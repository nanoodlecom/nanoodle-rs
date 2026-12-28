//! A local film from a workflow. The shared cases inspect the pictures.
mod common;

use common::{chromium, graph, node, on_path, Provider};
use nanoodle::{ErrorCode, Event, RunOptions};
use serde_json::json;

/// A bad row can be outside the selected clip. Catch it before sending
/// the chat, even when the layout comes over a wire.
#[test]
fn every_row_must_fit() {
    let provider = Provider::echo();
    let layout = json!({
        "cell": [256, 512],
        "clips": {
            "walk": {"row": 0, "frames": 1, "seconds": 1},
            "wave": {"row": 15, "frames": 32, "seconds": 0.05, "loop": false}
        }
    });
    for (field, value, message) in [
        ("row", json!(16), "Check the row"),
        ("frames", json!("3"), "Check the row"),
        ("seconds", json!(0.049), "Check the row"),
        ("loop", json!(null), "Check the row"),
        ("width", json!(257), "doesn’t fit"),
        ("height", json!(513), "doesn’t fit"),
    ] {
        let mut wrong = layout.clone();
        match field {
            "width" => wrong["cell"][0] = value,
            "height" => wrong["cell"][1] = value,
            key => wrong["clips"]["wave"][key] = value,
        }
        let workflow = provider.workflow(graph(&[
            node("paid", "llm", json!({ "model": "m", "prompt": "write" })),
            node("rows", "text", json!({ "text": format!("```json\n{wrong}\n```") })),
            node("film", "animate2d", json!({ "layout": layout, "clip": "walk" })),
        ], &["rows.text > film.layout"]));
        let failure = workflow.run(RunOptions::new()).unwrap_err();
        assert_eq!(failure.code, Some(ErrorCode::InvalidSetting), "{field}: {failure}");
        assert_eq!(failure.node_id.as_deref(), Some("film"));
        assert!(failure.message.contains(message), "{field}: {failure}");
        assert!(failure.result.is_none());
        assert!(provider.requests().is_empty());
    }
}

#[test]
fn the_films_report_progress_and_cost_nothing() {
    if chromium().is_none() || on_path("ffmpeg").is_none() { return; }
    let provider = Provider::echo();
    let workflow = provider.workflow(graph(&[
        node("label", "text", json!({ "text": " Neon Rain " })),
        node("scene", "particles", json!({ "duration": 1, "effect": "bad", "seed": "0x9", "cycles": "2.0", "aspect": "1:1" })),
        node("film", "animate2d", json!({ "duration": 1, "plan": { "effect": "stars" }, "effect": "none", "seed": "bad" })),
    ], &["label.text > scene.effect"]));
    let mut drawing = Vec::new();
    let run = workflow.run(RunOptions::new().max_concurrency(1).on_progress(|progress| {
        if let Event::NodeProgress { message } = &progress.event {
            if message.starts_with("drawing… ") && message.ends_with('%') {
                drawing.push(progress.node_id.clone());
            }
        }
    })).unwrap();
    for id in ["scene", "film"] {
        assert!(run.nodes[id].out["video"].as_str().unwrap().starts_with("data:video/mp4;base64,"));
        assert!(drawing.iter().any(|step| step == id), "{id}: {drawing:?}");
    }
    assert_eq!((run.cost_usd, run.cost_exact), (0.0, true));
    assert!(provider.requests().is_empty());
}

#[test]
fn animation_controls_stay_visible_under_partial_plans() {
    let provider = Provider::echo();
    let film = node("film", "animate2d", json!({"plan":{"size":60}}));
    let saved = provider.workflow(graph(std::slice::from_ref(&film), &[]));
    for (key, default, min, max) in [("film.size", "42", 1.0, 100.0), ("film.travel", "18", 0.0, 45.0)] {
        let setting = saved.find_setting(key).unwrap();
        assert_eq!(setting.kind, nanoodle::Kind::Number);
        assert_eq!((setting.default, setting.min, setting.max), (Some(json!(default)), Some(min), Some(max)));
    }
    assert_eq!(saved.find_setting("film.path").unwrap().default, Some(json!("drift")));
    for (source, visible) in [
        (node("s", "text", json!({"text":"orbit"})), [true, true, true]),
        (node("s", "choice", json!({"options":" Drift \n ORBIT \n still "})), [false, true, true]),
        (node("s", "choice", json!({"options":"orbit\n{\"size\":65}"})), [true, true, true]),
        (node("s", "choice", json!({"options":"  "})), [true, true, true]),
        (node("s", "llm", json!({})), [true, true, true]),
        (node("s", "motiondirector", json!({})), [false, false, false]),
    ] {
        let workflow = provider.workflow(graph(&[source, film.clone()], &["s.text > film.plan"]));
        assert_eq!(["film.path", "film.size", "film.travel"].map(|key| workflow.find_setting(key).is_ok()), visible);
    }
    assert!(provider.requests().is_empty());
}

#[test]
fn check_fallback_controls_before_paying_for_a_partial_plan() {
    let provider = Provider::echo();
    for (fields, wire, problem) in [
        (json!({"size":0}), "write.text > film.plan", "Set size"),
        (json!({"path":"zigzag"}), "write.text > film.plan", "Choose drift"),
        (json!({"size":0, "travel":46}), "partial.text > film.plan", "Set travel"),
        (json!({"plan":{"travel":0}}), "bad.text > film.size", "Set size"),
        (json!({"plan":{"size":65}}), "bad.text > film.travel", "Set travel"),
    ] {
        let workflow = provider.workflow(graph(&[
            node("write", "llm", json!({"model":"demo", "prompt":"move"})),
            node("bad", "text", json!({"text":"101"})),
            node("partial", "text", json!({"text":"{\"size\":65}"})),
            node("film", "animate2d", fields),
        ], &[wire]));
        let failure = workflow.run(RunOptions::new()).unwrap_err();
        assert_eq!(failure.code, Some(ErrorCode::InvalidSetting), "{wire}: {failure}");
        assert_eq!(failure.node_id.as_deref(), Some("film"));
        assert!(failure.message.contains(problem), "{wire}: {failure}");
        assert!(failure.result.is_none());
    }
    assert!(provider.requests().is_empty());
}

#[test]
fn a_director_replaces_every_animation_control() {
    if chromium().is_none() || on_path("ffmpeg").is_none() { return; }
    let edit = "--- a/motion.json\n+++ b/motion.json\n@@ -2 +2 @@\n-  \"path\": \"drift\",\n+  \"path\": \"orbit\",";
    let provider = Provider::start(move |_| common::chat(edit, 0.0));
    let workflow = provider.workflow(graph(&[
        node("d", "motiondirector", json!({"model":"demo", "prompt":"Orbit"})),
        node("film", "animate2d", json!({"duration":1, "path":"bad", "size":-1, "travel":100})),
    ], &["d.text > film.plan"]));
    let run = workflow.run(RunOptions::new()).unwrap();
    assert!(run.nodes["film"].out["video"].as_str().unwrap().starts_with("data:video/mp4;base64,"));
    assert_eq!(provider.requests().len(), 1);
}
