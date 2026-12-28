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

fn transition_director(id: &str, target: &str) -> Value {
    node(id, "motiondirector", json!({"target":target, "model":"demo", "prompt":"Change the movement."}))
}

#[test]
fn the_selected_animation_determines_the_file_and_the_instructions() {
    for (target, instructions, line, old, new, expected) in [
        ("particlemorph", "Particle morph.", 2, "\"scatter\": 83", "\"scatter\": 38",
            json!({"scatter":38, "duration":8, "playback":"loop", "hold":10, "seed":1})),
        ("inktransition", "Ink transition.", 3, "\"direction\": \"right\"", "\"direction\": \"center\"",
            json!({"detail":74, "direction":"center", "duration":8, "playback":"loop", "hold":6, "seed":42})),
    ] {
        let edit = format!("--- a/motion.json\n+++ b/motion.json\n@@ -{line} +{line} @@\n-  {old},\n+  {new},");
        let provider = Provider::start(move |_| chat(&edit, 0.02));
        let workflow = provider.workflow(graph(&[transition_director("d", "animate2d")], &[]));
        let result = workflow.run(RunOptions::new().setting("d.target", target.to_uppercase())).unwrap();
        let requests = provider.requests();
        assert_eq!(requests.len(), 1);
        let system = requests[0].body["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains(instructions) && !system.contains("path is drift"));
        let after = result.outputs["d"].as_str().unwrap();
        assert_eq!(after, serde_json::to_string_pretty(&expected).unwrap());
        let before = after.replace(new, old);
        assert_eq!(requests[0].body["messages"][1]["content"], format!("Change the movement.\nFile: motion.json\nContent:\n{before}"));
        assert_eq!((result.cost_usd, result.cost_exact), (0.02, true));
    }
}

#[test]
fn directors_must_agree_with_the_receiving_step_after_overrides() {
    let provider = Provider::echo();
    let first = transition_director("d", "particlemorph");
    let second = transition_director("next", "particlemorph");
    let pair = provider.workflow(graph(&[first.clone(), second], &["d.text > next.plan"]));
    for key in ["d.target", "next.target"] {
        let failure = pair.run(RunOptions::new().setting(key, "inktransition")).unwrap_err();
        assert_eq!(failure.code, Some(ErrorCode::InvalidSetting));
        assert_eq!(failure.node_id.as_deref(), Some("next"));
        assert!(failure.message.contains("matching animation"));
        assert!(failure.result.is_none());
    }
    for (ty, port, code) in [
        ("inktransition", "plan", ErrorCode::InvalidSetting),
        ("particlemorph", "word", ErrorCode::InvalidInput),
        ("particles", "effect", ErrorCode::InvalidInput),
        ("animate2d", "layout", ErrorCode::InvalidInput),
        ("inktransition", "image2", ErrorCode::InvalidTargetPort),
        ("motiondirector", "target", ErrorCode::UnsupportedTargetPort),
    ] {
        let workflow = provider.workflow(graph(&[first.clone(), node("next", ty, json!({}))], &[&format!("d.text > next.{port}")]));
        let failure = workflow.run(RunOptions::new()).unwrap_err();
        assert_eq!(failure.code, Some(code), "{ty}.{port}: {failure}");
        assert!(failure.result.is_none());
    }
    assert!(provider.requests().is_empty());
}

#[test]
fn a_particle_morph_offers_an_end_word_if_the_end_picture_can_be_absent() {
    let provider = Provider::echo();
    for optional in [false, true] {
        let picture = node("end", "upload", json!({"optional":optional}));
        let film = node("film", "particlemorph", json!({"plan":{"hold":7}}));
        let workflow = provider.workflow(graph(&[picture, film], &["end.image > film.image2"]));
        assert_eq!(workflow.find_setting("film.word").is_ok(), optional);
        assert_eq!(workflow.find_setting("film.plan").unwrap().default, Some(json!("{\"hold\":7}")));
    }
    assert!(provider.requests().is_empty());
}

#[test]
fn a_conditional_director_is_checked_when_its_plan_arrives() {
    // A skipped step could deliver nothing. When it succeeds, the next
    // director must reject the wrong plan without sending another request.
    let provider = Provider::start(|_| chat(EDIT, 0.03));
    let mut first = transition_director("d", "inktransition");
    first["fields"]["onError"] = "skip".into();
    let second = transition_director("next", "inktransition");
    let pair = provider.workflow(graph(&[first, second], &["d.text > next.plan"]));
    let failure = pair.run(RunOptions::new().setting("d.target", "animate2d")).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::InvalidSetting), "{failure}");
    let result = failure.result.unwrap();
    assert_eq!(result.nodes["next"].code, Some(ErrorCode::InvalidSetting));
    assert!(result.nodes["next"].error.as_deref().unwrap().contains("matching animation"));
    assert_eq!(result.cost_usd, 0.03);
    assert_eq!(provider.requests().len(), 1);
}

#[test]
fn a_saved_list_does_not_select_an_animation_by_implicit_conversion() {
    let provider = Provider::echo();
    let mut director = transition_director("d", "animate2d");
    director["fields"]["target"] = json!(["inktransition"]);
    let failure = provider.workflow(graph(&[director], &[])).run(RunOptions::new()).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::InvalidSetting));
    assert!(failure.result.is_none());
    assert!(provider.requests().is_empty());
}
