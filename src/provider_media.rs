//! Turn provider content handles into values the next node can actually use.
//! Keep signed file links intact. Only a content route at the configured
//! provider can receive credentials, including after any redirect.

use crate::client::{media_agent, Request};
use crate::media::{bytes_to_data_url, MEDIA_INLINE_MAX};
use crate::{Ctx, ErrorCode, NanoodleError, Result};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::time::Duration;
use url::Url;

pub(super) fn resolve_outputs(ctx: &Ctx, ty: &str, out: &mut Map<String, Value>) -> Result<()> {
    // Do not treat uploads, text, custom endpoints or layer metadata as handles.
    if !matches!(
        ty,
        "image"
            | "edit"
            | "inpaint"
            | "tvideo"
            | "ivideo"
            | "vedit"
            | "model3d"
            | "lipsync"
            | "music"
            | "tts"
            | "remix"
            | "cleanvoice"
    ) {
        return Ok(());
    }
    let mut cache = HashMap::<String, String>::new();
    let mut resolve = |value: &mut Value| -> Result<()> {
        let Value::String(raw) = value else {
            return Ok(());
        };
        let s = raw.trim();
        let root_path = s.starts_with('/') && !s.starts_with("//");
        if !root_path
            && !s.split_once(':').is_some_and(|(scheme, _)| {
                scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http")
            })
        {
            return Ok(());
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

fn check_file_url(url: &Url) -> Result<()> {
    if !matches!(url.scheme(), "https" | "http")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(NanoodleError::new("provider media needs an HTTP or HTTPS file URL"));
    }
    Ok(())
}

fn is_content(base: &Url, url: &Url) -> Result<bool> {
    check_file_url(url)?;
    if url.origin() != base.origin() {
        return Ok(false);
    }
    match url.path() {
        "/api/generate-video/content" | "/api/images/content" | "/v1/audio/content" => Ok(true),
        "/api" | "/v1" => Err(not_content()),
        path if path.starts_with("/api/") || path.starts_with("/v1/") => Err(not_content()),
        _ => Ok(false),
    }
}

fn not_content() -> NanoodleError {
    NanoodleError::new("that URL is not a provider content file, so it was not fetched")
}

fn resolve_url(ctx: &Ctx, raw: &str) -> Result<String> {
    let base =
        Url::parse(&ctx.base_url).map_err(|_| NanoodleError::new("invalid provider base URL"))?;
    let current = base
        .join(raw)
        .map_err(|_| NanoodleError::new("invalid provider media URL"))?;
    if !is_content(&base, &current)? {
        return Ok(if raw.starts_with('/') {
            current.into()
        } else {
            raw.to_owned()
        });
    }
    fetch(ctx, current, Some(&base))
}

/// Chat accepts inline audio only. Download a hosted track without any
/// provider credentials, even if the file redirects onto the API origin.
pub(super) fn download_recording(ctx: &Ctx, raw: &str) -> Result<String> {
    let url = Url::parse(raw)
        .map_err(|_| NanoodleError::new("expected a hosted recording or an audio data URL"))?;
    check_file_url(&url)?;
    fetch(ctx, url, None)
}

fn fetch(ctx: &Ctx, mut current: Url, content_base: Option<&Url>) -> Result<String> {
    for _ in 0..5 {
        // Base64 uses four characters per three bytes, plus the data URL header.
        let max_bytes = (MEDIA_INLINE_MAX / 4 * 3) as u64;
        let mut request = Request::get(current.as_str());
        request.max_redirects = Some(0);
        request.timeout = Some(Duration::from_secs(30));
        request.max_bytes = max_bytes;
        let (request, agent) = match content_base {
            Some(_) if !ctx.api_key.is_empty() => (ctx.authorized(request), &ctx.agent),
            _ => (request, media_agent()),
        };
        let response = request.send(agent)?.map_err(|_| failed("couldn't fetch provider media"))?;
        let status = response.status;
        if (300..400).contains(&status) {
            current = response
                .header("location")
                .filter(|s| !s.trim().is_empty())
                .and_then(|s| current.join(s).ok())
                .ok_or_else(|| {
                    NanoodleError::new("provider media redirect had no usable location")
                })?;
            if let Some(base) = content_base {
                if !is_content(base, &current)? {
                    // Hand the signed URL to the next step. No GET to the file host.
                    return Ok(current.into());
                }
            } else {
                check_file_url(&current)?;
            }
            continue;
        }
        if !response.ok() || status == 206 {
            return Err(NanoodleError::new(format!(
                "couldn't fetch provider media (HTTP {})",
                status
            )));
        }
        let mime = Some(response.mime()).filter(|s| {
            !matches!(s.as_str(), "" | "application/octet-stream" | "binary/octet-stream")
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-./_".contains(&b))
        });
        if response.header("content-length").and_then(|s| s.parse::<u64>().ok()).is_some_and(|n| n > max_bytes) {
            return Err(too_large());
        }
        let bytes = response.body.map_err(|e| match e {
            ureq::Error::BodyExceedsLimit(_) => too_large(),
            _ => failed("couldn't read provider media"),
        })?;
        if bytes.is_empty() {
            return Err(NanoodleError::new("the provider returned an empty media file"));
        }
        if matches!(
            mime.as_deref(),
            Some("text/html" | "application/json" | "application/problem+json")
        ) {
            return Err(NanoodleError::new("the provider returned a page or message instead of a media file"));
        }
        let url = bytes_to_data_url(&bytes, mime.as_deref());
        if url.len() > MEDIA_INLINE_MAX {
            return Err(too_large());
        }
        return Ok(url);
    }
    Err(NanoodleError::new("provider media redirect did not resolve to a file"))
}

fn failed(message: &str) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::Download, message)
}

fn too_large() -> NanoodleError {
    NanoodleError::with_code(
        ErrorCode::BodyTooLarge,"provider media is too large to send inline (about 4 MB maximum). Use a hosted file URL.")
}
