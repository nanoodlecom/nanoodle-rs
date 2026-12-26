//! Audio family: music, tts, remix and cleanvoice.
//!
//! POST /api/v1/audio/speech serves them all. Its answer is JSON with a URL,
//! JSON with a job to wait for, or the audio itself, which becomes a data:
//! URL.

use crate::audio_params::{audio_params, remix_track};
use crate::client::Job;
use crate::inputs::Inputs;
use crate::media::{bytes_to_data_url, is_page};
use crate::model_rules::{takes_audio_prompt, takes_audio_style};
use crate::nodes::{model_of, prompt_of, trimmed, NodeOutcome};
use crate::step::{empty_result, job_id, Content, Expect, Step};
use crate::unset::js_trim;
use crate::values::{has_prefix, is_blank, object, value_text};
use crate::video::url_encode;
use crate::voice_sample::with_voice_sample;
use crate::{ErrorCode, NanoodleError, Node, Result};
use serde_json::{json, Map, Value};

const SPEECH_PATH: &str = "/api/v1/audio/speech";

fn audio_mime_for(fmt: Option<&str>) -> &'static str {
    match fmt {
        Some("opus") => "audio/ogg",
        Some("aac") => "audio/aac",
        Some("flac") => "audio/flac",
        Some("wav") | Some("pcm") => "audio/wav",
        _ => "audio/mpeg", // mp3 + AUDIO_MIME fallback
    }
}

/// application/x-www-form-urlencoded component encoding (URLSearchParams).
fn form_encode(s: &str) -> String {
    url_encode(s).replace("%20", "+").replace("%2A", "*").replace('~', "%7E")
}

/// Wait for an audio job that `submitted` announced.
fn poll_audio(step: &Step, model: &str, submitted: &Value, id: &str) -> Result<String> {
    let mut query = format!("runId={}&model={}", form_encode(id), form_encode(model));
    // With these the server can refund a job that fails.
    for key in ["cost", "paymentSource", "isApiRequest"] {
        let value = submitted.get(key).filter(|value| !value.is_null()).map(value_text);
        if let Some(value) = value.filter(|value| !(key == "paymentSource" && value.is_empty())) {
            query.push_str(&format!("&{key}={}", form_encode(&value)));
        }
    }
    let path = format!("/api/tts/status?{query}");
    step.poll_job(&Job::new("audio", id, &path, step.polling.audio_interval, Some(step.polling.audio_timeout)), |answer| {
        audio_url(answer, ["audioUrl", "url"]).ok_or_else(|| empty_result("completed but no audio url"))
    })
}

/// The first of these keys that holds a URL, at the top or in `data`.
fn audio_url(answer: &Value, keys: [&str; 2]) -> Option<String> {
    [Some(answer), answer.get("data")].into_iter().flatten()
        .flat_map(|place| keys.map(|key| place.get(key))).flatten().filter_map(Value::as_str).find(|url| !url.trim().is_empty()).map(str::to_owned)
}

/// Ask for speech or music. Returns a hosted URL or a data: URL.
fn gen_audio(step: &Step, model: &str, input: &str, extra: Map<String, Value>) -> Result<String> {
    let mut body = Map::from_iter([("model".to_owned(), json!(model)), ("input".to_owned(), json!(input))]);
    body.extend(extra);
    // Some models take the text under another name.
    if takes_audio_prompt(model) {
        if is_blank(body.get("prompt")) {
            body.insert("prompt".into(), json!(input));
        }
        body.shift_remove("input");
    } else if takes_audio_style(model) {
        if is_blank(body.get("style")) {
            body.insert("style".into(), json!(input));
        }
        body.shift_remove("input");
        body.shift_remove("prompt");
    }
    let format = ["upload_audio_format", "output_format", "response_format"].iter().find_map(|key| body.get(*key)?.as_str().filter(|format| !format.is_empty()));
    let format = format.map(str::to_owned);
    let answer = step.post(SPEECH_PATH, &Value::Object(body), Expect::Either)?;
    match answer.content {
        Content::Json(submitted) => {
            if let Some(url) = audio_url(&submitted, ["url", "audioUrl"]) {
                return Ok(url);
            }
            let id = job_id(&submitted).ok_or_else(|| empty_result("no audio url in response"))?;
            poll_audio(step, model, &submitted, &id)
        }
        Content::Bytes(bytes) if bytes.is_empty() => Err(empty_result("no audio in response (empty)")),
        Content::Bytes(_) if is_page(&answer.mime) => Err(empty_result(format!("no audio in response ({})", answer.mime))),
        Content::Bytes(bytes) => {
            let generic = matches!(answer.mime.as_str(), "" | "application/octet-stream" | "binary/octet-stream");
            let mime = if generic { audio_mime_for(format.as_deref()) } else { &answer.mime };
            Ok(bytes_to_data_url(&bytes, Some(mime)))
        }
    }
}

fn done(url: String) -> Result<NodeOutcome> {
    Ok(NodeOutcome::Done(object("audio", url)))
}

pub(crate) fn run_music(node: &Node, step: &Step) -> Result<NodeOutcome> {
    done(gen_audio(step, &model_of(node), &prompt_of(node), audio_params(node, step)?)?)
}

pub(crate) fn run_speech(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let params = with_voice_sample(node, inputs.text("audio"), audio_params(node, step)?, step)?;
    done(gen_audio(step, &model_of(node), &prompt_of(node), params)?)
}

pub(crate) fn run_remix(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let model = model_of(node);
    let mut params = audio_params(node, step)?;
    let (key, track) = remix_track(node, inputs.text("audio").unwrap_or_default(), step.cat_item("audio", &model))?;
    params.shift_remove("audio");
    params.insert(key.into(), track);
    done(gen_audio(step, &model, &prompt_of(node), params)?)
}

// ------------------------------------------------------------- cleanvoice

const CLEANVOICE_DEFAULT_MODEL: &str = "elevenlabs/audio-isolation";
/// A quote only: the server measures the file before it bills.
const CLEANVOICE_SECONDS: i64 = 60;

/// NanoGPT's refusals, reworded into the fix.
fn cleanvoice_error(e: NanoodleError) -> NanoodleError {
    let says = |phrases: &[&str]| phrases.iter().any(|phrase| e.message.to_ascii_lowercase().contains(phrase));
    let message = if says(&["verify the source duration", "verify the source audio duration"]) {
        "NanoGPT couldn't read this file's length — use MP3, WAV, M4A/AAC or MP4 (OGG isn't accepted)."
    } else if says(&["unable to download"]) {
        "NanoGPT couldn't download the file — the link must be public (no sign-in, not expired)."
    } else if says(&["public http source", "public https source", "public http(s) source"]) {
        "Clean voice needs a public https link — clips uploaded in the browser can't reach it."
    } else {
        return e;
    };
    // The better words keep what the failure is known by.
    NanoodleError { message: message.into(), ..e }
}

pub(crate) const CLEANVOICE_FILE: &str = "Clean voice needs a hosted file — NanoGPT downloads it from a public link, and a clip uploaded or made in your browser has none. Wire a generated video or track, or paste a public https link to the recording.";

/// Clean voice reads its recording from a public link.
pub(crate) fn hosted_source(url: &str) -> Result<&str> {
    let url = js_trim(url);
    if url.is_empty() {
        return Err(NanoodleError::with_code(
            ErrorCode::MissingInput, "no audio — wire audio or a video in, or paste a public link to the recording",
        ));
    }
    if !has_prefix(url, "http://") && !has_prefix(url, "https://") {
        return Err(NanoodleError::with_code(ErrorCode::InvalidInput, CLEANVOICE_FILE));
    }
    Ok(url)
}

pub(crate) fn run_cleanvoice(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let wired = ["audio", "video"].iter().filter_map(|port| inputs.text(port)).find(|url| !js_trim(url).is_empty());
    let link = trimmed(node, "url");
    let url = hosted_source(wired.unwrap_or(&link))?;
    let model = Some(model_of(node)).filter(|model| !model.is_empty()).unwrap_or_else(|| CLEANVOICE_DEFAULT_MODEL.into());
    let extra = Map::from_iter([("audio".to_owned(), json!(url)), ("duration".to_owned(), json!(CLEANVOICE_SECONDS))]);
    done(gen_audio(step, &model, "", extra).map_err(cleanvoice_error)?)
}
