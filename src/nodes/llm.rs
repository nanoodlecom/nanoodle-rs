//! Chat steps: LLM and Vision.

use crate::errors::{NodeError, NodeResult};
use crate::nodes::decide::collect_img_ports;
use crate::unset::{self, is_unset};
use crate::*;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

/// POST /api/v1/chat/completions — mirrors JS client.chat.
pub(crate) fn chat(
    ctx: &Ctx,
    messages: Value,
    model: &str,
    temperature: Option<f64>,
    response_format: bool,
    reasoning_effort: Option<&str>,
    show_thinking: bool,
    max_tokens: Option<i64>,
) -> NodeResult<(String, Option<f64>)> {
    let mut body = json!({ "model": model, "messages": messages });
    // max_tokens only when the caller explicitly opted in (D1 ruling:
    // default-off, honored exactly when set — mirrors JS llmOpts / Py _run_llm).
    if let Some(mt) = max_tokens {
        body["max_tokens"] = json!(mt);
    }
    if model != "google/gemini-4-carbon" {
        body["temperature"] = json!(temperature.unwrap_or(0.8));
    }
    if response_format {
        body["response_format"] = json!({ "type": "json_object" });
    }
    if model != "google/gemini-4-carbon" {
        if let Some(e) = reasoning_effort {
            body["reasoning_effort"] = json!(e);
        }
    }
    let (j, cost) = ctx.post_billed_json("/api/v1/chat/completions", &body)?;
    let msg = j
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .cloned()
        .unwrap_or(Value::Null);
    let content = msg.get("content").cloned().unwrap_or(Value::Null);
    let mut out = match &content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .map(|p| p.get("text").and_then(|t| t.as_str()).unwrap_or(""))
            .collect::<Vec<_>>()
            .join(""),
        _ => return Err(NodeError { message: "no text in response".into(), cost }),
    };
    if show_thinking {
        if let Some(r) = msg.get("reasoning").and_then(|r| r.as_str()) {
            out = format!("```thinking\n{}\n```\n\n{}", r, out);
        }
    }
    Ok((out, cost))
}

pub(crate) fn run_llm(
    node: &Node,
    inputs: &HashMap<String, Value>,
    ctx: &Ctx,
) -> NodeResult<NodeOutcome> {
    let prompt = prompt_of(node, inputs)
        .ok_or_else(|| NanoodleError("no prompt".into()))?;
    let model = mdl(node)?;
    let audio = match inputs.get("audio").and_then(Value::as_str) {
        Some(source) => {
            audio::check_chat_model(ctx, &model)?;
            Some(audio::chat_part(ctx, source)?)
        }
        None if inputs.contains_key("audio") =>
            return Err(NanoodleError("connect a recording to the audio input".into()).into()),
        None => None,
    };
    let imgs = collect_img_ports(inputs);
    // IO def backfill: an empty system field means the documented default.
    let system = node.field_str("system").unwrap_or_default();
    let system = if system.trim().is_empty() {
        "You are a helpful, concise assistant.".to_string()
    } else {
        system.trim().to_string()
    };
    let mut messages = vec![json!({ "role": "system", "content": system })];
    if imgs.is_empty() && audio.is_none() {
        messages.push(json!({ "role": "user", "content": prompt }));
    } else {
        let mut content = vec![json!({ "type": "text", "text": prompt })];
        for u in &imgs {
            content.push(json!({ "type": "image_url", "image_url": { "url": u } }));
        }
        content.extend(audio);
        messages.push(json!({ "role": "user", "content": content }));
    }
    let temperature = node.field_str("temperature").and_then(|s| s.parse::<f64>().ok());
    let response_format = node.field_str("format").as_deref() == Some("JSON");
    let effort = node.field_str("reasoningEffort");
    let effort = effort.as_deref().filter(|e| !e.is_empty() && *e != "default");
    let show_thinking = matches!(node.fields.get("showThinking"), Some(Value::Bool(true)))
        || node.field_str("showThinking").as_deref() == Some("true");
    // D1 ruling (2026-11-18): maxTokens opt-in — a set, finite field →
    // max_tokens = trunc(+v); absent/non-numeric → nothing sent. A blank or
    // zero cap (" ", "0") or a list is no cap either (is_unset).
    let max_tokens = match node.fields.get("maxTokens") {
        v if is_unset(v) => None,
        Some(Value::String(s)) => Some(unset::js_number(s)),
        Some(Value::Number(n)) => n.as_f64(),
        _ => None,
    }
    .filter(|v| v.is_finite())
    .map(|v| v.trunc() as i64);
    let (text, cost) = chat(
        ctx,
        Value::Array(messages),
        &model,
        temperature,
        response_format,
        effort,
        show_thinking,
        max_tokens,
    )?;
    let mut out = Map::new();
    out.insert("text".into(), json!(text));
    Ok(NodeOutcome::Done(out, cost))
}

pub(crate) fn run_vision(
    node: &Node,
    inputs: &HashMap<String, Value>,
    ctx: &Ctx,
) -> NodeResult<NodeOutcome> {
    let img = input_text(inputs, "image")
        .ok_or_else(|| NanoodleError("no image input".into()))?;
    let q = node.field_str("q").unwrap_or_default();
    let q = if q.trim().is_empty() { "Describe this image." } else { q.trim() };
    let messages = json!([{
        "role": "user",
        "content": [
            { "type": "text", "text": q },
            { "type": "image_url", "image_url": { "url": img } }
        ]
    }]);
    let (text, cost) = chat(ctx, messages, &mdl(node)?, None, false, None, false, None)?;
    let mut out = Map::new();
    out.insert("text".into(), json!(text));
    Ok(NodeOutcome::Done(out, cost))
}

// ---- decide (mirrors JS decide.mjs; image fitting is identity in this slice —
// the conformance corpus uses small data: URLs that JS also passes unchanged)
