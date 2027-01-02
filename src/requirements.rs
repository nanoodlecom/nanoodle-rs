//! What each step must be given before it can work. One set of rules, asked
//! twice: by the preflight, before a run sends anything, and by the engine
//! once the step's wires have delivered.

use crate::audio_params::{check_instructions, extra_json};
use crate::client::{chat_model_can, takes_no_prompt};
use crate::compare::{check_value, compare};
use crate::documents::{check_document, check_known_request};
use crate::known_picture::KnownPicture;
use crate::link_only::{check_no_file, Address};
use crate::lora::lora_params;
use crate::model_lists::no_entry;
use crate::model_needs::{check_needs, check_port_cap, PortCap};
use crate::model_rules::{has_optional_prompt, lookup, needs_lyrics, IMG_INPUT_ROLES, MESH_MODE_MODELS};
use crate::music_files::check_music_files;
use crate::nodes::{model_of, trimmed};
use crate::nodes::decide::{image_limits, list_of, question_for};
use crate::nodes::pictures::inline_length;
use crate::open_options::{check_each_job, check_each_option};
use crate::picture_sets::count_pictures;
use crate::public_link::input_media;
use crate::spec::{port_number, Kind, Runs};
use crate::split_text::{check_names, split_text};
use crate::media::{check_inline_clip, MEDIA_INLINE_MAX};
use crate::transcript::{public_link, Output};
use crate::unset::{js_space, js_trim};
use crate::values::{has_prefix, is_blank, js_string, json_reader, not_scalar, number, number_text, quoted_start, reader, value_text, Reading};
use crate::model3d_request::{check_json_settings, check_meshes, check_paint_model, model3d_input_mods, model3d_model, plan_pictures, settings_in_use, Wired};
use crate::video::model_opts;
use crate::video_jobs::{check_fabric, fabric_versions, is_set, needs_video_list, speaker_option, MAGIXX};
use crate::video_reference::{VideoModel, PIXVERSE_V7};
use crate::voice_sample::check_voice_sample;
use crate::air::air_params;
use crate::fitted_sound::check_track;
use crate::long_recording::check_held_recording;
use crate::prompt_caps::listed_cap;
use crate::saved_drawing::check_drawing;
use crate::sound_limit::check_held_length;
use crate::speech_parts::{speech_input, texts_to_speak};
use crate::{audio, endpoint, lettering, local_media, qr_code, cat_item, io::choice_options, ErrorCode, NanoodleError, Node, Result};
use serde_json::Value;
use std::collections::BTreeMap;

const IMAGE: &str = "no image input";
const VIDEO: &str = "no video input";
const AUDIO: &str = "no audio input";

/// Ports that must carry a value, with the message when one does not.
fn required_ports(ty: &str) -> &'static [(&'static str, &'static str)] {
    match ty {
        "skeleton" | "localskeleton" => &[("mesh", "Connect a standing character GLB to Skeleton.")],
        "moveset" => &[("mesh", "Connect the model from Skeleton to Moveset.")],
        "resize" | "mask" | "vision" | "ivideo" => &[("image", IMAGE)],
        "vedit" | "vframes" | "trimvideo" | "extractaudio" => &[("video", VIDEO)],
        "transitionvideo" => &[("video", "Connect the first clip."), ("video2", "Connect the second clip.")],
        "overlayvideo" => &[("video", local_media::NO_LOWER), ("top", local_media::NO_UPPER)],
        "soundtrack" => &[("video", VIDEO), ("audio", AUDIO)],
        "splitsong" => &[("audio", "Connect a song to split.")],
        "videosound" => &[("video", "Connect a video first.")],
        "trim" | "lipsync" => &[("audio", AUDIO)],
        "remix" => &[("audio", "no audio — wire a source track into the audio port")],
        "render3d" => &[("model", "render3d: connect a model first")],
        "facerig" => &[("mesh", "Connect a GLB model to Face Rig.")],
        "lipsync3d" => &[("mesh", "Connect a face rig to Lip Sync 3D.")],
        "animated" => &[("mesh", "Connect a GLB model to Animated.")],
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
        "mupload" => ("model", "no 3D file — add one, or a public link to it"),
        "dupload" => ("document", "no document — this Document input has no file"),
        _ => return None,
    })
}

/// The file of a 3D input: the uploaded one, else its public link, else "".
/// Whether the link works shows when a step opens it.
pub(crate) fn mesh_source(model: Option<&Value>, url: Option<&Value>) -> Result<String> {
    if !is_blank(model) {
        return Ok(value_text(model.unwrap_or_default()));
    }
    let link = url.map(js_string).unwrap_or_default();
    let link = js_trim(&link);
    if !link.is_empty() && !has_prefix(link, "https://") {
        return Err(NanoodleError::with_code(ErrorCode::InvalidInput, "the link to the 3D file must start with https://"));
    }
    Ok(link.to_owned())
}

/// The receiving port, sending step, outgoing port and sending step's type.
/// Animate 2D can pair a layout with its original Draw 2D sheet this way.
pub(crate) type Origin<'a> = (&'a str, &'a str, &'a str, &'a str);

pub(crate) fn origin<'a>(link: &'a crate::Link, source: &'a Node) -> Origin<'a> {
    (&link.to_port, &link.from_node, &link.from_port, &source.ty)
}

/// What is known about a step's surroundings.
pub(crate) struct Given<'a> {
    /// Animation and design wires, including those that supply a layout or a complete plan.
    pub sources: &'a [Origin<'a>],
    /// The data ports a wire reaches, and whether each carries a usable value.
    pub ports: &'a [(&'a str, bool)],
    /// The ports that bring a list of pictures, with their number, or 0 as
    /// long as nobody knows it.
    pub lists: &'a [(&'a str, usize)],
    /// The file or the list that a port will carry, where the graph already
    /// holds it.
    pub media: &'a [(&'a str, &'a str)],
    /// What a port brings, or the field `url`, where that is known.
    pub link: &'a dyn Fn(&str) -> Option<Address>,
    /// The kinds of 3D file that input steps bring to a port, "" where nobody
    /// knows.
    pub meshes: &'a dyn Fn(&str) -> Vec<&'static str>,
    /// What is known of the picture on the port `image`.
    pub picture: &'a dyn Fn() -> KnownPicture,
    /// Fields a wire decides later, so nothing about them is known yet.
    pub pending: &'a [&'a str],
    pub catalog: Option<&'a Value>,
    /// Does a wire leave this output?
    pub taken: &'a dyn Fn(&str) -> bool,
    /// The text that a wire is sure to bring to a Speech step.
    pub spoken: Option<&'a str>,
}

/// Fails when a step cannot work with what it has.
pub(crate) fn check_requirements(node: &Node, given: &Given) -> Result<()> {
    let Some(spec) = node.spec() else { return Ok(()) };
    let ty = node.ty.as_str();
    let check = Check { node, given };
    if crate::game_networks::is_step(ty) {
        return crate::game_networks::recipe(node, given.pending).map(|_| ());
    }
    if crate::asset_design::is_step(ty) {
        return crate::asset_design::check(node, given);
    }
    if ty == "animated" { check.animation()?; }
    let invalid = |message| NanoodleError::with_code(ErrorCode::InvalidSetting, message);
    if matches!(ty, "skeleton" | "localskeleton") {
        for key in ["model", "prompt"] {
            if let Some(value) = node.fields.get(key).filter(|v| check.known(key) && !v.is_null()) {
                if value.as_str().is_none_or(|s| {
                    let text = s.to_ascii_lowercase();
                    let at_word = |i| !text[..i].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
                    js_trim(&text).starts_with("data:") || text.match_indices("blob:").any(|(i, _)| at_word(i))
                        || text.match_indices("data:").any(|(i, _)| {
                            at_word(i) && text[i..].split(js_space).next().is_some_and(|part| part.contains(','))
                        })
                }) {
                    return Err(invalid("Use text for Skeleton’s model and fitting notes."));
                }
            }
        }
    }
    if ty == "moveset" {
        let take = node.fields.get("take").and_then(number).filter(|_| check.known("take"));
        if take.is_some_and(|x| x.fract() != 0.0 || !(0.0..=8.0).contains(&x)) {
            return Err(invalid("Choose take 1 to 8 or use 0 for all takes."));
        }
        if check.known("moves") && (!check.is_empty("moves") || node.fields.get("moves").is_some_and(Value::is_array)) {
            let options = &spec.settings.iter().find(|s| s.field == "moves").unwrap().options;
            let list = node.fields.get("moves").and_then(Value::as_str).unwrap_or_default();
            let mut choices = BTreeMap::new();
            for part in list.split(',') {
                let mut parts = js_trim(part).splitn(2, '@');
                let label = parts.next().unwrap_or_default().to_lowercase();
                let Some(&name) = options.iter().find(|name| name.eq_ignore_ascii_case(&label)) else {
                    return Err(invalid("Select a Moveset pack or use comma-separated clip names."));
                };
                if let Some(pin) = parts.next() {
                    if matches!(name, "All" | "Starter" | "Travel" | "Combat" | "Reactions" | "Gestures")
                        || !matches!(pin.as_bytes(), [b'1'..=b'8']) {
                        return Err(invalid("Choose a take for a single clip, such as Walk@3."));
                    }
                    if take == Some(0.0) {
                        return Err(invalid("Use a default take from 1 to 8 when choosing individual takes."));
                    }
                    if choices.insert(name, pin).is_some_and(|old| old != pin) {
                        return Err(invalid("Choose just one take for each clip."));
                    }
                }
            }
        }
        check.limits()?; // Check speed before a missing mesh, like the other Moveset options.
    }
    if ty == "game" && (!check.is_empty("voice") || node.fields.get("voice").is_some_and(Value::is_array)) {
        return Err(invalid("Connect Voice Network to Network on Game."));
    }
    if matches!(ty, "facerig" | "lipsync3d") { check.face()?; }
    if ty == "motiondirector" {
        return crate::motion_director::check(node, |field| check.known(field));
    }
    if crate::spec::is_motion_film(ty) {
        return crate::motion::check(node, given);
    }
    if spec.runs == Runs::Network && !spec.has_default_model && check.known("model") && check.is_empty("model") {
        return Err(NanoodleError::with_code(ErrorCode::NoModel, format!("pick a model first (node {})", node.id)));
    }
    if let Some((field, message)) = held_media(ty) {
        if check.known("optional") && check.known(field) && !node.optional() {
            let link = if ty == "mupload" { mesh_source(node.fields.get("model"), node.fields.get("url"))? } else { String::new() };
            if link.is_empty() && check.is_empty(field) {
                return Err(missing(message));
            }
        }
        if ty == "dupload" {
            if check.known(field) && !check.is_empty(field) {
                check_document(
                    &node.field_str(field).unwrap_or_default(),
                    (given.taken)("text"),
                )?;
            }
        } else if check.known(field) {
            input_media(node, field)?;
            let file = node.fields.get(field).and_then(Value::as_str).filter(|file| has_prefix(js_trim(file), "data:"));
            if file.is_some_and(|file| file.split_once(',').is_none_or(|(_, content)| js_trim(content).is_empty())) {
                return Err(NanoodleError::with_code(ErrorCode::InvalidInput, "the saved file is cut off — choose it again"));
            }
        }
    }
    match ty {
        "split" => check.split()?,
        "compare" => check.compare()?,
        _ => {}
    }
    if ty == "game" && check.known("game") && !check.has("game") && !check.is_empty("game") {
        let kept = node.field_str("game").unwrap_or_default();
        let start = js_trim(&kept);
        if !start.starts_with('<') && !["data:", "http:", "https:"].iter().any(|prefix| has_prefix(start, prefix)) {
            return Err(NanoodleError::with_code(
                ErrorCode::InvalidInput, "the saved game is neither a page nor a link to one — choose the .html file again",
            ));
        }
    }
    if ty == "lipsync" && check.known("model") && needs_portrait(given.catalog, &check.model()) && !check.has("image") {
        return Err(missing(IMAGE));
    }
    if let Some(row) = check.row("image").filter(|_| ty == "image") {
        check_needs(ty, row)?;
    }
    if ty == "edit" {
        check.edit_images()?;
    }
    if let Some((_, message)) = required_ports(ty).iter().find(|(port, _)| !check.has(port)) {
        return Err(missing(*message));
    }
    if matches!(ty, "tvideo" | "ivideo" | "vedit" | "lipsync") && check.known("model") {
        check.video_model()?;
    }
    let recording = ["audio", "video"].into_iter().find(|port| check.has(port)).unwrap_or("url");
    if (given.link)(recording) == Some(Address::File) {
        check_no_file(node, |field| check.known(field), given.catalog)?;
    }
    if ty != "model3d" || check.known("model") {
        check_meshes(node, given.ports.iter().map(|(port, _)| *port), given.meshes, (given.link)("model"), given.catalog)?;
    }
    match ty {
        "tts" if check.known("model") => {
            if check.known("extraJson") {
                let own = || node.field_str("prompt").filter(|_| check.known("prompt"));
                let mut extra = extra_json(node)?;
                let text = speech_input(node, &mut extra, || given.spoken.map(str::to_owned).or_else(own).unwrap_or_default())?;
                let row = check.row("audio");
                let instructions = node.fields.get("instructions").filter(|_| check.known("instructions"));
                check_instructions(row, instructions, &extra)?;
                texts_to_speak(node, &text, row, listed_cap(row))?;
            }
            let sound = check.has("audio").then(|| (given.link)("audio"));
            check_voice_sample(node, sound, check.known("extraJson"), given.catalog)?;
        }
        "combine" if check.count("clip") + check.count("vid") < 2 => return Err(missing("wire at least two clips to combine")),
        "mixaudio" => {
            let sure = given.ports.iter().filter(|(_, usable)| *usable).map(|(port, _)| *port);
            local_media::check_mix(node, sure, check.known("mode"))?;
        }
        "composite" if count_pictures(check.count("image"), given.lists).1 < 2 => return Err(missing("Connect at least two pictures.")),
        "music" if check.known("model") => {
            let link = |port: &str| (given.link)(port).or_else(|| check.media(port).and_then(Address::of_text));
            check_music_files(node, |port| check.has(port), link, check.known("extraJson"), check.row("audio"))?;
        }
        "inpaint" if !check.has_port_or_field("image") => return Err(missing("no image — supply the image to repaint")),
        "inpaint" if !check.has_port_or_field("mask") => return Err(missing("no mask — supply a B/W mask (white = repaint)")),
        "choice" if check.known("options") && choice_options(node.fields.get("options")).is_empty() => {
            return Err(missing("no options — this Choice has no options to pick from"));
        }
        "cleanvoice" if recording == "url" && check.known("url") => {
            audio::hosted_source(&node.field_str("url").unwrap_or_default())?;
        }
        "transcribe" => {
            if !check.has("audio") && check.known("url") {
                public_link(&node.field_str("url").unwrap_or_default())?;
            }
            if check.known("model") {
                let model = check.model();
                if check.known("language") {
                    crate::transcribe::language(node, &model)?;
                }
                if check.known("output") {
                    Output::of(node.fields.get("output"))?.fields(&model, check.row("audio"))?;
                }
            }
        }
        // A wired address is checked when it arrives.
        "endpoint" if ["url", "mode"].iter().all(|field| check.known(field) && check.port(field).is_none()) => endpoint::check_stored(node)?,
        "decide" => check.decide()?,
        "model3d" if check.known("model") => check.model3d()?,
        "vlettering" => {
            if check.known("text") {
                lettering::check_film_words(&node.field_str("text").unwrap_or_default())?;
            }
            if check.known("finish") {
                lettering::check_finish(&node.fields.get("finish").map(js_string).unwrap_or_default())?;
            }
        }
        _ => {}
    }
    check.held_media()?;
    if ty == "mask" && check.known("from") {
        local_media::check_mask_source(node, &(given.picture)())?;
    }
    let no_prompt = match ty {
        "llm" | "image" => "no prompt",
        "tvideo" => "no prompt — describe the video to generate",
        "inpaint" => "no prompt — say what to paint into the masked area",
        "music" => "no prompt — describe the track",
        "tts" => "no text — give the Speech node something to say",
        "remix" => "no prompt — describe the cover / extension first",
        "videosound" => "Type what you want to hear.",
        "game" => "no game idea — describe the game to build, or the change to make",
        "draw2d" => "nothing to draw — describe the drawing, or the change to make",
        "build3d" => "nothing to build — describe the 3D model, or the change to make",
        "trainnet" => "nothing to learn — describe what the network should make, or the change to it",
        "animated" => "Describe how the 3D model should move.",
        _ => "",
    };
    let works_alone = check.has_shots() || ty == "inpaint" && check.known("model") && takes_no_prompt(given.catalog, &check.model());
    if !no_prompt.is_empty() && !works_alone && !check.has_port_or_field("prompt") {
        return Err(missing(no_prompt));
    }
    if matches!(ty, "llm" | "vision" | "game" | "draw2d" | "build3d" | "trainnet" | "animated" | "facerig") && check.known("model") {
        check.chat_model()?;
    }
    check.request_settings()?;
    if ty != "moveset" { check.limits()?; }
    local_media::check_settings(node, |field| check.known(field))?;
    if ty == "qr" {
        qr_code::check_sides(node, |port| check.has(port))?;
        if check.known("text") {
            qr_code::check_picture(node, &(given.picture)())?;
        }
    }
    Ok(())
}

/// What the catalog calls the model of this row.
pub(crate) fn model_name(row: &Value) -> String {
    ["name", "id"].iter().map(|key| &row[*key]).find(|name| is_set(name)).map(value_text).unwrap_or_default()
}

/// Does this lip-sync model need a portrait? True unless the catalog says
/// that it only animates its own avatars.
pub(crate) fn needs_portrait(catalog: Option<&Value>, model: &str) -> bool {
    catalog.and_then(|catalog| cat_item(catalog, "video", model)).is_none_or(|item| {
        let says = |path: &str| item.pointer(path).and_then(Value::as_bool) == Some(true);
        says("/capabilities/image_to_video") || says("/i2v")
    })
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
    fn face(&self) -> Result<()> {
        let text = |field| self.node.field_str(field).filter(|_| self.known(field)).unwrap_or_default();
        let bad = |message| NanoodleError::with_code(ErrorCode::InvalidSetting, message);
        if self.node.ty == "facerig" {
            if ["prompt", "model"].iter().any(|field| crate::motion_director::inline_file(&text(field))) {
                return Err(NanoodleError::with_code(ErrorCode::InvalidInput, "Face Rig takes text here. Connect the GLB to the mesh input."));
            }
            return Ok(());
        }
        // A saved choice or switch can retain an object or array, which field_str would read as absent.
        for field in ["mode", "expression", "blink"] {
            if self.known(field) && self.node.fields.get(field).and_then(not_scalar).is_some() {
                return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, format!("Check Lip Sync 3D's {field} setting.")));
            }
        }
        let value = |k| self.node.fields.get(k).filter(|_| self.known(k)).and_then(number);
        let source = text("mode");
        let mode = js_trim(&source);
        if !matches!(mode, "" | "recording" | "game") {
            return Err(bad("Choose Recording or Game dialogue in Lip Sync 3D."));
        }
        if value("take").is_some_and(|v| v.fract() != 0.0 || !(1.0..=8.0).contains(&v)) {
            return Err(bad("Pick a gesture take from 1 to 8."));
        }
        if value("strength").is_some_and(|v| !(0.25..=1.5).contains(&v)) {
            return Err(bad("Set speech strength from 0.25 to 1.5."));
        }
        if !matches!(js_trim(&text("expression")), "" | "neutral" | "happy" | "worried" | "surprised" | "focused") {
            return Err(bad("Use neutral, happy, worried, surprised or focused."));
        }
        if !matches!(js_trim(&text("blink")).to_ascii_lowercase().as_str(), "" | "true" | "false" | "yes" | "no" | "on" | "off" | "1" | "0") {
            return Err(bad("Set Blink to true or false."));
        }
        if !self.known("mode") {
            return Ok(());
        }
        if mode == "game" {
            let incompatible = ["audio", "dialogue", "cues"].iter().any(|port| {
                self.has(port) || self.given.sources.iter().any(|source| source.0 == *port)
            });
            if incompatible || (self.given.taken)("audio") || (self.given.taken)("cues") {
                return Err(bad(
                    "Game dialogue takes only a fitted face. Connect Voice Network to Game for speech or choose Recording here.",
                ));
            }
            return Ok(());
        }
        if self.has("mesh") && !self.has("audio") {
            return Err(missing(
                "Connect a voice to Lip Sync 3D or choose Game dialogue.",
            ));
        }
        let cues = text("cues");
        let words = text("dialogue");
        let words = js_trim(&words);
        if js_trim(&cues).is_empty() && !words.is_empty() && (words.encode_utf16().count() > 2000 || !words.bytes().any(|b| b.is_ascii_alphabetic())
            || words.bytes().any(|b| b.is_ascii_digit()))
        {
            return Err(bad("Use up to 2,000 characters of English dialogue. Spell out numbers."));
        }
        let input = js_trim(&cues);
        if input.is_empty() { return Ok(()); }
        if input.encode_utf16().count() > 250000 {
            return Err(bad("Use up to 250,000 characters of mouth cue JSON."));
        }
        let tree: Value = serde_json::from_str(input).map_err(|_| bad("Use a JSON object with a mouthCues array."))?;
        let stated = if tree["duration"].is_null() { &tree["metadata"]["duration"] } else { &tree["duration"] };
        let limit = if stated.is_null() { 60.0 } else { stated.as_f64().unwrap_or(0.0) };
        if limit <= 0.0 || limit > 60.05 { return Err(bad("Match the cue duration to the voice in seconds.")); }
        const MOUTHS: &[&str] = &["rest", "aa", "ee", "ih", "oh", "ou", "mbp", "fv", "ss", "sh", "l", "dd", "rr",
            "A", "B", "C", "D", "E", "F", "G", "H", "X"];
        const MOODS: &[&str] = &["happy", "worried", "surprised", "focused", "blink", "wink"];
        for (kind, names, size) in [("mouthCues", MOUTHS, 6000), ("expressions", MOODS, 256)] {
            if kind == "expressions" && tree[kind].is_null() { continue; }
            let rows = tree[kind].as_array().filter(|v| v.len() <= size).ok_or_else(||
                NanoodleError::with_code(ErrorCode::InvalidSetting, format!("Use an array of up to {size} {kind}.")))?;
            let mut previous = 0.0;
            for (i, row) in rows.iter().enumerate() {
                let start = row["start"].as_f64().unwrap_or(-1.0);
                let end = row["end"].as_f64().unwrap_or(-1.0);
                if start < 0.0 || start < previous - 1e-7 || start >= limit || end > limit + 0.025 || end - start < 0.00001
                    || !row["value"].as_str().is_some_and(|v| names.contains(&v)) {
                    return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, format!(
                        "Check {kind} item {}. Use ordered, non-overlapping start and end seconds within the voice and a valid value.", i + 1)));
                }
                previous = end;
            }
        }
        Ok(())
    }

    fn animation(&self) -> Result<()> {
        let text = |field| self.node.field_str(field).filter(|_| self.known(field)).unwrap_or_default();
        let bad = |message| NanoodleError::with_code(ErrorCode::InvalidSetting, message);
        let clip = text("clip");
        let name = js_trim(&clip);
        if name.chars().count() > 64 || name.chars().any(|ch| ch.is_ascii_control() || matches!(ch, '\u{2028}' | '\u{2029}')) {
            return Err(bad("Use a single line of up to 64 characters for the clip name."));
        }
        if (self.known("loop") && self.node.fields.get("loop").is_some_and(|v| v.is_array() || v.is_object()))
            || !matches!(js_trim(&text("loop")).to_ascii_lowercase().as_str(), "" | "true" | "false" | "yes" | "no" | "on" | "off" | "1" | "0") {
            return Err(bad("Set Loop to true or false."));
        }
        if self.known("rounds") && self.node.fields.get("rounds").and_then(number).is_some_and(|n| n.fract() != 0.0) {
            return Err(bad("Animated takes 0 to 6 repairs."));
        }
        if ["prompt", "model", "clip"].iter().any(|field| crate::motion_director::inline_file(&text(field))) {
            return Err(NanoodleError::with_code(ErrorCode::InvalidInput, "Animated takes text here. Connect the GLB to the mesh input."));
        }
        Ok(())
    }

    fn known(&self, field: &str) -> bool {
        !self.given.pending.contains(&field)
    }

    fn is_empty(&self, field: &str) -> bool {
        is_blank(self.node.fields.get(field))
    }

    fn model(&self) -> String {
        model_of(self.node)
    }

    /// The model in this list of the catalog, as soon as it is known.
    fn row(&self, kind: &str) -> Option<&Value> {
        self.given.catalog.filter(|_| self.known("model")).and_then(|catalog| cat_item(catalog, kind, &self.model()))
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
        match self.node.ty.as_str() {
            "draw2d" => inline("drawing").map_or(Ok(()), check_drawing),
            "overlayvideo" if self.known("start") => inline("video").map_or(Ok(()), |below| local_media::check_overlay_start(self.node, below)),
            "remix" if self.known("model") && self.known("extraJson") => match inline("audio") {
                Some(track) => check_track(self.node, track, self.given.catalog),
                None => Ok(()),
            },
            "llm" => {
                let clips = ["audio", "video"].map(|port| (port, inline(port)));
                clips.iter().filter_map(|(port, clip)| Some((*port, (*clip)?))).try_for_each(|(port, clip)| check_inline_clip(clip, port))?;
                let Some(document) = inline("document") else { return Ok(()) };
                let typed = |field| if self.known(field) { trimmed(self.node, field) } else { String::new() };
                let [audio, video] = clips.map(|(_, clip)| clip.and_then(|clip| clip.split_once(',')).map_or("", |(_, data)| data));
                check_known_request(document, &typed("prompt"), &[&typed("system"), audio, video])
            }
            "tvideo" | "ivideo" | "vedit" | "lipsync" if self.known("model") => {
                check_held_length(self.node, self.given.media, self.given.catalog, self.known("modelOpts.version"))
            }
            "transcribe" if self.known("model") => inline("audio").map_or(Ok(()), |sound| {
                let model = self.model();
                check_held_recording(sound, &model, self.given.catalog.and_then(|catalog| cat_item(catalog, "audio", &model)), None)
            }),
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

    /// Split text fails for sure without names, and with a text that is known
    /// by now and lacks one of them. Without a wire there is none.
    fn split(&self) -> Result<()> {
        check_names(&self.node.fields)?;
        let text = if self.port("text").is_some() { self.media("text") } else { Some("") };
        match text.filter(|_| self.known("missing")) {
            Some(text) => split_text(&self.node.fields, text).map(drop),
            None => Ok(()),
        }
    }

    /// Compare fails for sure without a text, with a value that fits none, and
    /// with a text that is known by now and can't be compared.
    fn compare(&self) -> Result<()> {
        if self.port("text").is_none() {
            return Err(missing("There is no text to compare."));
        }
        if self.known("value") {
            check_value(self.node)?;
            self.media("text").map(|text| compare(self.node, text)).transpose()?;
        }
        Ok(())
    }

    /// What only some video models take, need or can do.
    fn video_model(&self) -> Result<()> {
        let id = self.model();
        let model = VideoModel::new(&self.node.ty, self.given.catalog, &id);
        let unlisted = || no_entry("video", self.given.catalog.map(|catalog| &catalog["video"]), &id);
        // Every MAGIXX job needs its catalog row, even when a writer
        // has yet to choose the job's options.
        if id == MAGIXX && self.row("video").is_none() {
            return Err(unlisted());
        }
        let ports: Vec<&str> = self.given.ports.iter().filter(|(_, usable)| *usable).map(|(port, _)| *port).collect();
        // A pending provider may still select auto. Other controls cannot
        // change the input limits on fal, even with many possible settings.
        if id == PIXVERSE_V7 && self.known("modelOpts.provider") {
            let prompt = self.known("prompt").then(|| crate::nodes::prompt_of(self.node));
            model.check_pixverse(&model_opts(self.node), &ports, prompt.as_deref())?;
        }
        if !self.known("modelOpts") {
            model.check_pending_magixx(self.has_port_or_field("prompt"))?;
            let row = self.row("video").unwrap_or(&Value::Null);
            if self.known("modelOpts.version") && fabric_versions(&self.node.ty, row).is_some() {
                check_fabric(self.node, row, &model_opts(self.node), self.known("resolution"))?;
            }
            // The writer may supply a saved pair of voices, but cannot make
            // a wired second voice fit a single-speaker job.
            if ports.contains(&"audio2") && speaker_option(&self.node.ty, &id).is_some_and(|(_, port)| self.known(port)) {
                model.check_ports(&model_opts(self.node), &["audio2"])?;
            }
            check_each_job(row, |options| model.check_ports(options, &ports))?;
            // A wire can change the job, but cannot add a missing port to this step.
            return check_needs(&self.node.ty, row);
        }
        let wired: Vec<(&str, Option<&str>)> = ports.iter().map(|port| (*port, self.media(port))).collect();
        check_each_option(self.node, self.given.pending, self.given.catalog, |options| {
            if self.row("video").is_none() && needs_video_list(&self.node.ty, Some(&id), options) {
                return Err(unlisted());
            }
            model.check_ports(options, &ports)?;
            if let Some(row) = self.row("video") {
                check_needs(&self.node.ty, row)?;
                check_fabric(self.node, row, options, self.known("resolution"))?;
            }
            model.check_quote(options)?;
            model.check(self.node, options.clone(), &wired, self.has_port_or_field("prompt"))?;
            model.check_links(options, &ports, self.given.link)
        })
    }

    /// Some models take a list of shots in place of the prompt. Which one runs
    /// can still be open.
    fn has_shots(&self) -> bool {
        let takes_them = || VideoModel::new(&self.node.ty, self.given.catalog, &self.model()).takes_shots_as_prompt(&model_opts(self.node));
        self.node.ty == "tvideo" && self.has("multi_prompt") && (!self.known("model") || !self.known("modelOpts") || takes_them())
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
        if let Some((_, _, why)) = needs.iter().find(|(needed, ability, _)| *needed && !chat_model_can(self.given.catalog, &model, ability)) {
            return Err(unsupported(format!("{model} {why}")));
        }
        let row = self.given.catalog.and_then(|catalog| cat_item(catalog, "chat", &model));
        match row.filter(|row| ty == "llm" && self.has("document") && matches!(row["capabilities"]["pdf_upload"], Value::Null | Value::Bool(false))) {
            Some(row) => Err(unsupported(format!("{} can’t read documents. Pick another model.", model_name(row)))),
            None => Ok(()),
        }
    }

    /// The limits every reader of the node table is told about.
    fn limits(&self) -> Result<()> {
        for spec in self.node.spec().iter().flat_map(|spec| &spec.settings).filter(|spec| self.known(spec.field)) {
            let (min, max) = (spec.min.unwrap_or(f64::NEG_INFINITY), spec.max.unwrap_or(f64::INFINITY));
            let Some(value) = self.node.fields.get(spec.field).filter(|_| spec.kind == Kind::Number).and_then(number) else { continue };
            if !(min..=max).contains(&value) {
                if self.node.ty == "moveset" && spec.field == "speed" {
                    return Err(NanoodleError::with_code(ErrorCode::InvalidSetting,
                        format!("Choose a Moveset speed from {min} to {max}.")));
                }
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
            let model = self.model();
            if known(&["model", "lyrics"]) && is_blank(lyrics) && needs_lyrics(&model) {
                return Err(missing(if model.to_ascii_lowercase().ends_with("/extend-song") {
                    "This model needs lyrics. Type them in the Lyrics box or connect a text.".into()
                } else {
                    format!("{model} needs Lyrics — fill the Lyrics field of this step")
                }));
            }
        }
        Ok(())
    }

    fn edit_images(&self) -> Result<()> {
        let model = self.model();
        if let Some(row) = self.row("image") {
            let mut wired: Vec<(u32, &str)> = self.given.ports.iter().filter(|(_, usable)| *usable)
                .filter_map(|(port, _)| Some((port_number(port, "image")?, *port))).collect();
            wired.sort_by_key(|(number, _)| *number);
            let names: Vec<String> = wired.iter().map(|(_, port)| js_trim(&port.replacen("image", "image ", 1)).to_owned()).collect();
            let cap = number(&row["supported_parameters"]["max_input_images"]).filter(|most| *most >= 1.0).map_or(1, |most| most as usize);
            check_port_cap(&names, PortCap { cap, model: &model_name(row), kind: Kind::Image })?;
            check_needs("edit", row)?;
        }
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
        // Some models need no instruction, and neither does turning a picture
        // into a vector drawing.
        let known = ["model", "modelOpts", "prompt"].iter().all(|field| self.known(field));
        if !known || !self.is_empty("prompt") || takes_no_prompt(self.given.catalog, &model) || has_optional_prompt(&model) {
            return Ok(());
        }
        check_each_option(self.node, self.given.pending, self.given.catalog, |options| {
            let converts = model == "ideogram/vector" && options.get("vector_operation").is_some_and(|operation| operation == "convert");
            if converts { Ok(()) } else { Err(missing("no edit instruction")) }
        })
    }

    fn decide(&self) -> Result<()> {
        let (images, likely) = count_pictures(self.count("img"), self.given.lists);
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
        if ["mode", "branch"].into_iter().chain(list_of(self.node)).all(|field| self.known(field)) {
            question_for(self.node, likely)?;
        }
        if self.known("question") && !self.has("text") && images == 0 && self.is_empty("question") {
            return Err(missing("nothing to judge — wire text or an image into Decide"));
        }
        Ok(())
    }

    fn model3d(&self) -> Result<()> {
        let (catalog, model) = (self.given.catalog, model3d_model(self.node));
        let (takes_image, takes_text, takes_mesh) = model3d_input_mods(catalog, &model);
        if !takes_image && takes_mesh != Some(true) && self.count("image") > 0 {
            return Err(unsupported("this 3D model takes text only — remove the image wire, or pick a model that takes pictures"));
        }
        let number = |port: &str| port_number(port, "image").map(|number| number.max(1) as usize);
        let mut wired: Vec<usize> = self.given.ports.iter().filter(|(_, usable)| *usable).filter_map(|(port, _)| number(port)).collect();
        if self.port("image").is_none() && !self.is_empty("image") {
            wired.push(1);
        }
        let listed = |place: usize| self.given.lists.iter().find(|(port, _)| if place == 1 { *port == "image" } else { **port == format!("image{place}") });
        let counts: BTreeMap<usize, usize> = wired.into_iter().map(|place| (place, listed(place).map_or(1, |(_, count)| *count))).collect();
        let has_picture = !counts.is_empty();
        let plan = plan_pictures(catalog, &model, &Wired { counts, mesh: self.has("model"), reference: self.has("reference") })?;
        let options = settings_in_use(model_opts(self.node), catalog, &model, self.has("model"), |_, _| {});
        if self.known("modelOpts") {
            check_json_settings(&options, &plan, catalog, &model)?;
            check_paint_model(&options, has_picture || self.has("reference"), catalog, &model)?;
        }
        if self.has("model") {
            return Ok(());
        }
        let is_set_to_mesh = self.known("modelOpts") && options.get("input_mode").is_some_and(|mode| mode == "mesh");
        if takes_mesh == Some(true) && (is_set_to_mesh || !MESH_MODE_MODELS.contains(&&*model)) {
            return Err(missing("Connect a 3D file first."));
        }
        if !(takes_image && has_picture) && !(takes_text && self.has_port_or_field("prompt")) {
            return Err(missing(match (takes_image, takes_text) {
                (_, false) => "Connect an image first.",
                (false, true) => "Add a prompt first.",
                (true, true) => "Add a prompt or connect an image first.",
            }));
        }
        Ok(())
    }
}

/// Bring one stored field to the type its step reads: `Ok(None)` when it is
/// right as it stands, else the value to use, where None means unset. A
/// number or color that cannot be read counts as unset, as does a blank yes/no
/// or choice. A word that is not in the list stays as it is, and so do a list
/// and an object there. Where text belongs they have no single meaning, so
/// they are refused.
pub(crate) fn normal_field(node: &str, field: &str, reading: Reading, value: &Value) -> Result<Option<Option<Value>>> {
    if let Some((read, _)) = reader(reading) {
        return Ok(if matches!(reading, Reading::Number) && value.is_number() { None } else { Some(read(value)) });
    }
    let shape = not_scalar(value);
    if let Reading::YesNo | Reading::OneOf(_) = reading {
        if shape.is_none() && is_blank(Some(value)) {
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

/// A bad value on such a wire can stop the step before it runs.
pub(crate) fn may_misread(node: &Node, field: &str) -> bool {
    node.spec().and_then(|spec| spec.reading(field)).and_then(reader).is_some() || json_reader(field).is_some()
        || matches!(field, "extraJson" | "timeoutMs") || (field == "url" && node.ty != "endpoint")
        || matches!((node.ty.as_str(), field), ("tts", "instructions") | ("transcribe", "output"))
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
