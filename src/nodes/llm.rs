//! Chat steps: LLM and Vision.

use crate::chat_stream::Hear;
use crate::client::chat_model_can;
use crate::inputs::Inputs;
use crate::media::{check_inline_clip, clip_type, sound_format};
use crate::model_rules::FIXED_SAMPLING_MODELS;
use crate::model_settings::chat_settings;
use crate::nodes::pictures::{inline_length, send_pictures, text_length, Named};
use crate::nodes::{model_of, prompt_of, trimmed, NodeOutcome};
use crate::provider_media::download_recording;
use crate::step::{answer_text, empty_result, Step};
use crate::unset::is_unset;
use crate::values::{has_prefix, is_hosted, is_true, json_number, number, object};
use crate::{Node, Result};
use serde_json::{json, Value};
use std::borrow::Cow;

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

/// Ask a chat model once. Gives its text and what it thought. With `hear` the
/// answer is streamed.
pub(crate) fn ask(step: &Step, model: &str, messages: Value, options: &ChatOptions, hear: Option<Hear>) -> Result<(String, String)> {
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
    if hear.is_some() {
        body["stream"] = true.into();
        body["stream_options"] = json!({ "include_usage": true });
    }
    let answer = step.post_chat(&body, hear)?;
    let message = &answer["choices"][0]["message"];
    let text = match &message["content"] {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts.iter().filter_map(|part| part["text"].as_str()).collect(),
        _ => return Err(empty_result("no text in response")),
    };
    Ok((text, answer_text(&message["reasoning"])))
}

fn chat(step: &Step, model: &str, messages: Vec<Value>, options: &ChatOptions) -> Result<String> {
    let (text, reasoning) = ask(step, model, messages.into(), options, None)?;
    Ok(if options.show_thinking && !reasoning.is_empty() { format!("```thinking\n{reasoning}\n```\n\n{text}") } else { text })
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
    let model = model_of(node);
    let mut own = chat_settings(node, step.cat_item("chat", &model)).send(step);
    let options = ChatOptions::of(node, own.remove("reasoning_effort"));
    // A chat model reads whole documents, so here the text needs room too.
    let sound = audio.as_ref().and_then(|part| part["input_audio"]["data"].as_str()).map_or(0, str::len);
    let clip = video.as_ref().and_then(|part| part["video_url"]["url"].as_str()).map_or(0, inline_length);
    let text = send_pictures(step, &pictures, sound + clip + text_length(&prompt) + text_length(&system), |images| {
        let content = if images.is_empty() && audio.is_none() && video.is_none() {
            json!(prompt)
        } else {
            let images = images.into_iter().map(|url| json!({ "type": "image_url", "image_url": { "url": url } }));
            std::iter::once(json!({ "type": "text", "text": prompt })).chain(images).chain(audio.clone()).chain(video.clone()).collect()
        };
        let system = Some(&system).filter(|system| !system.is_empty()).map(|system| json!({ "role": "system", "content": system }));
        chat(step, &model, system.into_iter().chain([json!({ "role": "user", "content": content })]).collect(), &options)
    }, |_| None)?;
    Ok(NodeOutcome::Done(object("text", text)))
}

pub(crate) fn run_vision(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let question = Some(trimmed(node, "q")).filter(|q| !q.is_empty()).unwrap_or_else(|| "Describe this image.".into());
    let text = send_pictures(step, &[(inputs.text("image"), "image")], text_length(&question), |images| {
        let messages = vec![json!({
            "role": "user",
            "content": [
                { "type": "text", "text": question },
                { "type": "image_url", "image_url": { "url": images[0] } }
            ]
        })];
        chat(step, &model_of(node), messages, &ChatOptions::default())
    }, |_| None)?;
    Ok(NodeOutcome::Done(object("text", text)))
}
