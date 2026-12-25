//! Chat steps: LLM and Vision.

use crate::client::chat_model_can;
use crate::inputs::Inputs;
use crate::model_rules::FIXED_SAMPLING_MODELS;
use crate::model_settings::chat_settings;
use crate::nodes::{fit_image, model_of, prompt_of, trimmed, NodeOutcome};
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
    reasoning_effort: Option<Value>,
    show_thinking: bool,
    /// Sent only when the graph sets it.
    max_tokens: Option<f64>,
}

fn chat(step: &Step, model: &str, messages: Vec<Value>, options: ChatOptions) -> Result<String> {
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
    if let Some(effort) = options.reasoning_effort.filter(|_| tunable) {
        body["reasoning_effort"] = effort;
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
    let images = inputs.numbered("img").into_iter().map(|url| fit_image(step, url, "wired image")).collect::<Result<Vec<_>>>()?;
    let mut messages = Vec::new();
    // Blank means none. The editor's default was filled in with the inputs.
    let system = trimmed(node, "system");
    if !system.is_empty() {
        messages.push(json!({ "role": "system", "content": system }));
    }
    let content = if images.is_empty() && audio.is_none() {
        json!(prompt)
    } else {
        let images = images.into_iter().map(|url| json!({ "type": "image_url", "image_url": { "url": url } }));
        std::iter::once(json!({ "type": "text", "text": prompt })).chain(images).chain(audio).collect()
    };
    messages.push(json!({ "role": "user", "content": content }));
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
    let text = chat(step, &model, messages, options)?;
    Ok(NodeOutcome::Done(object("text", text)))
}

pub(crate) fn run_vision(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let question = Some(trimmed(node, "q")).filter(|q| !q.is_empty()).unwrap_or_else(|| "Describe this image.".into());
    let image = inputs.text("image").map(|url| fit_image(step, url, "image")).transpose()?;
    let messages = vec![json!({
        "role": "user",
        "content": [
            { "type": "text", "text": question },
            { "type": "image_url", "image_url": { "url": image } }
        ]
    })];
    let text = chat(step, &model_of(node), messages, ChatOptions::default())?;
    Ok(NodeOutcome::Done(object("text", text)))
}
