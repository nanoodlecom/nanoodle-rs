//! What each step must be given before it can work. One set of rules, asked
//! twice: by the preflight, before a run sends anything, and by the engine
//! once the step's wires have delivered.

use crate::client::chat_model_can;
use crate::lora::lora_params;
use crate::model_rules::{lookup, IMG_INPUT_ROLES};
use crate::nodes::decide::{image_limits, question_for};
use crate::spec::{port_number, Kind, Runs};
use crate::values::{is_blank, number, number_text, value_text};
use crate::video::{model3d_input_mods, model3d_model, video_input_mods};
use crate::air::air_params;
use crate::{audio, local_media, cat_item, io::choice_options, ErrorCode, NanoodleError, Node, Result};
use serde_json::Value;

const IMAGE: &str = "no image input";
const VIDEO: &str = "no video input";
const AUDIO: &str = "no audio input";
const CANNOT_SEE: &str = "cannot see images — pick a model that can, or remove the image wire";

/// Ports that must carry a value, with the message when one does not.
fn required_ports(ty: &str) -> &'static [(&'static str, &'static str)] {
    match ty {
        "resize" | "vision" | "ivideo" => &[("image", IMAGE)],
        "vedit" | "vframes" | "extractaudio" => &[("video", VIDEO)],
        "soundtrack" => &[("video", VIDEO), ("audio", AUDIO)],
        "trim" | "transcribe" | "lipsync" => &[("audio", AUDIO)],
        "remix" => &[("audio", "no audio — wire a source track into the audio port")],
        "render3d" => &[("model", "render3d: connect a model first")],
        "depthshift" => &[("image", IMAGE), ("depth", "no depth input — wire a depth map (e.g. model3d's depth port from MoGe)")],
        "slice-3d" => &[("model", "Wire a 3D model into Slice 3D.")],
        "sprite-stack-render" => &[("sheet", "Wire the Slice 3D sheet into Sprite stack render.")],
        _ => &[],
    }
}

fn missing(message: impl Into<String>) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::MissingInput, message)
}

fn unsupported(message: impl Into<String>) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::UnsupportedModelInput, message)
}

/// What is known about a step's surroundings.
pub(crate) struct Given<'a> {
    /// The data ports a wire reaches, and whether each carries a usable value.
    pub ports: &'a [(&'a str, bool)],
    /// Fields a wire decides later, so nothing about them is known yet.
    pub pending: &'a [&'a str],
    pub catalog: Option<&'a Value>,
}

/// Fails when a step cannot work with what it has.
pub(crate) fn check_requirements(node: &Node, given: &Given) -> Result<()> {
    let Some(spec) = node.spec() else { return Ok(()) };
    let ty = node.ty.as_str();
    let check = Check { node, given };
    if spec.runs == Runs::Network && !spec.has_default_model && check.known("model") && check.is_empty("model") {
        return Err(NanoodleError::with_code(ErrorCode::NoModel, format!("pick a model first (node {})", node.id)));
    }
    let own_media = match ty {
        "upload" => Some(("image", "no image — this Image input has no image")),
        "aupload" => Some(("audio", "no audio — this Audio input has no clip")),
        "vupload" => Some(("video", "no video — this Video input has no clip")),
        "mupload" => Some(("model", "no 3D file — drop a .glb first")),
        _ => None,
    };
    if let Some((field, message)) = own_media {
        if check.known("optional") && check.known(field) && check.is_empty(field) && !node.optional() {
            return Err(missing(message));
        }
    }
    if check.known("model") && check.has("image") {
        let refused = match ty {
            "lipsync" if refuses_portrait(given.catalog, &check.model()) => Some("takes no portrait — remove the image wire, or pick a model that animates one"),
            "vedit" if video_input_mods(given.catalog, &check.model()).is_some_and(|mods| !mods.contains(&"image")) => {
                Some("takes no character image — remove the image wire, or pick a model that does")
            }
            _ => None,
        };
        if let Some(why) = refused {
            return Err(unsupported(format!("{} {why}", check.model())));
        }
    }
    if ty == "lipsync" && check.known("model") && needs_portrait(given.catalog, &check.model()) && !check.has("image") {
        return Err(missing(IMAGE));
    }
    if ty == "edit" {
        check.edit_images()?;
    }
    if let Some((_, message)) = required_ports(ty).iter().find(|(port, _)| !check.has(port)) {
        return Err(missing(*message));
    }
    match ty {
        "combine" if check.count("clip") + check.count("vid") < 2 => return Err(missing("wire at least two clips to combine")),
        "composite" if check.count("image") < 2 => return Err(missing("composite: wire at least two images")),
        "inpaint" if !check.has_port_or_field("image") => return Err(missing("no image — supply the image to repaint")),
        "inpaint" if !check.has_port_or_field("mask") => return Err(missing("no mask — supply a B/W mask (white = repaint)")),
        "choice" if check.known("options") && choice_options(node.fields.get("options")).is_empty() => {
            return Err(missing("no options — this Choice has no options to pick from"));
        }
        "cleanvoice" if check.known("url") && !check.has("audio") && !check.has("video") => {
            audio::hosted_source(&node.field_str("url").unwrap_or_default())?;
        }
        "llm" if check.known("model") => {
            if check.has("audio") {
                check.chat_model("audio_input", "cannot hear audio — pick a model that can, or remove the audio wire")?;
            }
            if check.count("img") > 0 {
                check.chat_model("vision", CANNOT_SEE)?;
            }
        }
        "vision" if check.known("model") => check.chat_model("vision", CANNOT_SEE)?,
        "decide" => check.decide()?,
        "model3d" if check.known("model") => check.model3d()?,
        _ => {}
    }
    check.limits()?;
    // What a wire sets, and anything it could affect, is checked by the step.
    if given.pending.iter().all(|field| *field == "prompt") {
        check.request_settings()?;
    }
    local_media::check_settings(node, |field| check.known(field))?;
    let no_prompt = match ty {
        "llm" | "image" | "tvideo" => "no prompt",
        "inpaint" => "no prompt — say what to paint into the masked area",
        "music" => "no prompt — describe the track",
        "tts" => "no text — give the Speech node something to say",
        "remix" => "no prompt — describe the cover / extension first",
        _ => return Ok(()),
    };
    if check.has_port_or_field("prompt") { Ok(()) } else { Err(missing(no_prompt)) }
}

/// Does this lip-sync model need a portrait? True unless the catalog says
/// that it only animates its own avatars.
pub(crate) fn needs_portrait(catalog: Option<&Value>, model: &str) -> bool {
    catalog.and_then(|catalog| cat_item(catalog, "video", model)).is_none_or(|item| {
        let says = |path: &str| item.pointer(path).and_then(Value::as_bool) == Some(true);
        says("/capabilities/image_to_video") || says("/i2v")
    })
}

/// Does the catalog say that this model takes no portrait? A row that lists
/// nothing about it does not.
fn refuses_portrait(catalog: Option<&Value>, model: &str) -> bool {
    !needs_portrait(catalog, model) && catalog.and_then(|catalog| cat_item(catalog, "video", model))
        .is_some_and(|item| item.get("capabilities").is_some_and(|listed| !listed.is_null()) || item.get("i2v") == Some(&Value::Bool(false)))
}

struct Check<'a> {
    node: &'a Node,
    given: &'a Given<'a>,
}

impl Check<'_> {
    fn known(&self, field: &str) -> bool {
        !self.given.pending.contains(&field)
    }

    fn is_empty(&self, field: &str) -> bool {
        is_blank(self.node.fields.get(field))
    }

    fn model(&self) -> String {
        self.node.field_str("model").unwrap_or_default().trim().to_owned()
    }

    fn port(&self, port: &str) -> Option<bool> {
        self.given.ports.iter().find(|(name, _)| *name == port).map(|(_, usable)| *usable)
    }

    fn has(&self, port: &str) -> bool {
        self.port(port) == Some(true)
    }

    fn count(&self, family: &str) -> usize {
        self.given.ports.iter().filter(|(port, usable)| *usable && port_number(port, family).is_some()).count()
    }

    /// A wire decides the value even when it delivers a blank. Only an
    /// unwired port falls back to the field.
    fn has_port_or_field(&self, name: &str) -> bool {
        !self.known(name) || self.port(name).unwrap_or_else(|| !self.is_empty(name))
    }

    /// A chat model that cannot see or hear would be paid for an answer
    /// about nothing.
    fn chat_model(&self, ability: &str, why: &str) -> Result<()> {
        let model = self.model();
        if chat_model_can(self.given.catalog, &model, ability) {
            return Ok(());
        }
        Err(unsupported(format!("{model} {why}")))
    }

    /// The limits every reader of the node table is told about.
    fn limits(&self) -> Result<()> {
        for spec in self.node.spec().iter().flat_map(|spec| &spec.settings).filter(|spec| self.known(spec.field)) {
            let (min, max) = (spec.min.unwrap_or(f64::NEG_INFINITY), spec.max.unwrap_or(f64::INFINITY));
            let Some(value) = self.node.fields.get(spec.field).filter(|_| spec.kind == Kind::Number).and_then(number) else { continue };
            if !(min..=max).contains(&value) {
                let range = if max.is_finite() { format!("between {min} and {max}") } else { format!("at least {min}") };
                return Err(NanoodleError::with_code(
                    ErrorCode::InvalidSetting, format!("{} must be {range} — got {}", spec.field, number_text(value)),
                ));
            }
        }
        Ok(())
    }

    /// Settings of a request that no input can make right.
    fn request_settings(&self) -> Result<()> {
        match self.node.ty.as_str() {
            "tts" | "music" | "remix" => audio::extra_json(self.node).map(drop),
            "tvideo" | "ivideo" | "vedit" => lora_params(self.node).map(drop),
            "image" | "edit" | "inpaint" => lora_params(self.node).and_then(|_| air_params(self.node)).map(drop),
            _ => Ok(()),
        }
    }

    fn edit_images(&self) -> Result<()> {
        let model = self.model();
        // Look at the ports themselves: closing the gaps would put a lone
        // garment in the person's place and buy a wrong picture.
        let roles = if self.known("model") { lookup(IMG_INPUT_ROLES, &model).unwrap_or_default() } else { &[] };
        let port = |index: usize| if index == 0 { "image".to_owned() } else { format!("image{}", index + 1) };
        let holes: Vec<_> = roles.iter().enumerate().filter(|(index, _)| !self.has(&port(*index))).map(|(_, role)| *role).collect();
        if !holes.is_empty() {
            let slots: Vec<_> = roles.iter().enumerate().map(|(index, role)| format!("{role} ({})", port(index))).collect();
            return Err(missing(format!(
                "{model} needs {} images: {} — {} wired (missing: {})",
                roles.len(), slots.join(", "), roles.len() - holes.len(), holes.join(", ")
            )));
        }
        if self.count("image") == 0 {
            return Err(missing(IMAGE));
        }
        // Upscalers and vector conversion work without an instruction.
        let converts = || model == "ideogram/vector"
            && self.node.fields.get("modelOpts").and_then(|options| options.get("vector_operation")).is_some_and(|op| op == "convert");
        let known = ["model", "modelOpts", "prompt"].iter().all(|field| self.known(field));
        if known && self.is_empty("prompt") && !model.to_lowercase().contains("upscal") && !converts() {
            return Err(missing("no edit instruction"));
        }
        Ok(())
    }

    fn decide(&self) -> Result<()> {
        let images = self.count("img");
        if images > 0 && self.known("model") {
            match image_limits(self.given.catalog, &self.model()) {
                None => return Err(unsupported("this decision model can't see images — pick one that can (e.g. PPLX Decider or Clef)")),
                Some(limits) if images > limits.max_images => {
                    return Err(unsupported(format!("this decision model takes at most {} images — unwire the extras", limits.max_images)));
                }
                Some(_) => {}
            }
        }
        // The question builder already knows which setups cannot be asked.
        if ["mode", "options", "levels"].iter().all(|field| self.known(field)) {
            question_for(self.node, images)?;
        }
        if self.known("question") && !self.has("text") && images == 0 && self.is_empty("question") {
            return Err(missing("nothing to judge — wire text or an image into Decide"));
        }
        Ok(())
    }

    fn model3d(&self) -> Result<()> {
        let (takes_image, takes_text, takes_mesh) = model3d_input_mods(self.given.catalog, &model3d_model(self.node));
        if takes_mesh {
            return if self.has("model") { Ok(()) } else { Err(missing("Connect a model first.")) };
        }
        if !takes_image && self.count("image") > 0 {
            return Err(unsupported("this 3D model takes text only — remove the image wire, or pick a model that takes pictures"));
        }
        let image = takes_image && self.has_port_or_field("image");
        let prompt = takes_text && self.has_port_or_field("prompt");
        if !image && !prompt {
            return Err(missing(match (takes_image, takes_text) {
                (_, false) => "Connect an image first.",
                (false, true) => "Add a prompt first.",
                (true, true) => "Add a prompt or connect an image first.",
            }));
        }
        if takes_image && !image && self.count("image") > 0 {
            return Err(missing("connect the first view to the image port before adding other views"));
        }
        Ok(())
    }
}

/// Bring one stored field to the type its step reads: `Ok(None)` when it is
/// right as it stands, else the value to use, where None means unset. A
/// number that does not parse counts as unset. A list or object where text
/// belongs has no single meaning, so it is refused.
pub(crate) fn normal_field(node: &str, field: &str, is_number: bool, value: &Value) -> Result<Option<Option<Value>>> {
    if is_number {
        return Ok(if value.is_number() { None } else { Some(crate::values::number(value).map(crate::values::json_number)) });
    }
    if let Some(shape) = crate::values::not_scalar(value) {
        return Err(NanoodleError::with_code(ErrorCode::InvalidInput, format!("node {node}: fields.{field} expects text — got {shape}")).blaming(node));
    }
    Ok(if value.is_string() || value.is_null() { None } else { Some(Some(value_text(value).into())) })
}

/// A value arriving on a wire that sets `field`; None when it sets nothing.
/// Unlike a stored value, a number that does not parse is an error: something
/// upstream made it, and dropping it would bill for another setting.
pub(crate) fn wired_field(node: &Node, field: &str, value: &Value) -> Result<Option<Value>> {
    let kind = node.spec().and_then(|spec| spec.scalar_fields().find(|(name, _)| *name == field));
    let Some((_, is_number)) = kind else { return Ok(Some(value.clone())) };
    let text = value_text(value);
    if !is_number {
        return Ok(Some(text.into()));
    }
    if text.trim().is_empty() {
        return Ok(None);
    }
    crate::values::number(&Value::from(text.as_str())).map(|number| Some(crate::values::json_number(number))).ok_or_else(|| {
        let shown: String = text.chars().take(60).collect();
        NanoodleError::with_code(ErrorCode::InvalidSetting, format!("{field} expects a number — got {}", Value::from(shown)))
    })
}
