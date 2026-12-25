//! Chat steps: LLM and Vision.

use crate::client::chat_model_can;
use crate::inputs::Inputs;
use crate::media::{check_inline_clip, clip_type, sound_format};
use crate::model_rules::FIXED_SAMPLING_MODELS;
use crate::model_settings::chat_settings;
use crate::nodes::pictures::{inline_length, send_pictures, text_length, Named};
use crate::nodes::{model_of, prompt_of, trimmed, NodeOutcome};
use crate::provider_media::download_recording;
use crate::step::{empty_result, Step};
use crate::unset::is_unset;
use crate::values::{has_prefix, is_hosted, is_true, json_number, number, object};
use crate::{Node, Result};
use serde_json::{json, Value};
use std::borrow::Cow;

/// The knobs of a chat request.
#[derive(Default)]
struct ChatOptions {
    temperature: Option<f64>,
    json: bool,
    reasoning_effort: Option<Value>,
    show_thinking: bool,
    /// Sent only when the graph sets it.
    max_tokens: Option<f64>,
}

/// A text, or the texts of a list of parts. `plain` reads a part that is no
/// object with a `text`. None when there is neither.
fn said(value: &Value, plain: fn(&Value) -> Option<&str>) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Array(parts) => Some(parts.iter().filter_map(|part| part["text"].as_str().or_else(|| plain(part))).collect()),
        _ => None,
    }
}

/// A chat answer: `text`, and `thinking` when it was asked for and told.
fn chat(step: &Step, model: &str, messages: Vec<Value>, options: &ChatOptions) -> Result<NodeOutcome> {
    let mut body = json!({ "model": model, "messages": messages });
    if let Some(tokens) = options.max_tokens {
        body["max_tokens"] = json_number(tokens);
    }
    let tunable = !FIXED_SAMPLING_MODELS.contains(&model);
    if tunable {
        body["temperature"] = json_number(options.temperature.unwrap_or(0.8));
    }
    // A model without it bills for JSON and answers nothing.
    if options.json && chat_model_can(step.catalog.as_ref(), model, "structured_output") {
        body["response_format"] = json!({ "type": "json_object" });
    }
    if let Some(effort) = options.reasoning_effort.as_ref().filter(|_| tunable) {
        body["reasoning_effort"] = effort.clone();
    }
    let answer = step.post_json("/api/v1/chat/completions", &body)?;
    let message = &answer["choices"][0]["message"];
    let mut out = object("text", said(&message["content"], |_| None).ok_or_else(|| empty_result("no text in response"))?);
    // Some providers send thoughts as a list of plain texts.
    if let Some(thinking) = said(&message["reasoning"], Value::as_str).filter(|thinking| options.show_thinking && !thinking.is_empty()) {
        out.insert("thinking".into(), thinking.into());
    }
    Ok(NodeOutcome::Done(out))
}

/// A wired sound or clip as a `data:` URL that a chat request can carry.
fn inline_clip<'a>(url: &'a str, what: &str) -> Result<Cow<'a, str>> {
    let clip = if is_hosted(url) { Cow::Owned(download_recording(url)?) } else { Cow::Borrowed(url) };
    check_inline_clip(&clip, what)?;
    Ok(clip)
}

/// Sound goes out as bytes, never as a link, which would be paid for as
/// garbage.
fn audio_part(url: &str) -> Result<Value> {
    let sound = inline_clip(url, "audio")?;
    let data = sound.split_once(',').map(|(_, data)| data);
    Ok(json!({ "type": "input_audio", "input_audio": { "data": data, "format": sound_format(&sound) } }))
}

/// The provider opens an https link itself.
fn video_part(url: &str) -> Result<Value> {
    let mut clip = Cow::Borrowed(url);
    if !has_prefix(url, "https:") {
        clip = inline_clip(url, "video")?;
        let head = format!("data:{}", clip_type(&clip).unwrap_or_default());
        if !has_prefix(&clip, &head) {
            let data = clip.split_once(',').map_or("", |(_, data)| data);
            clip = format!("{head};base64,{data}").into();
        }
    }
    Ok(json!({ "type": "video_url", "video_url": { "url": clip } }))
}

pub(crate) fn run_llm(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let prompt = prompt_of(node);
    let audio = inputs.text("audio").map(audio_part).transpose()?;
    let video = inputs.text("video").map(video_part).transpose()?;
    let pictures: Vec<Named> = inputs.numbered("img").into_iter().map(|url| (Some(url), "wired image")).collect();
    // Blank means none. The editor's default was filled in with the inputs.
    let system = trimmed(node, "system");
    let field = |name: &str| node.fields.get(name);
    let model = model_of(node);
    let mut own = chat_settings(node, step.cat_item("chat", &model)).send(step);
    let options = ChatOptions {
        temperature: field("temperature").and_then(number),
        json: node.field_str("format").as_deref() == Some("JSON"),
        reasoning_effort: own.remove("reasoning_effort"),
        show_thinking: is_true(field("showThinking")),
        max_tokens: field("maxTokens").filter(|tokens| !is_unset(Some(tokens))).and_then(number).map(f64::trunc),
    };
    // A chat model reads whole documents, so here the text needs room too.
    let sound = audio.as_ref().and_then(|part| part["input_audio"]["data"].as_str()).map_or(0, str::len);
    let clip = video.as_ref().and_then(|part| part["video_url"]["url"].as_str()).map_or(0, inline_length);
    send_pictures(step, node, &pictures, sound + clip + text_length(&prompt) + text_length(&system), |images| {
        let content = if images.is_empty() && audio.is_none() && video.is_none() {
            json!(prompt)
        } else {
            let images = images.into_iter().map(|url| json!({ "type": "image_url", "image_url": { "url": url } }));
            std::iter::once(json!({ "type": "text", "text": prompt })).chain(images).chain(audio.clone()).chain(video.clone()).collect()
        };
        let system = Some(&system).filter(|system| !system.is_empty()).map(|system| json!({ "role": "system", "content": system }));
        chat(step, &model, system.into_iter().chain([json!({ "role": "user", "content": content })]).collect(), &options)
    }, |_| None)
}

pub(crate) fn run_vision(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let question = Some(trimmed(node, "q")).filter(|q| !q.is_empty()).unwrap_or_else(|| "Describe this image.".into());
    send_pictures(step, node, &[(inputs.text("image"), "image")], text_length(&question), |images| {
        let messages = vec![json!({
            "role": "user",
            "content": [
                { "type": "text", "text": question },
                { "type": "image_url", "image_url": { "url": images[0] } }
            ]
        })];
        chat(step, &model_of(node), messages, &ChatOptions::default())
    }, |_| None)
}
