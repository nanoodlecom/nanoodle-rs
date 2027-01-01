//! Chat steps: LLM and Vision.

use crate::chat_stream::Hear;
use crate::client::chat_model_can;
use crate::documents::{check_document_fits, document_too_much, with_document};
use crate::inputs::Inputs;
use crate::media::{check_inline_clip, clip_type, sound_format, Sizes};
use crate::model_rules::{ignores_temperature, FIXED_SAMPLING_MODELS};
use crate::model_settings::{chat_settings, clamp, temperature_range};
use crate::nodes::pictures::{send_pictures, text_length, Named};
use crate::nodes::{model_of, prompt_of, trimmed, NodeOutcome};
use crate::provider_media::download_recording;
use crate::reply::reply_text;
use crate::step::{empty_result, Step};
use crate::unset::is_unset;
use crate::values::{has_prefix, is_hosted, is_true, json_number, number, number_text, object};
use crate::{Node, Result};
use serde_json::{json, Map, Value};
use std::borrow::Cow;

const DEFAULT_TEMPERATURE: f64 = 0.8;

/// The knobs of a chat request.
#[derive(Default)]
pub(crate) struct ChatOptions {
    pub temperature: Option<f64>,
    pub json: bool,
    pub reasoning_effort: Option<Value>,
    pub show_thinking: bool,
    /// Sent only when the graph sets it.
    pub max_tokens: Option<f64>,
}

impl ChatOptions {
    /// What the step sets. The reasoning effort is chosen apart.
    pub fn of(node: &Node, reasoning_effort: Option<Value>) -> Self {
        let field = |name: &str| node.fields.get(name);
        ChatOptions {
            temperature: field("temperature").and_then(number),
            json: node.field_str("format").as_deref() == Some("JSON"),
            reasoning_effort,
            show_thinking: is_true(field("showThinking")),
            max_tokens: field("maxTokens").filter(|tokens| !is_unset(Some(tokens))).and_then(number).map(f64::trunc),
        }
    }
}

/// Ask a chat model once: `text`, and `thinking` when it was asked for and
/// told. With `hear` the answer is streamed.
pub(crate) fn ask(step: &Step, model: &str, messages: Value, options: &ChatOptions, hear: Option<Hear>) -> Result<Map<String, Value>> {
    let mut body = json!({ "model": model, "messages": messages });
    if let Some(tokens) = options.max_tokens {
        body["max_tokens"] = json_number(tokens);
    }
    let tunable = !FIXED_SAMPLING_MODELS.contains(&model);
    if tunable {
        body["temperature"] = json_number(options.temperature.unwrap_or(DEFAULT_TEMPERATURE));
    }
    // A model without it bills for JSON and answers nothing.
    if options.json && chat_model_can(step.catalog.as_ref(), model, "structured_output") {
        body["response_format"] = json!({ "type": "json_object" });
    }
    if let Some(effort) = options.reasoning_effort.as_ref().filter(|_| tunable) {
        body["reasoning_effort"] = effort.clone();
    }
    if hear.is_some() {
        body["stream"] = true.into();
        body["stream_options"] = json!({ "include_usage": true });
    }
    let answer = step.post_chat(&body, hear)?;
    let message = &answer["choices"][0]["message"];
    let mut out = object("text", reply_text(&message["content"]).ok_or_else(|| empty_result("no text in response"))?);
    if let Some(thinking) = reply_text(&message["reasoning"]).filter(|thinking| options.show_thinking && !thinking.is_empty()) {
        out.insert("thinking".into(), thinking.into());
    }
    Ok(out)
}

fn chat(step: &Step, model: &str, messages: Value, options: &ChatOptions) -> Result<NodeOutcome> {
    ask(step, model, messages, options, None).map(NodeOutcome::Done)
}

/// A wired sound or clip as a `data:` URL that a chat request can carry.
fn inline_clip<'a>(url: &'a str, what: &str) -> Result<Cow<'a, str>> {
    let clip = if is_hosted(url) { Cow::Owned(download_recording(url, false)?) } else { Cow::Borrowed(url) };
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
    let mut prompt = prompt_of(node);
    let document = inputs.text("document").filter(|document| !document.is_empty());
    let mut file = None;
    if let Some(document) = document {
        (prompt, file) = with_document(&prompt, document)?;
    }
    let audio = inputs.text("audio").map(audio_part).transpose()?;
    let video = inputs.text("video").map(video_part).transpose()?;
    let pictures: Vec<Named> = inputs.numbered("img").into_iter().map(|url| (Some(url), "wired image")).collect();
    // Blank means none. The editor's default was filled in with the inputs.
    let system = trimmed(node, "system");
    let model = model_of(node);
    let row = step.cat_item("chat", &model);
    let mut own = chat_settings(node, row);
    let mut options = ChatOptions::of(node, None);
    // A wire has already been fitted to the final model's control. Only a
    // saved number or an override needs a warning when it has to move.
    if let Some(range) = temperature_range(row).filter(|_| !ignores_temperature(&model)) {
        let used = clamp(options.temperature.unwrap_or(DEFAULT_TEMPERATURE), range);
        if let Some(chosen) = options.temperature.filter(|&n| n != used) {
            own.replaced("temperature", &json_number(chosen), Some(&number_text(used)));
        }
        options.temperature = Some(used);
    }
    options.reasoning_effort = own.send(step).remove("reasoning_effort");
    // A chat model reads whole documents, so here the text needs room too.
    let mut beside = Sizes { text: text_length(&prompt) + text_length(&system), ..Sizes::default() };
    let parts: Vec<Value> = audio.into_iter().chain(video).chain(file).collect();
    parts.iter().for_each(|part| beside.add_files(part));
    send_pictures(step, node, &pictures, beside, |images| {
        let content = if images.is_empty() && parts.is_empty() {
            json!(prompt)
        } else {
            let images = images.into_iter().map(|url| json!({ "type": "image_url", "image_url": { "url": url } }));
            std::iter::once(json!({ "type": "text", "text": prompt })).chain(images).chain(parts.iter().cloned()).collect()
        };
        let system = Some(&system).filter(|system| !system.is_empty()).map(|system| json!({ "role": "system", "content": system }));
        let messages = system.into_iter().chain([json!({ "role": "user", "content": content })]).collect();
        if document.is_some() {
            check_document_fits(&messages)?;
        }
        chat(step, &model, messages, &options)
    }, |_| document.map(|_| document_too_much()))
}

pub(crate) fn run_vision(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let question = Some(trimmed(node, "q")).filter(|q| !q.is_empty()).unwrap_or_else(|| "Describe this image.".into());
    send_pictures(step, node, &[(inputs.text("image"), "image")], Sizes { text: text_length(&question), ..Sizes::default() }, |images| {
        let messages = json!([{
            "role": "user",
            "content": [
                { "type": "text", "text": question },
                { "type": "image_url", "image_url": { "url": images[0] } }
            ]
        }]);
        chat(step, &model_of(node), messages, &ChatOptions::default())
    }, |_| None)
}
