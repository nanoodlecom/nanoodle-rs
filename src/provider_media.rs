//! Turn provider content handles into values the next node can actually use.
//! Keep signed file links intact. Only a content route at the configured
//! provider can receive credentials, including after any redirect.

use crate::local_media::{bytes_to_data_url, MEDIA_INLINE_MAX};
use crate::{Ctx, NanoodleError, Result};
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
        return Err(NanoodleError(
            "provider media needs an HTTP or HTTPS file URL".into(),
        ));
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
    NanoodleError("that URL is not a provider content file, so it was not fetched".into())
}

fn resolve_url(ctx: &Ctx, raw: &str) -> Result<String> {
    let base =
        Url::parse(&ctx.base_url).map_err(|_| NanoodleError("invalid provider base URL".into()))?;
    let current = base
        .join(raw)
        .map_err(|_| NanoodleError("invalid provider media URL".into()))?;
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
        .map_err(|_| NanoodleError("expected a hosted recording or an audio data URL".into()))?;
    check_file_url(&url)?;
    fetch(ctx, url, None)
}

fn fetch(ctx: &Ctx, mut current: Url, content_base: Option<&Url>) -> Result<String> {
    for _ in 0..5 {
        let mut request = ctx.agent.get(current.as_str());
        if content_base.is_some() && !ctx.api_key.is_empty() {
            request = request.header("Authorization", format!("Bearer {}", ctx.api_key));
        }
        let mut response = request
            .config()
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .call()
            .map_err(|_| NanoodleError("couldn't fetch provider media".into()))?;
        let status = response.status();
        if status.is_redirection() {
            current = response
                .headers()
                .get("location")
                .and_then(|s| s.to_str().ok())
                .filter(|s| !s.trim().is_empty())
                .and_then(|s| current.join(s).ok())
                .ok_or_else(|| {
                    NanoodleError("provider media redirect had no usable location".into())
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
        if !status.is_success() || status.as_u16() == 206 {
            return Err(NanoodleError(format!(
                "couldn't fetch provider media (HTTP {})",
                status.as_u16()
            )));
        }
        let mime = response
            .headers()
            .get("content-type")
            .and_then(|s| s.to_str().ok())
            .map(|s| {
                s.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase()
            })
            .filter(|s| {
                !matches!(
                    s.as_str(),
                    "" | "application/octet-stream" | "binary/octet-stream"
                ) && s
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"+-./_".contains(&b))
            });
        // Base64 uses four characters per three bytes, plus the data URL header.
        let max_bytes = MEDIA_INLINE_MAX / 4 * 3;
        if response
            .headers()
            .get("content-length")
            .and_then(|s| s.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
            .is_some_and(|n| n > max_bytes as u64)
        {
            return Err(too_large());
        }
        let bytes = response
            .body_mut()
            .with_config()
            .limit(max_bytes as u64)
            .read_to_vec()
            .map_err(|e| match e {
                ureq::Error::BodyExceedsLimit(_) => too_large(),
                _ => NanoodleError("couldn't read provider media".into()),
            })?;
        if bytes.is_empty() {
            return Err(NanoodleError(
                "the provider returned an empty media file".into(),
            ));
        }
        if matches!(
            mime.as_deref(),
            Some("text/html" | "application/json" | "application/problem+json")
        ) {
            return Err(NanoodleError(
                "the provider returned a page or message instead of a media file".into(),
            ));
        }
        let url = bytes_to_data_url(&bytes, mime.as_deref());
        if url.len() > MEDIA_INLINE_MAX {
            return Err(too_large());
        }
        return Ok(url);
    }
    Err(NanoodleError(
        "provider media redirect did not resolve to a file".into(),
    ))
}

fn too_large() -> NanoodleError {
    NanoodleError(
        "provider media is too large to send inline (about 4 MB maximum). Use a hosted file URL."
            .into(),
    )
}
