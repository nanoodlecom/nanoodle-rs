//! Turn provider content handles into values the next node can actually use.
//! Keep signed file links intact. Only a content route at the configured
//! provider can receive credentials, including after any redirect.

use crate::client::{fetch_file, media_agent, shown_url, Redirects, Request, MAX_HOPS};
use crate::inputs::Inputs;
use crate::media::{bytes_to_data_url, is_generic, is_page};
use crate::values::{has_prefix, is_hosted};
use crate::{Ctx, ErrorCode, NanoodleError, Result};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::collections::HashMap;
use std::time::Duration;
use url::Url;

/// `job` is the provider's id of the paid job, so that an error says where
/// its result can still be found.
pub(super) fn resolve_outputs(ctx: &Ctx, ty: &str, out: &mut Map<String, Value>, job: Option<&str>) -> Result<()> {
    // Do not treat uploads, text, custom endpoints or layer metadata as handles.
    if !matches!(
        ty,
        "image" | "edit" | "inpaint" | "tvideo" | "ivideo" | "vedit" | "model3d" | "lipsync" | "music" | "tts" | "remix" | "cleanvoice"
    ) {
        return Ok(());
    }
    resolve_ports(ctx, ty, out).map_err(|mut error| {
        if let (Some(ErrorCode::Download), Some(job)) = (error.code, job) {
            error.message = format!("{} — the finished result is NanoGPT job {job}", error.message);
        }
        error
    })
}

fn resolve_ports(ctx: &Ctx, ty: &str, out: &mut Map<String, Value>) -> Result<()> {
    let mut cache = HashMap::<String, String>::new();
    let mut resolve = |value: &mut Value| -> Result<()> {
        let Value::String(raw) = value else {
            return Ok(());
        };
        let s = raw.trim();
        if s.is_empty() || has_prefix(s, "data:") {
            return Ok(());
        }
        // Whatever a provider calls a result, only a web link or the file
        // itself may become an output.
        if !is_hosted(s) && !(s.starts_with('/') && !s.starts_with("//")) {
            return Err(refused("the result is not an http(s) link"));
        }
        // An image may appear both in the selected output and in the batch.
        if let Some(previous) = cache.get(s) {
            *raw = previous.clone();
        } else {
            let resolved = resolve_url(ctx, s)?;
            cache.insert(s.to_owned(), resolved.clone());
            *raw = resolved;
        }
        Ok(())
    };
    for (port, value) in out {
        if port == "images" {
            if let Value::Array(items) = value {
                for item in items {
                    resolve(item)?;
                }
            }
        } else if matches!(
            port.as_str(),
            "image"
                | "video"
                | "audio"
                | "matte"
                | "cutout"
                | "model"
                | "depth"
                | "normals"
                | "mask"
                | "points"
        ) || (ty == "model3d"
            && port
                .strip_prefix("model")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())))
        {
            resolve(value)?;
        }
    }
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
        let request = ctx.authorized(Request { timeout: Some(FILE_TIMEOUT), ..Request::get(current.as_str()) });
        let answer = fetch(Request { redirects: Redirects::Manual, ..request }, &ctx.agent, &current)?;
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
        let request = Request { timeout: Some(FILE_TIMEOUT), redirects: Redirects::Manual, ..Request::get(current.as_str()) };
        match fetch(request, media_agent(), &current)? {
            Fetched::File(bytes, mime) => return Ok(bytes_to_data_url(&bytes, mime.as_deref())),
            Fetched::Moved(next) => current = next,
        }
    }
    Err(refused(format!("{} keeps redirecting and did not lead to a file", shown_url(&current))))
}

/// How long one try to read a file may take.
const FILE_TIMEOUT: Duration = Duration::from_secs(300);

enum Fetched {
    /// With its type, unless that says nothing.
    File(Vec<u8>, Option<String>),
    Moved(Url),
}

fn fetch(request: Request, agent: &ureq::Agent, url: &Url) -> Result<Fetched> {
    let shown = shown_url(url);
    let response = fetch_file(&request, agent).map_err(|error| match error.code {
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
