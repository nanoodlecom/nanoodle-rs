//! What each step must be given before it can work. One set of rules, asked
//! twice: by the preflight, before a run sends anything, and by the engine
//! once the step's wires have delivered.

use crate::client::chat_model_can;
use crate::audio_params::extra_json;
use crate::lora::lora_params;
use crate::model_rules::{lookup, needs_lyrics, IMG_INPUT_ROLES, MESH_MODE_MODELS};
use crate::nodes::model_of;
use crate::nodes::decide::{image_limits, question_for};
use crate::nodes::pictures::inline_length;
use crate::spec::{port_number, Kind, Runs};
use crate::media::{check_inline_clip, MEDIA_INLINE_MAX};
use crate::unset::js_trim;
use crate::values::{has_prefix, is_blank, json_reader, not_scalar, number, number_text, quoted_start, reader, value_text, Reading};
use crate::video::{model3d_input_mods, model3d_model, video_input_mods};
use crate::air::air_params;
use crate::{audio, endpoint, lettering, local_media, cat_item, io::choice_options, ErrorCode, NanoodleError, Node, Result};
use serde_json::Value;

const IMAGE: &str = "no image input";
const VIDEO: &str = "no video input";
const AUDIO: &str = "no audio input";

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

/// The field with the file that an input step hands on, and what to say when
/// it has none.
pub(crate) fn held_media(ty: &str) -> Option<(&'static str, &'static str)> {
    Some(match ty {
        "upload" => ("image", "no image — this Image input has no image"),
        "aupload" => ("audio", "no audio — this Audio input has no clip"),
        "vupload" => ("video", "no video — this Video input has no clip"),
        "mupload" => ("model", "no 3D file — drop a .glb first"),
        _ => return None,
    })
}

/// What is known about a step's surroundings.
pub(crate) struct Given<'a> {
    /// The data ports a wire reaches, and whether each carries a usable value.
    pub ports: &'a [(&'a str, bool)],
    /// What a port will carry, where the graph already holds it.
    pub media: &'a [(&'a str, &'a str)],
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
    if let Some((field, message)) = held_media(ty) {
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
        "cleanvoice" => match ["audio", "video"].into_iter().find(|port| check.has(port)) {
            Some(port) => {
                check.media(port).map(audio::hosted_source).transpose()?;
            }
            None if check.known("url") => {
                audio::hosted_source(&node.field_str("url").unwrap_or_default())?;
            }
            None => {}
        },
        // A wired address is checked when it arrives.
        "endpoint" if ["url", "mode"].iter().all(|field| check.known(field) && check.port(field).is_none()) => endpoint::check_stored(node)?,
        "decide" => check.decide()?,
        "model3d" if check.known("model") => check.model3d()?,
        "vlettering" => {
            if check.known("text") {
                lettering::check_film_words(&node.field_str("text").unwrap_or_default())?;
            }
            if check.known("finish") {
                lettering::check_finish(&node.field_str("finish").unwrap_or_default())?;
            }
        }
        _ => {}
    }
    check.held_media()?;
    let no_prompt = match ty {
        "llm" | "image" | "tvideo" => "no prompt",
        "inpaint" => "no prompt — say what to paint into the masked area",
        "music" => "no prompt — describe the track",
        "tts" => "no text — give the Speech node something to say",
        "remix" => "no prompt — describe the cover / extension first",
        "game" => "no game idea — describe the game to build, or the change to make",
        "draw2d" => "nothing to draw — describe the drawing, or the change to make",
        "build3d" => "nothing to build — describe the 3D model, or the change to make",
        _ => "",
    };
    if !no_prompt.is_empty() && !check.has_port_or_field("prompt") {
        return Err(missing(no_prompt));
    }
    if matches!(ty, "llm" | "vision" | "game" | "draw2d" | "build3d") && check.known("model") {
        check.chat_model()?;
    }
    check.request_settings()?;
    check.limits()?;
    local_media::check_settings(node, |field| check.known(field))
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

/// Characters of a request that are kept free for an avatar's picture. Enough
/// for any JPEG at its smallest.
const PORTRAIT_SHARE: usize = 512 * 1024;
/// More than the characters before the first sample of a WAV.
const WAV_HEAD: usize = 100;

/// The picture that an avatar's sound shares its request with.
pub(crate) enum Portrait<'a> {
    None,
    Known(&'a str),
    /// An earlier step makes it.
    Pending,
}

/// The error for an avatar whose sound cannot go out, not even with the
/// picture as small as it gets. It says how much of the sound would fit, and
/// that much then does.
pub(crate) fn sound_too_long(portrait: Portrait, cause: Option<NanoodleError>) -> NanoodleError {
    let taken = match portrait {
        Portrait::None => 0,
        Portrait::Pending => PORTRAIT_SHARE,
        Portrait::Known(url) => match inline_length(url) {
            // A see-through picture stays a PNG, and may need more than that share.
            length if length > PORTRAIT_SHARE => match local_media::smallest_inline(url) {
                Ok(smallest) => smallest.max(PORTRAIT_SHARE),
                Err(stopped) => return stopped,
            },
            length => length,
        },
    };
    // Three seconds take 128,000 characters as a Trim step makes them: 16-bit
    // mono WAV at 16 kHz, in base64.
    let seconds = local_media::INLINE_IMAGE_BUDGET.saturating_sub(WAV_HEAD + taken) * 3 / 128_000;
    let too_large = |message: String| NanoodleError::with_code(ErrorCode::BodyTooLarge, message);
    if seconds == 0 {
        return cause.unwrap_or_else(|| too_large("the picture leaves no room for sound (~4 MB limit of one request) — use a smaller picture".into()));
    }
    too_large(format!(
        "the audio is too long to send{} (~4 MB limit of one request). About {seconds} seconds fit: put a Trim audio step with a length of {seconds} or less before this one, or use a hosted link",
        if taken > 0 { " together with the picture" } else { "" }
    ))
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
        model_of(self.node)
    }

    fn port(&self, port: &str) -> Option<bool> {
        self.given.ports.iter().find(|(name, _)| *name == port).map(|(_, usable)| *usable)
    }

    fn media(&self, port: &str) -> Option<&str> {
        self.given.media.iter().find(|(name, _)| *name == port).map(|(_, media)| *media)
    }

    /// The clips and pictures in the graph itself that no request can carry.
    /// The step refuses them too, but by then an earlier one may have been
    /// paid for.
    fn held_media(&self) -> Result<()> {
        let inline = |port: &str| self.media(port).filter(|media| has_prefix(media, "data:"));
        let too_long = |port: &str| inline(port).is_some_and(|media| media.len() > MEDIA_INLINE_MAX);
        match self.node.ty.as_str() {
            "remix" if too_long("audio") && self.known("model") && self.known("extraJson") => {
                let sends_link = audio::takes_audio_url(&self.model()) && !is_blank(extra_json(self.node)?.get("audio_url"));
                if sends_link { Ok(()) } else { Err(audio::source_too_large()) }
            }
            "llm" => ["audio", "video"].into_iter().filter_map(|port| Some((port, inline(port)?)))
                .try_for_each(|(port, clip)| check_inline_clip(clip, port)),
            "transcribe" => inline("audio").map_or(Ok(()), audio::check_transcribable),
            // Other steps make a picture smaller. This one's has to keep
            // the size of its mask.
            "inpaint" => {
                let stored = || self.node.fields.get("image").and_then(Value::as_str).filter(|_| self.port("image").is_none() && self.known("image"));
                let source = self.media("image").or_else(stored).filter(|media| has_prefix(media, "data:"));
                if source.is_none_or(|media| media.len() <= MEDIA_INLINE_MAX) {
                    return Ok(());
                }
                Err(NanoodleError::with_code(
                    ErrorCode::BodyTooLarge, "the image to repaint is too large to inline (~4 MB send limit) — use a smaller image",
                ))
            }
            _ => Ok(()),
        }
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
    fn chat_model(&self) -> Result<()> {
        let (model, ty) = (self.model(), self.node.ty.as_str());
        // The other steps play the sounds and clips themselves.
        let sees = match ty {
            "vision" => true,
            "llm" => self.count("img") > 0,
            _ => self.count("image") > 0,
        };
        let needs = [
            (sees, "vision", "cannot see images — pick a model that can, or remove the image wire"),
            (ty == "llm" && self.has("audio"), "audio_input", "cannot hear audio — pick a model that can, or remove the audio wire"),
            (ty == "llm" && self.has("video"), "video_input", "cannot watch video — pick a model that can, or remove the video wire"),
        ];
        match needs.iter().find(|(needed, ability, _)| *needed && !chat_model_can(self.given.catalog, &model, ability)) {
            Some((_, _, why)) => Err(unsupported(format!("{model} {why}"))),
            None => Ok(()),
        }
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

    /// Settings of a request that no input can make right. What a wire has
    /// yet to bring is checked by the step.
    fn request_settings(&self) -> Result<()> {
        let known = |fields: &[&str]| fields.iter().all(|field| self.known(field));
        let ty = self.node.ty.as_str();
        if known(&["model", "loras", "loraUrl", "loraStrength"]) {
            lora_params(self.node, self.given.catalog)?;
        }
        if matches!(ty, "image" | "edit" | "inpaint") && known(&["model", "customCivitaiAir"]) {
            air_params(self.node)?;
        }
        if matches!(ty, "tts" | "music" | "remix") && known(&["extraJson"]) {
            let extra = extra_json(self.node)?;
            let lyrics = extra.get("lyrics").or(self.node.fields.get("lyrics"));
            if ty != "tts" && known(&["model", "lyrics"]) && is_blank(lyrics) && needs_lyrics(&self.model()) {
                return Err(missing(format!("{} needs Lyrics — fill the Lyrics field of this step", self.model())));
            }
        }
        Ok(())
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
                None => return Err(unsupported("this decision model can’t see images — pick one that can (e.g. PPLX Decider or Clef)")),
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
        let model = model3d_model(self.node);
        let (takes_image, takes_text, takes_mesh) = model3d_input_mods(self.given.catalog, &model);
        if takes_mesh != Some(false) && self.has("model") {
            return Ok(());
        }
        let stored_mode = self.node.fields.get("modelOpts").and_then(|options| options.get("input_mode")).filter(|_| self.known("modelOpts"));
        let from_scratch = MESH_MODE_MODELS.contains(&&*model) && stored_mode.is_none_or(|mode| mode != "mesh");
        if takes_mesh == Some(true) && !from_scratch {
            return Err(missing("Connect a model first."));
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
/// number or color that cannot be read counts as unset, as does a blank yes/no
/// or choice. A word that is not in the list stays as it is. A list or object
/// where text belongs has no single meaning, so it is refused.
pub(crate) fn normal_field(node: &str, field: &str, reading: Reading, value: &Value) -> Result<Option<Option<Value>>> {
    if let Some((read, _)) = reader(reading) {
        return Ok(if matches!(reading, Reading::Number) && value.is_number() { None } else { Some(read(value)) });
    }
    let shape = not_scalar(value);
    if let Reading::YesNo | Reading::OneOf(_) = reading {
        if is_blank(Some(value)) {
            return Ok(Some(None));
        }
        let word = reading.word(&value_text(value)).filter(|word| shape.is_none() && !value.is_boolean() && value != word);
        return Ok(word.map(|word| Some(word.into())));
    }
    if let Some(shape) = shape {
        return Err(NanoodleError::with_code(ErrorCode::InvalidInput, format!("node {node}: fields.{field} expects text — got {shape}")).blaming(node));
    }
    Ok(if value.is_string() || value.is_null() { None } else { Some(Some(value_text(value).into())) })
}

/// The stored value of a field whose wire brought nothing, in the form that
/// [`normal_field`] gives. The run is under way, so what cannot be read counts as
/// unset. An input that is unset gets its default, unless the caller wants
/// none.
pub(crate) fn stored_field(node: &Node, field: &str, defaults: bool) -> Option<Option<Value>> {
    let spec = node.spec()?;
    let stored = node.fields.get(field);
    let read = if field == "timeoutMs" {
        crate::preflight::step_limit(node).is_err().then_some(None)
    } else {
        match spec.reading(field).zip(stored) {
            Some((reading, value)) => normal_field(&node.id, field, reading, value).unwrap_or(Some(None)),
            None => None,
        }
    };
    let value = read.as_ref().map_or(stored, Option::as_ref);
    let is_unset = matches!(value, None | Some(Value::Null)) || value.is_some_and(|value| value == "");
    let default = spec.inputs.iter().find(|input| defaults && input.field == field).and_then(|input| input.default);
    match default.filter(|default| is_unset && **default != "" && !default.is_null()) {
        Some(default) => Some(Some(default.clone())),
        None => read,
    }
}

/// A value arriving on a wire that sets `field`; None when it sets nothing.
/// Unlike a stored value, a number, a color or JSON that cannot be read is an
/// error: something upstream made it, and dropping it would bill for another
/// setting.
pub(crate) fn wired_field(node: &Node, field: &str, value: &Value) -> Result<Option<Value>> {
    let reading = node.spec().and_then(|spec| spec.reading(field));
    let reader = reading.map_or_else(|| json_reader(field), reader);
    let text = value_text(value);
    match (reading, reader) {
        (None, None) => Ok(Some(value.clone())),
        (Some(Reading::Text), _) => Ok(Some(text.into())),
        _ if js_trim(&text).is_empty() => Ok(None),
        (_, Some((read, what))) => read(&Value::from(text.as_str())).map(Some).ok_or_else(|| {
            NanoodleError::with_code(ErrorCode::InvalidSetting, format!("{field} expects {what} — got {}", quoted_start(&text)))
        }),
        (Some(reading), None) => Ok(Some(reading.word(&text).map_or_else(|| text.into(), Value::from))),
    }
}
