//! Audio family: music, tts, remix, transcribe and cleanvoice.
//!
//! POST /api/v1/audio/speech serves all but transcribe. Its answer is JSON
//! with a URL, JSON with a job to wait for, or the audio itself, which
//! becomes a data: URL. Transcription is a multipart POST whose audio must
//! be in the field "file".

use crate::client::Request;
use crate::inputs::Inputs;
use crate::local_media::MEDIA_INLINE_MAX;
use crate::media::{b64_encode, bytes_to_data_url, data_url_bytes, download};
use crate::nodes::{model_of, prompt_of, trimmed, NodeOutcome};
use crate::step::{job_id, Content, Expect, Step};
use crate::unset::{is_unset, js_number, js_trim};
use crate::values::{has_prefix, is_blank, is_hosted, json_number, object, value_text};
use crate::{ErrorCode, NanoodleError, Node, PollStep, Result};
use serde_json::{json, Map, Value};

const SPEECH_PATH: &str = "/api/v1/audio/speech";

fn non_empty(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(v) => !value_text(v).trim().is_empty(),
    }
}

/// JS Number(v): numbers pass through, strings parse, anything else is NaN.
fn num_of(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        // Text is read as JS Number() reads it ("0x1e" is 30, "inf" is NaN).
        // Blank text is no number here, though Number("") is 0: JS skips
        // blank text before it reads a number, but non_empty uses Rust's
        // trim(), which keeps U+FEFF, so text of only U+FEFF reaches this.
        Value::String(s) if js_trim(s).is_empty() => None,
        Value::String(s) => Some(js_number(s)).filter(|x| !x.is_nan()),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

fn num_field(n: &Node, key: &str) -> Option<f64> {
    n.fields.get(key).and_then(num_of)
}

// ------------------------------------------------------- audioParams (nodes.mjs)

/// JS audioParams with no catalog (sp = null): duration/voice gates pass and
/// format follows the pre-catalog rule (response_format unless mp3).
fn audio_params(n: &Node) -> Result<Map<String, Value>> {
    let f = &n.fields;
    let mut body = Map::new();
    let put_format = |body: &mut Map<String, Value>| {
        if let Some(fmt) = f.get("response_format") {
            if non_empty(Some(fmt)) {
                let fmt = value_text(fmt);
                if fmt != "mp3" {
                    body.insert("response_format".into(), json!(fmt));
                }
            }
        }
    };
    match n.ty.as_str() {
        "music" => {
            if non_empty(f.get("lyrics")) {
                body.insert("lyrics".into(), f.get("lyrics").cloned().unwrap_or(Value::Null));
            }
            if matches!(f.get("instrumental"), Some(Value::Bool(true)))
                || f.get("instrumental").and_then(|v| v.as_str()) == Some("true")
            {
                body.insert("instrumental".into(), json!(true));
            }
            // A zero, false or listed length (is_unset) is no length: left out.
            if !is_unset(f.get("duration")) {
                if let Some(d) = num_field(n, "duration") {
                    body.insert("duration".into(), json_number(d));
                }
            }
            if non_empty(f.get("negative_prompt")) {
                body.insert(
                    "negative_prompt".into(),
                    f.get("negative_prompt").cloned().unwrap_or(Value::Null),
                );
            }
            if non_empty(f.get("seed")) {
                if let Some(s) = num_field(n, "seed") {
                    body.insert("seed".into(), json_number(s));
                }
            }
            put_format(&mut body);
        }
        "tts" => {
            if non_empty(f.get("voice")) {
                body.insert("voice".into(), f.get("voice").cloned().unwrap_or(Value::Null));
            }
            if non_empty(f.get("speed")) {
                if let Some(s) = num_field(n, "speed") {
                    if s != 1.0 {
                        body.insert("speed".into(), json_number(s));
                    }
                }
            }
            if non_empty(f.get("instructions")) {
                body.insert(
                    "instructions".into(),
                    f.get("instructions").cloned().unwrap_or(Value::Null),
                );
            }
            put_format(&mut body);
        }
        "remix" => {
            if non_empty(f.get("lyrics")) {
                body.insert("lyrics".into(), f.get("lyrics").cloned().unwrap_or(Value::Null));
            }
            if !is_unset(f.get("duration")) {
                if let Some(d) = num_field(n, "duration") {
                    body.insert("duration".into(), json_number(d));
                }
            }
            put_format(&mut body);
        }
        _ => {}
    }
    // fields.extraJson merges verbatim last (invalid JSON is a hard error).
    body.extend(extra_json(n)?);
    // Surface-one-track clamp for music/remix, re-enforced after extraJson.
    if n.ty == "music" || n.ty == "remix" {
        let drop: Vec<String> = body
            .keys()
            .filter(|k| {
                let lk = k.to_ascii_lowercase();
                matches!(
                    lk.as_str(),
                    "number_of_songs" | "n" | "num_songs" | "song_count" | "generation_count"
                        | "generation_count_parameter"
                ) || lk.contains("generation_count")
                    || lk.contains("numsongs")
                    || lk.contains("num_songs")
                    || lk.contains("songcount")
                    || lk.contains("song_count")
            })
            .cloned()
            .collect();
        for k in drop {
            body.shift_remove(&k);
        }
    }
    Ok(body)
}

// ------------------------------------------------------- client.audio (client.mjs)

/// AUDIO_PROMPT_MODEL_RE (client.mjs), hand-matched:
/// (?:^|/)(prompt-to-song|generate-bgm)$ | (?:^|/)mureka-ai/[^/]+/generate-song$ | ^minimax/music-3$
fn is_prompt_model(model: &str) -> bool {
    let m = model.trim().to_ascii_lowercase();
    if m == "minimax/music-3" {
        return true;
    }
    for seg in ["prompt-to-song", "generate-bgm"] {
        if m == seg || m.ends_with(&format!("/{}", seg)) {
            return true;
        }
    }
    // mureka-ai/<one segment>/generate-song anchored at the end, with the
    // "mureka-ai" segment at the start or right after a '/'.
    let mut idx = 0;
    while let Some(pos) = m[idx..].find("mureka-ai/") {
        let at = idx + pos;
        if at == 0 || m.as_bytes()[at - 1] == b'/' {
            let rest = &m[at + "mureka-ai/".len()..];
            if let Some(stripped) = rest.strip_suffix("/generate-song") {
                if !stripped.is_empty() && !stripped.contains('/') {
                    return true;
                }
            }
        }
        idx = at + 1;
    }
    false
}

/// AUDIO_STYLE_MODEL_RE: /yue2-3b\/(?:text|music)-to-music$/i (unanchored start).
fn is_style_model(model: &str) -> bool {
    let m = model.trim().to_ascii_lowercase();
    m.ends_with("yue2-3b/text-to-music") || m.ends_with("yue2-3b/music-to-music")
}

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
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// Wait for an audio job that `submitted` announced.
fn poll_audio(step: &Step, model: &str, submitted: &Value, id: &str) -> Result<String> {
    let mut query = format!("runId={}&model={}", form_encode(id), form_encode(model));
    for key in ["cost", "paymentSource", "isApiRequest"] {
        if let Some(value) = submitted.get(key).filter(|value| !value.is_null()) {
            query.push_str(&format!("&{key}={}", form_encode(&value_text(value))));
        }
    }
    let limits = (step.polling.audio_interval, Some(step.polling.audio_timeout));
    let status_of = |answer: &Value| answer.get("status").map(value_text).unwrap_or_default().to_ascii_lowercase();
    step.poll_job("audio", id, &format!("/api/tts/status?{query}"), limits, status_of, |status, answer| match status {
        "completed" | "succeeded" => match audio_url(&answer, ["audioUrl", "url"]) {
            Some(url) => PollStep::Done(url),
            None => PollStep::Failed("completed but no audio url".into()),
        },
        "error" | "failed" | "canceled" | "cancelled" | "content_policy_violation" => {
            let why = ["error", "message"].iter().filter_map(|key| answer.get(*key)).map(value_text).find(|why| !why.is_empty());
            PollStep::Failed(format!("audio failed: {}", why.as_deref().unwrap_or(status)))
        }
        _ => PollStep::Pending,
    })
}

/// The first of these keys that holds a URL, at the top or in `data`.
fn audio_url(answer: &Value, keys: [&str; 2]) -> Option<String> {
    [Some(answer), answer.get("data")].into_iter().flatten()
        .flat_map(|place| keys.map(|key| place.get(key))).flatten().map(value_text).find(|url| !url.is_empty())
}

/// Ask for speech or music. Returns a hosted URL or a data: URL.
fn gen_audio(step: &Step, model: &str, input: &str, extra: Map<String, Value>) -> Result<String> {
    let mut body = Map::from_iter([("model".to_owned(), json!(model)), ("input".to_owned(), json!(input))]);
    body.extend(extra);
    // Some models take the text under another name.
    let blank = |value: Option<&Value>| !non_empty(value);
    if is_prompt_model(model) {
        if blank(body.get("prompt")) {
            body.insert("prompt".into(), json!(input));
        }
        body.shift_remove("input");
    } else if is_style_model(model) {
        if blank(body.get("style")) {
            body.insert("style".into(), json!(input));
        }
        body.shift_remove("input");
        body.shift_remove("prompt");
    }
    let format = body.get("output_format").or_else(|| body.get("response_format")).map(value_text);
    let answer = step.post(SPEECH_PATH, &Value::Object(body), Expect::Either)?;
    match answer.content {
        Content::Json(submitted) => {
            if let Some(url) = audio_url(&submitted, ["url", "audioUrl"]) {
                return Ok(url);
            }
            let id = job_id(&submitted).ok_or_else(|| NanoodleError::new("no audio url in response"))?;
            poll_audio(step, model, &submitted, &id)
        }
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

/// Music and Speech.
pub(crate) fn run_speech(node: &Node, step: &Step) -> Result<NodeOutcome> {
    done(gen_audio(step, &model_of(node), &prompt_of(node), audio_params(node)?)?)
}

pub(crate) fn run_remix(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let audio = inputs.text("audio").unwrap_or_default();
    let model = model_of(node);
    let mut params = audio_params(node)?;
    // MiniMax Cover expects a hosted track in audio_url. As in the editor,
    // an explicit saved URL overrides the wire and only one source is sent.
    let saved = params.get("audio_url").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty());
    if model.eq_ignore_ascii_case("minimax/music-cover") && (saved || is_hosted(audio)) {
        if !saved {
            params.insert("audio_url".into(), json!(audio));
        }
        params.shift_remove("audio");
    } else {
        if !is_hosted(audio) && audio.len() > MEDIA_INLINE_MAX {
            return Err(NanoodleError::with_code(
                ErrorCode::BodyTooLarge, "source audio is too large to inline (~4 MB send limit) — use a shorter clip",
            ));
        }
        params.insert("audio".into(), json!(audio));
    }
    done(gen_audio(step, &model, &prompt_of(node), params)?)
}

/// The request fields an author wrote by hand.
pub(crate) fn extra_json(node: &Node) -> Result<Map<String, Value>> {
    let refused = |why| NanoodleError::with_code(ErrorCode::InvalidSetting, format!("advanced params: {why}"));
    let parsed = match node.fields.get("extraJson") {
        field if is_blank(field) => return Ok(Map::new()),
        Some(Value::String(text)) => serde_json::from_str(text).map_err(|_| refused("invalid JSON in extraJson"))?,
        field => field.cloned().unwrap_or_default(),
    };
    match parsed {
        Value::Object(extra) => Ok(extra),
        _ => Err(refused("extraJson must be a JSON object")),
    }
}

// An absent catalog is normal for offline runs. If the selected chat model
// is in the catalog, don't spend on a text-only answer to an audio question.
pub(crate) fn check_chat_model(catalog: Option<&Value>, model: &str) -> Result<()> {
    if let Some(item) = catalog.and_then(|c| crate::cat_item(c, "chat", model)) {
        if item["capabilities"]["audio_input"].as_bool() != Some(true) {
            return Err(NanoodleError::with_code(ErrorCode::UnsupportedModelInput, format!(
                "the selected model {model} cannot hear audio. Choose a model with audio input."
            )));
        }
    }
    Ok(())
}

/// The recording as the inline part a chat request carries.
pub(crate) fn chat_part(step: &Step, source: &str) -> Result<Value> {
    let hosted;
    let inline = if has_prefix(source, "data:") {
        source
    } else {
        hosted = crate::provider_media::download_recording(step, source)?;
        &hosted
    };
    if inline.len() > MEDIA_INLINE_MAX {
        return Err(NanoodleError::with_code(ErrorCode::BodyTooLarge, "audio clip is too large to inline. Use a shorter clip."));
    }
    let (bytes, mime) = data_url_bytes(inline)?;
    if bytes.is_empty() {
        return Err(NanoodleError::new("the recording is empty"));
    }
    let mime = mime.to_ascii_lowercase();
    let format = match mime.strip_prefix("audio/") {
        Some("mpeg" | "mp3") => "mp3",
        Some("x-wav" | "wave") => "wav",
        Some(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"+.-".contains(&b)) => s,
        _ => return Err(NanoodleError::new("the recording needs an audio file type")),
    };
    let data = b64_encode(&bytes);
    if data.len() + mime.len() + "data:;base64,".len() > MEDIA_INLINE_MAX {
        return Err(NanoodleError::with_code(ErrorCode::BodyTooLarge, "audio clip is too large to inline. Use a shorter clip."));
    }
    Ok(json!({"type":"input_audio","input_audio":{"data":data,"format":format}}))
}

// ------------------------------------------------------------- transcribe

/// One part of a multipart form.
fn form_part(body: &mut Vec<u8>, boundary: &str, head: &str, content: &[u8]) {
    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; {head}\r\n\r\n").as_bytes());
    body.extend_from_slice(content);
    body.extend_from_slice(b"\r\n");
}

fn transcribe(step: &Step, model: &str, audio: &str, language: &str) -> Result<String> {
    let (bytes, mime) = if has_prefix(audio, "data:") {
        data_url_bytes(audio)?
    } else {
        download(audio)?
    };
    if bytes.len() as f64 > 3.5 * 1024.0 * 1024.0 {
        return Err(NanoodleError::with_code(
            ErrorCode::BodyTooLarge,
            "this clip is too big to transcribe directly (~3.5 MB max) — nanoodle sends audio inline; use a shorter clip",
        ));
    }
    let mime = if mime.is_empty() { "audio/mpeg" } else { &mime };
    let extension = mime.split('/').nth(1).filter(|part| !part.is_empty()).unwrap_or("mp3");
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_nanos());
    let boundary = format!("----nanoodleRsBoundary{:x}{nanos:x}", std::process::id());
    let mut body = Vec::with_capacity(bytes.len() + 1024);
    form_part(&mut body, &boundary, &format!("name=\"file\"; filename=\"audio.{extension}\"\r\nContent-Type: {mime}"), &bytes);
    form_part(&mut body, &boundary, "name=\"model\"", model.as_bytes());
    if !language.is_empty() {
        form_part(&mut body, &boundary, "name=\"language\"", language.as_bytes());
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let url = format!("{}/api/v1/audio/transcriptions", step.base_url);
    let request = Request::post(url, &format!("multipart/form-data; boundary={boundary}"), body);
    let answer = step.send_billed(step.authorized(request), Expect::Json)?.json()?;
    ["/transcription", "/text", "/data/transcription", "/data/text"].iter()
        .filter_map(|place| answer.pointer(place)).find(|text| !text.is_null()).map(value_text)
        .ok_or_else(|| NanoodleError::new("no transcription in response"))
}

pub(crate) fn run_transcribe(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    // "auto" goes out as a real form field.
    let language = match node.fields.get("language") {
        Some(language) if !language.is_null() => trimmed_text(language),
        _ => "auto".into(),
    };
    let text = transcribe(step, &model_of(node), inputs.text("audio").unwrap_or_default(), &language)?;
    Ok(NodeOutcome::Done(object("text", text)))
}

fn trimmed_text(value: &Value) -> String {
    js_trim(&value_text(value)).to_owned()
}

// ------------------------------------------------------------- cleanvoice

const CLEANVOICE_DEFAULT_MODEL: &str = "elevenlabs/audio-isolation";
/// A quote only: the server measures the file before it bills.
const CLEANVOICE_SECONDS: i64 = 60;

/// NanoGPT's refusals, reworded into the fix.
fn cleanvoice_error(e: NanoodleError) -> NanoodleError {
    let says = |phrases: &[&str]| phrases.iter().any(|phrase| e.message.to_ascii_lowercase().contains(phrase));
    NanoodleError::new(if says(&["verify the source duration", "verify the source audio duration"]) {
        "NanoGPT couldn't read this file's length — use MP3, WAV, M4A/AAC or MP4 (OGG isn't accepted)."
    } else if says(&["unable to download"]) {
        "NanoGPT couldn't download the file — the link must be public (no sign-in, not expired)."
    } else if says(&["public http source", "public https source", "public http(s) source"]) {
        "Clean voice needs a public https link — clips uploaded in the browser can't reach it."
    } else {
        return e;
    })
}

/// Clean voice reads its recording from a public link.
pub(crate) fn hosted_source(url: &str) -> Result<&str> {
    let url = js_trim(url);
    if url.is_empty() {
        return Err(NanoodleError::with_code(
            ErrorCode::MissingInput, "no audio — wire audio or a video in, or paste a public link to the recording",
        ));
    }
    if !has_prefix(url, "http://") && !has_prefix(url, "https://") {
        return Err(NanoodleError::with_code(
            ErrorCode::InvalidInput,
            "Clean voice needs a hosted file — NanoGPT downloads it from a public link, and a clip uploaded or made in your browser has none. Wire a generated video or track, or paste a public https link to the recording.",
        ));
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
