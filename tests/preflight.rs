//! A run whose failure is certain is refused before anything is sent.

mod common;

use common::{graph, node, Provider};
use nanoodle::{ErrorCode, RunFailure, RunOptions};
use serde_json::{json, Value};

const PICTURE: &str = "data:image/png;base64,iVBORw0KGgo=";

/// Run next to a step that bills, and expect that it never started.
fn refusal(mut nodes: Vec<Value>, wires: &[&str], options: RunOptions) -> RunFailure {
    let provider = Provider::echo();
    nodes.insert(0, node("paid", "llm", json!({ "model": "m", "prompt": "p" })));
    let failure = provider.workflow(graph(&nodes, wires)).run(options).unwrap_err();
    assert!(failure.result.is_none(), "refused before the first step: {failure}");
    assert!(provider.requests().is_empty(), "nothing was sent: {failure}");
    failure
}

fn refused(nodes: Vec<Value>, wires: &[&str]) -> (ErrorCode, String) {
    let failure = refusal(nodes, wires, RunOptions::new());
    (failure.code.unwrap(), failure.message)
}

#[test]
fn a_step_that_cannot_work_stops_the_run() {
    let step = |ty: &str, fields: Value| node("broken", ty, fields);
    let cases: Vec<(Value, &[&str], ErrorCode)> = vec![
        (step("llm", json!({ "prompt": "p" })), &[], ErrorCode::NoModel),
        (step("choice", json!({ "options": " \n" })), &[], ErrorCode::MissingInput),
        (step("resize", json!({ "width": 8 })), &[], ErrorCode::MissingInput),
        (step("resize", json!({})), &["pic.image > broken.image"], ErrorCode::InvalidSetting),
        (step("resize", json!({ "width": 9000 })), &["pic.image > broken.image"], ErrorCode::InvalidSetting),
        (step("vframes", json!({ "stride": 0 })), &["clip.video > broken.video"], ErrorCode::InvalidSetting),
        (step("vframes", json!({ "frames": 49 })), &["clip.video > broken.video"], ErrorCode::InvalidSetting),
        (step("vframes", json!({ "frames": 0 })), &["clip.video > broken.video"], ErrorCode::InvalidSetting),
        (step("slice-3d", json!({ "frames": 65 })), &["clip.video > broken.model"], ErrorCode::InvalidSetting),
        (step("decide", json!({ "model": "m", "question": "q" })), &["paid.text > broken.branch"], ErrorCode::UnsupportedTargetPort),
        (step("join", json!({})), &["paid.text > broken.onError"], ErrorCode::UnsupportedTargetPort),
        (step("sprite-stack-render", json!({ "pitch": 91 })), &["pic.image > broken.sheet"], ErrorCode::InvalidSetting),
        (step("vlettering", json!({ "text": "I", "finish": ["a"] })), &[], ErrorCode::InvalidSetting),
        (step("tts", json!({ "model": "m", "prompt": "p", "extraJson": "[1]" })), &[], ErrorCode::InvalidSetting),
        (step("tts", json!({ "model": "m", "prompt": "p", "extraJson": [1] })), &[], ErrorCode::InvalidSetting),
        (step("decide", json!({ "model": "m", "question": "q" })), &["pic.image > broken.img1"], ErrorCode::MissingInput),
        (step("decide", json!({ "model": "m", "mode": "choose", "question": "q", "options": "a\na" })), &["paid.text > broken.text"], ErrorCode::MissingInput),
        (step("llm", json!({ "model": "m", "prompt": "p", "timeoutMs": -1 })), &[], ErrorCode::InvalidTimeout),
        (step("llm", json!({ "model": "m", "prompt": "p", "timeoutMs": false })), &[], ErrorCode::InvalidTimeout),
        (step("llm", json!({ "model": "m", "prompt": "p", "timeoutMs": [] })), &[], ErrorCode::InvalidTimeout),
        (step("join", json!({ "sep": ["a", "b"] })), &["paid.text > broken.a"], ErrorCode::InvalidInput),
        (step("mystery", json!({})), &[], ErrorCode::UnknownNodeType),
    ];
    for (broken, wires, code) in cases {
        let shown = broken.to_string();
        let pictures = [
            node("pic", "upload", json!({ "image": PICTURE })),
            node("clip", "vupload", json!({ "video": "https://example.invalid/a.mp4" })),
        ];
        let failure = refusal([vec![broken], pictures.to_vec()].concat(), wires, RunOptions::new());
        assert_eq!(failure.code, Some(code), "{shown}: {failure}");
        assert!(failure.message.contains("broken"), "names the step: {failure}");
    }
}

#[test]
fn a_blind_model_is_refused_when_the_catalog_says_so() {
    let provider = Provider::echo();
    let mut ctx = provider.ctx();
    ctx.catalog = Some(json!({ "chat": [{ "id": "blind", "capabilities": { "vision": false } }] }));
    let nodes = [
        node("pic", "upload", json!({ "image": PICTURE })),
        node("look", "llm", json!({ "model": "blind", "prompt": "what is it?" })),
    ];
    let workflow = provider.workflow(graph(&nodes, &["pic.image > look.img1"])).with_ctx(ctx);
    let failure = workflow.run(RunOptions::new()).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::UnsupportedModelInput));
    assert_eq!(failure.node_id.as_deref(), Some("look"));

    let failure = provider.workflow(graph(&[node("t", "text", json!({ "text": "x", "timeoutMs": "5s" }))], &[])).run(RunOptions::new()).unwrap_err();
    assert_eq!((failure.code, failure.node_id.as_deref()), (Some(ErrorCode::InvalidTimeout), Some("t")));
    assert!(provider.requests().is_empty());
}

#[test]
fn loops_competing_wires_and_a_missing_key_stop_the_run() {
    let join = |id: &str| node(id, "join", json!({}));
    let (code, message) = refused(vec![join("x"), join("y")], &["x.text > y.a", "y.text > x.a"]);
    assert_eq!(code, ErrorCode::Cycle);
    assert!(message.contains("Join (x), Join (y)"), "{message}");

    let text = |id: &str| node(id, "text", json!({ "text": id }));
    let (code, message) = refused(vec![text("t"), text("u"), join("x")], &["t.text > x.a", "u.text > x.a"]);
    assert_eq!(code, ErrorCode::CompetingInputWires);
    assert!(message.contains("x.a") && message.contains("t.text, u.text"), "{message}");

    let provider = Provider::echo();
    let workflow = provider.workflow(graph(&[node("n", "llm", json!({ "model": "m", "prompt": "p" }))], &[]));
    let failure = workflow.api_key("  ").run(RunOptions::new()).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::NoKey));
    assert!(provider.requests().is_empty());
}

#[test]
fn a_loop_is_also_a_warning_so_that_it_can_be_repaired() {
    let nodes = [node("x", "join", json!({})), node("y", "join", json!({}))];
    let provider = Provider::echo();
    let workflow = provider.workflow(graph(&nodes, &["x.text > y.a", "y.text > x.a"]));
    assert_eq!(workflow.warnings()[0].code, Some(ErrorCode::Cycle));
}

#[test]
fn a_step_that_may_not_run_or_may_fail_does_not_stop_the_run() {
    let provider = Provider::echo();
    let nodes = [
        node("ok", "llm", json!({ "model": "m", "prompt": "p" })),
        node("broken", "llm", json!({ "prompt": "p", "onError": "skip" })),
    ];
    let result = provider.workflow(graph(&nodes, &[])).run(RunOptions::new()).unwrap();
    assert_eq!(result.nodes["broken"].code, Some(ErrorCode::NoModel));
    assert_eq!((result.cost_usd, result.cost_exact), (0.01, true));

    // This one needs a picture, but it is behind a gate that says no.
    let nodes = [
        node("gate", "decide", json!({ "model": "d", "mode": "yesno", "gate": true, "question": "q" })),
        node("ok", "text", json!({ "text": "hi" })),
        node("behind", "resize", json!({})),
    ];
    let provider = Provider::start(|_| json!({ "answers": { "answer": { "type": "noul", "noul": 0.1 } }, "usage": { "cost": 0.001 } }));
    let result = provider.workflow(graph(&nodes, &["ok.text > gate.text", "gate.image > behind.image"])).run(RunOptions::new());
    let result = result.unwrap();
    assert_eq!(result.gated[0].node_id, "gate");
    assert_eq!(result.gated[0].skipped, ["behind"]);
    assert_eq!(result.nodes["behind"].gated_by.as_deref(), Some("gate"));
}

#[test]
fn wrong_names_and_values_are_refused() {
    let cases: Vec<(RunOptions, ErrorCode)> = vec![
        (RunOptions::new().input("Nope", "x"), ErrorCode::UnknownInput),
        (RunOptions::new().setting("broken.nope", "x"), ErrorCode::UnknownSetting),
        (RunOptions::new().setting("broken.temperature", "50px"), ErrorCode::InvalidSetting),
        (RunOptions::new().input("Topic", json!(["a", "b"])), ErrorCode::InvalidInput),
        (RunOptions::new().input("Topic", ""), ErrorCode::MissingInput),
        (RunOptions::new().setting("fixed.model", "x"), ErrorCode::Locked),
        (RunOptions::new().input("broken.prompt", "x"), ErrorCode::Wired),
        (RunOptions::new().max_concurrency(0), ErrorCode::InvalidSetting),
    ];
    for (options, code) in cases {
        let nodes = vec![
            json!({ "id": "topic", "type": "text", "name": "Topic", "fields": { "text": "" } }),
            node("broken", "llm", json!({ "model": "m" })),
            node("fixed", "llm", json!({ "model": "m", "prompt": "p", "locked": true })),
        ];
        let options = if code == ErrorCode::MissingInput { options } else { options.input("topic", "t") };
        let failure = refusal(nodes, &["topic.text > broken.prompt"], options);
        assert_eq!(failure.code, Some(code), "{failure}");
    }
}
