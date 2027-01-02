//! Transcribe: the request, and the wait for a model that answers later. What
//! goes into it and comes out of it as text is in `transcript.rs`.

use crate::client::Job;
use crate::inputs::Inputs;
use crate::long_recording::{limits_matter, sound_type, LongRecording, QwenLimits, QWEN_ASR};
use crate::media::{data_url_bytes, download_within, is_no_file};
use crate::nodes::{model_of, trimmed, NodeOutcome};
use crate::paid_parts::{in_parts, After, Parts, Work};
use crate::step::{Answer, Expect, Step};
use crate::transcript::{job_in, public_link, Heard, Output};
use crate::values::{has_prefix, object, value_text};
use crate::{stop, ErrorCode, Event, NanoodleError, Node, Result};
use serde_json::{json, Map, Value};

const PATH: &str = "/api/v1/audio/transcriptions";
/// The largest recording that is downloaded to be cut into parts: an hour and
/// a half of WAV as a CD has it.
const RECORDING_MOST: usize = 1 << 30;

/// A language can arrive by wire after the graph was checked.
pub(crate) fn language(node: &Node, model: &str) -> Result<String> {
    let language = trimmed(node, "language");
    if language.is_empty() || model == QWEN_ASR && language.eq_ignore_ascii_case("auto") {
        return Ok("auto".into());
    }
    if model == QWEN_ASR {
        return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, "Qwen Audio 4 ASR detects the language automatically. Set language to auto."));
    }
    Ok(language)
}

pub(crate) fn run_transcribe(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let link = node.field_str("url").unwrap_or_default();
    let source = inputs.text("audio").map_or_else(|| public_link(&link), Ok)?;
    let model = model_of(node);
    let row = step.cat_item("audio", &model);
    let output = Output::of(node.fields.get("output"))?;
    let language = language(node, &model)?;
    let takes_links = model != QWEN_ASR && row.is_none_or(|row| row["supported_parameters"]["supports_remote_url"] != false);
    let options = output.fields(&model, row)?;
    let mut params = Map::from_iter([("model".to_owned(), model.into()), ("language".to_owned(), language.into())]);
    params.extend(options);
    let (text, missing) = output.read(&transcribe(step, params, source, takes_links)?)?;
    if let Some(missing) = missing {
        step.warn(ErrorCode::OutputMissing, format!("the model sent no {missing}, so this is the plain text"));
    }
    Ok(NodeOutcome::Done(object("text", text)))
}

/// Everything that the provider said about the recording.
///
/// NanoGPT opens an https link itself, so a long recording goes out as one, if
/// the model takes links. For any other source the file is uploaded. The
/// provider refuses a link that it cannot open with status 400, before it does
/// anything, and then the file is uploaded if it can be read from here.
/// No other endpoint promises that a 400 makes a second POST safe.
fn transcribe(step: &Step, params: Map<String, Value>, source: &str, takes_links: bool) -> Result<Heard> {
    if !takes_links || !has_prefix(source, "https:") {
        return upload(step, params, sound_file(source)?, source);
    }
    let mut body = params.clone();
    body.insert("file_url".into(), source.into());
    match step.post(PATH, &body.into(), Expect::Json) {
        Err(refusal) if !step.endpoints.contains_key(step.id) && step.free_refusal() == Some(400) => match sound_file(source) {
            Ok(file) => upload(step, params, file, source),
            Err(_) => {
                stop::current().check()?;
                // It says more than a file that cannot be read.
                Err(refusal)
            }
        },
        answer => Ok(Heard::Whole(transcript_in(step, &params, answer?)?)),
    }
}

/// A file and its type.
type SoundFile = (Vec<u8>, String);

/// Upload a recording, in parts when the model does not take it as it is.
fn upload(step: &Step, params: Map<String, Value>, mut file: SoundFile, url: &str) -> Result<Heard> {
    let model = value_text(&params["model"]);
    let row = if limits_matter(&model, file.0.len()) {
        step.find_row("audio", &model)?
    } else if model == QWEN_ASR {
        step.cat_item("audio", &model).map(std::borrow::Cow::Borrowed)
    } else {
        None
    };
    let limits = QwenLimits::for_model(&model, row.as_deref());
    let Some(recording) = LongRecording::open(&mut file, url, &model, row.as_deref())? else {
        return Ok(Heard::Whole(ask(step, &params, file, limits)?));
    };
    let count = recording.count();
    let tell = |index: usize| if count > 1 {
        step.report(Event::NodeProgress { message: format!("transcribing part {}/{count}…", index + 1) });
    };
    let prepare = |index: usize, job: Option<Value>| {
        let (start, params) = (recording.start(index)?, params.clone());
        let file = if job.is_none() { recording.part(index)? } else { SoundFile::default() };
        let work: Work = Box::new(move |step| {
            let reply = job.map_or_else(|| ask(step, &params, file, limits), |job| finished(step, job))?;
            Ok(json!({ "start": start, "reply": reply }))
        });
        Ok(work)
    };
    let name = format!("transcribe {} {}", recording.name(), Value::from(params.clone()));
    let parts = Parts { name, shared: true, count, tell: &tell, prepare: &prepare };
    in_parts(step, &parts, |_| Ok(After::GoOn), |answers| {
        Ok(Heard::Parts(answers.into_iter().map(|mut answer| (answer["start"].as_f64().unwrap_or_default(), answer["reply"].take())).collect()))
    })
}

/// Buy the transcript of one file.
fn ask(step: &Step, params: &Map<String, Value>, file: SoundFile, limits: Option<QwenLimits>) -> Result<Value> {
    if let Some(limits) = limits {
        limits.check_file(&file.0)?;
    }
    let adapted;
    let params = if let Some(endpoint) = step.endpoints.get(step.id) {
        adapted = endpoint.prepare(&Value::Object(params.clone()))?;
        adapted.as_object().ok_or_else(|| NanoodleError::new("expected a map of transcription fields"))?
    } else {
        params
    };
    let (content_type, body) = form(file, params);
    if limits.is_some_and(|limits| body.len() > limits.body_bytes) {
        return Err(NanoodleError::with_code(ErrorCode::BodyTooLarge, "Qwen Audio 4 ASR request exceeds the upload limit."));
    }
    let answer = step.submit(PATH, &content_type, body, Expect::Json, None)?;
    transcript_in(step, params, answer)
}

/// The transcript in an answer, or what the job that it names makes.
fn transcript_in(step: &Step, params: &Map<String, Value>, answer: Answer) -> Result<Value> {
    let priced = answer.priced;
    let answer = answer.json()?;
    let Some(mut job) = job_in(&answer, params) else { return Ok(answer) };
    if priced == job["cost"].is_null() {
        job["priced"] = priced.into(); // a price in a header is not in the job
    }
    step.keep_job(&job);
    finished(step, job)
}

/// Wait for a job. When the submit already said what it cost, nothing is
/// counted here. `priced` in the job tells that where its own `cost` does not.
fn finished(step: &Step, mut job: Value) -> Result<Value> {
    let priced = job.as_object_mut().and_then(|job| job.shift_remove("priced"));
    step.poll_job(&Job {
        label: "transcription",
        id: &value_text(&job["runId"]),
        path: "/api/transcribe/status",
        body: Some(&job),
        interval: step.polling.transcribe_interval,
        cap: Some(step.polling.transcribe_timeout),
        self_paced: true,
        priced: priced.map_or(!job["cost"].is_null(), |priced| priced == true),
    }, |answer| Ok(answer.clone()))
}

/// The recording and its type.
fn sound_file(source: &str) -> Result<SoundFile> {
    let (bytes, mime) = if has_prefix(source, "data:") {
        data_url_bytes(source)?
    } else {
        let failed = |why: &str| NanoodleError::with_code(ErrorCode::Download, format!("the link to the sound answered with {why}")).with_url(source);
        let (bytes, mime) = download_within(source, RECORDING_MOST)?.ok_or_else(|| failed("more than 1 GB"))?;
        if is_no_file(&bytes, &mime, false, false) {
            return Err(failed("a page or nothing instead of a file"));
        }
        (bytes, mime)
    };
    let mime = sound_type(&bytes, mime);
    Ok((bytes, mime))
}

/// A multipart form with the file and the settings: its type, and itself. The
/// type of the file can come from a graph, and adds no line to the form.
fn form((bytes, mime): SoundFile, params: &Map<String, Value>) -> (String, Vec<u8>) {
    let extension = mime.split('/').nth(1).filter(|part| !part.is_empty()).unwrap_or("mp3");
    let extension = extension.replace('\r', "%0D").replace('\n', "%0A").replace('"', "%22");
    let mime = match mime.as_str() {
        "" => "audio/mpeg".into(),
        mime if mime.bytes().all(|byte| matches!(byte, b' '..=b'~')) => mime.to_ascii_lowercase(),
        _ => "application/octet-stream".into(),
    };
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
        params.extend(output.fields("m", Some(&row)).unwrap());
        let result = transcribe(&step, params, LINK, true).map(|heard| match heard {
            Heard::Whole(answer) => answer,
            Heard::Parts(_) => panic!("it went in parts"),
        });
        check(&net, &step, result);
    }

    const QWEN: &str = "qwen-audio-4-asr";

    fn qwen_row() -> Value {
        json!({ "id": QWEN, "capabilities": { "speech_to_text": true }, "supported_parameters": {
            "min_duration_seconds": 1, "max_duration_seconds": 300, "max_request_body_mb": 4, "max_file_size_mb": 4,
            "supported_formats": ["WAV"], "supported_languages": ["auto"], "response_formats": ["json"], "supports_remote_url": false,
        } })
    }

    fn qwen_net() -> Net {
        Net::new(|request| match request.method.as_str() {
            "GET" if request.path.ends_with("audio-models") => json!({ "data": [] }).into(),
            "GET" => Reply::file("audio/wav", crate::local_media::test_wav(1.0)),
            _ => json!({ "text": "words", "cost": 0.01 }).into(),
        })
    }

    fn qwen_workflow(bytes: &[u8], row: Option<Value>, fields: Value, language: Option<&str>) -> crate::Workflow {
        use crate::mock::{graph, node};
        let url = crate::media::bytes_to_data_url(bytes, Some("audio/wav"));
        let mut target = node("s", "transcribe", fields);
        target["fields"]["model"] = QWEN.into();
        let mut nodes = vec![node("a", "aupload", json!({ "audio": url })), target];
        let mut links = vec!["a.audio > s.audio"];
        if let Some(text) = language {
            nodes.push(node("t", "text", json!({ "text": text })));
            links.push("t.text > s.language");
        }
        let mut ctx = Ctx::new("https://nano-gpt.com", "test-key");
        ctx.catalog = row.map(|row| json!({ "audio": [row] }));
        crate::Workflow::from_json(&graph(&nodes, &links).to_string()).unwrap().with_ctx(ctx)
    }

    fn uploaded(request: &Request) -> &[u8] {
        assert!(request.body.is_null());
        assert!(request.raw.len() <= 4 * 1024 * 1024);
        let marker = b"Content-Type: audio/wav\r\n\r\n";
        let at = request.raw.windows(marker.len()).position(|part| part == marker).unwrap() + marker.len();
        let bytes = &request.raw[at..];
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(&bytes[20..22], &1u16.to_le_bytes());
        let len = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize + 8;
        assert!(String::from_utf8_lossy(&bytes[len..]).contains("name=\"language\"\r\n\r\nauto\r\n"));
        &bytes[..len]
    }

    #[test]
    fn qwen_uses_the_file_behind_an_https_link_even_without_a_catalog() {
        use crate::mock::{graph, node};
        let net = qwen_net();
        let graph = graph(&[node("s", "transcribe", json!({ "model": QWEN, "url": LINK, "language": " AUTO " }))], &[]);
        net.run_in(Ctx::new("https://nano-gpt.com", "test-key"), graph).unwrap();
        assert_eq!(net.opened(), ["files.example/talk.webm"]);
        assert_eq!(uploaded(&net.posts()[0]), crate::local_media::test_wav(1.0));
    }

    #[test]
    fn qwen_checks_the_effective_language_and_output_before_payment() {
        use crate::RunOptions;
        let net = qwen_net();
        let wav = crate::local_media::test_wav(1.0);
        for row in [None, Some(qwen_row())] {
            for fields in [json!({ "language": "en" }), json!({ "output": "times" }), json!({ "output": "srt" }), json!({ "output": "speakers" })] {
                let error = qwen_workflow(&wav, row.clone(), fields, None).run(RunOptions::new()).unwrap_err();
                assert_eq!(error.code, Some(ErrorCode::InvalidSetting));
            }
            let wf = qwen_workflow(&wav, row, json!({}), None);
            let error = wf.run(RunOptions::new().setting("s.language", "en")).unwrap_err();
            assert_eq!(error.code, Some(ErrorCode::InvalidSetting));
        }
        assert!(net.posts().is_empty());
        for row in [None, Some(qwen_row())] {
            let wf = qwen_workflow(&wav, row, json!({ "language": "en" }), Some("AUTO"));
            wf.run(RunOptions::new()).unwrap();
            assert!(wf.run(RunOptions::new().input("t", "en")).is_err());
        }
        assert!(net.opened().is_empty());
        assert_eq!(net.posts().len(), 2);
        assert!(net.posts().iter().all(|request| uploaded(request) == wav));
    }

    #[test]
    fn qwen_measures_tiny_wavs_and_converts_float_samples() {
        use crate::local_media::test_wav;
        let net = qwen_net();
        let too_short = test_wav(0.999);
        for row in [None, Some(qwen_row())] {
            let error = qwen_workflow(&too_short, row, json!({}), None).run(Default::default()).unwrap_err();
            assert_eq!(error.code, Some(ErrorCode::UnsupportedModelInput));
        }
        assert!(net.posts().is_empty());
        let mut float = test_wav(2.0);
        float[20..22].copy_from_slice(&3u16.to_le_bytes());
        float[28..32].copy_from_slice(&32000u32.to_le_bytes());
        float[32..36].copy_from_slice(&[4, 0, 32, 0]);
        qwen_workflow(&float, Some(qwen_row()), json!({}), None).run(Default::default()).unwrap();
        let posts = net.posts();
        let pcm = uploaded(&posts[0]);
        assert_eq!(&pcm[24..28], &16000u32.to_le_bytes());
        assert_eq!(pcm.len(), 32044);
    }

    #[test]
    fn qwen_splits_a_long_upload_even_when_it_is_smaller_than_400_kb() {
        for seconds in [300, 301] {
            let net = qwen_net();
            let mut wav = crate::local_media::test_wav(seconds as f64 / 16.0);
            wav[24..28].copy_from_slice(&500u32.to_le_bytes());
            wav[28..32].copy_from_slice(&1000u32.to_le_bytes());
            assert!(wav.len() < 400_000);
            let result = qwen_workflow(&wav, Some(qwen_row()), json!({}), None).run(Default::default()).unwrap();
            let posts = net.posts();
            if seconds == 300 {
                assert_eq!(uploaded(&posts[0]), wav);
            } else {
                assert_eq!(posts.len(), 4);
                let samples: usize = posts.iter().map(|post| (uploaded(post).len() - 44) / 2).sum();
                assert_eq!(samples, seconds * 16000);
                assert_eq!(result.outputs["s"], "words words words words");
                assert_eq!(result.cost_usd, 0.04);
            }
        }
    }

    #[test]
    fn qwen_converts_flac_even_when_the_mime_type_claims_wav() {
        let made = std::process::Command::new("ffmpeg")
            .args("-v error -f lavfi -i anullsrc=r=8000:cl=mono -t 2 -f flac pipe:1".split_whitespace()).output();
        let Ok(made) = made else { return };
        assert!(made.status.success());
        let net = qwen_net();
        qwen_workflow(&made.stdout, None, json!({}), None).run(Default::default()).unwrap();
        assert_eq!(uploaded(&net.posts()[0]).len(), 64044);
    }

    #[test]
    fn qwen_honors_tighter_limits_or_refuses_before_sending_the_first_part() {
        use crate::local_media::test_wav;
        let net = qwen_net();
        let mut row = qwen_row();
        let sp = &mut row["supported_parameters"];
        sp["min_duration_seconds"] = 2.into();
        sp["max_duration_seconds"] = 3.into();
        for seconds in [1.5, 3.5] {
            let error = qwen_workflow(&test_wav(seconds), Some(row.clone()), json!({}), None).run(Default::default()).unwrap_err();
            assert_eq!(error.code, Some(ErrorCode::UnsupportedModelInput));
        }
        assert!(net.posts().is_empty());
        qwen_workflow(&test_wav(4.0), Some(row), json!({}), None).run(Default::default()).unwrap();
        assert_eq!(net.posts().len(), 2);
        assert!(net.posts().iter().all(|post| uploaded(post).len() == 64044));
    }

    #[test]
    fn qwen_splits_for_a_smaller_cap_on_either_the_file_or_the_whole_form() {
        for limit in ["max_request_body_mb", "max_file_size_mb"] {
            let net = qwen_net();
            let mut row = qwen_row();
            row["supported_parameters"][limit] = json!(0.04);
            qwen_workflow(&crate::local_media::test_wav(5.0), Some(row), json!({}), None).run(Default::default()).unwrap();
            let posts = net.posts();
            assert_eq!(posts.len(), 5);
            for post in &posts {
                assert!(post.raw.len() <= 41943);
                assert_eq!(uploaded(post).len(), 32044);
            }
        }
    }

    #[test]
    fn a_blank_output_or_a_list_of_nothing_is_the_text() {
        for blank in [json!(null), json!(" "), json!([]), json!([null])] {
            assert!(matches!(Output::of(Some(&blank)), Ok(Output::Text)), "{blank}");
        }
    }

    #[test]
    fn the_type_of_a_file_adds_no_header_and_no_field_to_the_form() {
        for (stated, head) in [
            ("audio/x\"\r\nX-More: 1\r\n\r\nz", "audio.x%22%0D%0AX-More: 1%0D%0A%0D%0Az\"\r\nContent-Type: application/octet-stream"),
            ("audio/../../A", "audio...\"\r\nContent-Type: audio/../../a"),
            ("audio/WAV", "audio.WAV\"\r\nContent-Type: audio/wav"),
        ] {
            let (_, body) = form((vec![1], stated.into()), &Map::new());
            let body = String::from_utf8(body).unwrap();
            assert!(body.contains(&format!("name=\"file\"; filename=\"{head}\r\n\r\n\u{1}\r\n")), "{body}");
        }
    }

    #[test]
    fn a_link_with_a_space_in_it_goes_out_as_it_came() {
        let net = Net::new(|_| json!({ "text": "hello" }).into());
        let ctx = Ctx::new("https://nano-gpt.com", "test-key");
        let link = "https://files.example/my talk.webm";
        transcribe(&Step::detached(&ctx), Map::from_iter([("model".to_owned(), json!("m"))]), link, true).unwrap();
        assert_eq!((net.opened().len(), &net.posts()[0].body["file_url"]), (0, &json!(link)));
    }

    #[test]
    fn a_model_endpoint_refusing_a_link_never_gets_a_second_request_or_opens_the_link() {
        let net = Net::new(|request| match request.method.as_str() {
            "GET" => Reply::file("audio/webm", [1, 2, 3]),
            _ if request.body.is_null() => json!({ "text": "second upload" }).into(),
            _ => Reply::status(400),
        });
        let mut ctx = net.mock.ctx();
        ctx.set_model_endpoint("t", crate::ModelEndpoint::new(&format!("{}/listen", net.mock.url)).unwrap());
        let step = Step::new(&ctx, "t", "Transcribe", &|_| {});
        let result = transcribe(&step, Map::from_iter([("model".to_owned(), json!("m"))]), LINK, true);
        assert_eq!(net.mock.routes(), ["POST /listen"]);
        assert_eq!(net.posts()[0].body["file_url"], LINK);
        assert_eq!(result.err().unwrap().code, Some(ErrorCode::Http));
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
        let files: [fn() -> Reply; 3] = [
            || Reply::status(404), || Reply::file("text/html; charset=utf-8", "<html>"), || json!({ "error": "sign in" }).into(),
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
