//! What each type of step does. The engine has checked by then that a step
//! has what it needs (see [`crate::requirements`]).

pub(crate) mod basic;
pub(crate) mod decide;
pub(crate) mod image;
pub(crate) mod llm;

use crate::inputs::Inputs;
use crate::step::Step;
use crate::unset::js_trim;
use crate::media::MEDIA_INLINE_MAX;
use crate::model_rules::{lookup, RETIRED_DECIDE_MODELS};
use crate::{audio, endpoint, local_media, page_drawing, prompt_caps, provider_media, render3d, video};
use crate::{ErrorCode, Event, NanoodleError, Node, Result};
use serde_json::{Map, Value};
use std::borrow::Cow;

#[derive(Debug)]
pub(crate) enum NodeOutcome {
    Done(Map<String, Value>),
    /// A Decide gate that answered no. The step ran and billed; its answer
    /// is kept, and nothing downstream runs.
    Gated(Map<String, Value>),
}

pub(crate) fn run_node(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let fitted = prompt_caps::fitted(node, step);
    let node = match &fitted {
        Some((node, trim)) => {
            step.report(Event::PromptTrimmed { from: trim.from, to: trim.to, cap: trim.cap });
            node
        }
        None => node,
    };
    dispatch(node, inputs, step).map_err(|mut error| {
        if prompt_caps::learn(node, step, &error.message) {
            error.message.push_str(" — noted: nanoodle keeps this model's prompt inside that limit from now on, so running again should succeed");
        }
        error
    })
}

fn dispatch(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let inputs = &*provider_media::resolve_inputs(step, inputs)?;
    let mut outcome = match node.ty.as_str() {
        "text" | "upload" | "aupload" | "vupload" | "mupload" | "choice" | "join" => basic::run(node, inputs, step),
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
        "resize" | "composite" | "vframes" | "combine" | "soundtrack" | "trim" | "extractaudio" | "depthshift" => local_media::run(node, inputs),
        "render3d" => render3d::run_render3d(node, inputs),
        "lettering" => page_drawing::run_lettering(node, inputs),
        "inpaint" => image::run_inpaint(node, inputs, step),
        "lipsync" => video::run_lipsync(node, inputs, step),
        other => Err(NanoodleError::new(format!("node type '{other}' is not implemented in nanoodle-rs"))),
    }?;
    if let NodeOutcome::Done(out) = &mut outcome {
        provider_media::resolve_outputs(step, &node.ty, out)?;
    }
    Ok(outcome)
}

/// A picture small enough to be sent inline. A hosted one goes as its link.
pub(crate) fn fit_image<'a>(step: &Step, url: &'a str, what: &str) -> Result<Cow<'a, str>> {
    let fitted = local_media::fit_image_inline(url)?;
    if let Cow::Owned(_) = fitted {
        step.report(Event::NodeProgress { message: format!("{what} resized to fit the ~4 MB send limit") });
    }
    Ok(fitted)
}

/// Pictures that fit one by one can still be too much for one request.
pub(crate) fn check_total_size<T: AsRef<str>>(pictures: &[T]) -> Result<()> {
    if pictures.iter().map(|url| url.as_ref().len()).sum::<usize>() <= MEDIA_INLINE_MAX {
        return Ok(());
    }
    Err(NanoodleError::with_code(
        ErrorCode::BodyTooLarge, "reference images too large (~4 MB combined limit) — use fewer or smaller images",
    ))
}

/// The node's model. The engine refuses to run a step whose model is blank
/// unless its type has a default.
pub(crate) fn model_of(node: &Node) -> String {
    successor(node).map_or_else(|| trimmed(node, "model"), str::to_owned)
}

/// What took over from a retired model of a Decide step.
pub(crate) fn successor(node: &Node) -> Option<&'static str> {
    lookup(RETIRED_DECIDE_MODELS, &trimmed(node, "model")).filter(|_| node.ty == "decide")
}

/// The prompt to send. A wired prompt has replaced the stored one by now.
pub(crate) fn prompt_of(node: &Node) -> String {
    trimmed(node, "prompt")
}

pub(crate) fn trimmed(node: &Node, field: &str) -> String {
    js_trim(&node.field_str(field).unwrap_or_default()).to_owned()
}
