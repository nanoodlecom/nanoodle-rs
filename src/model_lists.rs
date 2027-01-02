//! The provider's lists of models. A run asks for one only when no catalog was
//! given that has a step's model, and its settings, wires or job need a row
//! (`planned_settings.rs`). A row can also say whether the model copies a
//! voice (`voice_sample.rs`) or how much text or audio it takes at once.

use crate::client::{fetch_file, http_error, parse_json, read_error, Redirects, Request, USER_AGENT};
use crate::once::Once;
use crate::values::object;
use crate::{cat_item, stop, Ctx, ErrorCode, NanoodleError, Node, Result};
use serde_json::{Map, Value};
use std::sync::Arc;
use std::time::Duration;

/// How long to wait for a list, all attempts together.
const LIMIT: Duration = if cfg!(test) { Duration::from_millis(1500) } else { Duration::from_secs(30) };

/// The catalog list with the models of a step type. None for a step that
/// NanoGPT does not run.
pub(crate) fn list_of(ty: &str) -> Option<&'static str> {
    Some(match ty {
        "llm" | "vision" | "game" | "draw2d" | "skeleton" | "build3d" | "trainnet" | "animated" | "facerig" | "motiondirector" | "artdirector" => "chat",
        "decide" => "decision",
        "image" | "edit" | "inpaint" => "image",
        "tvideo" | "ivideo" | "vedit" | "lipsync" => "video",
        "music" | "remix" | "tts" | "transcribe" | "cleanvoice" | "splitsong" | "videosound" => "audio",
        "model3d" => "model3d",
        _ => return None,
    })
}

/// The error for a step that only the row of its model can explain, when no
/// list has it. `what` is how the website calls the list.
pub(crate) fn no_entry(what: &str, rows: Option<&Value>, model: &str) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::UnsupportedModelInput, if rows.and_then(Value::as_array).is_some_and(|rows| !rows.is_empty()) {
        format!("The {what} model list has no “{model}”, so nothing says how to ask it for this. Pick another model.")
    } else {
        format!("The {what} model list is unavailable. Check your connection and try again once it loads.")
    })
}

/// The models of one kind. The list is public, so the key stays at home.
fn load(ctx: &Ctx, kind: &str) -> Result<Vec<Value>> {
    let _loading = stop::enter(stop::current().at_most(LIMIT));
    let name = if kind == "model3d" { "3d" } else { kind };
    let url = format!("{}/api/v1/{name}-models", ctx.base_url);
    let request = Request { redirects: Redirects::AtHome, ..Request::get(url) }.header("User-Agent", USER_AGENT);
    let response = fetch_file(&request, &ctx.agents)?;
    let ok = response.ok();
    let bytes = response.body.map_err(|error| read_error(&error))?;
    if !ok {
        return Err(http_error(response.status, &response.headers, &bytes));
    }
    Ok(match parse_json(&bytes)? {
        Value::Array(rows) => rows,
        mut answer => answer.get_mut("data").map(Value::take).and_then(|rows| match rows {
            Value::Array(rows) => Some(rows),
            _ => None,
        }).unwrap_or_default(),
    })
}

/// The lists that the steps of a run ask for, by kind.
pub(crate) type Lists = Once<Arc<Value>>;

/// The application supplies the catalog for its own endpoints. A list read
/// during this run describes only the default provider, even when two models
/// have the same name. Preflight and execution must use the same client.
pub(crate) struct ModelClients<'a> {
    pub host: &'a Ctx,
    with_lists: Option<Ctx>,
}

impl<'a> ModelClients<'a> {
    pub fn new(host: &'a Ctx) -> Self {
        Self { host, with_lists: None }
    }

    pub fn load(&mut self, kinds: &[&'static str]) {
        self.with_lists = Some(with_model_lists(self.host, kinds));
    }

    /// No list will arrive later for a host-selected endpoint.
    pub fn final_catalog(&self, node: &Node) -> bool {
        self.with_lists.is_some() || self.host.endpoints.contains_key(&node.id)
    }

    pub fn for_node(&self, node: &Node) -> &Ctx {
        match &self.with_lists {
            Some(ctx) if !self.host.endpoints.contains_key(&node.id) => ctx,
            _ => self.host,
        }
    }

    pub fn catalog(&self, node: &Node) -> Option<&Value> {
        self.for_node(node).catalog.as_ref()
    }
}

/// The catalog row of a model that no list has: of the provider's own list.
pub(crate) fn listed_row(ctx: &Ctx, lists: &Lists, kind: &'static str, model: &str) -> Result<Option<Value>> {
    let list = lists.get(kind.into(), || Arc::new(object(kind, load(ctx, kind).unwrap_or_default()).into()))?;
    Ok(cat_item(&list, kind, model).cloned())
}

/// The client with these lists behind the rows that were given. One that does
/// not come adds nothing.
fn with_model_lists(ctx: &Ctx, kinds: &[&'static str]) -> Ctx {
    let stop = stop::current();
    let lists: Vec<Vec<Value>> = std::thread::scope(|scope| {
        let loading: Vec<_> = kinds.iter().map(|kind| {
            let stop = stop.clone();
            scope.spawn(move || {
                let _current = stop::enter(stop);
                load(ctx, kind).unwrap_or_default()
            })
        }).collect();
        loading.into_iter().map(|list| list.join().unwrap_or_default()).collect()
    });
    let mut catalog = ctx.catalog.as_ref().and_then(Value::as_object).cloned().unwrap_or_else(Map::new);
    for (kind, list) in kinds.iter().zip(lists) {
        let given = catalog.get_mut(*kind).and_then(Value::as_array_mut).map(std::mem::take).unwrap_or_default();
        catalog.insert((*kind).to_owned(), given.into_iter().chain(list).collect());
    }
    ctx.with_catalog(catalog.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{Provider, Reply};
    use std::time::Instant;

    #[test]
    fn the_motion_director_uses_chat_rows_but_never_requests_a_chat_list() {
        assert_eq!(list_of("motiondirector"), Some("chat"));
        assert_eq!(crate::planned_settings::missing_list("motiondirector", Some("m"), &[], None, true), None);
        assert_eq!(crate::planned_settings::missing_list("motiondirector", None, &[], None, true), None);
    }

    #[test]
    fn all_attempts_together_have_one_time_limit() {
        let provider = Provider::start(|_| Reply { delay: LIMIT * 3 / 4, ..Reply::status(503) });
        let start = Instant::now();
        let ctx = with_model_lists(&provider.ctx(), &["image"]);
        assert_eq!(ctx.catalog.unwrap()["image"], Value::Array(Vec::new()));
        assert!(start.elapsed() < LIMIT * 2, "{:?}", start.elapsed());
        assert!(provider.requests().len() < 3);
    }
}
