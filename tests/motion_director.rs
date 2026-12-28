//! One request for a plan edit. All answers and prices come from a loopback
//! server, including failures that follow a billed answer.

mod common;

use common::{chat, graph, node, Provider, Reply};
use nanoodle::{ErrorCode, RunOptions};
use serde_json::{json, Value};

const EDIT: &str = "--- a/motion.json\n+++ b/motion.json\n@@ -2 +2 @@\n-  \"path\": \"drift\",\n+  \"path\": \"orbit\",";

fn director() -> Value {
    node("d", "motiondirector", json!({
        "model": " google/gemini-demo ", "prompt": " Circle the pond. ",
        "plan": { "tilt": -2.5, "x": 62 }, "temperature": 1, "maxTokens": 50,
    }))
}

#[test]
fn a_single_request_edits_the_plan_in_canonical_order() {
    let provider = Provider::start(|_| chat(EDIT, 0.03));
    let workflow = provider.workflow(graph(&[director()], &[]));
    let result = workflow.run(RunOptions::new()).unwrap();
    assert_eq!((result.cost_usd, result.cost_exact), (0.03, true));
    let requests = provider.requests();
    assert_eq!(requests.len(), 1);
    let body = &requests[0].body;
    assert_eq!(body["model"], "google/gemini-demo");
    assert_eq!(body["temperature"], 0);
    assert_eq!(body.as_object().unwrap().len(), 3);
    let system = body["messages"][0]["content"].as_str().unwrap();
    let after = result.outputs["d"].as_str().unwrap();
    let before = after.replace("orbit", "drift");
    assert_eq!(body["messages"][1]["content"], format!("{system}\nCircle the pond.\nFile: motion.json\nContent:\n{before}"));
    assert!(after.starts_with("{\n  \"path\": \"orbit\",\n  \"x\": 62,"));
    assert!(after.contains("\"tilt\": -2.5,"));
    assert!(after.ends_with("\"points\": []\n}"));
}

#[test]
fn a_bad_edit_keeps_its_price_and_has_no_repair_request() {
    for answer in [String::from("no change"), EDIT.replace("orbit", "wrong"), EDIT.replace("orbit", "drift")] {
        let provider = Provider::start(move |_| chat(&answer, 0.07));
        let failure = provider.workflow(graph(&[director()], &[])).run(RunOptions::new()).unwrap_err();
        assert_eq!(failure.code, Some(ErrorCode::EmptyResult));
        let result = failure.result.unwrap();
        assert_eq!((result.cost_usd, result.cost_exact), (0.07, true));
        assert!(result.outputs.is_empty());
        assert_eq!(provider.requests().len(), 1);
    }
}

#[test]
fn a_refused_request_keeps_the_provider_error() {
    let provider = Provider::start(|_| Reply::status(401));
    let failure = provider.workflow(graph(&[director()], &[])).run(RunOptions::new()).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::Auth));
    assert_eq!(provider.requests().len(), 1);
}

#[test]
fn known_bad_inputs_and_motion_wires_prevent_every_request() {
    let provider = Provider::echo();
    for (port, value, code) in [
        ("plan", "{ \"cycles\": 4.5 }", ErrorCode::InvalidSetting),
        ("model", "idBLob:file", ErrorCode::InvalidSetting),
        ("prompt", "moveDaTA:image/png;base64,AA==", ErrorCode::InvalidInput),
    ] {
        let nodes = [
            node("first", "llm", json!({ "model": "m", "prompt": "test" })),
            node("source", "text", json!({ "text": value })), director(),
        ];
        let workflow = provider.workflow(graph(&nodes, &[&format!("source.text > d.{port}")]));
        let failure = workflow.run(RunOptions::new()).unwrap_err();
        assert_eq!(failure.code, Some(code), "{failure}");
        assert!(failure.result.is_none());
    }
    let picture = node("pic", "upload", json!({ "image": "data:image/png;base64,iVBORw0KGgo=" }));
    let workflow = provider.workflow(graph(&[picture, director()], &["pic.image > d.prompt"]));
    assert_eq!(workflow.run(RunOptions::new()).unwrap_err().code, Some(ErrorCode::InvalidTargetPort));
    assert!(provider.requests().is_empty());
}
