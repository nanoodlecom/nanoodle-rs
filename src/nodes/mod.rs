//! What each type of step does.

pub(crate) mod basic;
pub(crate) mod decide;
pub(crate) mod image;
pub(crate) mod llm;
pub(crate) mod pictures;

use crate::fitted_sound::with_fitted_sounds;
use crate::inputs::Inputs;
use crate::known_picture::KnownPicture;
use crate::link_only::Address;
use crate::makers::{self, Maker};
use crate::model_lists::list_of;
use crate::requirements::{check_requirements, Given};
use crate::step::Step;
use crate::unset::js_trim;
use crate::model_rules::{lookup, RETIRED_DECIDE_MODELS};
use crate::result_files::ResultFiles;
use crate::sound_limit::check_sound_length;
use crate::video_jobs::video_id;
use crate::{audio, endpoint, linked_sound, local_media, model3d, page_drawing, prompt_caps, provider_media, qr_code, render3d, transcribe, video};
use crate::{Event, NanoodleError, Node, Result};
use serde_json::{Map, Value};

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
    let link = |port: &str| inputs.get(port)?.as_str().and_then(Address::of);
    let meshes = |port: &str| step.meshes.iter().filter(|(wired, _)| *wired == port).map(|(_, kind)| *kind).collect();
    let given = Given {
        sources: &step.sources,
        ports: &inputs.ports(), lists: &inputs.lists(), media: &[], link: &link, meshes: &meshes, picture: &KnownPicture::default, pending: &[], catalog: step.catalog.as_ref(),
        taken: &|port| step.leads_to.iter().any(|(link, _)| link.from_port == port),
        spoken: None,
    };
    check_requirements(node, &given)?;
    check_sound_length(node, inputs, step.catalog.as_ref())?;
    dispatch(node, with_fitted_sounds(node, inputs, step)?.as_ref(), step).map_err(|mut error| {
        if prompt_caps::learn(node, step, &error.message) {
            error.message.push_str(" — noted: nanoodle keeps this model's prompt inside that limit from now on, so running again should succeed");
        }
        error
    })
}

fn dispatch(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let files = ResultFiles::for_node(step, node);
    let mut outcome = match node.ty.as_str() {
        "text" | "upload" | "aupload" | "vupload" | "mupload" | "dupload" | "choice" | "join" | "split" | "compare" => basic::run(node, inputs, step),
        "llm" => llm::run_llm(node, inputs, step),
        "motiondirector" => crate::motion_director::run(node, step),
        "vision" => llm::run_vision(node, inputs, step),
        "decide" => decide::run_decide(node, inputs, step),
        "image" => image::run_image(node, step),
        "edit" => image::run_edit(node, inputs, step),
        "tvideo" => video::run_tvideo(node, inputs, step),
        "ivideo" => video::run_ivideo(node, inputs, step),
        "vedit" => video::run_vedit(node, inputs, step),
        "model3d" => model3d::run_model3d(node, inputs, step, &files),
        "music" => audio::run_music(node, inputs, step),
        "tts" => audio::run_speech(node, inputs, step, &files),
        "remix" => audio::run_remix(node, inputs, step),
        "transcribe" => transcribe::run_transcribe(node, inputs, step),
        "cleanvoice" => audio::run_cleanvoice(node, inputs, step),
        "splitsong" => linked_sound::run_splitsong(node, inputs, step),
        "videosound" => linked_sound::run_videosound(node, inputs, step, &files),
        "endpoint" => endpoint::run_endpoint(node, inputs, step),
        "slice-3d" | "sprite-stack-render" => local_media::run_sprite(node, inputs),
        "resize" | "composite" | "mask" | "vframes" | "combine" | "soundtrack" | "mixaudio" | "trim" | "trimvideo" | "transitionvideo" | "overlayvideo" | "extractaudio" | "depthshift" => {
            local_media::run(node, inputs, step)
        }
        "render3d" => render3d::run_render3d(node, inputs),
        "lettering" => page_drawing::run_lettering(node, inputs),
        ty if ty == "vlettering" || crate::spec::is_motion_film(ty) => local_media::film::run(node, inputs, step),
        "qr" => qr_code::run_qr(node, inputs, step),
        ty if crate::game_networks::is_step(ty) => {
            let text = crate::values::compact_json(&crate::game_networks::recipe(node, &[])?);
            Ok(NodeOutcome::Done(crate::values::object("network", text)))
        }
        "inpaint" => image::run_inpaint(node, inputs, step),
        "game" => makers::run(Maker::Game, node, inputs, step),
        "draw2d" => makers::run(Maker::Draw2d, node, inputs, step),
        "localskeleton" => makers::run(Maker::LocalSkeleton, node, inputs, step),
        "skeleton" => makers::run(Maker::Skeleton, node, inputs, step),
        "moveset" => makers::run(Maker::Moveset, node, inputs, step),
        "build3d" => makers::run(Maker::Build3d, node, inputs, step),
        "trainnet" => makers::run(Maker::TrainNetwork, node, inputs, step),
        "facerig" => makers::run(Maker::FaceRig, node, inputs, step),
        "lipsync3d" => makers::run(Maker::LipSync3d, node, inputs, step),
        "animated" => makers::run(Maker::Animated, node, inputs, step),
        "spellforge" => makers::run(Maker::SpellForge, node, inputs, step),
        "livingworlds" => makers::run(Maker::LivingWorlds, node, inputs, step),
        "artdirector" => makers::run(Maker::ArtDirector, node, inputs, step),
        "lipsync" => video::run_lipsync(node, inputs, step),
        other => Err(NanoodleError::new(format!("node type '{other}' is not implemented in nanoodle-rs"))),
    }?;
    if let NodeOutcome::Done(out) = &mut outcome {
        provider_media::resolve_outputs(&files, &node.ty, out)?;
    }
    Ok(outcome)
}

/// The node's model. The engine refuses to run a step whose model is blank
/// unless its type has a default.
pub(crate) fn model_of(node: &Node) -> String {
    successor(node).map_or_else(|| model_id(node, &node.field_str("model").unwrap_or_default()), str::to_owned)
}

/// Resolve the ID at execution and preflight only. Loading or inspecting a
/// workflow must preserve the model spelling the author saved.
pub(crate) fn model_id(node: &Node, name: &str) -> String {
    let id = js_trim(name);
    let id = if list_of(&node.ty) == Some("video") { video_id(id) } else { id };
    id.to_owned()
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
