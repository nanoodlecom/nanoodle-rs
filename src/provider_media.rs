//! Turn provider content handles into values the next node can actually use.
//! Keep signed file links intact. Only a content route at the configured
//! provider can receive credentials, including after any redirect.

use crate::client::{fetch_file, media_agents, shown_url, Agents, Redirects, Request, MAX_HOPS};
use crate::inputs::Inputs;
use crate::media::{bytes_to_data_url, is_generic, is_page};
use crate::values::{has_prefix, is_hosted};
use crate::spec::{node_spec, Runs};
use crate::step::Step;
use crate::{stop, Ctx, ErrorCode, NanoodleError, Result};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::collections::HashMap;
use url::Url;

/// Fetch what a finished step made when only the provider's key opens it.
///
/// The answer was paid for, so a link that cannot be fetched stays in the
/// step's record. A missing picture of a batch is left out with a warning,
/// unless it is the chosen one: without that, or any other file, the step
/// fails, and the pictures that came inline are kept in its record.
pub(super) fn resolve_outputs(step: &Step, ty: &str, out: &mut Map<String, Value>) -> Result<()> {
    let Some(spec) = node_spec(ty).filter(|spec| spec.runs == Runs::Network) else { return Ok(()) };
    if ty == "decide" {
        return Ok(()); // it hands on pictures it was given
    }
    let mut cache = HashMap::new();
    let ports: Vec<String> = out.keys().filter(|port| spec.emits_media(port)).cloned().collect();
    let links: Vec<String> = ports.iter().flat_map(|port| match &out[port] {
        Value::Array(items) => items.iter().collect(),
        item => vec![item],
    }).filter_map(|item| absolute(step, item.as_str()?.trim())).collect();

    for port in &ports {
        let Some(Value::String(raw)) = out.get_mut(port) else { continue };
        if let Err(error) = resolve_file(step, raw, &mut cache) {
            for link in absolute(step, raw.trim()).into_iter().chain(links) {
                step.note_unfetched(link);
            }
            let pictures = out.get("images").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
            step.salvage(pictures.filter(|picture| has_prefix(picture, "data:")).map(str::to_owned).collect());
            return Err(naming_job(step, error));
        }
    }
    // The chosen picture is there. The others are extras.
    let Some(Value::Array(pictures)) = out.get_mut("images") else { return Ok(()) };
    let total = pictures.len();
    let mut missing = Vec::new();
    for (index, picture) in pictures.iter_mut().enumerate() {
        let Value::String(raw) = picture else { continue };
        let Err(error) = resolve_file(step, raw, &mut cache) else { continue };
        if let Some(link) = absolute(step, raw.trim()) {
            step.note_unfetched(link);
        }
        stop::current().check()?;
        let message = format!("picture {} of {total} is missing — {}", index + 1, error.message);
        step.warn(error.code.unwrap_or(ErrorCode::Download), message);
        missing.push(index);
    }
    // `layers` describes the pictures one by one.
    for port in ["images", "layers"] {
        if let Some(Value::Array(items)) = out.get_mut(port) {
            let mut index = 0..;
            items.retain(|_| index.next().is_some_and(|index| !missing.contains(&index)));
        }
    }
    Ok(())
}

/// Say where a finished job's result can still be found.
fn naming_job(step: &Step, mut error: NanoodleError) -> NanoodleError {
    if let (Some(ErrorCode::Download), Some(job)) = (error.code, step.ledger().run_id) {
        error.message = format!("{} — the finished result is NanoGPT job {job}", error.message);
    }
    error
}

/// A link with its site, if it is one.
fn absolute(ctx: &Ctx, link: &str) -> Option<String> {
    if is_hosted(link) {
        return Some(link.to_owned());
    }
    let path = Some(link).filter(|link| link.starts_with('/') && !link.starts_with("//"))?;
    Some(Url::parse(&ctx.base_url).ok()?.join(path).ok()?.into())
}

/// Replace a provider link by what it leads to. A picture may appear both as
/// the chosen output and in the batch, and is fetched once.
fn resolve_file(ctx: &Ctx, raw: &mut String, cache: &mut HashMap<String, String>) -> Result<()> {
    let link = raw.trim();
    if link.is_empty() || has_prefix(link, "data:") {
        return Ok(());
    }
    // Whatever a provider calls a result, only a web link or the file itself
    // may become an output.
    if !is_hosted(link) && !(link.starts_with('/') && !link.starts_with("//")) {
        return Err(refused("the result is not an http(s) link"));
    }
    *raw = match cache.get(link) {
        Some(resolved) => resolved.clone(),
        None => {
            let resolved = resolve_url(ctx, link)?;
            cache.insert(link.to_owned(), resolved.clone());
            resolved
        }
    };
    Ok(())
}

/// Resolve provider links that arrive on media wires, such as one kept in a
/// Text step, before the step puts them in a request.
pub(super) fn resolve_inputs<'i>(ctx: &Ctx, inputs: &'i Inputs) -> Result<Cow<'i, Inputs>> {
    let mut inputs = Cow::Borrowed(inputs);
    let links: Vec<(String, String)> = inputs.media_links().map(|(port, link)| (port.to_owned(), link.to_owned())).collect();
    for (port, link) in links {
        let resolved = resolve_url(ctx, &link)?;
        if resolved != link {
            inputs.to_mut().set(port, resolved);
        }
    }
    Ok(inputs)
}

/// The exact paths that answer with a file. A prefix is not enough.
const CONTENT_PATHS: [&str; 4] =
    ["/api/generate-video/content", "/api/images/content", "/v1/audio/content", "/v1/media/content"];

fn refused(message: impl Into<String>) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::Download, message)
}

fn check_file_url(url: &Url) -> Result<()> {
    if !matches!(url.scheme(), "https" | "http") || !url.username().is_empty() || url.password().is_some() {
        return Err(refused("provider media needs an HTTP or HTTPS file URL"));
    }
    Ok(())
}

/// True for a content path, false for a public link. The rest of the
/// provider's API is refused: its answer would be fetched with the caller's
/// key and end up in an output.
fn needs_key(base: &Url, url: &Url) -> Result<bool> {
    check_file_url(url)?;
    let path = url.path();
    let is_api = ["/api", "/v1"].iter().any(|root| path.strip_prefix(root).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')));
    if url.origin() != base.origin() || !is_api {
        return Ok(false);
    }
    if CONTENT_PATHS.contains(&path) {
        return Ok(true);
    }
    Err(refused(format!("{} is not a provider content file, so it was not fetched", shown_url(url))))
}

/// A link anybody can open, or a data: URL that holds the file. Its size does
/// not matter here: only a request body has a limit.
fn resolve_url(ctx: &Ctx, raw: &str) -> Result<String> {
    let base = match Url::parse(&ctx.base_url) {
        Ok(base) => base,
        // Local steps work without a provider, and a web link is not its.
        Err(_) if is_hosted(raw) => return Ok(raw.to_owned()),
        Err(_) => return Err(NanoodleError::new("invalid provider base URL")),
    };
    let mut current = base.join(raw).map_err(|_| refused("invalid provider media URL"))?;
    if !needs_key(&base, &current)? {
        return Ok(if raw.starts_with('/') { current.into() } else { raw.to_owned() });
    }
    for _ in 0..MAX_HOPS {
        let request = ctx.authorized_file(Request::get(current.as_str()));
        let answer = fetch(Request { redirects: Redirects::Manual, ..request }, &ctx.agents, &current)?;
        match answer {
            Fetched::File(bytes, mime) => return Ok(bytes_to_data_url(&bytes, mime.as_deref())),
            Fetched::Moved(next) => current = next,
        }
        if !needs_key(&base, &current)? {
            // Hand the signed link to the next step. No request to the file host.
            return Ok(current.into());
        }
    }
    Err(refused(format!("{} keeps redirecting and did not lead to a file", shown_url(&current))))
}

/// Chat accepts inline audio only. Download a hosted track without any
/// provider credentials, even if the file redirects onto the API origin.
pub(super) fn download_recording(raw: &str) -> Result<String> {
    let mut current = Url::parse(raw).map_err(|_| refused("expected a hosted recording or an audio data URL"))?;
    for _ in 0..MAX_HOPS {
        check_file_url(&current)?;
        let request = Request { redirects: Redirects::Manual, ..Request::get(current.as_str()) };
        match fetch(request, media_agents(), &current)? {
            Fetched::File(bytes, mime) => return Ok(bytes_to_data_url(&bytes, mime.as_deref())),
            Fetched::Moved(next) => current = next,
        }
    }
    Err(refused(format!("{} keeps redirecting and did not lead to a file", shown_url(&current))))
}

enum Fetched {
    /// With its type, unless that says nothing.
    File(Vec<u8>, Option<String>),
    Moved(Url),
}

fn fetch(request: Request, agents: &Agents, url: &Url) -> Result<Fetched> {
    let shown = shown_url(url);
    let response = fetch_file(&request, agents).map_err(|error| match error.code {
        Some(ErrorCode::Network | ErrorCode::Timeout) => refused(format!("couldn't fetch {shown} (the connection failed three times)")),
        _ => error,
    })?;
    if matches!(response.status, 300..=399) {
        return response.redirect().filter(|to| !to.trim().is_empty()).and_then(|to| url.join(to).ok()).map(Fetched::Moved)
            .ok_or_else(|| refused(format!("{shown} redirected to no usable location")));
    }
    // Nothing asked for a part of the file.
    if !response.ok() || response.status == 206 {
        return Err(refused(format!("couldn't fetch {shown} (HTTP {})", response.status)));
    }
    let mime = response.mime();
    let bytes = response.body.unwrap_or_default();
    if bytes.is_empty() {
        return Err(refused(format!("{shown} answered with an empty file")));
    }
    if is_page(&mime) {
        return Err(refused(format!("{shown} answered with a page or message instead of a media file")));
    }
    let usable = !is_generic(&mime) && mime.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-./_".contains(&b));
    Ok(Fetched::File(bytes, usable.then_some(mime)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::node_type_names;

    /// A link that needs the key is no use as an output.
    #[test]
    fn every_file_a_provider_step_makes_is_resolved() {
        let mut checked = 0;
        for ty in node_type_names() {
            let spec = node_spec(ty).unwrap();
            let files: Vec<_> = spec.outputs.iter().filter(|port| port.kind.is_media()).map(|port| &port.name).collect();
            if spec.runs != Runs::Network || ty == "decide" {
                continue;
            }
            for port in files {
                let ctx = Ctx::new("http://127.0.0.1:9", "k");
                let step = Step::detached(&ctx);
                let mut out = Map::from_iter([(port.clone(), Value::from("/api/v1/not-a-file"))]);
                let error = resolve_outputs(&step, ty, &mut out).unwrap_err();
                assert_eq!(error.code, Some(ErrorCode::Download), "{ty}.{port}");
                assert_eq!(step.take_unfetched().links[0], "http://127.0.0.1:9/api/v1/not-a-file");
                checked += 1;
            }
        }
        assert!(checked > 12);
    }
}
