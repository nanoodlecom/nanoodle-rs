//! Audio family: music, tts, remix, transcribe and cleanvoice.
//!
//! POST /api/v1/audio/speech serves all but transcribe. Its answer is JSON
//! with a URL, JSON with a job to wait for, or the audio itself, which
//! becomes a data: URL. Transcription is a multipart POST whose audio must
//! be in the field "file".

use crate::client::Request;
use crate::inputs::Inputs;
use crate::media::{b64_encode, bytes_to_data_url, data_url_bytes, download, is_page, MEDIA_INLINE_MAX};
use crate::model_rules::{orders_songs, takes_audio_prompt, takes_audio_style, AUDIO_URL_MODELS};
use crate::nodes::{model_of, prompt_of, trimmed, NodeOutcome};
use crate::step::{answer_text, empty_result, job_id, Content, Expect, Step};
use crate::unset::{is_unset, js_trim};
use crate::values::{has_prefix, is_blank, is_hosted, is_true, json_number, number, object, value_text};
use crate::video::url_encode;
use crate::{ErrorCode, NanoodleError, Node, Result};
use serde_json::{json, Map, Value};

const SPEECH_PATH: &str = "/api/v1/audio/speech";

/// A length, seed or speed in JavaScript syntax.
fn number_field(node: &Node, key: &str) -> Option<Value> {
    node.fields.get(key).and_then(number).map(json_number)
}

/// What becomes of the language that a Speech step has.
enum Language {
    Unset,
    Sent(String),
    /// Left out, for this reason.
    Ignored(String),
}

/// The language of a Speech step goes out only to a model whose row lists
/// languages.
///
/// Until December 2026 the editor filled in the first language of the list
/// where the row names no default, or says that the model detects the language
/// by itself: "ar" for HeyGen. Nobody chose that one, and an English text must
/// not be read as Arabic. So there the first one goes out only when it was
/// picked: the editor saves a picked language as `languagePicked` too, and a
/// wire counts (`preflight::choose`).
fn speech_language(node: &Node, step: &Step) -> Language {
    let listed = step.cat_item("audio", &model_of(node)).and_then(|item| item.pointer("/supported_parameters/language")).unwrap_or(&Value::Null);
    let language = node.fields.get("language").and_then(Value::as_str).map(js_trim).unwrap_or_default();
    let (Some(values), default) = (listed["values"].as_array().filter(|values| !values.is_empty()), &listed["default"]) else { return Language::Unset };
    if language.is_empty() || language.eq_ignore_ascii_case("auto") || default == language {
        return Language::Unset;
    }
    let by_hand = format!("To ask for it, put {{\"language\": {}}} into extraJson.", json!(language));
    if !values.iter().any(|value| value == language) {
        return Language::Ignored(format!("the language \"{language}\" was not sent, because this model does not list it. {by_hand}"));
    }
    let picked = node.fields.get("languagePicked").map(value_text).unwrap_or_default();
    if values[0] == language && js_trim(&picked) != language && (default.is_null() || listed["autodetect_when_omitted"] == true) {
        return Language::Ignored(format!(
            "the language \"{language}\" was not sent, because the editor used to fill it in by itself. The model detects the language. {by_hand}"
        ));
    }
    Language::Sent(language.to_owned())
}

/// The settings of a Music, Speech or Remix step as request keys: only what
/// is filled in, defaults left out, `extraJson` last. A setting is also left
/// out when the catalog has the model and does not list it. Without a row,
/// everything goes out.
fn audio_params(node: &Node, step: &Step) -> Result<Map<String, Value>> {
    let item = step.cat_item("audio", &model_of(node));
    let supported = item.and_then(|item| item.get("supported_parameters")).filter(|supported| supported.is_object());
    let lists = |key: &str| supported.is_none_or(|supported| supported.get(key).is_some_and(|value| !value.is_null()));
    let has_range = lists("min_duration") && lists("max_duration");
    let priced_by_second = supported.is_none()
        || item.and_then(|item| item.pointer("/pricing/per_second")).and_then(number).is_some_and(|price| price > 0.0);
    let has_voices = supported.is_none_or(|supported| supported["voices"].as_array().is_some_and(|voices| !voices.is_empty()));
    let formats = supported.and_then(|supported| supported.pointer("/output_format/values")?.as_array());
    let default_format = supported.and_then(|supported| supported.pointer("/output_format/default")?.as_str()).unwrap_or("mp3");

    let by_hand = extra_json(node)?;
    let mut body = Map::new();
    let mut put = |key: &str, value: Option<Value>| {
        if let Some(value) = value {
            body.insert(key.into(), value);
        }
    };
    let text = |key: &str| node.fields.get(key).filter(|value| !is_blank(Some(value))).cloned();
    // A zero, false or listed length (is_unset) is no length.
    let duration = Some("duration").filter(|key| !is_unset(node.fields.get(*key))).and_then(|key| number_field(node, key));
    // Models that list formats take them as output_format, and ignore the
    // OpenAI key: a chosen wav came back as mp3.
    let format = text("response_format").map(|format| value_text(&format)).and_then(|format| match formats {
        None => Some("response_format").filter(|_| format != "mp3"),
        Some(listed) => Some("output_format").filter(|_| listed.iter().any(|value| *value == *format) && format != default_format),
    }.map(|key| (key, format)));
    match node.ty.as_str() {
        "music" => {
            put("lyrics", text("lyrics"));
            put("instrumental", is_true(node.fields.get("instrumental")).then(|| json!(true)));
            put("duration", duration.filter(|_| has_range));
            put("negative_prompt", text("negative_prompt"));
            put("seed", number_field(node, "seed"));
        }
        "tts" => {
            put("voice", text("voice").filter(|_| has_voices));
            put("speed", number_field(node, "speed").filter(|speed| *speed != json!(1)));
            put("instructions", text("instructions"));
            match speech_language(node, step) {
                Language::Sent(language) => put("language", Some(language.into())),
                Language::Ignored(why) if !by_hand.contains_key("language") => step.warn(ErrorCode::SettingDropped, why),
                Language::Ignored(_) | Language::Unset => {}
            }
        }
        _ => {
            put("lyrics", text("lyrics"));
            put("duration", duration.filter(|_| has_range && priced_by_second));
        }
    }
    // A cover model whose row lists no formats must not get a leftover one.
    let takes_format = node.ty != "remix" || supported.is_none() || formats.is_some_and(|formats| !formats.is_empty());
    if let Some((key, format)) = format.filter(|_| takes_format) {
        put(key, Some(json!(format)));
    }
    body.extend(by_hand);
    if node.ty != "tts" {
        // After extraJson, which could order, and pay for, several songs.
        body.retain(|key, _| !orders_songs(key));
    }
    Ok(body)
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
    let limits = (step.polling.audio_interval, Some(step.polling.audio_timeout));
    step.poll_job("audio", id, &format!("/api/tts/status?{query}"), limits, |answer| {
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
    let format = body.get("output_format").or_else(|| body.get("response_format")).map(value_text);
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

/// Music and Speech.
pub(crate) fn run_speech(node: &Node, step: &Step) -> Result<NodeOutcome> {
    done(gen_audio(step, &model_of(node), &prompt_of(node), audio_params(node, step)?)?)
}

pub(crate) fn run_remix(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let audio = inputs.text("audio").unwrap_or_default();
    let model = model_of(node);
    let mut params = audio_params(node, step)?;
    // MiniMax Cover expects a hosted track in audio_url. As in the editor,
    // an explicit saved URL overrides the wire and only one source is sent.
    let saved = !is_blank(params.get("audio_url"));
    if takes_audio_url(&model) && (saved || is_hosted(audio)) {
        if !saved {
            params.insert("audio_url".into(), json!(audio));
        }
        params.shift_remove("audio");
    } else {
        if !is_hosted(audio) && audio.len() > MEDIA_INLINE_MAX {
            return Err(source_too_large());
        }
        params.insert("audio".into(), json!(audio));
    }
    done(gen_audio(step, &model, &prompt_of(node), params)?)
}

/// Does this model read its source from a public link?
pub(crate) fn takes_audio_url(model: &str) -> bool {
    AUDIO_URL_MODELS.iter().any(|listed| model.eq_ignore_ascii_case(listed))
}

pub(crate) fn source_too_large() -> NanoodleError {
    NanoodleError::with_code(ErrorCode::BodyTooLarge, "source audio is too large to inline (~4 MB send limit) — use a shorter clip")
}

pub(crate) fn clip_too_large() -> NanoodleError {
    NanoodleError::with_code(ErrorCode::BodyTooLarge, "audio clip is too large to inline. Use a shorter clip.")
}

/// The request fields an author wrote by hand.
pub(crate) fn extra_json(node: &Node) -> Result<Map<String, Value>> {
    let refused = |why| NanoodleError::with_code(ErrorCode::InvalidSetting, format!("advanced params: {why}"));
    let parsed = match node.fields.get("extraJson") {
        field if is_blank(field) => return Ok(Map::new()),
        Some(Value::String(text)) => crate::json_text::parse(text).map_err(|_| refused("invalid JSON in extraJson"))?,
        field => field.cloned().unwrap_or_default(),
    };
    match parsed {
        Value::Object(extra) => Ok(extra),
        _ => Err(refused("extraJson must be a JSON object")),
    }
}

/// The recording as the inline part a chat request carries.
pub(crate) fn chat_part(source: &str) -> Result<Value> {
    let hosted;
    let inline = if has_prefix(source, "data:") {
        source
    } else {
        hosted = crate::provider_media::download_recording(source)?;
        &hosted
    };
    if inline.len() > MEDIA_INLINE_MAX {
        return Err(clip_too_large());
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
        return Err(clip_too_large());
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

const TRANSCRIBE_MAX: usize = 3_670_016;

fn too_long_to_transcribe() -> NanoodleError {
    NanoodleError::with_code(
        ErrorCode::BodyTooLarge,
        "this clip is too big to transcribe directly (~3.5 MB max) — nanoodle sends audio inline; use a shorter clip",
    )
}

/// Refuse a `data:` clip that is certainly too big, without decoding it. The
/// 200 bytes are for its type and padding.
pub(crate) fn check_transcribable(clip: &str) -> Result<()> {
    let is_base64 = clip.split_once(',').is_some_and(|(head, _)| head.to_ascii_lowercase().ends_with(";base64"));
    if is_base64 && clip.len() > TRANSCRIBE_MAX / 3 * 4 + 200 { Err(too_long_to_transcribe()) } else { Ok(()) }
}

fn transcribe(step: &Step, model: &str, audio: &str, language: &str) -> Result<String> {
    let (bytes, mime) = if has_prefix(audio, "data:") {
        data_url_bytes(audio)?
    } else {
        let (bytes, mime) = download(audio)?;
        if bytes.is_empty() || is_page(&mime) {
            return Err(NanoodleError::with_code(ErrorCode::Download, "the link to the sound answered with a page or nothing instead of a file").with_url(audio));
        }
        (bytes, mime)
    };
    if bytes.len() > TRANSCRIBE_MAX {
        return Err(too_long_to_transcribe());
    }
    let mime = if mime.is_empty() { "audio/mpeg" } else { &mime };
    let extension = mime.split('/').nth(1).filter(|part| !part.is_empty()).unwrap_or("mp3");
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_nanos());
    let boundary = format!("----nanoodleRsBoundary{:x}{nanos:x}", std::process::id());
    let mut body = Vec::with_capacity(bytes.len() + 1024);
    form_part(&mut body, &boundary, &format!("name=\"file\"; filename=\"audio.{extension}\"\r\nContent-Type: {mime}"), &bytes);
    form_part(&mut body, &boundary, "name=\"model\"", model.as_bytes());
    form_part(&mut body, &boundary, "name=\"language\"", language.as_bytes());
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let url = format!("{}/api/v1/audio/transcriptions", step.base_url);
    let request = Request::post(url, &format!("multipart/form-data; boundary={boundary}"), body);
    let answer = step.send_billed(step.authorized(request), Expect::Json)?.json()?;
    ["/transcription", "/text", "/data/transcription", "/data/text"].iter()
        .filter_map(|place| answer.pointer(place)).find(|text| !text.is_null()).map(answer_text)
        .ok_or_else(|| empty_result("no transcription in response"))
}

pub(crate) fn run_transcribe(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    // "auto" goes out as a real form field.
    let language = Some(trimmed(node, "language")).filter(|language| !language.is_empty()).unwrap_or_else(|| "auto".into());
    let text = transcribe(step, &model_of(node), inputs.text("audio").unwrap_or_default(), &language)?;
    Ok(NodeOutcome::Done(object("text", text)))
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
