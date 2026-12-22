//! Reads nanoodle share links. Links are made by the editor; this only
//! decodes them:
//!
//! - `#g=` a workflow: base64url of gzipped graph JSON
//! - `#j=` the same without gzip
//! - `#a=` an app: gzipped JSON with the graph in `graph`; `#a=u` is not gzipped

use crate::client::{media_agent, Redirects, Request};
use crate::graph::{from_value, parse_graph_json, Graph, Warning};
use crate::media::b64_decode;
use crate::values::has_prefix;
use crate::{ErrorCode, NanoodleError, Result};
use flate2::bufread::{DeflateDecoder, MultiGzDecoder};
use serde_json::{json, Value};
use std::io::Read;
use url::Url;

const MAX_HOPS: usize = 5;

fn fragment(text: &str) -> Option<&str> {
    let text = text.strip_prefix('#').unwrap_or(text);
    ["ga=", "g=", "j=", "a="].iter().any(|kind| text.starts_with(kind)).then_some(text)
}

fn is_url(text: &str) -> bool {
    has_prefix(text, "http://") || has_prefix(text, "https://")
}

/// The fragment that holds a graph. Only what follows a URL's first `#`
/// counts.
fn fragment_of(reference: &str) -> Option<&str> {
    if is_url(reference) { fragment(reference.split_once('#')?.1) } else { fragment(reference) }
}

pub(crate) fn is_share_ref(text: &str) -> bool {
    let text = text.trim();
    is_url(text) || fragment(text).is_some()
}

fn bad(why: impl std::fmt::Display) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::InvalidGraph, format!("share link: {why}"))
}

/// Decode a link. One without a graph in it is a short link: its redirects
/// are followed, without any credentials, until one carries a graph.
pub(crate) fn decode(reference: &str) -> Result<Graph> {
    let mut link = reference.trim().to_owned();
    for _ in 0..MAX_HOPS {
        if let Some(fragment) = fragment_of(&link) {
            return decode_fragment(fragment);
        }
        let mut request = Request::get(link.as_str());
        request.redirects = Redirects::Manual;
        let response = request.send(media_agent())?.map_err(|e| {
            NanoodleError::with_code(ErrorCode::Network, format!("share link: could not resolve {link}: {}", NanoodleError::from(e).message))
        })?;
        let next = response.header("location").filter(|_| (300..400).contains(&response.status))
            .and_then(|next| Url::parse(&link).ok()?.join(next).ok());
        link = next.ok_or_else(|| bad(format!(
            "{link} answered {} with no #g=/#j=/#a= fragment and no redirect — open it in a browser and share the long nanoodle.com URL instead",
            response.status
        )))?.into();
    }
    match fragment_of(&link) {
        Some(fragment) => decode_fragment(fragment),
        None => Err(bad(format!("gave up after {MAX_HOPS} redirects without finding a share fragment"))),
    }
}

fn decode_fragment(fragment: &str) -> Result<Graph> {
    let (kind, payload) = fragment.split_once('=').unwrap_or_default();
    if kind == "ga" {
        return Err(bad("#ga= is the editor's handoff to the app builder, an internal format. Open the link in a browser and use Share to make a #g= workflow link instead."));
    }
    let what = format!("#{kind}=");
    let plain = if kind == "a" { payload.strip_prefix('u') } else { Some(payload).filter(|_| kind == "j") };
    let is_base64url = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    let encoded = plain.unwrap_or(payload);
    // Whole data never leaves one character over, but a link that was cut can.
    let encoded = if encoded.is_ascii() && encoded.len() % 4 == 1 { &encoded[..encoded.len() - 1] } else { encoded };
    let bytes = Some(encoded).filter(|text| is_base64url(text))
        .and_then(|text| b64_decode(&text.replace('-', "+").replace('_', "/")).ok())
        .ok_or_else(|| bad(format!("{what} payload is not base64url data — is the URL complete?")))?;
    let (text, intact) = if plain.is_some() { (bytes, true) } else { gunzip(&bytes) };
    let problem = match parse_graph_json(&text, "share link") {
        Ok(payload) if intact => {
            let graph = if kind == "a" { payload.get("graph").cloned().unwrap_or_default() } else { payload };
            return if kind == "a" && graph.is_null() { Err(bad("#a= app payload has no graph in it")) } else { from_value(graph) };
        }
        _ if intact => "payload decoded but is not valid JSON",
        _ => "payload is not valid gzip data",
    };
    // Chat apps and copying often damage a character or two. Everything a
    // run needs is in `nodes` and `links`, so look for those.
    let text = String::from_utf8_lossy(&text);
    let salvaged = salvage(&text).ok_or_else(|| bad(format!("{what} {problem} — the link may be truncated")))?;
    let mut graph = from_value(salvaged)?;
    let message = "this share link is damaged — its steps and wires were recovered, but copy the link again to be sure";
    graph.warnings.insert(0, Warning::new(ErrorCode::ShareLinkRecovered, message, None));
    Ok(graph)
}

/// The text, and whether the data was intact. Damaged data gives as much
/// text as can be read.
fn gunzip(bytes: &[u8]) -> (Vec<u8>, bool) {
    let mut text = Vec::new();
    if MultiGzDecoder::new(bytes).read_to_end(&mut text).is_ok() {
        return (text, true);
    }
    text.clear();
    if let Some(body) = gzip_body(bytes) {
        // Keeps what it read before the damage.
        let _ = DeflateDecoder::new(body).read_to_end(&mut text);
    }
    (text, false)
}

/// The compressed data after a gzip header.
fn gzip_body(bytes: &[u8]) -> Option<&[u8]> {
    let [0x1f, 0x8b, 8, flags, _, _, _, _, _, _, rest @ ..] = bytes else { return None };
    let mut rest = rest;
    if flags & 4 != 0 {
        let [low, high, extra @ ..] = rest else { return None };
        rest = extra.get(usize::from(u16::from_le_bytes([*low, *high]))..)?;
    }
    for text in [8, 16] {
        if flags & text != 0 {
            rest = &rest[rest.iter().position(|b| *b == 0)? + 1..];
        }
    }
    if flags & 2 != 0 { rest.get(2..) } else { Some(rest) }
}

fn salvage(text: &str) -> Option<Value> {
    let nodes = json_value(text, "nodes")?;
    let usable = |node: &Value| node["type"].is_string();
    if !nodes.as_array().is_some_and(|nodes| !nodes.is_empty() && nodes.iter().all(usable)) {
        return None;
    }
    let links = json_value(text, "links").filter(Value::is_array).unwrap_or_else(|| json!([]));
    Some(json!({ "nodes": nodes, "links": links }))
}

/// The list or object after the first `"key":` that parses. All attempts
/// together read the text a few times at most, so that a link that repeats
/// the key cannot take quadratic time.
fn json_value(text: &str, key: &str) -> Option<Value> {
    let needle = format!("\"{key}\"");
    let mut budget = 4 * text.len() + 1024;
    for (at, _) in text.match_indices(&needle) {
        let Some(rest) = text[at + needle.len()..].trim_start().strip_prefix(':') else { continue };
        let rest = rest.trim_start();
        let Some(end) = closing_bracket(rest, &mut budget) else {
            if budget == 0 { return None } else { continue }
        };
        if let Ok(value) = serde_json::from_str(&rest[..=end]) {
            return Some(value);
        }
    }
    None
}

/// Where the bracket that `text` starts with is closed.
fn closing_bracket(text: &str, budget: &mut usize) -> Option<usize> {
    if !text.starts_with(['[', '{']) {
        return None;
    }
    let (mut depth, mut in_string, mut escaped) = (0_usize, false, false);
    for (at, byte) in text.bytes().enumerate() {
        *budget = budget.checked_sub(1)?;
        match byte {
            _ if escaped => escaped = false,
            b'\\' if in_string => escaped = true,
            b'"' => in_string = !in_string,
            b'[' | b'{' if !in_string => depth += 1,
            b']' | b'}' if !in_string => {
                depth -= 1;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
    }
    None
}
