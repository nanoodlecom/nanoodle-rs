//! Parts of a long text or recording: what is paid for is used, never bought
//! twice and never given to two sounds. The shared cases show it for the
//! command line, one run after another.

mod common;

use base64::{engine::general_purpose::STANDARD, Engine};
use common::{graph, node, Provider, Reply, Request};
use nanoodle::{CancelToken, ErrorCode, Event, PaidParts, RunFailure, RunOptions, RunResult, Workflow};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

const THREE: &str = "One two three four. Five six seven. Eight nine ten.";

/// 16-bit mono at 8 kHz.
fn wav(samples: usize, level: f64) -> Vec<u8> {
    let sample = ((level * 32767.0) as i16).to_le_bytes();
    let (length, rate) = (samples as u32 * 2, 8000_u32);
    let head = [&b"RIFF"[..], &(length + 36).to_le_bytes(), b"WAVEfmt ", &16_u32.to_le_bytes(), &[1, 0, 1, 0], &rate.to_le_bytes(),
        &(rate * 2).to_le_bytes(), &[2, 0, 16, 0], b"data", &length.to_le_bytes()];
    [head.concat(), sample.repeat(samples)].concat()
}

/// Request `number` gets a sound of a tenth of a second with its number as
/// the level, in hundredths.
fn sound(number: usize) -> Reply {
    Reply::file("audio/wav", wav(800, number as f64 / 100.0)).header("x-cost", "0.01")
}

/// The levels in the sound that a run made, one for each part.
fn levels(result: &RunResult) -> Vec<usize> {
    let url = result.outputs["Voice"].as_str().unwrap();
    let bytes = STANDARD.decode(url.split_once(',').unwrap().1).unwrap();
    bytes[44..].chunks(1600).map(|part| (f64::from(i16::from_le_bytes([part[800], part[801]])) / 327.67).round() as usize).collect()
}

/// A provider that counts the texts that it gets. `answer` knows the number
/// of the text, or None for another request.
fn provider(answer: impl Fn(Option<usize>, &Request) -> Option<Reply> + Send + Sync + 'static) -> Provider {
    let count = AtomicUsize::new(0);
    Provider::start(move |request| {
        let number = (request.method == "POST").then(|| count.fetch_add(1, Ordering::SeqCst) + 1);
        answer(number, request).unwrap_or_else(|| sound(number.unwrap_or_default()))
    })
}

fn broken() -> Option<Reply> {
    Some(Reply { body: json!({ "error": "broken" }), ..Reply::status(500) })
}

/// A provider that fails at one text.
fn failing_at(text: usize) -> Provider {
    provider(move |number, _| if number == Some(text) { broken() } else { None })
}

fn speech(provider: &Provider, parts: &PaidParts) -> Workflow {
    let mut ctx = provider.ctx();
    ctx.catalog = Some(json!({ "audio": [{ "id": "m1", "supported_parameters": { "max_chars": 20, "voices": ["nova", "echo"] } }] }));
    ctx.parts = parts.clone();
    let mut voice = node("s", "tts", json!({ "model": "m1", "prompt": THREE }));
    voice["name"] = "Voice".into();
    Workflow::from_json(&graph(&[voice], &[]).to_string()).unwrap().with_ctx(ctx)
}

fn run(workflow: &Workflow) -> Result<RunResult, RunFailure> {
    workflow.run(RunOptions::new())
}

fn weighted_voice(cap: usize) -> Value {
    json!({ "id": "qwen-audio-4-tts", "supported_parameters": {
        "voices": ["longanlingxin_v4"], "max_chars": cap,
        "character_weighting": "Han characters count twice. Other Unicode code points count once."
    } })
}

fn byte_voice(cap: usize) -> Value {
    json!({ "id": "kotoba-technologies/kotoba-tts/v2/tts/ws", "pricing": { "per_thousand_utf8_bytes": 0.0255 },
        "supported_parameters": { "max_input_bytes": cap } })
}

#[test]
fn byte_priced_speech_splits_wired_and_advanced_text_at_utf8_boundaries() {
    let first = format!("{}😀é", "語".repeat(3998));
    assert_eq!(first.len(), 12_000);
    let text = format!("{first}𠀀A");
    for snapshot in [true, false] {
        let provider = provider(|_, request| (request.path == "/api/v1/audio-models")
            .then(|| json!({ "data": [byte_voice(12_000)] }).into()));
        let mut ctx = provider.ctx();
        if snapshot {
            ctx.catalog = Some(json!({ "audio": [byte_voice(12_000)] }));
        }
        let model = byte_voice(12_000)["id"].clone();
        let input = if snapshot { json!({ "input": text }).to_string() } else { text.clone() };
        let target = if snapshot { "t.text > s.extraJson" } else { "t.text > s.prompt" };
        let nodes = [node("t", "text", json!({ "text": input })), node("s", "tts", json!({ "model": model, "prompt": "hi" }))];
        let result = run(&provider.workflow(graph(&nodes, &[target])).with_ctx(ctx)).unwrap();
        assert_eq!(result.cost_usd, 0.02);
        assert_eq!(sent(&provider), [first.as_str(), "𠀀A"]);
        assert_eq!(provider.requests().len(), if snapshot { 2 } else { 3 });
    }
}

#[test]
fn byte_priced_speech_refuses_an_impossible_character_or_forty_first_part_before_paying() {
    for (cap, input, message) in [
        (3, "ok😀".to_owned(), "A character needs more UTF-8 bytes than this model allows. Choose another model."),
        (3, "語".repeat(41), "123 UTF-8 bytes, and at most about 120 go in one run"),
    ] {
        let provider = provider(|_, _| None);
        let mut ctx = provider.ctx();
        let row = byte_voice(cap);
        ctx.catalog = Some(json!({ "audio": [row] }));
        let voice = node("s", "tts", json!({ "model": row["id"], "prompt": input }));
        let error = run(&provider.workflow(graph(&[voice], &[])).with_ctx(ctx)).unwrap_err();
        assert_eq!(error.code, Some(ErrorCode::UnsupportedModelInput));
        assert!(error.message.contains(message), "{error}");
        assert!(provider.requests().is_empty());
    }
}

#[test]
fn the_wired_transcript_output_is_checked_before_other_steps_are_paid_for() {
    for (saved, wired) in [("text", "times"), ("times", "text")] {
        let provider = Provider::start(|request| match request.path.as_str() {
            "/api/v1/chat/completions" => common::chat("words", 0.02),
            "/api/v1/audio/transcriptions" => json!({ "text": "ok", "cost": 0.01 }),
            other => panic!("unexpected {other}"),
        });
        let workflow = provider.workflow(graph(&[
            node("prior", "llm", json!({ "model": "m", "prompt": "hi" })),
            node("a", "aupload", json!({ "audio": common::data_url("audio/wav", &wav(8800, 0.2)) })),
            node("t", "text", json!({ "text": wired })),
            node("s", "transcribe", json!({ "model": "qwen-audio-4-asr", "output": saved })),
        ], &["a.audio > s.audio", "t.text > s.output"]));
        let result = run(&workflow);
        if wired == "times" {
            assert_eq!(result.unwrap_err().code, Some(ErrorCode::InvalidSetting));
            assert!(provider.requests().is_empty());
        } else {
            result.unwrap();
            assert_eq!(provider.requests().len(), 2);
        }
    }
}

#[test]
fn weighted_speech_splits_wired_text_the_same_with_a_snapshot_or_a_fetched_row() {
    let first = format!("{}😀", "汉".repeat(9_999));
    let text = format!("{first}𠀀A");
    for snapshot in [true, false] {
        let provider = provider(|_, request| (request.path == "/api/v1/audio-models")
            .then(|| json!({ "data": [weighted_voice(20_000)] }).into()));
        let mut ctx = provider.ctx();
        if snapshot {
            ctx.catalog = Some(json!({ "audio": [weighted_voice(20_000)] }));
        }
        let source = node("t", "text", json!({ "text": text }));
        let mut voice = node("s", "tts", json!({ "model": "qwen-audio-4-tts", "voice": "longanlingxin_v4" }));
        voice["name"] = "Voice".into();
        let workflow = provider.workflow(graph(&[source, voice], &["t.text > s.prompt"])).with_ctx(ctx);
        let mut notices = Vec::new();
        let result = workflow.run(RunOptions::new().on_progress(|progress| {
            if let Event::NodeProgress { message } = &progress.event {
                notices.push(message.clone());
            }
        })).unwrap();
        assert_eq!(levels(&result), [1, 2]);
        assert_eq!(notices, ["speaking part 1/2…", "speaking part 2/2…"]);
        let requests = provider.requests();
        assert_eq!(requests.len(), if snapshot { 2 } else { 3 });
        for (request, input) in requests[requests.len() - 2..].iter().zip([first.as_str(), "𠀀A"]) {
            assert_eq!(request.method, "POST");
            assert_eq!(request.path, "/api/v1/audio/speech");
            assert_eq!(request.body, json!({ "model": "qwen-audio-4-tts", "voice": "longanlingxin_v4", "input": input }));
        }
    }
}

#[test]
fn weighted_speech_keeps_the_count_when_the_model_teaches_a_shorter_limit() {
    let address = Arc::new(Mutex::new(String::new()));
    let host = address.clone();
    let provider = provider(move |number, _| match number {
        Some(1) => Some(Reply { status: 400, ..json!({ "error": "Please shorten it to 10 characters or less.", "code": "prompt_too_long" }).into() }),
        Some(3) => Some(json!({ "url": format!("{}/2.wav", host.lock().unwrap()), "cost": 0.01 }).into()),
        None => Some(Reply::status(403)),
        _ => None,
    });
    address.lock().unwrap().clone_from(&provider.url);
    let prompt = "汉汉汉汉汉𠀀😀汉AB汉CD";
    let mut ctx = provider.ctx();
    ctx.catalog = Some(json!({ "audio": [weighted_voice(20_000)] }));
    let voice = node("s", "tts", json!({ "model": "qwen-audio-4-tts", "prompt": prompt }));
    let workflow = provider.workflow(graph(&[voice], &[])).with_ctx(ctx);
    assert_eq!(run(&workflow).unwrap_err().code, Some(ErrorCode::Http));
    assert_eq!(sent(&provider), [prompt]);
    let result = run(&workflow).unwrap();
    assert_eq!(sent(&provider), [prompt, "汉汉汉汉汉", "𠀀😀汉AB汉C"]);
    let warning = result.warnings.iter().find(|warning| warning.code == Some(ErrorCode::TextCut)).unwrap();
    assert!(warning.message.contains("only the first 10 of 21 characters"), "{warning}");
}

#[test]
fn weighted_speech_that_must_be_joined_cannot_feed_a_link_only_step() {
    let provider = provider(|_, _| None);
    let mut ctx = provider.ctx();
    ctx.catalog = Some(json!({ "audio": [weighted_voice(4)] }));
    let nodes = [
        node("t", "text", json!({ "text": "汉汉汉" })),
        node("s", "tts", json!({ "model": "qwen-audio-4-tts" })),
        node("c", "cleanvoice", json!({})),
    ];
    let workflow = provider.workflow(graph(&nodes, &["t.text > s.prompt", "s.audio > c.audio"])).with_ctx(ctx);
    let error = run(&workflow).unwrap_err();
    assert_eq!(error.code, Some(ErrorCode::InvalidInput));
    assert!(error.message.contains("Clean voice needs a hosted file"), "{error}");
    assert!(provider.requests().is_empty());
}

#[test]
fn weighted_speech_refuses_an_impossible_character_or_a_forty_first_part_before_paying() {
    for (cap, text, message) in [
        (1, "a汉".to_owned(), "A Han character needs two units, but this model allows only one. Choose another model."),
        (2, "汉".repeat(41), "This text is too long for this model: 82 characters, and at most about 80 go in one run. Shorten it, or choose another model."),
    ] {
        let provider = provider(|_, _| None);
        let mut ctx = provider.ctx();
        ctx.catalog = Some(json!({ "audio": [weighted_voice(cap)] }));
        let voice = node("s", "tts", json!({ "model": "qwen-audio-4-tts", "prompt": text }));
        let workflow = provider.workflow(graph(&[voice], &[])).with_ctx(ctx);
        let failure = run(&workflow).unwrap_err();
        assert_eq!(failure.code, Some(ErrorCode::UnsupportedModelInput));
        assert!(failure.message.contains(message), "{}", failure.message);
        assert!(provider.requests().is_empty());
    }
}

#[test]
fn speech_splits_the_advanced_input_once_instead_of_repeating_it_for_every_prompt_part() {
    for (cap, prompt, input, expected) in [
        (4, "汉".repeat(90), " ok ", vec![" ok "]),
        (4, "old".into(), "汉𠀀😀AB", vec!["汉𠀀", "😀AB"]),
        (4, "old".into(), "  abcd  ", vec!["abcd"]),
    ] {
        let provider = provider(|_, _| None);
        let mut ctx = provider.ctx();
        ctx.catalog = Some(json!({ "audio": [weighted_voice(cap)] }));
        let extra = json!({ "input": input, "seed": 3 }).to_string();
        let nodes = [
            node("e", "text", json!({ "text": extra })),
            node("s", "tts", json!({ "model": "qwen-audio-4-tts", "prompt": prompt, "extraJson": { "input": "stale" } })),
        ];
        let workflow = provider.workflow(graph(&nodes, &["e.text > s.extraJson"])).with_ctx(ctx);
        let result = run(&workflow).unwrap();
        assert_eq!(result.cost_usd, 0.01 * expected.len() as f64);
        let requests = provider.requests();
        assert_eq!(requests.len(), expected.len());
        for (request, part) in requests.iter().zip(expected) {
            assert_eq!(request.body, json!({ "model": "qwen-audio-4-tts", "input": part, "seed": 3 }));
        }
    }
}

#[test]
fn blank_or_nonstring_speech_input_is_refused_without_spending() {
    for input in [Value::Null, json!(false), json!(12), json!("   "), json!([]), json!({})] {
        let provider = provider(|_, _| None);
        let voice = node("s", "tts", json!({ "model": "ordinary", "prompt": "short", "extraJson": { "input": input } }));
        let err = run(&provider.workflow(graph(&[voice], &[]))).unwrap_err();
        assert_eq!(err.code, Some(ErrorCode::InvalidSetting));
        assert!(err.message.contains("The extraJson.input setting for Speech must be a nonempty string."), "{err}");
        assert!(provider.requests().is_empty());
    }
}

/// The first word of each text that went out.
fn sent(provider: &Provider) -> Vec<String> {
    let texts = provider.requests().into_iter().filter(|request| request.method == "POST");
    texts.map(|request| request.body["input"].as_str().unwrap().split(' ').next().unwrap().to_owned()).collect()
}

fn wait_until(what: &str, is_so: impl Fn() -> bool) {
    let begun = Instant::now();
    while !is_so() {
        assert!(begun.elapsed() < Duration::from_secs(60), "{what} takes too long");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Two things at the same time.
fn both<T: Send>(work: impl Fn() -> T + Sync) -> [T; 2] {
    std::thread::scope(|scope| [scope.spawn(&work), scope.spawn(&work)].map(|thread| thread.join().unwrap()))
}

fn distinct(results: &[RunResult]) -> usize {
    let mut all: Vec<usize> = results.iter().flat_map(levels).collect();
    all.sort_unstable();
    all.dedup();
    all.len()
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("nanoodle-parts-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir(&folder).unwrap();
        Folder(folder)
    }

    /// A folder in it that is not there yet.
    fn parts(&self) -> PathBuf {
        self.0.join("parts")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// As another process would open it.
fn kept_in(dir: &Path) -> PaidParts {
    PaidParts::in_folder(dir, |error| panic!("{error}"))
}

/// The one take in a folder.
fn take_in(dir: &Path) -> PathBuf {
    let takes: Vec<_> = fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path()).collect();
    assert_eq!(takes.len(), 1, "{takes:?}");
    takes[0].clone()
}

#[test]
fn the_next_run_of_a_workflow_sends_only_the_parts_that_are_missing() {
    let provider = failing_at(2);
    let workflow = speech(&provider, &PaidParts::new());
    let failure = run(&workflow).unwrap_err();
    assert!(failure.message.contains("broken") && failure.message.contains("Part 2 of 3 failed. Run this step again: it sends only the parts that are missing."), "{failure}");
    assert_eq!(failure.result.unwrap().cost_usd, 0.01);
    assert_eq!(levels(&run(&workflow).unwrap()), [1, 3, 4]);
    assert_eq!(sent(&provider), ["One", "Five", "Five", "Eight"]);
    run(&workflow).unwrap();
    assert_eq!(sent(&provider).len(), 7, "a finished sound is not used again");
}

#[test]
fn runs_at_the_same_time_never_share_the_parts_of_a_sound() {
    let provider = provider(|_, _| None);
    let workflow = speech(&provider, &PaidParts::new());
    assert_eq!(distinct(&both(|| run(&workflow).unwrap())), 6);
    assert_eq!(sent(&provider).len(), 6);
}

#[test]
fn two_runs_that_failed_leave_a_part_each_and_each_is_used_once() {
    let fails = Arc::new(AtomicBool::new(true));
    let still = fails.clone();
    let provider = provider(move |_, request| {
        let is_second = request.body["input"].as_str().is_some_and(|text| text.starts_with("Five"));
        if is_second && still.load(Ordering::SeqCst) { broken() } else { None }
    });
    let workflow = speech(&provider, &PaidParts::new());
    both(|| run(&workflow).unwrap_err());
    assert_eq!(sent(&provider).len(), 4);
    fails.store(false, Ordering::SeqCst);
    assert_eq!(distinct(&[run(&workflow).unwrap(), run(&workflow).unwrap()]), 6);
    assert_eq!(sent(&provider).len(), 8);
}

#[test]
fn other_settings_and_another_provider_have_parts_of_their_own() {
    let every_second = || provider(|number, _| if number.unwrap() % 2 == 0 { broken() } else { None });
    let (parts, first, other) = (PaidParts::new(), every_second(), every_second());
    run(&speech(&first, &parts)).unwrap_err();
    speech(&first, &parts).run(RunOptions::new().setting("s.voice", "echo")).unwrap_err();
    run(&speech(&other, &parts)).unwrap_err();
    assert_eq!(sent(&first), ["One", "Five", "One", "Five"]);
    assert_eq!(sent(&other), ["One", "Five"]);
}

/// A provider whose second answer waits, and a run that is stopped by then.
struct Held {
    provider: Provider,
    release: Arc<AtomicBool>,
    stop: CancelToken,
}

fn held() -> Held {
    let (release, stop) = (Arc::new(AtomicBool::new(false)), CancelToken::new());
    let (waits, stops) = (release.clone(), stop.clone());
    let provider = provider(move |number, _| {
        if number == Some(2) {
            stops.cancel();
            wait_until("the release", || waits.load(Ordering::SeqCst));
        }
        None
    });
    Held { provider, release, stop }
}

#[test]
fn a_stopped_run_ends_at_once_and_the_answer_that_comes_later_is_kept() {
    let (Held { provider, release, stop }, parts) = (held(), PaidParts::new());
    let workflow = speech(&provider, &parts);
    let failure = workflow.run(RunOptions::new().cancel(&stop)).unwrap_err();
    assert_eq!((failure.code, parts.sending(), parts.left()), (Some(ErrorCode::Cancelled), 1, true));
    release.store(true, Ordering::SeqCst);
    wait_until("the answer", || parts.sending() == 0);
    assert_eq!(levels(&run(&workflow).unwrap()), [1, 2, 3]);
    assert_eq!(sent(&provider).len(), 3);
}

#[test]
fn a_run_that_starts_while_that_answer_is_on_its_way_waits_for_it() {
    let Held { provider, release, stop } = held();
    let workflow = speech(&provider, &PaidParts::new());
    workflow.run(RunOptions::new().cancel(&stop)).unwrap_err();
    std::thread::scope(|scope| {
        let next = scope.spawn(|| run(&workflow).unwrap());
        std::thread::sleep(Duration::from_millis(50));
        release.store(true, Ordering::SeqCst);
        assert_eq!(levels(&next.join().unwrap()), [1, 2, 3]);
    });
    assert_eq!(sent(&provider).len(), 3);
}

/// The second text becomes a job, and the run stops at the first question
/// about it. The next ones get `ending`.
fn with_a_job(ending: impl Fn(&str) -> Reply + Send + Sync + 'static) -> (Provider, Workflow) {
    let (asked, stop, address) = (AtomicUsize::new(0), CancelToken::new(), Arc::new(Mutex::new(String::new())));
    let (stops, host) = (stop.clone(), address.clone());
    let provider = provider(move |number, request| match number {
        Some(2) => Some(Reply { status: 202, ..json!({ "runId": "r2", "status": "pending", "cost": 0.01 }).into() }),
        Some(_) => None,
        None if request.path == "/2.wav" => Some(Reply::file("audio/wav", wav(800, 0.5))),
        None if asked.fetch_add(1, Ordering::SeqCst) == 0 => {
            stops.cancel();
            Some(json!({ "status": "pending" }).into())
        }
        None => Some(ending(&host.lock().unwrap())),
    });
    address.lock().unwrap().clone_from(&provider.url);
    let workflow = speech(&provider, &PaidParts::new());
    let failure = workflow.run(RunOptions::new().cancel(&stop)).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::Cancelled));
    assert_eq!(failure.result.unwrap().nodes["s"].run_id.as_deref(), Some("r2"));
    (provider, workflow)
}

#[test]
fn a_job_is_asked_for_again_after_a_stop() {
    let (provider, workflow) = with_a_job(|host| json!({ "status": "completed", "audioUrl": format!("{host}/2.wav") }).into());
    let ids = Mutex::new(Vec::new());
    let result = workflow.run(RunOptions::new().on_progress(|progress| if let Event::NodeRunId { run_id } = &progress.event {
        ids.lock().unwrap().push(run_id.clone());
    })).unwrap();
    assert_eq!(levels(&result), [1, 50, 3]);
    assert_eq!(sent(&provider), ["One", "Five", "Eight"]);
    // It is the job of this run too.
    assert_eq!((ids.into_inner().unwrap(), result.nodes["s"].run_id.as_deref()), (vec!["r2".to_owned()], Some("r2")));
}

#[test]
fn a_job_that_failed_or_that_the_provider_no_longer_knows_is_sent_again_by_the_run_after() {
    for (status, why) in [(200, "no luck"), (404, "404"), (410, "410")] {
        let (provider, workflow) = with_a_job(move |_| Reply { status, ..json!({ "status": "failed", "error": "no luck" }).into() });
        let failure = run(&workflow).unwrap_err();
        assert!(failure.message.contains(why) && failure.message.contains("Part 2 of 3 failed"), "{failure}");
        assert_eq!(levels(&run(&workflow).unwrap()), [1, 3, 4], "{status}");
        assert_eq!(sent(&provider), ["One", "Five", "Five", "Eight"]);
    }
}

#[test]
fn a_sound_that_cannot_be_opened_ends_the_purchase() {
    let address = Arc::new(Mutex::new(String::new()));
    let host = address.clone();
    let provider = provider(move |number, _| match number {
        None => Some(Reply::status(403)),
        Some(2) => Some(json!({ "url": format!("{}/2.wav", host.lock().unwrap()), "cost": 0.01 }).into()),
        _ => None,
    });
    address.lock().unwrap().clone_from(&provider.url);
    let result = run(&speech(&provider, &PaidParts::new())).unwrap();
    assert_eq!((sent(&provider).len(), levels(&result)), (2, vec![1]));
    let warning = result.warnings.iter().find(|warning| warning.code == Some(ErrorCode::TextCut)).unwrap();
    assert!(warning.message.contains("only the first 19 of 51 characters"), "{warning}");
}

#[test]
fn a_folder_keeps_the_parts_for_the_next_process_and_is_gone_when_they_are_used() {
    let folder = Folder::new("next");
    let dir = folder.parts();
    let provider = provider(|number, _| if matches!(number, Some(2 | 5..)) { broken() } else { None });
    let again = || run(&speech(&provider, &kept_in(&dir)));
    again().unwrap_err();
    let take = take_in(&dir);
    let files: Vec<_> = fs::read_dir(&take).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(files, ["part-1.json"]);
    assert!(!fs::read_to_string(take.join("part-1.json")).unwrap().contains("test-key"));
    #[cfg(unix)]
    {
        let mode = |path: &Path| std::os::unix::fs::PermissionsExt::mode(&fs::metadata(path).unwrap().permissions()) & 0o777;
        assert_eq!((mode(&dir), mode(&take), mode(&take.join("part-1.json"))), (0o700, 0o700, 0o600));
    }
    assert_eq!(levels(&again().unwrap()), [1, 3, 4]);
    assert_eq!(sent(&provider).len(), 4);
    assert!(!dir.exists());
    again().unwrap_err();
    assert!(!dir.exists(), "nothing was paid for, so nothing is kept");
}

#[test]
fn the_parts_of_a_process_that_is_at_work_are_left_alone() {
    let folder = Folder::new("alive");
    let dir = folder.parts();
    let provider = failing_at(2);
    run(&speech(&provider, &kept_in(&dir))).unwrap_err();
    let lock = take_in(&dir).join("running");
    let texts = || {
        let before = sent(&provider).len();
        run(&speech(&provider, &kept_in(&dir))).unwrap();
        sent(&provider).len() - before
    };
    let locked = |owner: Value, age: u64| {
        fs::write(&lock, owner.to_string()).unwrap();
        let file = fs::File::options().write(true).open(&lock).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(age)).unwrap();
    };
    locked(json!({ "pid": 1, "host": "elsewhere" }), 0);
    assert_eq!(texts(), 3);
    fs::write(&lock, "").unwrap();
    assert_eq!(texts(), 3, "it has just begun");
    locked(json!({ "pid": 1, "host": "elsewhere" }), 60);
    assert_eq!(texts(), 2);
}

#[test]
fn a_part_that_was_cut_off_on_disk_is_sent_again() {
    let folder = Folder::new("cut");
    let dir = folder.parts();
    let provider = failing_at(3);
    run(&speech(&provider, &kept_in(&dir))).unwrap_err();
    fs::write(take_in(&dir).join("part-2.json"), "{\"answer\":\"data:audio/wav;ba").unwrap();
    run(&speech(&provider, &kept_in(&dir))).unwrap();
    assert_eq!(sent(&provider), ["One", "Five", "Eight", "Five", "Eight"]);
}

#[cfg(unix)]
#[test]
fn without_a_folder_to_write_in_the_parts_are_in_memory() {
    // SAFETY: only asks who runs this. Root may write anywhere.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let folder = Folder::new("closed");
    let dir = folder.parts();
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o500)).unwrap();
    let failures = Arc::new(Mutex::new(Vec::new()));
    let told = failures.clone();
    let parts = PaidParts::in_folder(&dir, move |error| told.lock().unwrap().push(error.kind()));
    let provider = failing_at(2);
    let workflow = speech(&provider, &parts);
    run(&workflow).unwrap_err();
    run(&workflow).unwrap();
    assert_eq!(sent(&provider).len(), 4);
    assert_eq!(*failures.lock().unwrap(), [std::io::ErrorKind::PermissionDenied]);
    assert!(parts.has_failed());
}

#[test]
fn the_steps_of_a_run_ask_for_a_list_once() {
    let text = "One two three four. ".repeat(200);
    // The model is in the list, and in no list at all.
    for (listed, parts) in [("m1", 2), ("another", 1)] {
        let spoken = text.clone();
        let provider = provider(move |_, request| Some(match &*request.path {
            "/api/v1/chat/completions" => common::chat(&spoken, 0.01).into(),
            "/api/v1/audio-models" => json!({ "data": [{ "id": listed, "supported_parameters": { "max_chars": 2500 } }] }).into(),
            _ => return None,
        }));
        let voice = |id: &str, prompt: &str| node(id, "tts", json!({ "model": "m1", "prompt": prompt }));
        let writer = node("w", "llm", json!({ "model": "m", "prompt": "p" }));
        let wires = &["w.text > a.prompt", "w.text > b.prompt"];
        for steps in [vec![writer.clone(), voice("a", ""), voice("b", "")], vec![writer.clone(), voice("a", ""), voice("b", ""), voice("c", &text)]] {
            let before = provider.requests().len();
            let workflow = Workflow::from_json(&graph(&steps, wires).to_string()).unwrap().with_ctx(provider.ctx());
            run(&workflow).unwrap();
            let requests = provider.requests().split_off(before);
            let count = |path: &str| requests.iter().filter(|request| request.path == path).count();
            assert_eq!((count("/api/v1/audio-models"), count("/api/v1/audio/speech")), (1, parts * (steps.len() - 1)), "{listed}");
        }
    }
}
