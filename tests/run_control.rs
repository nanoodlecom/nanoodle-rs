//! What a run does while it works: limits, stops, failures, money, order.

mod common;

use common::{chat, graph, node, Provider, Reply};
use nanoodle::{CancelToken, ErrorCode, RunOptions, SkipReason, Status};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn llm(id: &str, fields: Value) -> Value {
    let mut all = json!({ "model": id, "prompt": "p" });
    all.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
    node(id, "llm", all)
}

fn slow(status: u16, delay_ms: u64) -> impl Fn(&common::Request) -> Reply {
    move |request| {
        let model = request.body["model"].as_str().unwrap();
        let delay = if model.starts_with("slow") { delay_ms } else { 0 };
        let status = if model.starts_with("bad") { status } else { 200 };
        let body = if status == 200 { chat(model, 0.01) } else { json!({ "error": "broken" }) };
        Reply { status, body, delay: Duration::from_millis(delay), ..Reply::default() }
    }
}

#[test]
fn a_skipped_failure_leaves_the_rest_of_the_run_alone() {
    let provider = Provider::start(slow(500, 0));
    let nodes = [
        llm("bad", json!({ "onError": "skip" })),
        llm("good", json!({})),
        node("both", "join", json!({ "sep": "+" })),
        node("alone", "join", json!({ "onError": "skip" })),
    ];
    let mut events = Vec::new();
    let workflow = provider.workflow(graph(&nodes, &["bad.text > both.a", "good.text > both.b", "bad.text > alone.a"]));
    let result = workflow.run(RunOptions::new().on_progress(|progress| events.push(progress.to_json()))).unwrap();
    assert_eq!(result.outputs["both"], "good");
    assert_eq!(result.nodes["bad"].status, Status::Skipped);
    assert_eq!(result.nodes["bad"].skip_reason, Some(SkipReason::Error));
    assert_eq!(result.nodes["alone"].code, Some(ErrorCode::InputsSkipped));
    let failed: Vec<_> = result.errors.iter().map(|error| error.node_id.as_str()).collect();
    assert_eq!(failed, ["bad", "alone"]);
    assert!(!result.cost_exact, "a failed request may have billed");
    let skipped = events.iter().find(|event| event["type"] == "node-skipped" && event["nodeId"] == "bad").unwrap();
    assert_eq!((&skipped["reason"], &skipped["code"]), (&json!("error"), &json!("http")));
}

#[test]
fn a_tolerated_failure_is_not_why_the_run_failed() {
    let provider = Provider::start(|request| {
        Reply::status(if request.body["model"] == "bad" { 500 } else { 401 })
    });
    let nodes = [llm("bad", json!({ "onError": "skip" })), llm("fatal", json!({}))];
    let failure = provider.workflow(graph(&nodes, &[])).run(RunOptions::new()).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::Auth));
    assert_eq!(failure.result.unwrap().errors[0].node_id, "bad");
}

#[test]
fn limits_stop_a_step_or_the_whole_run() {
    let provider = Provider::start(slow(500, 3_000));
    let nodes = [llm("slow", json!({ "timeoutMs": 100 })), llm("good", json!({}))];
    let start = Instant::now();
    let failure = provider.workflow(graph(&nodes, &[])).run(RunOptions::new()).unwrap_err();
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!(failure.code, Some(ErrorCode::Timeout));
    let result = failure.result.unwrap();
    assert_eq!(result.nodes["slow"].error.as_deref(), Some("node timed out after 100ms"));
    assert_eq!(result.outputs["good"], "good");
    assert_eq!((result.cost_usd, result.cost_exact), (0.01, false));

    // Skipping failures does not hide that the run was stopped.
    let nodes = [llm("slow", json!({ "onError": "skip" })), node("after", "join", json!({}))];
    let workflow = provider.workflow(graph(&nodes, &["slow.text > after.a"]));
    let failure = workflow.run(RunOptions::new().timeout(Duration::from_millis(100))).unwrap_err();
    assert_eq!(failure.message, "run timed out after 100ms");
    assert_eq!(failure.code, Some(ErrorCode::Timeout));
    assert_eq!(failure.result.unwrap().nodes["slow"].status, Status::Error);
}

#[test]
fn a_cancelled_run_keeps_what_it_finished_and_starts_nothing_else() {
    let provider = Provider::start(slow(500, 3_000));
    let nodes = [llm("good", json!({})), llm("slow", json!({})), llm("later", json!({}))];
    let token = CancelToken::new();
    let (cancel, finished) = (token.clone(), AtomicUsize::new(0));
    let options = RunOptions::new().cancel(&token).on_progress(move |progress| {
        if progress.event.kind() == "node-done" && finished.fetch_add(1, Ordering::Relaxed) == 0 {
            cancel.cancel();
        }
    });
    let start = Instant::now();
    let failure = provider.workflow(graph(&nodes, &["slow.text > later.prompt"])).run(options).unwrap_err();
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!((failure.message.as_str(), failure.code), ("run cancelled", Some(ErrorCode::Cancelled)));
    let result = failure.result.unwrap();
    assert_eq!(result.outputs["good"], "good");
    assert_eq!(result.cost_usd, 0.01);
    assert!(provider.requests().iter().all(|request| request.body["model"] != "later"));
}

#[test]
fn no_more_steps_than_allowed_run_at_once() {
    let busy = Arc::new((AtomicUsize::new(0), AtomicUsize::new(0)));
    let counters = busy.clone();
    let provider = Provider::start(move |_| {
        let now = counters.0.fetch_add(1, Ordering::SeqCst) + 1;
        counters.1.fetch_max(now, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(40));
        counters.0.fetch_sub(1, Ordering::SeqCst);
        chat("ok", 0.01)
    });
    let nodes: Vec<_> = (0..40).map(|i| llm(&format!("n{i}"), json!({}))).collect();
    let workflow = provider.workflow(graph(&nodes, &[]));
    let result = workflow.run(RunOptions::new().max_concurrency(3)).unwrap();
    assert_eq!(busy.1.swap(0, Ordering::SeqCst), 3);
    assert!((result.cost_usd - 0.4).abs() < 1e-9);
    workflow.run(RunOptions::new()).unwrap();
    let most = busy.1.load(Ordering::SeqCst);
    assert!((4..=32).contains(&most), "{most} at once");
}

#[test]
fn errors_follow_the_graph_and_the_message_names_the_cause() {
    // The first step fails last, and is still listed first.
    let provider = Provider::start(|request| {
        let first = request.body["model"] == "a";
        Reply { status: 500, body: json!("boom"), delay: Duration::from_millis(if first { 150 } else { 0 }), ..Reply::default() }
    });
    let nodes = [llm("a", json!({})), llm("b", json!({})), node("end", "join", json!({}))];
    let failure = provider.workflow(graph(&nodes, &["b.text > end.a"])).run(RunOptions::new()).unwrap_err();
    let result = failure.result.as_ref().unwrap();
    assert_eq!(result.errors.iter().map(|e| e.node_id.as_str()).collect::<Vec<_>>(), ["a", "b", "end"]);
    assert_eq!(result.nodes["end"].error.as_deref(), Some("upstream failed: LLM"));
    assert_eq!(result.nodes["end"].code, Some(ErrorCode::UpstreamFailed));
    assert_eq!(failure.code, Some(ErrorCode::Http));
    assert!(failure.message.contains("(root cause — \"LLM\": 500"), "{failure}");
}

#[test]
fn the_cost_is_exact_only_when_every_price_is_known() {
    let run = |status: u16, body: Value| {
        let body = Mutex::new(body);
        let provider = Provider::start(move |_| Reply { status, body: body.lock().unwrap().clone(), delay: Duration::ZERO, ..Reply::default() });
        let outcome = provider.workflow(graph(&[llm("n", json!({}))], &[])).run(RunOptions::new());
        let result = outcome.unwrap_or_else(|failure| *failure.result.unwrap());
        (result.nodes["n"].cost, result.cost_exact)
    };
    assert_eq!(run(200, chat("ok", 0.0)), (Some(0.0), true));
    assert_eq!(run(200, json!({ "choices": [{ "message": { "content": "ok" } }] })), (None, false));
    // Paid, and then nothing usable: the price still counts.
    assert_eq!(run(200, json!({ "choices": [], "cost": 0.07 })), (Some(0.07), true));
    assert_eq!(run(500, json!({})), (None, false));
    assert_eq!(run(401, json!({})), (None, true));
    assert_eq!(run(402, json!({})), (None, true));
}

#[test]
fn a_pick_that_half_fails_keeps_the_price_of_the_other_half() {
    let answers = AtomicUsize::new(0);
    let provider = Provider::start(move |_| match answers.fetch_add(1, Ordering::SeqCst) {
        0 => Reply::from(json!({
            "answers": { "answer": { "type": "choice", "probabilities": { "image_1": 0.7, "image_2": 0.3 } } },
            "usage": { "cost": 0.03 }
        })),
        _ => Reply { status: 500, body: json!({}), delay: Duration::from_millis(100), ..Reply::default() },
    });
    let pixel = nanoodle::media_from_file("tests/fixtures/media/pixel.png").unwrap();
    let picture = |id: &str| node(id, "upload", json!({ "image": pixel.url() }));
    let nodes = [picture("x"), picture("y"), node("pick", "decide", json!({ "model": "pplx-decider", "question": "which?" }))];
    let workflow = provider.workflow(graph(&nodes, &["x.image > pick.img1", "y.image > pick.img2"]));
    let failure = workflow.run(RunOptions::new()).unwrap_err();
    let result = failure.result.unwrap_or_else(|| panic!("{}", failure.message));
    assert_eq!((result.nodes["pick"].cost, result.cost_exact), (Some(0.03), false));
}

#[test]
fn the_balance_is_the_last_one_that_the_provider_told() {
    let polls = Arc::new(AtomicUsize::new(0));
    let seen = polls.clone();
    let provider = Provider::start(move |request| match request.path.as_str() {
        "/api/generate-video" => json!({ "runId": "job-1", "cost": 0.3, "remainingBalance": 9.0 }).into(),
        "/api/v1/chat/completions" => {
            // The film has been ordered by now, and is not done yet.
            while seen.load(Ordering::SeqCst) == 0 {
                std::thread::sleep(Duration::from_millis(5));
            }
            let mut answer = chat("hi", 0.01);
            answer["remainingBalance"] = json!(8.5);
            answer.into()
        }
        _ => {
            seen.fetch_add(1, Ordering::SeqCst);
            let film = json!({ "video": { "url": "https://files.example.test/a.mp4" } });
            Reply { delay: Duration::from_millis(300), ..json!({ "data": { "status": "COMPLETED", "output": film } }).into() }
        }
    });
    let nodes = [node("v", "tvideo", json!({ "model": "m", "prompt": "p" })), llm("m", json!({}))];
    let result = provider.workflow(graph(&nodes, &[])).run(RunOptions::new()).unwrap();
    assert_eq!((result.remaining_balance, polls.load(Ordering::SeqCst)), (Some(8.5), 1));
}

/// The least of three tries, because the machine may be busy.
fn time(mut work: impl FnMut()) -> f64 {
    (0..3).map(|_| {
        let start = Instant::now();
        work();
        start.elapsed().as_secs_f64()
    }).fold(f64::INFINITY, f64::min)
}

#[test]
fn time_grows_with_the_graph_not_with_its_square() {
    let provider = Provider::echo();
    let run = |workflow: &nanoodle::Workflow| {
        workflow.run(RunOptions::new()).unwrap();
        workflow.inputs();
        workflow.outputs();
        workflow.settings();
    };
    let chain = |length: usize| {
        let nodes: Vec<_> = (0..length).map(|i| node(&format!("n{i}"), if i == 0 { "text" } else { "join" }, json!({ "text": "x" }))).collect();
        let wires: Vec<_> = (1..length).map(|i| format!("n{}.text > n{i}.a", i - 1)).collect();
        provider.workflow(graph(&nodes, &wires.iter().map(String::as_str).collect::<Vec<_>>()))
    };
    let (small, large) = (chain(1_000), chain(8_000));
    let ratio = time(|| run(&large)) / time(|| run(&small));
    // 8 when linear and 64 when quadratic.
    assert!(ratio < 28.0, "8 times the steps took {ratio:.1} times as long");
}
