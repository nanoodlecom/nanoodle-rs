//! Custom endpoint: POSTs a NanoGPT-shaped body to a server the graph names.
//!
//! The request goes straight to that server and never carries the NanoGPT
//! key; its only login is the step's `auth` field. What it costs is that
//! server's business, so nothing here counts towards the run's cost.

mod reply;
mod target;

use crate::client::{Redirects, Request};
use crate::inputs::Inputs;
use crate::local_links::{is_local_link, strangers_link, Origin, Writers};
use crate::media::sound_format;
use crate::nodes::{trimmed, NodeOutcome};
use crate::provider_media::download_recording;
use crate::spec::{Kind, Port};
use crate::step::Step;
use crate::unset::js_trim;
use crate::values::{is_hosted, json_bytes, value_text};
use crate::{ErrorCode, NanoodleError, Node, Result};
use serde_json::{json, Map, Value};
use std::borrow::Cow;

/// What the endpoint is asked for, and how its answer is read.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Chat,
    Image,
    Video,
    Audio,
    Json,
}

impl Mode {
    const ALL: [(&'static str, Mode); 5] =
        [("chat", Mode::Chat), ("image", Mode::Image), ("video", Mode::Video), ("audio", Mode::Audio), ("json", Mode::Json)];

    fn parse(text: &str) -> Option<Mode> {
        Self::ALL.iter().find(|(name, _)| text.eq_ignore_ascii_case(name)).map(|(_, mode)| *mode)
    }
}

/// Refuse a stored address that no request may go to.
pub(crate) fn check_stored(node: &Node) -> Result<()> {
    target::allowed(&target::resolve(node, &Inputs::default()).0).map(drop)
}

/// Is the prompt of this step its text input too? Only JSON is sent beside it.
pub(crate) fn takes_prompt(node: &Node, route: &Inputs) -> bool {
    target::resolve(node, route).1 != Mode::Json
}

/// Is the server on this computer or its own network?
pub(crate) fn is_at_home(node: &Node, inputs: &Inputs) -> bool {
    is_local_link(&target::resolve(node, inputs).0)
}

/// In a chat the sound itself goes out, so it must not come from a link that
/// stays closed. `writers` had a part in it.
pub(crate) fn check_sound(node: &Node, inputs: &Inputs, writers: &Writers) -> Result<()> {
    match inputs.text("audio").filter(|link| is_local_link(link) && writers.origin(link) == Origin::Stranger) {
        Some(link) if target::resolve(node, inputs).1 == Mode::Chat => Err(strangers_link(link)),
        _ => Ok(()),
    }
}

/// The port a step's stored settings lead to. A wire can still change it.
pub(crate) fn stored_output_port(node: &Node) -> Port {
    let (name, kind) = match target::resolve(node, &Inputs::default()).1 {
        Mode::Image => ("image", Kind::Image),
        Mode::Video => ("video", Kind::Video),
        Mode::Audio => ("audio", Kind::Audio),
        Mode::Chat | Mode::Json => ("text", Kind::Text),
    };
    Port { name: name.into(), kind }
}

/// What to say with the request. Text on a wire wins over the stored prompt.
fn prompt_of(node: &Node, inputs: &Inputs) -> String {
    match inputs.get("text").filter(|value| !value.is_null()) {
        Some(text) => js_trim(&value_text(text)).to_owned(),
        None => trimmed(node, "prompt"),
    }
}

fn request_body(mode: Mode, node: &Node, inputs: &Inputs) -> Result<Value> {
    // An empty wire brings nothing.
    let media = |port: &str| inputs.get(port).filter(|value| !matches!(value, Value::Null | Value::Bool(false)) && *value != "");
    let linked = |value: &Value| value.as_str().is_some_and(is_hosted);
    let prompt = prompt_of(node, inputs);
    let model = Some(trimmed(node, "model")).filter(|model| !model.is_empty()).unwrap_or_else(|| "local".into());
    let mut body = Map::from_iter([("model".to_owned(), json!(model))]);
    match mode {
        Mode::Chat => {
            let mut messages = Vec::new();
            let system = trimmed(node, "system");
            if !system.is_empty() {
                messages.push(json!({ "role": "system", "content": system }));
            }
            let mut parts = Vec::new();
            match media("image") {
                Some(Value::Array(images)) => parts.extend(images.iter().map(|url| json!({ "type": "image_url", "image_url": { "url": url } }))),
                Some(url) => parts.push(json!({ "type": "image_url", "image_url": { "url": url } })),
                None => {}
            }
            if let Some(sound) = media("audio").map(value_text) {
                // The message carries the sound itself, so a link is followed
                // first, without anybody's login.
                let sound = if is_hosted(&sound) { Cow::Owned(download_recording(&sound, false)?) } else { Cow::Borrowed(&*sound) };
                let data = sound.strip_prefix("data:").map_or(&*sound, |rest| rest.split_once(',').map_or("", |(_, data)| data));
                let format = Some(sound_format(&sound)).filter(|format| !format.is_empty()).unwrap_or_else(|| "wav".into());
                parts.push(json!({ "type": "input_audio", "input_audio": { "data": data, "format": format } }));
            }
            let content = if parts.is_empty() {
                json!(prompt)
            } else {
                parts.insert(0, json!({ "type": "text", "text": prompt }));
                Value::Array(parts)
            };
            messages.push(json!({ "role": "user", "content": content }));
            body.insert("messages".into(), json!(messages));
            body.insert("temperature".into(), json!(0.8));
        }
        Mode::Image => {
            let size = node.field_str("size").filter(|size| !size.is_empty()).unwrap_or_else(|| "1024x1024".into());
            body.extend([("size".into(), json!(size)), ("n".into(), json!(1)), ("response_format".into(), json!("b64_json"))]);
            if !prompt.is_empty() {
                body.insert("prompt".into(), json!(prompt));
            }
            body.extend(media("image").map(|image| ("imageDataUrl".to_owned(), image.clone())));
        }
        Mode::Video => {
            body.insert("prompt".into(), json!(prompt));
            body.extend(media("image").map(|image| ("imageDataUrl".to_owned(), image.clone())));
            body.extend(media("video").map(|clip| (if linked(clip) { "videoUrl" } else { "videoDataUrl" }.to_owned(), clip.clone())));
        }
        Mode::Audio => {
            body.insert("input".into(), json!(prompt));
            body.extend(media("audio").map(|sound| (if linked(sound) { "audioUrl" } else { "audioDataUrl" }.to_owned(), sound.clone())));
        }
        // The wired values go through under the names of their ports.
        Mode::Json => {
            body.clear();
            if let Some(text) = media("text") {
                body.insert("text".into(), text.clone());
            } else if !prompt.is_empty() {
                body.insert("text".into(), json!(prompt));
            }
            body.extend(["image", "video", "audio"].into_iter().filter_map(|port| Some((port.to_owned(), media(port)?.clone()))));
        }
    }
    Ok(Value::Object(body))
}

pub(crate) fn run_endpoint(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let (url, mode) = target::resolve(node, inputs);
    let url = target::allowed(&url)?;
    let body = json_bytes(&request_body(mode, node, inputs)?);
    let mut request = Request { redirects: Redirects::Whole, ..Request::post(url.as_str(), "application/json", body) };
    let auth = trimmed(node, "auth");
    if !auth.is_empty() {
        let scheme = if auth.contains(char::is_whitespace) { "" } else { "Bearer " };
        request = request.header("Authorization", format!("{scheme}{auth}"));
    }
    let answer = step.send_elsewhere(request)?;
    if !answer.ok() {
        return Err(NanoodleError::with_code(ErrorCode::Http, reply::refusal(answer.status, &answer.bytes)));
    }
    reply::parse(mode, &answer, &url).map(NodeOutcome::Done)
}
