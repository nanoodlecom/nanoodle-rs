//! What a run may repeat, what it counts, and what it refuses before anything
//! is paid for.

mod common;

use common::{chat, cli, graph, node, Provider, Reply};
use nanoodle::{Ctx, ErrorCode, RunOptions, Workflow};
use serde_json::{json, Value};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const PNG_URL: &str = "data:image/png;base64,iVBORw0KGgo=";
/// More than one request can carry.
const TOO_MUCH: usize = 4_700_000;

fn load(graph: &Value, ctx: Ctx) -> Workflow {
    Workflow::from_json(&graph.to_string()).unwrap().with_ctx(ctx)
}

fn llm(id: &str) -> Value {
    node(id, "llm", json!({ "model": "m", "prompt": "p" }))
}

/// Lipsync with a clip that a refusal can have shortened.
fn lipsync() -> Value {
    let mut wav = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data".to_vec();
    let samples = vec![0_u8; 2 * 8000 * 20];
    wav.extend((samples.len() as u32).to_le_bytes());
    wav.extend(samples);
    use base64::Engine;
    let track = format!("data:audio/wav;base64,{}", base64::engine::general_purpose::STANDARD.encode(wav));
    graph(&[
        node("i", "text", json!({ "text": "https://files.example.test/i.png" })),
        node("a", "text", json!({ "text": track })),
        node("v", "lipsync", json!({ "model": "m", "prompt": "p" })),
    ], &["i.text > v.image", "a.text > v.audio"])
}

#[test]
fn lipsync_is_not_submitted_again_after_a_redirect_or_with_a_job() {
    let long = || json!({ "error": "audio duration may be up to 10 seconds" });
    for by_redirect in [true, false] {
        let submits = AtomicUsize::new(0);
        let provider = Provider::start(move |request| match request.path.split('?').next().unwrap() {
            "/api/generate-video" if submits.fetch_add(1, Ordering::SeqCst) > 0 => json!({ "runId": "second", "cost": 0.5 }).into(),
            "/api/generate-video" if by_redirect => Reply::redirect(307, "/next"),
            "/api/generate-video" => Reply { status: 400, body: json!({ "error": "audio duration may be up to 10 seconds", "id": "job-7" }), ..Reply::default() },
            "/next" => Reply { status: 400, body: long(), ..Reply::default() },
            _ => json!({ "status": "COMPLETED", "output": { "url": "https://files.example.test/v.mp4" } }).into(),
        });
        let failure = provider.workflow(lipsync()).run(RunOptions::new()).unwrap_err();
        assert_eq!(failure.code, Some(ErrorCode::Http), "{failure}");
        assert_eq!(provider.routes().iter().filter(|route| *route == "POST /api/generate-video").count(), 1);
        let result = failure.result.unwrap();
        assert!(!result.cost_exact);
        assert_eq!(result.nodes["v"].run_id.as_deref(), (!by_redirect).then_some("job-7"));
    }
}

#[test]
fn the_submit_limit_says_when_nothing_was_sent() {
    // It accepts connections and never answers the TLS handshake.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut ctx = Ctx::new(&format!("https://{}", silent.local_addr().unwrap()), "k");
    ctx.request_timeout = Duration::from_millis(500);
    let failure = load(&graph(&[llm("a")], &[]), ctx).run(RunOptions::new()).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::Timeout), "{failure}");
    assert!(failure.message.contains("nothing was sent"), "{failure}");
    assert!(failure.result.unwrap().cost_exact);
}

#[test]
fn a_base_url_that_cannot_work_is_refused_without_showing_it() {
    for base_url in ["ftp://s3cret.invalid", "s3cret", "https:s3cret", "https://user:s3cret@stub.invalid"] {
        let failure = load(&graph(&[llm("a")], &[]), Ctx::new(base_url, "k")).run(RunOptions::new()).unwrap_err();
        assert_eq!(failure.code, Some(ErrorCode::InvalidSetting), "{base_url}: {failure}");
        assert!(failure.result.is_none() && !failure.message.contains("s3cret"), "{failure}");
    }
    let text = graph(&[node("t", "text", json!({ "text": "hi" }))], &[]);
    load(&text, Ctx::new("nowhere", "")).run(RunOptions::new()).expect("a run that asks the provider nothing needs no address");
}

#[test]
fn a_stored_limit_that_cannot_be_read_is_unset_when_its_wire_brings_nothing() {
    let provider = Provider::start(|request| if request.body["model"] == "bad" { Reply::status(404) } else { chat("ok", 0.0).into() });
    let steps = [
        node("x", "llm", json!({ "model": "bad", "prompt": "x", "onError": "skip" })),
        node("t", "text", json!({ "text": "hi" })),
        node("w", "llm", json!({ "model": "m", "timeoutMs": "soon", "maxTokens": "many" })),
    ];
    let result = provider.workflow(graph(&steps, &["x.text > w.timeoutMs", "x.text > w.maxTokens", "t.text > w.prompt"])).run(RunOptions::new()).unwrap();
    assert_eq!(result.outputs["w"], "ok");
}

#[test]
fn a_stored_picture_too_large_to_repaint_is_refused_first_unless_a_wire_replaces_it() {
    let provider = Provider::start(|_| json!({ "data": [{ "url": PNG_URL }], "cost": 0.1 }));
    let steps = [
        llm("first"),
        node("i", "text", json!({ "text": "https://files.example.test/i.png" })),
        node("n", "inpaint", json!({
            "model": "m", "prompt": "p", "mask": "https://files.example.test/m.png",
            "image": format!("data:image/png;base64,{}", "A".repeat(TOO_MUCH)),
        })),
    ];
    let failure = provider.workflow(graph(&steps, &[])).run(RunOptions::new()).unwrap_err();
    assert_eq!((failure.code, failure.result.is_none()), (Some(ErrorCode::BodyTooLarge), true), "{failure}");
    assert!(provider.requests().is_empty(), "nothing was paid for");
    let failure = provider.workflow(graph(&steps, &["i.text > n.image"])).run(RunOptions::new()).err();
    assert_ne!(failure.and_then(|failure| failure.code), Some(ErrorCode::BodyTooLarge));
}

#[test]
fn a_file_too_large_to_send_may_only_go_to_a_step_that_makes_it_smaller() {
    let provider = Provider::echo();
    let run = |input: &str, port: &str, mime: &str, steps: &[&str]| {
        let mut nodes = vec![llm("paid"), node("i", input, json!({}))];
        nodes.extend(steps.iter().map(|ty| node(ty, ty, json!({ "model": "m" }))));
        let wires: Vec<_> = steps.iter().map(|ty| format!("i.{port} > {ty}.{port}{}", if *ty == "mixaudio" { "3" } else { "" })).collect();
        let options = RunOptions::new().input("i", format!("data:{mime};base64,{}", "A".repeat(TOO_MUCH)));
        provider.workflow(graph(&nodes, &wires.iter().map(String::as_str).collect::<Vec<_>>())).run(options).unwrap_err()
    };
    for (input, port, mime, steps, help) in [
        ("vupload", "video", "video/mp4", &["vedit", "trimvideo"][..], "make it smaller with a Trim video step"),
        ("aupload", "audio", "audio/mpeg", &["transcribe", "mixaudio"], "cut it with a Trim audio step"),
        ("vupload", "video", "application/octet-stream", &["vedit"], "this file is too large to send (~4 MB limit of one request) — use a smaller one"),
    ] {
        let failure = run(input, port, mime, steps);
        assert_eq!((failure.code, failure.result.is_none()), (Some(ErrorCode::BodyTooLarge), true), "{failure}");
        assert!(failure.to_string().contains(help), "{failure}");
    }
    assert!(provider.requests().is_empty(), "nothing was paid for");
    // These read it on this computer. It is no real file, so they fail.
    for (input, port, mime, steps) in [
        ("vupload", "video", "video/mp4", ["trimvideo", "extractaudio"]), ("aupload", "audio", "audio/mpeg", ["mixaudio", "trim"]),
    ] {
        assert_ne!(run(input, port, mime, &steps).code, Some(ErrorCode::BodyTooLarge));
    }
}

#[test]
fn decide_refuses_an_answer_that_lacks_what_its_mode_reads() {
    let (choose, score, yes) = (json!({ "mode": "choose", "options": "a\nb" }), json!({ "mode": "score" }), json!({ "mode": "yesno" }));
    let ask = |fields: &Value, answer: Value| {
        let provider = Provider::start(move |_| json!({ "answers": { "answer": answer }, "usage": { "cost": 0.1 } }));
        let mut all = json!({ "model": "m", "question": "ok?" });
        all.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        let run = provider.workflow(graph(&[node("d", "decide", all)], &[])).run(RunOptions::new());
        run.map(|result| result.outputs["d"].clone()).map_err(|failure| (failure.code, failure.result.unwrap().cost_usd))
    };
    for (fields, answer) in [
        (&yes, json!({ "type": "noul" })), (&yes, json!({ "type": "noul", "noul": "maybe" })), (&yes, json!({ "type": "noul", "noul": null })),
        (&yes, json!(["noul"])), (&yes, json!("yes")), (&yes, json!(null)),
        (&choose, json!({ "type": "choice" })), (&choose, json!({ "type": "choice", "choice": "" })),
        (&score, json!({ "type": "score" })), (&score, json!({ "type": "score", "score": {} })),
    ] {
        assert_eq!(ask(fields, answer.clone()), Err((Some(ErrorCode::EmptyResult), 0.1)), "{fields} {answer}");
    }
    let branch = json!({ "mode": "yesno", "branch": true });
    assert_eq!(ask(&branch, json!("yes")), Err((Some(ErrorCode::DecideBranch), 0.1)));
    assert_eq!(ask(&score, json!({ "type": "score", "score": 0 })), Ok(json!("1")), "zero is an answer");
    assert_eq!(ask(&yes, json!({ "type": "noul", "noul": 0 })), Ok(json!("no")));
}

#[test]
fn half_an_emoji_reaches_the_provider_and_shows_as_a_replacement_mark() {
    let provider = Provider::start(|_| Reply::file("application/json", r#"{"choices":[{"message":{"content":"cut \ud83c"}}],"cost":0}"#));
    let text = graph(&[llm("a"), node("b", "llm", json!({ "model": "m" }))], &["a.text > b.prompt"]).to_string().replace("\"p\"", r#""x \ud83d y""#);
    let result = Workflow::from_json(&text).unwrap().with_ctx(provider.ctx()).run(RunOptions::new()).unwrap();
    let sent: Vec<String> = provider.requests().into_iter().map(|request| String::from_utf8(request.raw).unwrap()).collect();
    assert!(sent[0].contains(r"x \ud83d y") && sent[1].contains(r"cut \ud83c"), "{sent:?}");
    assert_eq!(result.outputs["b"], "cut \u{fffd}");
}

#[test]
#[cfg(target_os = "linux")]
fn a_report_that_nobody_gets_is_a_failure() {
    let file = std::env::temp_dir().join(format!("nanoodle-lost-report-{}.json", std::process::id()));
    std::fs::write(&file, graph(&[node("t", "text", json!({ "text": "hi" }))], &[]).to_string()).unwrap();
    for flags in [&["--json"][..], &[]] {
        let full = std::fs::OpenOptions::new().write(true).open("/dev/full").unwrap();
        let output = cli().arg("run").arg(&file).args(flags).stdout(full).output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{flags:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("the report could not be written"));
    }
    std::fs::remove_file(&file).unwrap();
}
