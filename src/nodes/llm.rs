//! Chat steps: LLM and Vision.

use crate::client::chat_model_can;
use crate::inputs::Inputs;
use crate::model_rules::FIXED_SAMPLING_MODELS;
use crate::nodes::pictures::{send_pictures, text_length, Named};
use crate::nodes::{model_of, prompt_of, trimmed, NodeOutcome};
use crate::step::{answer_text, empty_result, Step};
use crate::unset::is_unset;
use crate::values::{is_true, json_number, number, object};
use crate::{audio, Node, Result};
use serde_json::{json, Value};

/// The knobs of a chat request.
#[derive(Default)]
struct ChatOptions {
    temperature: Option<f64>,
    json: bool,
    reasoning_effort: Option<String>,
    show_thinking: bool,
    /// Sent only when the graph sets it.
    max_tokens: Option<f64>,
}

fn chat(step: &Step, model: &str, messages: Vec<Value>, options: &ChatOptions) -> Result<String> {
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
        body["reasoning_effort"] = json!(effort);
    }
    let answer = step.post_json("/api/v1/chat/completions", &body)?;
    let message = &answer["choices"][0]["message"];
    let text = match &message["content"] {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts.iter().filter_map(|part| part["text"].as_str()).collect(),
        _ => return Err(empty_result("no text in response")),
    };
    let reasoning = answer_text(&message["reasoning"]);
    Ok(if options.show_thinking && !reasoning.is_empty() { format!("```thinking\n{reasoning}\n```\n\n{text}") } else { text })
}

pub(crate) fn run_llm(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let prompt = prompt_of(node);
    let audio = inputs.text("audio").map(audio::chat_part).transpose()?;
    let pictures: Vec<Named> = inputs.numbered("img").into_iter().map(|url| (Some(url), "wired image")).collect();
    // Blank means none. The editor's default was filled in with the inputs.
    let system = trimmed(node, "system");
    let field = |name: &str| node.fields.get(name);
    let options = ChatOptions {
        temperature: field("temperature").and_then(number),
        json: node.field_str("format").as_deref() == Some("JSON"),
        reasoning_effort: node.field_str("reasoningEffort").filter(|effort| !effort.is_empty() && effort != "default"),
        show_thinking: is_true(field("showThinking")),
        max_tokens: field("maxTokens").filter(|tokens| !is_unset(Some(tokens))).and_then(number).map(f64::trunc),
    };
    // A chat model reads whole documents, so here the text needs room too.
    let sound = audio.as_ref().and_then(|part| part["input_audio"]["data"].as_str()).map_or(0, str::len);
    let text = send_pictures(step, &pictures, sound + text_length(&prompt) + text_length(&system), |images| {
        let content = if images.is_empty() && audio.is_none() {
            json!(prompt)
        } else {
            let images = images.into_iter().map(|url| json!({ "type": "image_url", "image_url": { "url": url } }));
            std::iter::once(json!({ "type": "text", "text": prompt })).chain(images).chain(audio.clone()).collect()
        };
        let system = Some(&system).filter(|system| !system.is_empty()).map(|system| json!({ "role": "system", "content": system }));
        chat(step, &model_of(node), system.into_iter().chain([json!({ "role": "user", "content": content })]).collect(), &options)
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
