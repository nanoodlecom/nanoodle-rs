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
