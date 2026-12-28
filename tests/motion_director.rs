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
        let workflow = provider.workflow(graph(&[transition_director("d", "")], &[]));
        let result = workflow.run(RunOptions::new().setting("d.target", format!(" {} ", target.to_uppercase()))).unwrap();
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
fn only_an_omitted_target_defaults_to_animate_2d() {
    let provider = Provider::echo();
    let omitted = provider.workflow(graph(&[director()], &[]));
    assert_eq!(omitted.find_setting("d.target").unwrap().default, Some(json!("animate2d")));
    for target in [
        json!(null), json!(""), json!(" \t\u{feff} "), json!([]), json!(["inktransition"]),
        json!({"name":"animate2d"}), json!(false), json!(0), json!("particles"),
    ] {
        let mut saved = director();
        saved["fields"]["target"] = target.clone();
        let workflow = provider.workflow(graph(&[saved], &[]));
        assert_eq!(workflow.find_setting("d.target").unwrap().default.as_ref(), Some(&target));
        for (candidate, options) in [
            (&workflow, RunOptions::new()),
            (&workflow, RunOptions::new().setting("d.target", target.clone())),
            (&omitted, RunOptions::new().setting("d.target", target.clone())),
        ] {
            let failure = candidate.run(options).unwrap_err();
            assert_eq!(failure.code, Some(ErrorCode::InvalidSetting), "{target}: {failure}");
            assert!(failure.message.contains("Choose Animate 2D, Particle morph or Ink transition."));
            assert_eq!(failure.node_id.as_deref(), Some("d"));
            assert!(failure.result.is_none());
        }
    }
    assert!(provider.requests().is_empty());
}

#[test]
fn a_bad_target_is_known_before_even_an_upstream_request() {
    let provider = Provider::echo();
    for wire in ["first.text > d.prompt", "first.text > d.runIf", "first.text > d.plan", "d.text > first.plan"] {
        let first = transition_director("first", "animate2d");
        for (stored, options) in [("  ", RunOptions::new()), ("animate2d", RunOptions::new().setting("d.target", Value::Null))] {
            let mut bad = transition_director("d", stored);
            if !wire.ends_with("runIf") {
                bad["fields"]["onError"] = "skip".into();
            }
            let workflow = provider.workflow(graph(&[first.clone(), bad], &[wire]));
            let failure = workflow.run(options).unwrap_err();
            assert_eq!(failure.code, Some(ErrorCode::InvalidSetting), "{wire}: {failure}");
            assert_eq!(failure.node_id.as_deref(), Some("d"));
            assert!(failure.result.is_none());
        }
    }
    assert!(provider.requests().is_empty());
}

#[test]
fn saved_target_uses_the_same_select_spelling_as_an_override() {
    let provider = Provider::start(|_| chat(EDIT, 0.0));
    let workflow = provider.workflow(graph(&[transition_director("d", "  Animate2D  ")], &[]));
    let result = workflow.run(RunOptions::new()).unwrap();
    assert!(result.outputs["d"].as_str().unwrap().contains("orbit"));
    assert_eq!(provider.requests().len(), 1);
}

/// Stop before tools or requests even when the film passes preflight.
fn stop_after_film() -> Value {
    node("stop", "particles", json!({"aspect":"invalid"}))
}

#[test]
fn a_director_into_an_active_scalar_fails_as_its_json_text_would() {
    let provider = Provider::echo();
    let end = node("end", "upload", json!({"optional":true, "image":common::noise(12, 12, 255)}));
    for (ty, fields, controls) in [
        ("animate2d", json!({"effect":"stars"}), "path size travel duration aspect backdrop color density cycles seed"),
        ("particles", json!({}), "duration aspect density cycles seed"),
        ("particlemorph", json!({}), "aspect mode backdrop color fit scatter duration hold playback seed"),
        ("inktransition", json!({}), "aspect color fit detail direction duration hold playback seed"),
    ] {
        for port in controls.split_whitespace() {
            let diagnostic = |source: &str| {
                let wire = format!("{source}.text > film.{port}");
                let mut links = vec![wire.as_str()];
                if ty == "particlemorph" && port == "fit" {
                    links.push("end.image > film.image2");
                }
                let workflow = provider.workflow(graph(&[
                    director(), node("json", "text", json!({"text":"{\"path\":\"orbit\"}"})), end.clone(),
                    node("film", ty, fields.clone()), stop_after_film(),
                ], &links));
                let failure = workflow.run(RunOptions::new()).unwrap_err();
                assert_eq!(failure.code, Some(ErrorCode::InvalidSetting), "{ty}.{port}: {failure}");
                assert_eq!(failure.node_id.as_deref(), Some("film"), "{ty}.{port}: {failure}");
                assert!(failure.result.is_none());
                failure.message
            };
            assert_eq!(diagnostic("d"), diagnostic("json"), "{ty}.{port}");
        }
    }
    assert!(provider.requests().is_empty());
}

#[test]
fn a_director_control_can_be_overridden_or_inactive() {
    let provider = Provider::echo();
    for (ty, port, fields, other) in [
        ("animate2d", "path", json!({"plan":" Orbit "}), ""),
        ("animate2d", "size", json!({"plan":{"size":50}}), ""),
        ("animate2d", "travel", json!({}), "write.text > film.plan"),
        ("animate2d", "seed", json!({"effect":"none"}), ""),
        ("animate2d", "density", json!({"effect":"plan"}), "write.text > film.plan"),
        ("animate2d", "cycles", json!({"effect":"stars"}), "write.text > film.effect"),
        ("particlemorph", "fit", json!({}), ""),
        ("particlemorph", "fit", json!({}), "blank.image > film.image2"),
        ("particlemorph", "fit", json!({}), "game.image > film.image2"),
        ("particlemorph", "scatter", json!({"plan":{"scatter":0}}), ""),
        ("inktransition", "hold", json!({}), "write.text > film.plan"),
    ] {
        let wire = format!("d.text > film.{port}");
        let mut links = vec![wire.as_str()];
        if !other.is_empty() { links.push(other); }
        let workflow = provider.workflow(graph(&[
            director(), node("write", "llm", json!({"model":"demo", "prompt":"write"})),
            node("blank", "upload", json!({"optional":true})),
            node("game", "game", json!({"model":"demo", "prompt":"draw"})),
            node("film", ty, fields), stop_after_film(),
        ], &links));
        let failure = workflow.run(RunOptions::new()).unwrap_err();
        assert_eq!(failure.node_id.as_deref(), Some("stop"), "{ty}.{port} {other}: {failure}");
        assert!(failure.result.is_none());
    }
    assert!(provider.requests().is_empty());
}

#[test]
fn an_optional_end_upload_can_receive_a_picture_on_a_wire() {
    let provider = Provider::echo();
    for (source, refused) in [
        (node("u", "text", json!({"text":common::noise(12, 12, 255)})), "film"),
        (node("u", "llm", json!({"model":"demo", "prompt":"image URL"})), "stop"),
    ] {
        let workflow = provider.workflow(graph(&[
            director(), source, node("end", "upload", json!({"optional":true})),
            node("film", "particlemorph", json!({})), stop_after_film(),
        ], &["u.text > end.image", "end.image > film.image2", "d.text > film.fit"]));
        let failure = workflow.run(RunOptions::new()).unwrap_err();
        assert_eq!(failure.node_id.as_deref(), Some(refused), "{failure}");
        assert!(failure.result.is_none());
    }
    assert!(provider.requests().is_empty());
}
