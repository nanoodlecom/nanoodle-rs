//! The sounds of a request, made small enough to go out. What a Trim or
//! Extract audio step cut has the full sound, and a step that hears speech
//! gets a copy in mono at 16 kHz. All other steps get the best copies that fit
//! into one request together, next to their pictures.

use crate::audio_params::remix_track;
use crate::inputs::Inputs;
use crate::local_media::{cut_sound, fits_alone, least_sound, longest_sound, sound_seconds, wav_copy, Quality, SoundCopy, INLINE_IMAGE_BUDGET, SPEECH_RATE};
use crate::long_recording::{check_held_recording, TRANSCRIBE_MAX_BYTES};
use crate::media::{data_url_bytes, sniff_mime, Sizes, MEDIA_INLINE_MAX};
use crate::nodes::model_of;
use crate::nodes::pictures::inline_length;
use crate::step::Step;
use crate::values::{compact_json, has_prefix, number_text};
use crate::video::model_opts;
use crate::video_reference::VideoModel;
use crate::{cat_item, ErrorCode, Kind, Node, Result};
use serde_json::{Map, Value};
use std::borrow::Cow;

/// Enough characters for one sharp picture. Asking for less gains nothing
/// worth having.
const SHARP_PICTURE: f64 = 400_000.0;

/// A Transcribe step sends a longer cut in parts, from its full sound
/// (`long_recording.rs`).
fn parts_seconds() -> f64 {
    TRANSCRIBE_MAX_BYTES as f64 / f64::from(SPEECH_RATE * 2) - 1.0
}

/// What a step sends besides its text.
struct Files<'a> {
    /// The ports of its sounds.
    sounds: Vec<&'a str>,
    /// The characters of each picture.
    pictures: Vec<usize>,
    /// The characters of all other files.
    others: usize,
}

fn sum_of<'a>(wired: &[(&'a str, &'a str)], ports: &[&str]) -> usize {
    wired.iter().filter(|(port, _)| ports.contains(port)).map(|(_, url)| inline_length(url)).sum()
}

/// `wired`: the ports that bring something, and what. The model of a video
/// step says what of it goes out.
fn files_of<'a>(node: &Node, wired: &[(&'a str, &'a str)], catalog: Option<&Value>) -> Result<Files<'a>> {
    let (ty, model) = (node.ty.as_str(), model_of(node));
    match ty {
        "remix" => {
            let row = catalog.and_then(|catalog| cat_item(catalog, "audio", &model));
            let mut sounds: Vec<&str> = wired.iter().filter(|(port, url)| *port == "audio" && has_prefix(url, "data:")).map(|(port, _)| *port).collect();
            // A link in its extra settings can take the place of the sound.
            if !sounds.is_empty() && remix_track(node, "data:audio/wav,", row)?.0 != "audio" {
                sounds.clear();
            }
            Ok(Files { sounds, pictures: Vec::new(), others: 0 })
        }
        "endpoint" => Ok(Files { sounds: vec!["audio"], pictures: Vec::new(), others: sum_of(wired, &["image", "video"]) }),
        _ => {
            let entry = VideoModel::new(ty, catalog, &model);
            let options = entry.options_for(model_opts(node), wired.iter().map(|(port, _)| *port));
            let wires = entry.wires(&options, wired, &|_| {})?;
            let own: &[&str] = match ty {
                "tvideo" => &[],
                "vedit" => &["image", "keyframe"],
                _ => &["image"],
            };
            let own = own.iter().map(|port| sum_of(wired, &[port]));
            let of = |kind| wires.iter().filter(move |wire| wire.kind == kind);
            Ok(Files {
                sounds: of(Kind::Audio).map(|wire| wire.port).collect(),
                pictures: own.chain(of(Kind::Image).map(|wire| inline_length(&wire.value))).filter(|length| *length > 0).collect(),
                others: of(Kind::Video).map(|wire| inline_length(&wire.value)).sum::<usize>() + if ty == "vedit" { sum_of(wired, &["video"]) } else { 0 },
            })
        }
    }
}

/// The ports of a video step whose sound goes out.
pub(crate) fn sound_ports<'a>(node: &Node, wired: &[(&'a str, &'a str)], catalog: Option<&Value>) -> Result<Vec<&'a str>> {
    Ok(files_of(node, wired, catalog)?.sounds)
}

/// Refuse the track that a Remix step holds when it cannot go out, not even
/// in a smaller copy.
pub(crate) fn check_track(node: &Node, track: &str, catalog: Option<&Value>) -> Result<()> {
    let sent = if least_sound(track, None) < track.len() as f64 { "data:audio/wav," } else { track };
    remix_track(node, sent, catalog.and_then(|catalog| cat_item(catalog, "audio", &model_of(node)))).map(drop)
}

/// The sounds of a step that are too large for its request. At least one of
/// them is no WAV, so only ffmpeg can read it.
pub(crate) struct Held {
    sounds: Vec<String>,
    /// The characters of the step's other files.
    others: usize,
}

/// What a step holds when that is too large. `media`: what the wires bring,
/// where that is known.
pub(crate) fn held_too_large(node: &Node, media: &[(&str, &str)], catalog: Option<&Value>) -> Result<Option<Held>> {
    let held: Vec<(&str, &str)> = media.iter().copied().filter(|(_, url)| has_prefix(url, "data:")).collect();
    let (files, most) = match node.ty.as_str() {
        "transcribe" => (Files { sounds: vec!["audio"], pictures: Vec::new(), others: 0 }, TRANSCRIBE_MAX_BYTES * 4 / 3),
        "remix" | "tvideo" | "ivideo" | "vedit" => (files_of(node, &held, catalog)?, MEDIA_INLINE_MAX),
        _ => return Ok(None),
    };
    let sounds: Vec<&str> = files.sounds.iter().filter_map(|port| held.iter().find(|(own, _)| own == port)).map(|(_, url)| *url).collect();
    let is_wav = |url: &&str| {
        let start = url.char_indices().nth(url.find(',').unwrap_or(0) + 89).map_or(*url, |(end, _)| &url[..end]);
        data_url_bytes(start).is_ok_and(|(bytes, _)| sniff_mime(&bytes) == "audio/wav")
    };
    if sounds.iter().map(|url| url.len()).sum::<usize>() + files.others <= most || sounds.iter().all(is_wav) {
        return Ok(None);
    }
    Ok(Some(Held { sounds: sounds.into_iter().map(str::to_owned).collect(), others: files.others }))
}

/// Refuse them when they cannot be made small enough. Their bytes do not
/// always say how long they are, so they are measured.
pub(crate) fn check_held(node: &Node, held: &Held, catalog: Option<&Value>) -> Result<()> {
    let mut smallest = 0.0;
    for url in &held.sounds {
        let seconds = sound_seconds(&data_url_bytes(url)?.0, url)?;
        if node.ty == "transcribe" {
            let model = model_of(node);
            return check_held_recording(url, &model, catalog.and_then(|catalog| cat_item(catalog, "audio", &model)), seconds);
        }
        smallest += least_sound(url, seconds);
    }
    let sizes = Sizes { audio: smallest.round() as usize, video: held.others, ..Sizes::default() };
    if smallest + held.others as f64 > MEDIA_INLINE_MAX as f64 { Err(sizes.too_large()) } else { Ok(()) }
}

/// The characters of the step's own texts. A picture that is saved in it
/// counts as a picture.
fn text_weight(fields: &Map<String, Value>) -> usize {
    fn without_pictures(value: &Value) -> Value {
        match value {
            Value::Array(items) => items.iter().map(without_pictures).collect(),
            Value::Object(fields) => of_fields(fields),
            value => value.clone(),
        }
    }
    fn of_fields(fields: &Map<String, Value>) -> Value {
        let is_picture = |key: &str, value: &Value| matches!(key, "image" | "mask" | "endframe") && value.as_str().is_some_and(|url| has_prefix(url, "data:"));
        fields.iter().map(|(key, value)| (key.clone(), if is_picture(key, value) { "".into() } else { without_pictures(value) })).collect::<Map<_, _>>().into()
    }
    compact_json(&of_fields(fields)).encode_utf16().count()
}

/// A sound that shares a request.
struct Sound<'a> {
    port: &'a str,
    url: &'a str,
    seconds: Option<f64>,
    own: SoundCopy,
}

impl Sound<'_> {
    fn full(&self) -> f64 {
        self.url.len() as f64
    }

    /// Its length, when it fits into a request at all.
    fn that_fits(&self) -> Option<f64> {
        self.seconds.filter(|seconds| fits_alone(*seconds))
    }

    /// The fewest characters it can go out in.
    fn least(&self) -> f64 {
        self.that_fits().map_or(self.full(), |seconds| self.own.smallest().chars(seconds).min(self.full()))
    }
}

/// The rate in mono for each sound, or None for as it is. A sound that fits
/// alone keeps its size and any other starts at the smallest. When that is too
/// much, all of them start there. The pictures come next, and what they leave
/// is shared by the sounds, so a better sound never costs a picture its
/// detail.
fn share_room(sounds: &[Sound], room: f64, pictures: &[usize]) -> Vec<Option<u32>> {
    let drawn = pictures.iter().sum::<usize>() as f64;
    let mut need: Vec<f64> = sounds.iter().map(|sound| if sound.url.len() <= INLINE_IMAGE_BUDGET { sound.full() } else { sound.least() }).collect();
    if need.iter().sum::<f64>() + drawn.min(pictures.len() as f64 * SHARP_PICTURE / 4.0) > room {
        need = sounds.iter().map(Sound::least).collect();
    }
    let mut spare = (room - need.iter().sum::<f64>()).max(0.0);
    spare -= spare.min(drawn);
    sounds.iter().zip(need).enumerate().map(|(index, (sound, need))| {
        let share = need + spare / (sounds.len() - index) as f64;
        let copy = sound.that_fits().filter(|_| sound.full() > share).map(|seconds| (sound.own.that_fits(seconds, share), seconds));
        spare -= copy.map_or(sound.full(), |(copy, seconds)| copy.chars(seconds)) - need;
        copy.map(|(copy, _)| copy.rate)
    }).collect()
}

/// A copy in mono. A sound that would go out anyway stays as it is when
/// ffmpeg is missing.
fn reduced(url: &str, rate: u32) -> Result<String> {
    match cut_sound(url, 0.0, None, Quality::Mono(rate)) {
        Err(e) if e.code == Some(ErrorCode::MissingTool) && url.len() <= MEDIA_INLINE_MAX => Ok(url.to_owned()),
        cut => cut.map(|(copy, _)| copy),
    }
}

/// The step's inputs with every sound it sends made small enough. What cannot
/// get that small stays as it is, and a sound that goes out with less than it
/// has is told.
pub(crate) fn with_fitted_sounds<'i>(node: &Node, inputs: &'i Inputs, step: &Step) -> Result<Cow<'i, Inputs>> {
    let ty = node.ty.as_str();
    let hears_speech = matches!(ty, "transcribe" | "llm" | "lipsync");
    if !hears_speech && !matches!(ty, "remix" | "tvideo" | "ivideo" | "vedit" | "endpoint") {
        return Ok(Cow::Borrowed(inputs));
    }
    let is_cut = |port: &str| step.cuts.contains(&port);
    let mut mine = inputs.filled();
    mine.retain(|(port, url)| port.contains("audio") && has_prefix(url, "data:") && (is_cut(port) || !hears_speech && ty != "endpoint"));
    if mine.is_empty() {
        return Ok(Cow::Borrowed(inputs));
    }
    let files = if hears_speech {
        None
    } else {
        // An endpoint can get lists of files.
        let lists = inputs.lists().into_iter().flat_map(|(port, _)| inputs.media(port).map(move |(_, url)| (port, url)));
        Some(files_of(node, &inputs.filled().into_iter().chain(lists).collect::<Vec<_>>(), step.catalog.as_ref())?)
    };
    if let Some(files) = &files {
        mine.retain(|(port, _)| files.sounds.contains(port));
    }
    let mut out = inputs.clone();
    let (mut sounds, mut beside) = (Vec::new(), 0);
    for (port, url) in mine {
        let bytes = data_url_bytes(url)?.0;
        let own = wav_copy(&bytes);
        let seconds = sound_seconds(&bytes, url)?;
        drop(bytes);
        let is_longer = |most: f64| seconds.is_some_and(|seconds| seconds > most);
        // A server of your own may take a long cut.
        let is_small = if hears_speech {
            ty == "transcribe" && is_longer(parts_seconds()) || own.is_some_and(|own| own.rate <= SPEECH_RATE && own.channels == 1)
        } else if is_cut(port) && is_longer(longest_sound()) {
            false
        } else {
            sounds.push(Sound { port, url, seconds, own: own.unwrap_or(SoundCopy { rate: 48_000, channels: 2 }) });
            continue;
        };
        if !is_small {
            let copy = reduced(url, SPEECH_RATE)?;
            beside += copy.len();
            out.replace(port, 0, copy);
        }
    }
    if let Some(files) = files.filter(|_| !sounds.is_empty()) {
        let taken = text_weight(&node.fields) + files.others + beside;
        let rates = share_room(&sounds, INLINE_IMAGE_BUDGET as f64 - taken as f64, &files.pictures);
        let mut told: Vec<String> = Vec::new();
        for (sound, rate) in sounds.iter().zip(rates) {
            let Some(rate) = rate else { continue };
            out.replace(sound.port, 0, reduced(sound.url, rate)?);
            let rate = number_text(f64::from(rate) / 1000.0);
            if !told.contains(&rate) {
                told.push(rate);
            }
        }
        if !told.is_empty() {
            step.warn(ErrorCode::SoundReduced, format!("Sound sent in mono at {} kHz to fit the size limit.", told.join(" / ")));
        }
    }
    Ok(Cow::Owned(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sounds_of_a_request_share_its_room() {
        /// Seconds, rate, channels and characters of a sound, for a room of
        /// its own size.
        type Of = (f64, u32, usize, usize);
        const ROOM: f64 = 4_482_662.0;
        let full = |seconds: f64, rate: u32, channels: usize| (seconds, rate, channels, SoundCopy { rate, channels }.chars(seconds) as usize);
        let cases: [(&[Of], &[usize], &[Option<u32>]); 6] = [
            (&[full(10.0, 48_000, 2)], &[], &[None]),
            (&[full(30.0, 48_000, 2)], &[], &[Some(44_100)]),
            (&[full(30.0, 48_000, 2), full(30.0, 48_000, 2)], &[], &[Some(24_000), Some(24_000)]),
            // A short one keeps its size, and the long one gets the rest.
            (&[full(3.0, 48_000, 2), full(60.0, 48_000, 2)], &[], &[None, Some(16_000)]),
            // The picture comes before a better sound.
            (&[full(20.0, 48_000, 2)], &[3_000_000], &[Some(24_000)]),
            // What fits into no request goes out as it is, or not at all.
            (&[full(104.0, 48_000, 1), (200.0, 48_000, 2, 9_000_000)], &[], &[Some(16_000), None]),
        ];
        for (sounds, pictures, rates) in cases {
            let urls: Vec<String> = sounds.iter().map(|(.., length)| "x".repeat(*length)).collect();
            let sounds: Vec<Sound> = sounds.iter().zip(&urls).map(|(&(seconds, rate, channels, _), url)| {
                Sound { port: "audio", url, seconds: Some(seconds), own: SoundCopy { rate, channels } }
            }).collect();
            assert_eq!(share_room(&sounds, ROOM, pictures), rates);
        }
    }

    #[test]
    fn a_saved_picture_is_no_text() {
        let fields = serde_json::json!({ "prompt": "né", "image": "data:image/png;base64,AAAA", "modelOpts": { "mask": "data:,x", "image": "https://a" } });
        let wanted = r#"{"prompt":"né","image":"","modelOpts":{"mask":"","image":"https://a"}}"#;
        assert_eq!(text_weight(fields.as_object().unwrap()), wanted.chars().count());
    }
}
