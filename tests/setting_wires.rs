//! Text wires into settings: what the shared cases (run/setting-texts,
//! run/setting-wires) cannot show.

mod common;

use common::{chat, graph, node, Provider, Reply, Request};
use nanoodle::{CancelToken, ErrorCode, RunOptions, Workflow};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const LIST: &str = "GET /api/v1/image-models";
const PICTURE: &str = "POST /v1/images/generations";

fn models() -> Value {
    json!({ "data": [{ "id": "pixels", "supported_parameters": { "resolutions": ["1024x1024", "768x1024"], "quality": ["low", "high"] } }] })
}

/// A picture step with a Text step, or with a chat model, in its settings.
fn picture(source: &str, text: &str, ports: &[&str]) -> Value {
    let nodes = [node("t", source, json!({ "text": text, "model": "m", "prompt": "p" })), node("n", "image", json!({ "model": "pixels", "prompt": "p" }))];
    let wires: Vec<String> = ports.iter().map(|port| format!("t.text > n.{port}")).collect();
    graph(&nodes, &wires.iter().map(String::as_str).collect::<Vec<_>>())
}

fn answer(request: &Request) -> Reply {
    match request.route().as_str() {
        LIST => models().into(),
        PICTURE => json!({ "data": [{ "b64_json": "iVBORw0KGgo=" }], "cost": 0.01 }).into(),
        _ => chat("no size", 0.01).into(),
    }
}

#[test]
fn temperature_limits_follow_the_final_model_without_changing_the_workflow() {
    let provider = Provider::echo();
    let catalog = json!({ "chat": [{ "id": "cool", "reasoning_efforts": ["medium"],
        "sampling_parameters": { "status": "declared", "scope": "automatic_routes", "supported_parameters": ["temperature"],
            "constraints": { "temperature": { "minimum": 0.1, "maximum": 0.5 } } }
    }] });
    let load = |graph| {
        let mut ctx = provider.ctx();
        ctx.catalog = Some(catalog.clone());
        provider.workflow(graph).with_ctx(ctx)
    };
    let nodes = [
        node("m", "text", json!({ "text": "cool" })),
        node("n", "llm", json!({ "model": "wide", "prompt": "n", "temperature": 1.5, "reasoningEffort": "high" })),
    ];
    let workflow = load(graph(&nodes, &["m.text > n.model"]));
    let first = workflow.run(RunOptions::new()).unwrap();
    let warnings: Vec<_> = first.warnings.iter().map(|w| (w.code, w.message.split_whitespace().next().unwrap())).collect();
    assert_eq!(warnings, [(Some(ErrorCode::SettingDropped), "reasoningEffort"), (Some(ErrorCode::SettingDropped), "temperature")]);
    let next = workflow.run(RunOptions::new().input("m", "wide")).unwrap();
    assert!(next.warnings.is_empty());
    let requests = provider.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].body["temperature"], 0.5);
    assert!(requests[0].body.get("reasoning_effort").is_none());
    assert_eq!(requests[1].body["temperature"], 1.5);
    assert_eq!(requests[1].body["reasoning_effort"], "high");

    let nodes = [node("t", "text", json!({ "text": "warm" })), node("n", "llm", json!({ "model": "cool", "prompt": "n" }))];
    let wired = load(graph(&nodes, &["t.text > n.temperature"]));
    let bad = wired.run(RunOptions::new()).unwrap_err();
    assert_eq!(bad.code, Some(ErrorCode::InvalidSetting));
    assert!(bad.message.contains("from 0.1 to 0.5"), "{}", bad.message);
    assert_eq!(provider.requests().len(), 2);
}

#[test]
fn the_list_of_models_is_asked_for_without_the_key_and_again_by_the_next_run() {
    let provider = Provider::start(answer);
    let workflow = provider.workflow(graph(
        &[node("t", "text", json!({ "text": "high" })), node("n", "image", json!({ "model": "pixels", "prompt": "p" }))], &[],
    ));
    workflow.run(RunOptions::new()).unwrap();
    assert_eq!(provider.routes(), [PICTURE], "without such a wire nothing is asked");

    let mut wired = picture("text", "high", &[]);
    wired["links"] = json!([{ "from": { "node": "t", "port": "text" }, "to": { "node": "n", "port": "modelOpts.quality" } }]);
    let workflow = provider.workflow(wired);
    assert!(!workflow.outputs().is_empty() && !workflow.settings().is_empty());
    assert_eq!(provider.requests().len(), 1, "loading asks for nothing");
    workflow.run(RunOptions::new()).unwrap();
    workflow.run(RunOptions::new()).unwrap();
    assert_eq!(provider.routes()[1..], [LIST, PICTURE, LIST, PICTURE]);
    for request in &provider.requests()[1..] {
        let has_key = request.headers.iter().any(|(_, value)| value.contains("test-key"));
        assert_eq!(has_key, request.method == "POST");
        assert!(request.method == "GET" || request.body["quality"] == "high");
    }
}

#[test]
fn saved_choices_share_a_public_list_and_honor_rows_the_caller_already_has() {
    let provider = Provider::start(|request| match request.route().as_str() {
        LIST => json!({"data":[
            {"id":"known","supported_parameters":{"aspect_ratio":["1:1","16:9"]}},
            {"id":"portrait","supported_parameters":{"aspect_ratio":["1:1","3:4"]}}
        ]}).into(),
        _ => answer(request),
    });
    let mut ctx = provider.ctx();
    ctx.catalog = Some(json!({"image":[{"id":"known","supported_parameters":{"aspect_ratio":["1:1","9:16"]}}]}));
    let picture = |id: &str, model: &str, aspect: &str| node(id, "image", json!({"model":model,"prompt":id,"aspect":aspect}));
    let workflow = provider.workflow(graph(&[
        picture("a", "known", "9:16"), picture("b", "portrait", "3:4"), picture("c", "portrait", "3:4"),
    ], &[])).with_ctx(ctx);
    assert!(provider.requests().is_empty());
    let result = workflow.run(RunOptions::new()).unwrap();
    assert!(result.warnings.is_empty(), "{:?}", result.warnings);
    assert_eq!(provider.routes(), [LIST, PICTURE, PICTURE, PICTURE]);
    let requests = provider.requests();
    assert!(!requests[0].headers.iter().any(|(_, value)| value.contains("test-key")));
    for request in &requests[1..] {
        assert_eq!(request.body["aspect_ratio"], if request.body["model"] == "known" { "9:16" } else { "3:4" });
    }
}

#[test]
fn a_run_that_is_stopped_while_it_waits_for_the_list_sends_nothing_more() {
    let provider = Provider::start(|request| Reply { delay: Duration::from_secs(3), ..answer(request) });
    let workflow = provider.workflow(picture("text", "1:1", &["size"]));
    let cancel = CancelToken::new();
    let stopper = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        stopper.cancel();
    });
    let start = Instant::now();
    let failure = workflow.run(RunOptions::new().cancel(&cancel)).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::Cancelled));
    let failure = workflow.run(RunOptions::new().timeout(Duration::from_millis(300))).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::Timeout));
    assert!(start.elapsed() < Duration::from_millis(2500), "{:?}", start.elapsed());
    assert_eq!(provider.routes(), [LIST, LIST]);
}

#[test]
fn a_list_that_does_not_come_refuses_the_wire_before_anything_is_paid() {
    type Answer = fn() -> Reply;
    let answers: [Answer; 8] = [
        || Reply::status(404), || Reply::file("text/html", "<html>"), || json!({ "data": 5 }).into(), || json!([5, null]).into(),
        || Reply::file("application/json", "[".repeat(100_000)), || Reply::file("application/json", "[NaN]"),
        || Reply::redirect(302, "http://127.0.0.1:9/elsewhere"), || Reply { drop: true, ..Reply::default() },
    ];
    for (place, answer) in answers.into_iter().enumerate() {
        let provider = Provider::start(move |_| answer());
        let failure = provider.workflow(picture("text", "1:1", &["size"])).run(RunOptions::new()).unwrap_err();
        assert_eq!(failure.code, Some(ErrorCode::InvalidSetting));
        assert!(failure.message.contains("are not known"), "{failure}");
        assert!(provider.requests().iter().all(|request| request.method == "GET"));
        assert!(place > 5 || provider.requests().len() == 1, "an answer that is no list is not asked for again");
    }
}

/// JavaScript keeps half of an emoji in a text. A Rust text shows U+FFFD.
#[test]
fn a_text_cut_in_an_emoji_is_shown_with_a_replacement_character() {
    let provider = Provider::start(|request| match request.route().as_str() {
        LIST => models().into(),
        "GET /api/v1/audio-models" => json!([]).into(),
        _ => Reply::file("audio/mpeg", "ID3"),
    });
    let run = |graph: Value| {
        let graph = graph.to_string().replace("CUT", r"\ud83d");
        Workflow::from_json(&graph).unwrap().with_ctx(provider.ctx()).run(RunOptions::new())
    };
    let refused = run(picture("text", "cut CUT", &["size"])).unwrap_err();
    assert!(refused.message.contains("“cut \u{fffd}”"), "{refused}");
    let speech = run(graph(&[node("s", "tts", json!({ "model": "m", "prompt": "p", "language": "cut CUT" }))], &[])).unwrap();
    assert!(speech.warnings[0].message.contains("cut \u{fffd}"), "{:?}", speech.warnings);
}

#[test]
fn a_wired_time_limit_is_read_after_the_other_settings() {
    for ports in [["size", "timeoutMs"], ["timeoutMs", "size"]] {
        let provider = Provider::start(answer);
        let failure = provider.workflow(picture("llm", "", &ports)).run(RunOptions::new()).unwrap_err();
        assert_eq!(failure.code, Some(ErrorCode::InvalidSetting), "{failure}");
    }
}
