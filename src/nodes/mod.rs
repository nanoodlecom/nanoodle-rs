//! What each type of step does. The engine has checked by then that a step
//! has what it needs (see [`crate::requirements`]).

pub(crate) mod basic;
pub(crate) mod decide;
pub(crate) mod image;
pub(crate) mod llm;

use crate::inputs::Inputs;
use crate::step::Step;
use crate::unset::js_trim;
use crate::{audio, endpoint, local_media, provider_media, render3d, video, NanoodleError, Node, Result};
use serde_json::{Map, Value};

#[derive(Debug)]
pub(crate) enum NodeOutcome {
    Done(Map<String, Value>),
    /// A Decide gate that answered no. The step ran and billed; its answer
    /// is kept, and nothing downstream runs.
    Gated(Map<String, Value>),
}

pub(crate) fn run_node(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let inputs = &*provider_media::resolve_inputs(step, inputs)?;
    let mut outcome = match node.ty.as_str() {
        "text" | "upload" | "aupload" | "vupload" | "mupload" | "choice" | "join" => basic::run(node, inputs),
        "llm" => llm::run_llm(node, inputs, step),
        "vision" => llm::run_vision(node, inputs, step),
        "decide" => decide::run_decide(node, inputs, step),
        "image" => image::run_image(node, step),
        "edit" => image::run_edit(node, inputs, step),
        "tvideo" => video::run_tvideo(node, inputs, step),
        "ivideo" => video::run_ivideo(node, inputs, step),
        "vedit" => video::run_vedit(node, inputs, step),
        "model3d" => video::run_model3d(node, inputs, step),
        "music" | "tts" => audio::run_speech(node, step),
        "remix" => audio::run_remix(node, inputs, step),
        "transcribe" => audio::run_transcribe(node, inputs, step),
        "cleanvoice" => audio::run_cleanvoice(node, inputs, step),
        "endpoint" => endpoint::run_endpoint(node, inputs, step),
        "slice-3d" | "sprite-stack-render" => local_media::run_sprite(node, inputs),
        "resize" => local_media::run_resize(node, inputs),
        "vframes" => local_media::run_vframes(node, inputs),
        "render3d" => render3d::run_render3d(node, inputs),
        "combine" => local_media::run_combine(node, inputs),
        "soundtrack" => local_media::run_soundtrack(node, inputs),
        "trim" => local_media::run_trim(node, inputs),
        "extractaudio" => local_media::run_extractaudio(node, inputs),
        "inpaint" => image::run_inpaint(node, inputs, step),
        "lipsync" => video::run_lipsync(node, inputs, step),
        other => Err(NanoodleError::new(format!("node type '{other}' is not implemented in nanoodle-rs"))),
    }?;
    if let NodeOutcome::Done(out) = &mut outcome {
        provider_media::resolve_outputs(step, &node.ty, out, step.ledger().run_id.as_deref())?;
    }
    Ok(outcome)
}

/// The node's model. The engine refuses to run a step whose model is blank
/// unless its type has a default.
pub(crate) fn model_of(node: &Node) -> String {
    trimmed(node, "model")
}

/// The prompt to send. A wired prompt has replaced the stored one by now.
pub(crate) fn prompt_of(node: &Node) -> String {
    trimmed(node, "prompt")
}

pub(crate) fn trimmed(node: &Node, field: &str) -> String {
    js_trim(&node.field_str(field).unwrap_or_default()).to_owned()
}
