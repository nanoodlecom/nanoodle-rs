//! Video family: tvideo, ivideo, vedit and lipsync. Each submits a job to
//! POST /api/generate-video and polls GET /api/video/status. So does the 3D
//! model step, in `model3d.rs`.

use crate::client::Job;
use crate::inputs::Inputs;
use crate::job_status::{parse_status_assets, status_output, Asset, Roles};
use crate::lora::lora_params;
use crate::local_media::{self, Quality, INLINE_IMAGE_BUDGET};
use crate::media::Sizes;
use crate::model_settings::video_settings;
use crate::nodes::pictures::{inline_length, send_pictures, text_length, Named};
use crate::nodes::{model_of, prompt_of, NodeOutcome};
use crate::reply::first_link;
use crate::requirements::{needs_portrait, sound_too_long, Portrait};
use crate::step::{empty_result, job_id, Step};
use crate::values::{is_hosted, json_number, truthy};
use crate::video_jobs::{job_options, job_row, name_files};
use crate::video_reference::{port_name, sound_key, VideoModel, Wire};
use crate::{ErrorCode, Event, Kind, NanoodleError, Node, Result};
use serde_json::{json, Map, Value};
use std::borrow::Cow;
use std::cell::RefCell;
use std::cmp::Ordering;

/// A step's own options for its model.
pub(crate) fn model_opts(node: &Node) -> Map<String, Value> {
    match node.fields.get("modelOpts") {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    }
}

/// The parameters a catalog row lists for a model.
pub(crate) fn parameters(item: &Value) -> &Value {
    let supported = &item["supported_parameters"];
    supported.get("parameters").unwrap_or(supported)
}

// ---------------------------------------------------------------- submit + poll

/// The parts of a video request that differ between steps.
#[derive(Clone, Default)]
pub(crate) struct VideoJob {
    pub model: String,
    /// None when a list of shots takes its place, or when a 3D model has none.
    pub prompt: Option<String>,
    pub settings: Map<String, Value>,
    pub lora: Map<String, Value>,
    /// The options of modelOpts, with the job that the wires ask for.
    pub extra: Map<String, Value>,
    /// What the wires bring, under its names in the request.
    pub wires: Vec<(&'static str, Value)>,
    pub is3d: bool,
    /// The step has no ports for the files that can come with a video.
    pub only_video: bool,
}

pub(crate) fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn video_status_url(out: &Value) -> Option<String> {
    first_link(out, &["/video/url", "/url", "/video/0/url"]).map(str::to_owned)
}

/// Submit a job and wait for it. `read` takes what it made out of the last
/// answer.
pub(crate) fn run_job<T>(step: &Step, job: VideoJob, read: impl Fn(&Value) -> Result<T>) -> Result<T> {
    let mut body = Map::from_iter([("model".to_owned(), json!(job.model))]);
    // Video sends a blank prompt too.
    body.extend(job.prompt.map(|prompt| ("prompt".to_owned(), prompt.into())));
    body.extend(job.lora);
    body.extend(job.extra);
    // The step's own settings and wires win over stale copies in modelOpts.
    body.extend(job.settings);
    for (key, value) in job.wires {
        // A link and a file are two names for one thing.
        for pair in [["videoUrl", "videoDataUrl"], ["audioUrl", "audioDataUrl"]].iter().filter(|pair| pair.contains(&key)) {
            pair.iter().for_each(|name| drop(body.shift_remove(*name)));
        }
        body.insert(key.into(), value);
    }
    let submitted = step.post_json("/api/generate-video", &Value::Object(body))?;
    let id = job_id(&submitted).ok_or_else(|| empty_result("no runId returned"))?;

    let (label, cap) = if job.is3d { ("3D", Some(step.polling.model3d_timeout)) } else { ("video", step.polling.video_timeout) };
    let path = format!("/api/video/status?requestId={}", url_encode(&id));
    step.poll_job(&Job::new(label, &id, &path, step.polling.video_interval, cap), read)
}

fn run_video(step: &Step, mut job: VideoJob) -> Result<NodeOutcome> {
    let only_video = job.only_video;
    if let Some(row) = step.cat_item("video", &job.model) {
        name_files(row, &mut job.extra, &mut job.wires);
    }
    run_job(step, job, |answer| {
        let url = video_status_url(&status_output(answer)).ok_or_else(|| empty_result("completed but no video url"))?;
        let mut out = if only_video { Map::new() } else { asset_outputs(&parse_status_assets(answer), &url) };
        out.insert("video".into(), url.into());
        Ok(NodeOutcome::Done(out))
    })
}

/// The files that came beside a video. `assets` always has the full list.
fn asset_outputs(assets: &[Asset], url: &str) -> Map<String, Value> {
    let mut roles = Roles::new(assets);
    roles.claim("matte", |asset| asset.kind == "video" && asset.is_called("matte"));
    roles.claim("cutout", |asset| asset.kind == "video" && asset.url != url && (asset.is_called("cutout") || asset.is_called("alpha")));
    roles.out
}

/// What every video step sends, and the wires that only some models take, as
/// this one takes them. Says what is left out.
fn video_job<'i>(node: &Node, inputs: &'i Inputs, step: &Step) -> Result<(VideoJob, Vec<Wire<'i>>)> {
    let (id, wired) = (model_of(node), inputs.filled());
    let ports: Vec<&str> = wired.iter().map(|(port, _)| *port).collect();
    let model = VideoModel::new(&node.ty, step.catalog.as_ref(), &id);
    model.check_reference_files(wired.iter().copied())?;
    let options = model.options_for(model_opts(node), &ports);
    let row = step.cat_item("video", &id);
    let own_row = row.map(|row| job_row(&node.ty, row, &options));
    let extra = match row.zip(own_row.as_deref()) {
        Some((row, own)) => job_options(&node.ty, row, own, &options),
        None => options.clone(),
    };
    let node = model.with_shot_secs(node, &options, inputs.text("multi_prompt"));
    let job = VideoJob {
        settings: video_settings(&node, own_row.as_deref(), &extra).send(step),
        lora: lora_params(&node, step.catalog.as_ref())?,
        extra,
        prompt: Some(prompt_of(&node)).filter(|_| !(ports.contains(&"multi_prompt") && model.takes_shots_as_prompt(&options))),
        only_video: node.ty == "lipsync",
        model: id.clone(),
        ..VideoJob::default()
    };
    let wires = model.wires(&node, &options, &wired, &|message| step.dropped(message))?;
    Ok((job, wires))
}

// ---------------------------------------------------------------- runners

/// Post a video request with its extra wires. All its pictures are made to
/// fit beside its clips and sounds. `image` is the picture that the step
/// always sends.
fn send_video(node: &Node, step: &Step, mut job: VideoJob, image: Named, wires: Vec<Wire>) -> Result<NodeOutcome> {
    job.extra.extend(wires.iter().filter_map(|wire| Some((wire.enables.clone()?, json!(true)))));
    let (stills, others): (Vec<Wire>, Vec<Wire>) = wires.into_iter().partition(|wire| wire.kind == Kind::Image);
    let names: Vec<String> = stills.iter().map(|wire| port_name(wire.port)).collect();
    let stills_named = stills.iter().zip(&names).map(|(wire, name)| (Some(&*wire.value), name.as_str()));
    let pictures: Vec<Named> = [image].into_iter().chain(stills_named).collect();
    // The clip of an edit is already in the job.
    let clip = job.wires.iter().filter_map(|(_, value)| value.as_str()).map(inline_length).sum();
    let mut beside = Sizes { video: clip, text: job.prompt.as_deref().map_or(0, text_length), ..Sizes::default() };
    others.iter().for_each(|wire| beside.add_as(wire.kind, &wire.value));
    send_pictures(step, node, &pictures, beside, |urls| {
        let mut urls = urls.into_iter();
        let mut job = job.clone();
        job.wires.extend(urls.next().flatten().map(|url| ("imageDataUrl", json!(url))));
        let mut sent: Vec<(&Wire, Value)> = others.iter().map(|wire| (wire, json!(wire.value))).chain(stills.iter().zip(urls.map(|url| json!(url)))).collect();
        // Keyframes go out by their times. Pictures without one keep their
        // order.
        sent.sort_by(|(a, _), (b, _)| a.time.partial_cmp(&b.time).unwrap_or(Ordering::Equal));
        for (wire, value) in sent {
            let value = wire.time.map_or(value.clone(), |time| json!({ "time": json_number(time), "image_url": value }));
            // The files of a list go out under one name.
            match job.wires.iter_mut().find(|(key, _)| wire.is_list && *key == wire.key) {
                Some((_, Value::Array(list))) => list.push(value),
                _ => job.wires.push((wire.key, if wire.is_list { json!([value]) } else { value })),
            }
        }
        run_video(step, job)
    }, |_| None)
}

pub(crate) fn run_tvideo(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let (job, wires) = video_job(node, inputs, step)?;
    send_video(node, step, job, (None, ""), wires)
}

pub(crate) fn run_ivideo(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let (job, wires) = video_job(node, inputs, step)?;
    send_video(node, step, job, (inputs.text("image"), "source image"), wires)
}

/// The kinds of input that a row states for a video model, such as text and
/// image. Its two lists differ on a few models, and the editor goes by this
/// one.
pub(crate) fn input_mods(row: &Value) -> Vec<&str> {
    let architecture = &row["architecture"];
    match architecture["modality"].as_str().filter(|modality| !modality.is_empty()) {
        Some(modality) => modality.split("->").next().unwrap_or_default().split('+').collect(),
        None => architecture["input_modalities"].as_array().into_iter().flatten().filter_map(Value::as_str).collect(),
    }
}

pub(crate) fn run_vedit(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let (mut job, wires) = video_job(node, inputs, step)?;
    let video = inputs.text("video").unwrap_or_default();
    // A picture or a background that the model does not take was refused by
    // now. What an earlier model left in the saved options stays
    // here.
    if let Some(row) = step.cat_item("video", &job.model) {
        if truthy(parameters(row).get("background_image")).is_none() {
            job.extra.shift_remove("background_image");
        }
        if parameters(row)["keyframes"]["type"] != "array" {
            job.extra.shift_remove("keyframes");
        }
    }
    if let Some(url) = inputs.text("background") {
        job.extra.insert("background_image".into(), json!(url));
    }
    job.wires.push((if is_hosted(video) { "videoUrl" } else { "videoDataUrl" }, json!(video)));
    send_video(node, step, job, (inputs.text("image"), "character image"), wires)
}

pub(crate) fn note(step: &Step, message: impl Into<String>) {
    step.report(Event::NodeProgress { message: message.into() });
}

// ---------------------------------------------------------------- lipsync

/// Most seconds of mono sound at 24 kHz that ride in one request beside a
/// picture.
const MAX_TRIM_SECONDS: f64 = 60.0;

/// The first part of a sound, just under the longest that the provider said
/// this model takes.
fn trim_sound(step: &Step, audio: &str, cap: f64) -> Result<String> {
    let seconds = (cap - 0.1).clamp(1.0, MAX_TRIM_SECONDS);
    note(step, format!("trimming audio to {}s…", seconds.round()));
    let (trimmed, _) = local_media::cut_sound(audio, 0.0, Some(seconds), Quality::Mono(24000)).map_err(|e| {
        if is_hosted(audio) {
            NanoodleError::with_code(ErrorCode::Download, format!(
                "this model takes about {}s of audio, and the track could not be downloaded to shorten it — make it shorter where it comes from",
                seconds.round()
            )).with_url(audio)
        } else {
            e
        }
    })?;
    let limit = if seconds < cap - 0.1 { format!(", and about {MAX_TRIM_SECONDS} s fit into a request") } else { String::new() };
    step.warn(ErrorCode::AudioTrimmed, format!(
        "only the first {} s of the audio were used: the provider takes at most {cap} s for this model{limit}", (seconds * 10.0).round() / 10.0
    ));
    Ok(trimmed)
}

/// Animate a portrait, or a preset avatar, to a recording.
///
/// An inline sound and the picture share one request. The picture gives way.
/// The sound is never cut to make it fit, because the video would end in the
/// middle of a sentence and be paid for.
///
/// Models cap the length of the sound, and the catalog does not always say
/// where. So the sound goes out as it is, and when the model refuses it and
/// says how much it takes, a trimmed copy goes out once. A refused request
/// started no job. Once a job was accepted, its failure is final: another
/// submit would bill twice. So is any answer that does not prove that the
/// request was refused for free.
pub(crate) fn run_lipsync(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let mut picture = inputs.text("image");
    if !needs_portrait(step.catalog.as_ref(), &model_of(node)) && picture.take().is_some() {
        step.dropped("wired image ignored — this model doesn't take one");
    }
    let audio = inputs.text("audio").unwrap_or_default();
    let (job, wires) = video_job(node, inputs, step)?;
    if !wires.is_empty() {
        // Two people: each voice goes out under its own name, and neither is cut.
        return send_video(node, step, job, (picture, "portrait image"), wires);
    }
    // The picture as it went out last.
    let portrait = RefCell::new(None);
    let post = |audio: &str| -> Result<NodeOutcome> {
        let mut wires = vec![(sound_key(audio), json!(audio))];
        wires.extend(portrait.borrow().as_deref().map(|url: &str| ("imageDataUrl", json!(url))));
        run_video(step, VideoJob { wires, ..job.clone() })
    };
    let submit = |audio: &str, refused: &dyn Fn(Option<NanoodleError>) -> Option<NanoodleError>| {
        send_pictures(step, node, &[(picture, "portrait image")], Sizes { audio: inline_length(audio), text: job.prompt.as_deref().map_or(0, text_length), ..Sizes::default() }, |images| {
            portrait.replace(images.into_iter().next().flatten().map(Cow::into_owned));
            post(audio)
        }, refused)
    };
    let too_long = |cause| Some(sound_too_long(picture.map_or(Portrait::None, Portrait::Known), cause));
    let refusal = match submit(audio, &too_long) {
        // Any other status can come from a gateway after the job started,
        // and a refusal with a price was billed.
        Err(e) if e.code == Some(ErrorCode::Http) && matches!(step.free_refusal(), Some(400 | 413 | 415 | 422)) => e,
        done => return done,
    };
    let said = refusal.message.to_lowercase();
    let Some(cap) = duration_cap(&said) else {
        return Err(if is_about_two_voices(&said) {
            NanoodleError::with_code(
                ErrorCode::UnsupportedModelInput,
                "This avatar model needs two separate audio tracks. Wire the second one into the audio2 port (right voice), or pick a single-speaker avatar model.",
            )
        } else {
            refusal
        });
    };
    let trimmed = trim_sound(step, audio, cap)?;
    // The same picture again, unless this sound leaves less room for it than
    // the first did.
    let taken = portrait.borrow().as_deref().map_or(0, inline_length);
    if taken + inline_length(&trimmed) <= INLINE_IMAGE_BUDGET { post(&trimmed) } else { submit(&trimmed, &|_| Some(refusal.clone())) }
}

/// Every place where `word` stands in the text and no letter or digit
/// touches it: "enlarge" is not "large", but "PAYLOAD_TOO_LARGE" has it.
fn places<'t>(text: &'t str, word: &'t str) -> impl Iterator<Item = (usize, usize)> + 't {
    let is_part = |b: Option<&u8>| b.is_some_and(u8::is_ascii_alphanumeric);
    text.match_indices(word).map(|(start, word)| (start, start + word.len())).filter(move |(start, end)| {
        !is_part(start.checked_sub(1).and_then(|before| text.as_bytes().get(before))) && !is_part(text.as_bytes().get(*end))
    })
}

/// Does `first` begin a word, and `second` end one at most `gap` characters
/// after it, on the same line?
fn follow(text: &str, first: &str, second: &str, gap: usize) -> bool {
    let starts_word = |at: usize| !text[..at].ends_with(|c: char| c.is_ascii_alphanumeric());
    let ends_word = |at: usize| !text[at..].starts_with(|c: char| c.is_ascii_alphanumeric());
    text.match_indices(first).filter(|(at, _)| starts_word(*at)).any(|(at, _)| {
        let rest = at + first.len();
        text[rest..].match_indices(second).any(|(distance, _)| {
            let between = &text[rest..rest + distance];
            between.chars().count() <= gap && !between.contains('\n') && ends_word(rest + distance + second.len())
        })
    })
}

/// The longest sound a refusal says the model takes, in seconds. `said` is
/// in lowercase.
fn duration_cap(said: &str) -> Option<f64> {
    if !follow(said, "audio", "duration", 15) {
        return None;
    }
    said.match_indices("up to").filter(|(at, _)| !said[..*at].ends_with(|c: char| c.is_ascii_alphanumeric())).find_map(|(at, _)| {
        let rest = &said[at + 5..];
        let number = rest.trim_start();
        let length = number.find(|c: char| !c.is_ascii_digit() && c != '.')?;
        let unit = number[length..].trim_start().strip_prefix("second")?;
        let unit = unit.strip_prefix('s').unwrap_or(unit);
        let whole = number.len() < rest.len() && !unit.starts_with(|c: char| c.is_ascii_alphanumeric());
        number[..length].parse().ok().filter(|_| whole)
    })
}

fn is_about_two_voices(said: &str) -> bool {
    places(said, "left and right").next().is_some() || ["left", "right"].iter().any(|side| follow(said, side, "audio", 6))
}

#[cfg(test)]
mod tests {
    use super::*;

    // A shortened copy of a real answer of NanoGPT.
    fn alphagen() -> Value {
        json!({"data": {"status": "COMPLETED", "output": {
            "video": {"url": "https://nano-gpt.com/v1/media/content?rid=abc"},
            "processing_assets": [
                {"label": "Alpha matte MP4", "filename": "matte.mp4", "url": "https://v3b.fal.media/files/b/0ab36d6e/MATTE_matte.mp4", "contentType": "video/mp4"},
                {"label": "Straight-alpha ProRes 4444 MOV", "filename": "cutout.mov", "url": "https://v3b.fal.media/files/b/0ab36d6e/CUT_cutout.mov", "contentType": "video/quicktime"}
            ]}}})
    }

    #[test]
    fn alphagen_matte_and_cutout() {
        let out = asset_outputs(
            &parse_status_assets(&alphagen()),
            "https://nano-gpt.com/v1/media/content?rid=abc",
        );
        assert_eq!(out["matte"], json!("https://v3b.fal.media/files/b/0ab36d6e/MATTE_matte.mp4"));
        assert_eq!(out["cutout"], json!("https://v3b.fal.media/files/b/0ab36d6e/CUT_cutout.mov"));
        assert!(asset_outputs(&[], "x").is_empty());
    }
}
