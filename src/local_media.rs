//! Steps that work on this computer: pictures, sound and video.
//!
//! PNG, common WAV files and matching MP4s are handled here. Everything else
//! runs ffmpeg and ffprobe from PATH, with the arguments the JavaScript
//! executor uses. Results are data: URLs.

mod clip;
mod combine;
#[cfg(test)]
mod combine_tests;
mod depthshift;
pub(crate) mod ffmpeg;
pub(crate) mod film;
mod fit;
mod frames;
mod jpeg;
mod mask;
mod mix;
mod mp4;
mod picture;
mod picture_size;
mod png;
mod qr;
mod recording;
mod sound;
mod sound_files;
mod sound_length;
mod soundtrack;
mod sprite_avif;
mod sprite_codecs;
mod sprite_geometry;
mod sprite_jpeg;
mod sprite_orientation;
mod sprite_sequence;
mod sprite_stack;
mod sprite_webp;
mod stills;
#[cfg(test)]
mod tests;
mod trim_video;
mod video_overlay;
mod video_transition;

pub(crate) use ffmpeg::{TempDir, Tool};
pub(crate) use fit::{fit_image_inline, model_image, picture_size, smallest_inline, Fitted, INLINE_IMAGE_BUDGET};
pub(crate) use mask::{check_source as check_mask_source, turned_mask};
pub(crate) use mix::check_mix;
pub(crate) use picture::{fit_image_jpeg, mask_to_source};
pub(crate) use picture_size::PictureLimit;
#[cfg(test)]
pub(crate) use png::decode_png;
pub(crate) use qr::plain_qr;
pub(crate) use recording::Recording;
pub(crate) use sound::{cut_sound, sample_file, sound_seconds, wav_copy, Copy as SoundCopy, Quality, SPEECH_RATE};
pub(crate) use sound_files::{fits_alone, join_sounds, least_sound, longest_sound, SoundFile};
#[cfg(test)]
pub(crate) use sound_files::tests::wav as test_wav;
pub(crate) use sound_length::{pcm_wav_seconds, stated_seconds, Tracks};
pub(crate) use sprite_avif::is_avif;
pub(crate) use sprite_stack::run_sprite;
pub(crate) use stills::video_stills;
pub(crate) use video_overlay::{check_start as check_overlay_start, NO_LOWER, NO_UPPER};

use crate::branches::is_run_if;
use crate::inputs::Inputs;
use crate::nodes::NodeOutcome;
use crate::progress::Event;
use crate::spec::port_number;
use crate::step::Step;
use crate::unset::js_trim;
use crate::values::{js_string, number, object, value_text};
use crate::texture_recipe::texture_recipe;
use crate::voice_sample::needs_converting;
use crate::{chromium, lettering, qr_code, render3d, ErrorCode, NanoodleError, Node, Result};
use media_failed as err; // the short name in the sprite modules
use png::PngImage;
use serde_json::Value;

/// Longest side of a picture that is read or made here.
const MAX_IMAGE_DIM: u32 = 8192;
const DEFAULT_TRIM_SECONDS: f64 = 30.0;

fn media_failed(message: impl Into<String>) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::MediaFailed, message)
}

fn bad_setting(message: impl Into<String>) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::InvalidSetting, message)
}

// ---------------------------------------------------------------- before a step runs

/// Steps that can tell from their settings alone that they will fail: the
/// fields that decide it, and the check.
type SettingsCheck = (&'static [&'static str], fn(&Node) -> Result<()>);

fn settings_check(ty: &str) -> Option<SettingsCheck> {
    Some(match ty {
        "resize" => (&["width", "height"], |node| picture::resize_target(node).map(drop)),
        "vframes" => (&["stride", "startSec", "endSec"], |node| frames::Request::from_node(node).map(drop)),
        "depthshift" => (&["shiftX", "shiftY"], |node| depthshift::Plan::from_node(node).map(drop)),
        "render3d" => (&["mode", "width", "height", "clipAxis", "fps", "duration"], |node| render3d::Plan::from_node(node).map(drop)),
        "lettering" => (&["text"], |node| lettering::check_words(&text(node, "text"))),
        "qr" => (&["text"], |node| qr_code::contents(&text(node, "text")).map(drop)),
        "slice-3d" => (&["preset", "resolution", "slices", "palette", "frames"], sprite_stack::check_settings),
        "sprite-stack-render" => (
            &["yaw", "pitch", "scale", "spacing", "turntable", "fps", "duration", "yawStart", "yawEnd"], sprite_stack::check_settings,
        ),
        _ => return None,
    })
}

/// Fails when a step's own settings cannot work, whatever its media is.
/// Nothing is checked while a wire still decides one of them.
pub(crate) fn check_settings(node: &Node, known: impl Fn(&str) -> bool) -> Result<()> {
    if node.ty == "transitionvideo" {
        if known("effect") {
            video_transition::effect(node)?;
        }
        if known("duration") {
            video_transition::overlap(node)?;
        }
        return Ok(());
    }
    match settings_check(&node.ty) {
        Some((fields, check)) if fields.iter().all(|field| known(field)) => check(node),
        _ => Ok(()),
    }
}

/// What a step cannot do without. Every local type is in the test of
/// `spec.rs`, so that a new one is not forgotten. One not listed may still use
/// ffmpeg for unusual files. `known` says whether a field is final, `has`
/// whether something is wired to a port of this family, and `sound` is the
/// wired sound, when that is known.
pub(crate) fn needed_tools(
    node: &Node, known: impl Fn(&str) -> bool, has: impl Fn(&str) -> bool, sound: Option<&str>, catalog: Option<&Value>,
) -> &'static [Tool] {
    use Tool::{Chromium, Ffmpeg, Ffprobe, Sandbox, H264};
    match node.ty.as_str() {
        "extractaudio" | "soundtrack" | "mixaudio" => &[Ffmpeg],
        "vframes" => &[Ffmpeg, Ffprobe],
        "trimvideo" | "transitionvideo" | "overlayvideo" => &[Ffmpeg, Ffprobe, H264],
        "depthshift" => &[Ffmpeg, H264],
        // Matching clips are joined without ffmpeg when every picture stays.
        "combine" if known("dedup") && drops_seams(node) => &[Ffmpeg, Ffprobe, H264],
        "render3d" if known("mode") && render3d::makes_video(node) => &[Chromium, Ffmpeg, H264],
        "render3d" | "lettering" => &[Chromium],
        "vlettering" if has("video") => &[Chromium, Ffmpeg, H264, Ffprobe],
        ty if ty == "vlettering" || crate::spec::is_motion_film(ty) => &[Chromium, Ffmpeg, H264],
        "qr" if known("look") && !qr_code::is_plain(node) || qr_code::has_own_sides(node, &has) => &[Chromium],
        "upload" if known("image") && node.fields.get("image").and_then(texture_recipe).is_some() => &[Chromium],
        "game" if has("vid") => &[Sandbox, Ffmpeg, Ffprobe],
        "game" | "draw2d" | "skeleton" | "localskeleton" | "moveset" | "build3d" | "trainnet" | "animated" | "facerig" | "lipsync3d"
        | "spellforge" | "livingworlds" | "artdirector" => &[Sandbox],
        // Pictures are made smaller for the decision model.
        "decide" if has("img") => &[Ffmpeg, Ffprobe],
        "tts" if known("model") && sound.is_some_and(|sound| needs_converting(node, sound, catalog)) => &[Ffmpeg],
        _ => &[],
    }
}

/// Does this step draw the picture on this port? For an SVG that takes
/// Chromium. None for a step that draws no pictures.
pub(crate) fn draws(ty: &str, port: &str) -> Option<bool> {
    Some(match ty {
        "resize" | "mask" | "qr" => port == "image",
        "inpaint" => matches!(port, "image" | "mask"),
        "composite" => port_number(port, "image").is_some(),
        "depthshift" => matches!(port, "image" | "depth"),
        "decide" => port_number(port, "img").is_some(),
        _ => return None,
    })
}

/// The error that the step with this name would end in without this tool, or
/// None when it is there. Fails itself when the run has to stop.
pub(crate) fn missing_tool(tool: Tool, step: &str) -> Result<Option<NanoodleError>> {
    match tool {
        Tool::Ffmpeg => Ok(ffmpeg::missing("ffmpeg")),
        Tool::Ffprobe => Ok(ffmpeg::missing("ffprobe")),
        Tool::H264 => ffmpeg::missing_encoder(),
        Tool::Chromium => Ok(chromium::missing()),
        Tool::Sandbox => chromium::missing_sandbox(step),
    }
}

/// Does joining leave out the first picture of each later clip? Yes, unless
/// the step says no.
fn drops_seams(node: &Node) -> bool {
    let value = node.fields.get("dedup");
    value.is_none_or(|value| js_trim(&js_string(value)).is_empty()) || is_on(value)
}

fn is_on(value: Option<&Value>) -> bool {
    value.is_some_and(|value| matches!(js_string(value).trim().to_ascii_lowercase().as_str(), "true" | "1"))
}

// ---------------------------------------------------------------- the steps

fn media<'a>(inputs: &'a Inputs, port: &str) -> &'a str {
    inputs.text(port).unwrap_or_default()
}

/// A field of the step as text. A list or an object comes as JSON, which is no
/// option of any list.
fn text(node: &Node, field: &str) -> String {
    node.fields.get(field).map(value_text).unwrap_or_default()
}

fn field_number(node: &Node, field: &str) -> Option<f64> {
    node.fields.get(field).and_then(number)
}

pub(crate) fn run(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let (port, url) = match node.ty.as_str() {
        "resize" => {
            let mode = Some(text(node, "mode")).filter(|mode| !mode.is_empty()).unwrap_or_else(|| "fit".into());
            let focus = ["focusX", "focusY"]
                .map(|key| field_number(node, key).unwrap_or(50.0).clamp(0.0, 100.0) / 100.0);
            (
                "image",
                picture::resize(
                    media(inputs, "image"),
                    &mode,
                    picture::resize_target(node)?,
                    focus,
                )?,
            )
        }
        "composite" => {
            let (layout, background) = (text(node, "layout"), text(node, "background"));
            let picture = if layout == "layer" {
                // An empty optional upload must not renumber the overlays. A list keeps one slot.
                let mut layers: Vec<_> = inputs.filled().into_iter().filter_map(|(port, url)| {
                    let slot = port_number(port, "image")?.max(1);
                    let rank = field_number(node, &format!("z{slot}")).unwrap_or(f64::from(slot - 1));
                    Some((slot, rank, url))
                }).collect();
                layers.sort_by_key(|&(slot, _, _)| slot);
                if let [_, overlays @ ..] = layers.as_mut_slice() {
                    overlays.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
                }
                picture::layer(node, &layers, &background)
            } else {
                picture::composite(&inputs.numbered("image"), &layout, field_number(node, "gap").unwrap_or(0.0), &background)
            };
            ("image", picture?)
        }
        "mask" => ("image", mask::mask(media(inputs, "image"), &mask::Request::from_node(node))?),
        "vframes" => {
            let pictures = frames::extract(media(inputs, "video"), &frames::Request::from_node(node)?)?;
            let ports = (1..).zip(pictures).map(|(number, picture)| (format!("frame{number}"), picture.into()));
            return Ok(NodeOutcome::Done(ports.collect()));
        }
        "combine" => ("video", combine::join(&clips(inputs), drops_seams(node))?),
        "soundtrack" => {
            let volume = |field: &str| mix::loudness(node.fields.get(field));
            let volumes = is_on(node.fields.get("keepSound")).then(|| mix::Volumes { own: volume("videoVolume"), added: volume("audioVolume") });
            ("video", soundtrack::replace(media(inputs, "video"), media(inputs, "audio"), is_on(node.fields.get("loop")), volumes)?)
        }
        "mixaudio" => ("audio", mix::mix(node, inputs)?),
        "transitionvideo" => {
            let tell = |message| step.report(Event::NodeProgress { message });
            (
                "video",
                video_transition::transition(
                    node,
                    [media(inputs, "video"), media(inputs, "video2")],
                    &tell,
                )?,
            )
        }
        "overlayvideo" => {
            let tell = |message| step.report(Event::NodeProgress { message });
            ("video", video_overlay::overlay(media(inputs, "video"), media(inputs, "top"), &video_overlay::Request::from_node(node), &tell)?)
        }
        "trimvideo" => ("video", trim_video::trim(media(inputs, "video"), &trim_video::Request::from_node(node))?),
        "depthshift" => ("video", depthshift::render(media(inputs, "image"), media(inputs, "depth"), &depthshift::Plan::from_node(node)?)?),
        "trim" | "extractaudio" => {
            let length = field_number(node, "length").filter(|length| *length > 0.0);
            let (port, unset) = if node.ty == "trim" { ("audio", Some(DEFAULT_TRIM_SECONDS)) } else { ("video", None) };
            let takers: Vec<&str> = step.leads_to.iter().filter(|(link, _)| !is_run_if(link)).map(|(_, taker)| taker.ty.as_str()).collect();
            let start = field_number(node, "start").unwrap_or(0.0);
            let (cut, reduced) = cut_sound(media(inputs, port), start, length.or(unset), Quality::for_steps(&takers))?;
            if let Some(rate) = reduced {
                step.warn(ErrorCode::SoundReduced, format!("this sound is too long to keep as it is, so it is in mono at {} kHz", f64::from(rate) / 1000.0));
            }
            ("audio", cut)
        }
        other => return Err(NanoodleError::new(format!("{other} is not a local media step"))),
    };
    Ok(NodeOutcome::Done(object(port, url)))
}

/// The clips to join, by port number. Older graphs call the ports vid1,
/// vid2, … A clip wired twice is played twice.
fn clips(inputs: &Inputs) -> Vec<&str> {
    let mut clips: Vec<_> = inputs.ports().into_iter().filter_map(|(port, _)| {
        let number = port_number(port, "clip").or_else(|| port_number(port, "vid"))?;
        Some((number, port, inputs.text(port)?))
    }).collect();
    clips.sort_by_key(|(number, port, _)| (*number, *port));
    clips.into_iter().map(|(_, _, url)| url).collect()
}
