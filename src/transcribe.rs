//! Transcribe: the request, and the wait for a model that answers later. What
//! goes into it and comes out of it as text is in `transcript.rs`.

use crate::client::Job;
use crate::inputs::Inputs;
use crate::media::{data_url_bytes, download_within, is_https, is_no_file};
use crate::nodes::{model_of, trimmed, NodeOutcome};
use crate::step::{Expect, Step};
use crate::transcript::{job_in, public_link, Output};
use crate::values::{has_prefix, object, value_text};
use crate::{stop, ErrorCode, NanoodleError, Node, Result};
use serde_json::{Map, Value};
use std::borrow::Cow;

const PATH: &str = "/api/v1/audio/transcriptions";
/// The most bytes of an upload.
const MOST: usize = 3_670_016;

pub(crate) fn run_transcribe(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let link = node.field_str("url").unwrap_or_default();
    let source = inputs.text("audio").map_or_else(|| public_link(&link), Ok)?;
    let model = model_of(node);
    let row = step.cat_item("audio", &model);
    let output = Output::of(node.fields.get("output"))?;
    // "auto" goes out as a real value.
    let language = Some(trimmed(node, "language")).filter(|language| !language.is_empty()).unwrap_or_else(|| "auto".into());
    let mut params = Map::from_iter([("model".to_owned(), model.into()), ("language".to_owned(), language.into())]);
    params.extend(output.fields(row)?);
    let takes_links = row.is_none_or(|row| row["supported_parameters"]["supports_remote_url"] != false);
    let (text, missing) = output.read(&transcribe(step, params, source, takes_links)?)?;
    if let Some(missing) = missing {
        step.warn(ErrorCode::OutputMissing, format!("the model sent no {missing}, so this is the plain text"));
    }
    Ok(NodeOutcome::Done(object("text", text)))
}

/// Everything that the provider said about the recording.
///
/// NanoGPT opens an https link itself, so a long recording goes out as one,
/// if the model takes links. For any other source the file is uploaded. The
/// provider refuses a link that it cannot open with status 400, before it does
/// anything, and then the file is uploaded once if it can be read from here.
fn transcribe(step: &Step, params: Map<String, Value>, source: &str, takes_links: bool) -> Result<Value> {
    let upload = |file| {
        let (content_type, body) = form(file, &params);
        step.submit(PATH, &content_type, body, Expect::Json, None)
    };
    let answer = if takes_links && is_https(source) {
        let mut body = params.clone();
        body.insert("file_url".into(), source.into());
        match step.post(PATH, &body.into(), Expect::Json) {
            Err(refusal) if step.free_refusal() == Some(400) => match sound_file(source) {
                Ok(file) => upload(file),
                Err(_) => {
                    stop::current().check()?;
                    // It says more than a file that cannot be read.
                    Err(refusal)
                }
            },
            answer => answer,
        }
    } else {
        upload(sound_file(source)?)
    }?;
    let priced = answer.priced;
    let answer = answer.json()?;
    let Some(job) = job_in(&answer, &params) else { return Ok(answer) };
    step.poll_job(&Job {
        label: "transcription",
        id: &value_text(&job["runId"]),
        path: "/api/transcribe/status",
        body: Some(&job),
        interval: step.polling.transcribe_interval,
        cap: Some(step.polling.transcribe_timeout),
        self_paced: true,
        priced,
    }, |answer| Ok(answer.clone()))
}

fn too_long() -> NanoodleError {
    NanoodleError::with_code(
        ErrorCode::BodyTooLarge,
        "this clip is too big to transcribe directly (~3.5 MB max) — nanoodle sends audio inline; cut it with a Trim audio step, or use a public https link",
    )
}

/// Refuse a `data:` clip that is certainly too big, without decoding it. The
/// 200 bytes are for its type and padding.
pub(crate) fn check_upload(clip: &str) -> Result<()> {
    let is_base64 = clip.split_once(',').is_some_and(|(head, _)| head.to_ascii_lowercase().ends_with(";base64"));
    if is_base64 && clip.len() > MOST / 3 * 4 + 200 { Err(too_long()) } else { Ok(()) }
}

/// The recording and its type.
fn sound_file(source: &str) -> Result<(Vec<u8>, Cow<'static, str>)> {
    let (bytes, mime) = if has_prefix(source, "data:") {
        data_url_bytes(source)?
    } else {
        let (bytes, mime) = download_within(source, MOST)?.ok_or_else(too_long)?;
        if is_no_file(&bytes, &mime, false, false) {
            return Err(NanoodleError::with_code(ErrorCode::Download, "the link to the sound answered with a page or nothing instead of a file").with_url(source));
        }
        (bytes, mime)
    };
    if bytes.len() > MOST {
        return Err(too_long());
    }
    Ok((bytes, if mime.is_empty() { "audio/mpeg".into() } else { mime.into() }))
}

/// A multipart form with the file and the settings: its type, and itself.
fn form((bytes, mime): (Vec<u8>, Cow<str>), params: &Map<String, Value>) -> (String, Vec<u8>) {
    let extension = mime.split('/').nth(1).filter(|part| !part.is_empty()).unwrap_or("mp3");
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_nanos());
    let boundary = format!("----nanoodleRsBoundary{:x}{nanos:x}", std::process::id());
    let mut body = Vec::with_capacity(bytes.len() + 1024);
    let mut part = |head: &str, content: &[u8]| {
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; {head}\r\n\r\n").as_bytes());
        body.extend_from_slice(content);
        body.extend_from_slice(b"\r\n");
    };
    part(&format!("name=\"file\"; filename=\"audio.{extension}\"\r\nContent-Type: {mime}"), &bytes);
    for (name, value) in params {
        match value {
            Value::Array(items) => items.iter().for_each(|item| part(&format!("name=\"{name}[]\""), value_text(item).as_bytes())),
            value => part(&format!("name=\"{name}\""), value_text(value).as_bytes()),
        }
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

/// What the shared cases leave open: an `https` file to upload, and answers
/// that are final.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_links::tests::Net;
    use crate::mock::{Reply, Request};
    use crate::Ctx;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    const LINK: &str = "https://files.example/talk.webm";

    fn answer(status: u16, body: Value) -> Reply {
        Reply { body, ..Reply::status(status) }
    }

    fn is_status(request: &Request) -> bool {
        request.path.ends_with("/transcribe/status")
    }

    /// Transcribe the link. The step has ended when `check` gets it.
    fn hear(answer: impl Fn(&Request) -> Reply + Send + Sync + 'static, output: Output, check: impl FnOnce(&Net, &Step, Result<Value>)) {
        let net = Net::new(answer);
        let mut ctx = Ctx::new("https://nano-gpt.com", "test-key");
        ctx.polling.transcribe_interval = Duration::from_millis(1);
        ctx.polling.transcribe_timeout = Duration::from_millis(300);
        let step = Step::detached(&ctx);
        let mut params = Map::from_iter([("model".to_owned(), json!("m"))]);
        let row = json!({ "supported_parameters": { "response_formats": ["verbose_json"], "timestamp_granularities": ["word", "segment"] } });
        params.extend(output.fields(Some(&row)).unwrap());
        let result = transcribe(&step, params, LINK, true);
        check(&net, &step, result);
    }

    #[test]
    fn a_blank_output_or_a_list_of_nothing_is_the_text() {
        for blank in [json!(null), json!(" "), json!([]), json!([null])] {
            assert!(matches!(Output::of(Some(&blank)), Ok(Output::Text)), "{blank}");
        }
    }

    #[test]
    fn a_link_that_the_provider_refuses_is_uploaded_once_without_the_key_at_the_files_host() {
        hear(|request| match request.method.as_str() {
            "GET" => Reply::file("audio/webm;codecs=opus", [1, 2, 3]),
            _ if request.body.is_null() => json!({ "text": "hello" }).into(),
            _ => answer(400, json!({ "error": "cannot open the link" })),
        }, Output::Speakers, |net, _, result| {
            assert_eq!(result.unwrap(), json!({ "text": "hello" }));
            let sent = net.posts();
            let fields = json!({ "model": "m", "response_format": "verbose_json", "timestamp_granularities": ["word", "segment"], "diarize": true, "file_url": LINK });
            assert_eq!((sent.len(), &sent[0].body), (2, &fields));
            let form = String::from_utf8_lossy(&sent[1].raw);
            for part in [
                "name=\"file\"; filename=\"audio.webm\"\r\nContent-Type: audio/webm\r\n\r\n\u{1}\u{2}\u{3}\r\n", "name=\"timestamp_granularities[]\"\r\n\r\nword\r\n",
                "name=\"timestamp_granularities[]\"\r\n\r\nsegment\r\n", "name=\"diarize\"\r\n\r\ntrue\r\n",
            ] {
                assert!(form.contains(part), "{part} in {form}");
            }
            let download = net.mock.requests().into_iter().find(|request| request.method == "GET").unwrap();
            assert_eq!((download.header("authorization"), download.header("x-api-key")), (None, None));
        });
    }

    #[test]
    fn a_recording_that_the_provider_could_not_open_is_not_fetched_from_the_users_own_network() {
        for (to, files) in [("https://192.168.1.10/talk.mp3", 0), ("https://files.example/new.webm", 1)] {
            hear(move |request| match request.path.as_str() {
                "/files.example/talk.webm" => Reply::redirect(302, to),
                _ if request.method == "GET" => Reply::file("audio/webm", [1, 2, 3]),
                _ if request.body.is_null() => json!({ "text": "hello" }).into(),
                _ => answer(400, json!({ "error": "cannot open the link" })),
            }, Output::Text, |net, _, result| {
                assert_eq!((result.is_ok(), net.opened().len(), net.posts().len()), (files == 1, 1 + files, 1 + files), "{to}");
            });
        }
    }

    #[test]
    fn what_is_no_sound_behind_a_refused_link_is_not_uploaded_and_the_refusal_is_the_error() {
        let files: [fn() -> Reply; 4] = [
            || Reply::status(404), || Reply::file("text/html; charset=utf-8", "<html>"), || json!({ "error": "sign in" }).into(),
            || Reply::file("audio/mpeg", vec![0; 4 << 20]),
        ];
        for file in files {
            hear(move |request| if request.method == "GET" { file() } else { answer(400, json!({ "error": "cannot open the link" })) }, Output::Text, |net, _, result| {
                let error = result.unwrap_err();
                assert_eq!(error.code, Some(ErrorCode::Http));
                assert!(error.message.contains("cannot open the link"), "{error}");
                assert_eq!(net.posts().len(), 1);
            });
        }
    }

    #[test]
    fn any_other_refusal_is_final_because_a_second_request_could_be_paid_for_twice() {
        for (status, body) in [
            (500, json!({ "error": "broken" })), (413, json!({ "error": "too large" })), (400, json!({ "error": "late", "run_id": "r1" })),
            (400, json!({ "error": "nothing heard", "cost": 0.01 })),
        ] {
            hear(move |_| answer(status, body.clone()), Output::Text, |net, _, result| {
                assert!(result.is_err());
                assert_eq!(net.mock.requests().len(), 1);
            });
        }
    }

    #[test]
    fn a_price_in_the_first_answer_is_not_counted_again() {
        for in_header in [false, true] {
            hear(move |request| match (is_status(request), in_header) {
                (true, _) => json!({ "status": "completed", "text": "hello", "cost": 0.02 }).into(),
                (_, true) => Reply::from(json!({ "runId": "r1" })).header("x-cost", "0.02"),
                _ => json!({ "runId": "r1", "cost": 0.02 }).into(),
            }, Output::Text, |net, step, result| {
                assert_eq!(result.unwrap()["text"], "hello");
                assert_eq!((step.cost(), step.ledger().unpriced), (Some(0.02), 0));
                let asked = if in_header { json!({ "runId": "r1" }) } else { json!({ "runId": "r1", "cost": 0.02 }) };
                assert_eq!(net.posts()[1].body, asked);
            });
        }
    }

    #[test]
    fn a_file_that_is_too_large_to_upload_is_not_read_to_its_end() {
        let read = Arc::<AtomicUsize>::default();
        let count = read.clone();
        hear(move |request| match request.method.as_str() {
            "GET" => Reply { endless: Some(count.clone()), ..Reply::file("audio/mpeg", "ID3") },
            _ => answer(400, json!({ "error": "cannot open the link" })),
        }, Output::Text, |net, _, result| {
            assert!(result.unwrap_err().message.contains("cannot open the link"));
            assert_eq!(net.posts().len(), 1);
        });
        assert!(read.load(Ordering::Relaxed) < 30 << 20, "{read:?} bytes were sent");
    }

    #[test]
    fn a_job_that_takes_too_long_or_fails_ends_the_step() {
        for (status, code, why) in [
            (json!({ "status": "processing" }), ErrorCode::PollTimeout, "request ID r1"),
            (json!({ "data": { "status": "FAILED", "error": "no speech" } }), ErrorCode::JobFailed, "no speech"),
        ] {
            hear(move |request| if is_status(request) { status.clone().into() } else { json!({ "run_id": "r1" }).into() }, Output::Text, |net, step, result| {
                let error = result.unwrap_err();
                assert_eq!(error.code, Some(code));
                assert!(error.message.contains(why), "{error}");
                assert_eq!(step.ledger().run_id.as_deref(), Some("r1"));
                assert_eq!(net.posts().iter().filter(|request| !is_status(request)).count(), 1);
            });
        }
    }
}
