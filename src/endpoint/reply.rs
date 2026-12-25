//! What a custom endpoint answered. Servers differ in where they put a
//! result, so each mode looks in every place the editor knows.

use super::Mode;
use crate::media::{b64_image_mime, bytes_to_data_url, is_generic, is_no_file, sniff_mime};
use crate::step::{empty_result, Reply};
use crate::values::{has_prefix, is_hosted, object, pretty_json, value_text};
use crate::{ErrorCode, NanoodleError, Result};
use serde_json::{json, Map, Value};
use url::Url;

type Ports = Map<String, Value>;

fn shape(mode: Mode) -> &'static str {
    match mode {
        Mode::Chat => "OpenAI chat JSON { choices:[{ message:{ content } }] }",
        Mode::Image => "{ data:[{ b64_json }] } or { data:[{ url }] }",
        Mode::Video => "{ \"url\" } or NanoGPT { output: { video: { url } } }",
        Mode::Audio => "{ \"url\" } or a binary audio body",
        Mode::Json => "{ \"text\" } or { \"data\": ... }",
    }
}

fn one_line(text: &str, max: usize) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect()
}

fn is_web_page(text: &str) -> bool {
    let low = text.to_ascii_lowercase();
    ["<html", "<body", "<!doctype"].iter().any(|tag| low.contains(tag))
}

/// The text of the first of these places that has any.
fn first_text<'a>(answer: &'a Value, places: &[&str]) -> Option<&'a str> {
    places.iter().find_map(|place| answer.pointer(place)?.as_str().filter(|text| !text.trim().is_empty()))
}

/// What the server itself says went wrong.
fn server_message(answer: &Value) -> Option<String> {
    first_text(answer, &["/error", "/error/message", "/message", "/detail", "/title"]).map(|text| one_line(text, 800))
}

/// Why a request came back with an error status.
pub(super) fn refusal(status: u16, body: &[u8]) -> String {
    let body: String = String::from_utf8_lossy(body).chars().take(800).collect();
    let hint = match status {
        404 => Some("check the custom endpoint URL"),
        401 | 403 => Some("check the Authorization field"),
        405 => Some("this endpoint must accept POST"),
        413 => Some("payload too large; send a smaller body"),
        415 => Some("send JSON (Content-Type: application/json)"),
        _ => None,
    };
    // Some servers write their own status in front of the JSON.
    let json = body.split_once(':').filter(|(start, _)| start.len() == 3 && start.bytes().all(|b| b.is_ascii_digit())).map_or(&*body, |(_, rest)| rest);
    if let Some(said) = serde_json::from_str(json).ok().as_ref().and_then(server_message) {
        return hint.map_or(said.clone(), |hint| format!("{said} — {hint}"));
    }
    if is_web_page(&body) {
        return format!("{status} — the URL returned a web page, not JSON; check the custom endpoint URL");
    }
    if let Some(hint) = hint {
        return format!("{status} — {hint}");
    }
    match body.trim_start().chars().next() {
        None => format!("{status} — the endpoint returned an error with no body; check the URL and mode"),
        Some('{' | '[') => format!("{status} — the endpoint rejected the request (check URL, mode, and the posted JSON)"),
        Some(_) => format!("{status}: {}", one_line(&body, 160)),
    }
}

/// A link in the answer. A relative one belongs to the endpoint, never to
/// NanoGPT, whose key could otherwise be sent for it.
fn link(raw: &str, endpoint: &Url) -> Result<String> {
    let raw = raw.trim();
    if has_prefix(raw, "data:") || is_hosted(raw) && Url::parse(raw).is_ok() {
        return Ok(raw.to_owned());
    }
    endpoint.join(raw).ok().filter(|url| matches!(url.scheme(), "http" | "https")).map(String::from)
        .ok_or_else(|| NanoodleError::with_code(ErrorCode::Download, "the endpoint's result is not an http(s) link"))
}

fn chat(answer: &Value) -> Option<Ports> {
    let text = match answer.pointer("/choices/0/message/content")? {
        Value::Null => return None,
        Value::Array(parts) => parts.iter().filter_map(|part| part["text"].as_str()).collect(),
        other => value_text(other),
    };
    Some(object("text", text))
}

fn image(answer: &Value, endpoint: &Url) -> Result<Option<Ports>> {
    let pictures = answer["data"].as_array().into_iter().flatten().filter_map(|item| {
        if let Some(bytes) = first_text(item, &["/b64_json"]) {
            return Some(Ok(format!("data:{};base64,{bytes}", b64_image_mime(bytes))));
        }
        first_text(item, &["/url"]).map(|url| link(url, endpoint))
    });
    let pictures = pictures.collect::<Result<Vec<_>>>()?;
    let Some(first) = pictures.first() else { return Ok(None) };
    Ok(Some(Ports::from_iter([("image".into(), json!(first)), ("images".into(), json!(pictures))])))
}

/// Does this look like a debugging server that sends back what it was sent?
fn is_echo(answer: &Value) -> bool {
    let has = |key: &str| answer.get(key).is_some_and(|value| !value.is_null());
    answer["headers"].is_object() && (answer.get("data").is_some() || answer.get("json").is_some())
        && (has("url") || has("origin") || has("method"))
}

fn echoed(answer: &Value) -> &Value {
    answer.get("json").filter(|json| !json.is_null()).unwrap_or(&answer["data"])
}

/// A value as text: structure becomes indented JSON.
fn shown(value: &Value) -> String {
    if matches!(value, Value::Array(_) | Value::Object(_)) { pretty_json(value) } else { value_text(value) }
}

/// The text in a value that can itself be JSON in text, or wrap a `text`.
fn unwrapped(value: &Value) -> String {
    match value {
        Value::String(text) => match serde_json::from_str(text) {
            Ok(inner @ (Value::Array(_) | Value::Object(_))) => unwrapped(&inner),
            _ => text.clone(),
        },
        Value::Object(_) if is_echo(value) => unwrapped(echoed(value)),
        Value::Object(fields) => shown(fields.get("text").filter(|text| !text.is_null()).unwrap_or(value)),
        other => shown(other),
    }
}

fn free_json(answer: &Value) -> Option<Ports> {
    let text = if is_echo(answer) {
        unwrapped(echoed(answer))
    } else if let Some(text) = answer.get("text").filter(|text| !text.is_null()) {
        shown(text)
    } else {
        unwrapped(answer.get("data")?)
    };
    Some(object("text", text))
}

/// The step's outputs, or why the answer holds none.
pub(super) fn parse(mode: Mode, reply: &Reply, endpoint: &Url) -> Result<Ports> {
    let Reply { mime, bytes, .. } = reply;
    if mode == Mode::Audio && !mime.contains("json") {
        if is_no_file(&bytes, mime, false) {
            let got = if bytes.is_empty() { "empty" } else { mime };
            return Err(empty_result(format!("no audio in response ({got}) — return {}", shape(mode))));
        }
        let sniffed = Some(sniff_mime(bytes)).filter(|mime| mime.starts_with("audio/")).unwrap_or("audio/mpeg");
        return Ok(object("audio", bytes_to_data_url(bytes, Some(if is_generic(mime) { sniffed } else { mime }))));
    }
    let text = String::from_utf8_lossy(bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    if text.trim().is_empty() {
        return Err(empty_result("empty response — the endpoint returned no body; check the URL and mode"));
    }
    let Ok(answer) = serde_json::from_str::<Value>(text) else {
        return Err(empty_result(if is_web_page(text) || mime == "text/html" {
            format!("the endpoint returned a web page, not JSON — check the URL (it must POST {})", shape(mode))
        } else {
            format!("response is not JSON — return {} (got: {})", shape(mode), one_line(text, 80))
        }));
    };
    let linked = |port: &str, places: &[&str]| -> Result<Option<Ports>> {
        first_text(&answer, places).map(|url| Ok(object(port, link(url, endpoint)?))).transpose()
    };
    let (found, wanted) = match mode {
        Mode::Chat => (chat(&answer), "no text in response"),
        Mode::Image => (image(&answer, endpoint)?, "no image in response"),
        Mode::Video => (linked("video", &[
            "/url", "/videoUrl", "/data/output/video/url", "/data/output/url", "/data/output/video/0/url",
            "/output/video/url", "/output/url", "/output/video/0/url", "/data/url",
        ])?, "no video url in response"),
        Mode::Audio => (linked("audio", &["/url", "/audioUrl", "/data/url", "/data/audioUrl"])?, "no audio url in response"),
        Mode::Json => (free_json(&answer), "json mode expected text or data"),
    };
    found.ok_or_else(|| {
        // Some servers report an error with status 200. Theirs says more.
        let said = answer.get("error").filter(|error| !matches!(error, Value::Null | Value::Bool(false))).and_then(|_| server_message(&answer));
        empty_result(match said {
            Some(said) => format!("the endpoint answered with an error: {said}"),
            None => format!("{wanted} — return {}", shape(mode)),
        })
    })
}
