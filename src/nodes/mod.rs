//! What each type of step does.

pub(crate) mod basic;
pub(crate) mod decide;
pub(crate) mod image;
pub(crate) mod llm;

use basic::run_local_node;
use decide::run_decide;
use image::{run_edit, run_image};
use llm::{run_llm, run_vision};

use crate::errors::{NodeError, NodeResult};
use crate::*;
use serde_json::{Map, Value};
use std::collections::HashMap;

pub fn value_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

pub enum NodeOutcome {
    Done(Map<String, Value>, Option<f64>),
    /// Decide yes/no gate answered no: the node ran and billed, `out` holds its
    /// answer, downstream is skipped (JS status "gated").
    Gated(Map<String, Value>, Option<f64>),
}

pub(crate) fn run_node(
    node: &Node,
    inputs: &HashMap<String, Value>,
    ctx: &Ctx,
) -> std::result::Result<NodeOutcome, NodeError> {
    let result: NodeResult<_> = match node.ty.as_str() {
        "llm" => run_llm(node, inputs, ctx),
        "vision" => run_vision(node, inputs, ctx),
        "decide" => run_decide(node, inputs, ctx),
        "image" => run_image(node, inputs, ctx),
        "edit" => run_edit(node, inputs, ctx),
        "tvideo" => video::run_tvideo(node, inputs, ctx),
        "ivideo" => video::run_ivideo(node, inputs, ctx),
        "vedit" => video::run_vedit(node, inputs, ctx),
        "model3d" => video::run_model3d(node, inputs, ctx),
        "music" => audio::run_music(node, inputs, ctx),
        "tts" => audio::run_tts(node, inputs, ctx),
        "remix" => audio::run_remix(node, inputs, ctx),
        "transcribe" => audio::run_billed_transcribe(node, inputs, ctx),
        "cleanvoice" => audio::run_cleanvoice(node, inputs, ctx),
        "endpoint" => endpoint::run_endpoint(node, inputs, ctx).map_err(Into::into),
        "slice-3d" | "sprite-stack-render" => local_media::run_sprite(node, inputs).map_err(Into::into),
        "resize" => local_media::run_resize(node, inputs, ctx).map_err(Into::into),
        "vframes" => local_media::run_vframes(node, inputs, ctx).map_err(Into::into),
        "render3d" => render3d::run_render3d(node, inputs, ctx).map_err(Into::into),
        "combine" => local_media::run_combine(node, inputs, ctx).map_err(Into::into),
        "soundtrack" => local_media::run_soundtrack(node, inputs, ctx).map_err(Into::into),
        "trim" => local_media::run_trim(node, inputs, ctx).map_err(Into::into),
        "extractaudio" => local_media::run_extractaudio(node, inputs, ctx).map_err(Into::into),
        "inpaint" => local_media::run_billed_inpaint(node, inputs, ctx),
        "lipsync" => local_media::run_lipsync(node, inputs, ctx),
        _ => run_local_node(node, inputs)
            .map(|out| NodeOutcome::Done(out, Some(0.0)))
            .map_err(Into::into),
    };
    let mut outcome = result?;
    if let NodeOutcome::Done(out, cost) = &mut outcome {
        // A failed download must keep any cost already incurred by the job.
        provider_media::resolve_outputs(ctx, &node.ty, out)
            .map_err(|err| NodeError { message: err.0, cost: *cost })?;
    }
    Ok(outcome)
}

pub fn input_text(inputs: &HashMap<String, Value>, port: &str) -> Option<String> {
    inputs.get(port).map(value_text).filter(|s| !s.is_empty())
}

/// Wired image ports (img1, img2, …) in numeric order — JS collectPorts(IMG_PORT_RE).
/// Step types whose runner stops with "pick a model first" when the model
/// is blank. model3d and cleanvoice have default models.
pub(crate) const MODEL_STEPS: &[&str] = &[
    "llm", "vision", "decide", "image", "edit", "inpaint", "tvideo", "ivideo", "vedit",
    "music", "tts", "remix", "transcribe", "lipsync",
];

pub fn model_of(node: &Node) -> String {
    node.field_str("model").unwrap_or_default()
}

/// JS mdl(): the model field, verbatim; empty is a hard error before any
/// request. Every model-driven runner except model3d (defaults to Tripo)
/// and cleanvoice (has a default) goes through here.
pub fn mdl(node: &Node) -> Result<String> {
    let m = model_of(node).trim().to_string();
    if m.is_empty() {
        return Err(NanoodleError(format!("pick a model first (node {})", node.id)));
    }
    Ok(m)
}

/// JS promptOf: a wired prompt wins over the field EVEN when empty (no
/// fallback), the result is trimmed, and empty-after-trim is "no prompt"
/// (None here; throwing runners map it to their error).
pub fn prompt_of(node: &Node, inputs: &HashMap<String, Value>) -> Option<String> {
    let raw = match inputs.get("prompt") {
        Some(v) if !v.is_null() => value_text(v),
        _ => match node.fields.get("prompt") {
            Some(v) if !v.is_null() => value_text(v),
            _ => return None,
        },
    };
    let p = raw.trim().to_string();
    if p.is_empty() {
        None
    } else {
        Some(p)
    }
}

