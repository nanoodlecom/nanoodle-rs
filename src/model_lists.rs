//! The provider's lists of models. A run asks for one only when a text wire
//! goes into a setting of a step, or a recording into a Speech step, and no
//! catalog was given that has its model: without the list the text cannot be
//! read (`wired_settings.rs`), and nothing says whether the model copies a
//! voice (`voice_sample.rs`).

use crate::client::{fetch_file, http_error, parse_json, read_error, Redirects, Request, USER_AGENT};
use crate::{stop, Ctx, Result};
use serde_json::{Map, Value};
use std::time::Duration;

/// The catalog list with the models of a step type. None for a step that
/// NanoGPT does not run.
pub(crate) fn list_of(ty: &str) -> Option<&'static str> {
    Some(match ty {
        "llm" | "vision" | "game" | "draw2d" | "build3d" => "chat",
        "decide" => "decision",
        "image" | "edit" | "inpaint" => "image",
        "tvideo" | "ivideo" | "vedit" | "lipsync" => "video",
        "music" | "remix" | "tts" | "transcribe" | "cleanvoice" => "audio",
        "model3d" => "model3d",
        _ => return None,
    })
}

/// The models of one kind. The list is public, so the key stays at home.
fn load(ctx: &Ctx, kind: &str) -> Result<Vec<Value>> {
    const LIMIT: Duration = Duration::from_secs(30);
    let url = format!("{}/api/v1/{kind}-models", ctx.base_url);
    let request = Request { timeout: Some(LIMIT), redirects: Redirects::AtHome, ..Request::get(url) }.header("User-Agent", USER_AGENT);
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

/// The client with these lists behind the rows that were given. One that does
/// not come adds nothing.
pub(crate) fn with_model_lists(ctx: &Ctx, kinds: &[&'static str]) -> Ctx {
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
