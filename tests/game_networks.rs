//! Local Network steps can run without Chromium or a provider key.
mod common;

use common::{graph, node, Provider};
use nanoodle::{ErrorCode, RunOptions, Workflow};
use serde_json::json;

#[test]
fn recipes_are_compact_and_stable() {
    let data = graph(&[
        node("c", "collisionnet", json!({})),
        node("e", "effectsnet", json!({"style": " bloom ", "seed": "0099"})),
        node("s", "steeringnet", json!({"style": "  ", "strength": 100.0, "seed": 0})),
    ], &[]);
    let workflow = Workflow::from_json(&data.to_string()).unwrap();
    assert!(workflow.inputs().is_empty());
    assert_eq!(workflow.find_setting("c.style").unwrap().options, ["rubber", "stone", "gel"]);
    let run = workflow.run(RunOptions::new().setting("e.strength", "0")).unwrap();
    assert_eq!((run.cost_usd, run.cost_exact), (0.0, true));
    for (id, recipe) in [
        ("c", r#"{"version":1,"kind":"collision","style":"rubber","strength":70,"seed":1}"#),
        ("e", r#"{"version":1,"kind":"effects","style":"bloom","strength":0,"seed":99}"#),
        ("s", r#"{"version":1,"kind":"steering","style":"seek","strength":100,"seed":0}"#),
    ] {
        let (port, text) = run.nodes[id].main_output().unwrap();
        assert_eq!(port, "network");
        assert_eq!(text, recipe);
    }
}

#[test]
fn text_can_control_every_setting_and_use_the_output() {
    let data = graph(&[
        node("s", "steeringnet", json!({"style": "bad", "strength": -1, "seed": false})),
        node("style", "text", json!({"text": "orbit"})),
        node("power", "text", json!({"text": " 08 "})),
        node("seed", "text", json!({"text": "9999"})),
        node("j", "join", json!({})),
    ], &["style.text > s.style", "power.text > s.strength", "seed.text > s.seed", "s.network > j.a"]);
    let workflow = Workflow::from_json(&data.to_string()).unwrap();
    assert!(workflow.find_setting("s.style").is_err());
    let run = workflow.run(RunOptions::new()).unwrap();
    assert_eq!(run.nodes["j"].out["text"], r#"{"version":1,"kind":"steering","style":"orbit","strength":8,"seed":9999}"#);
}

#[test]
fn bad_controls_are_refused_before_independent_paid_steps() {
    let provider = Provider::echo();
    let first = node("paid", "llm", json!({"model": "m", "prompt": "write one line"}));
    for (fields, reason) in [
        (json!({"style": "Stone"}), "choose rubber, stone or gel"),
        (json!({"style": []}), "choose rubber"),
        (json!({"strength": 1.5}), "strength must"),
        (json!({"strength": 101}), "strength must"),
        (json!({"seed": "1e2"}), "seed must"),
        (json!({"seed": "0x10"}), "seed must"),
        (json!({"seed": "１"}), "seed must"),
        (json!({"seed": true}), "seed must"),
        (json!({"seed": -1}), "seed must"),
    ] {
        let workflow = provider.workflow(graph(&[first.clone(), node("n", "collisionnet", fields)], &[]));
        let error = workflow.run(RunOptions::new()).unwrap_err();
        assert_eq!(error.code, Some(ErrorCode::InvalidInput), "{error}");
        assert_eq!(error.node_id.as_deref(), Some("n"));
        assert!(error.message.contains(reason), "{error}");
    }
    let known = provider.workflow(graph(&[
        first, node("n", "effectsnet", json!({})), node("t", "text", json!({"text": "1.0"})),
    ], &["t.text > n.seed"]));
    let error = known.run(RunOptions::new()).unwrap_err();
    assert_eq!(error.code, Some(ErrorCode::InvalidInput), "{error}");
    assert!(error.message.contains("Effects Network: seed must"));
    assert!(provider.requests().is_empty());
}

#[test]
fn game_accepts_only_the_matching_network_output() {
    let provider = Provider::echo();
    for (wire, reason) in [
        ("t.text > g.effects", "effects takes only the network output of Effects Network"),
        ("c.network > g.effects", "effects takes only the network output of Effects Network"),
        ("i.image > c.seed", "Connect text to this network setting."),
        ("c.network > g.trained", "trained takes only the network output of Train Network"),
        ("n.guide > g.trained3", "trained3 takes only the network output of Train Network"),
        ("n.preview > g.game", "connect the network output of Train Network to trained on Game."),
        ("n.network > g.image", "connect the network output of Train Network to trained on Game."),
        ("i.image > n.network", "network takes only the network output of Train Network"),
    ] {
        let workflow = provider.workflow(graph(&[
            node("t", "text", json!({})), node("g", "game", json!({})),
            node("i", "upload", json!({})), node("c", "collisionnet", json!({})), node("n", "trainnet", json!({})),
        ], &[wire]));
        let error = workflow.run(RunOptions::new()).unwrap_err();
        assert_eq!(error.code, Some(ErrorCode::InvalidTargetPort), "{error}");
        assert!(error.message.contains(reason), "{error}");
    }
    assert!(provider.requests().is_empty());
}

#[test]
fn trained_inputs_are_checked_before_any_paid_step() {
    let provider = Provider::echo();
    let paid = |id: &str, ty: &str| node(id, ty, json!({"model":"m","prompt":"make something"}));
    for (ty, wire) in [("game", "t.text > g.trained12"), ("trainnet", "t.text > g.network")] {
        for text in ["not a network", "{}", "   "] {
            let data = graph(&[
                paid("writer", "llm"), node("t", "text", json!({"text":text,"optional":true})), paid("g", ty),
            ], &[wire]);
            let error = provider.workflow(data).run(RunOptions::new()).unwrap_err();
            assert_eq!(error.code, Some(ErrorCode::InvalidInput), "{ty} {text:?}: {error}");
            assert_eq!(error.node_id.as_deref(), Some("g"));
            assert!(error.message.contains("not a network from Train Network"), "{error}");
            assert!(error.result.is_none());
        }
    }
    // No network needs to be trained to know that five occupied ports are too many.
    let data = graph(&[paid("writer", "llm"), paid("n", "trainnet"), paid("g", "game")], &[
        "n.network > g.trained", "n.network > g.trained2", "n.network > g.trained3",
        "n.network > g.trained4", "n.network > g.trained77",
    ]);
    let error = provider.workflow(data).run(RunOptions::new()).unwrap_err();
    assert_eq!(error.code, Some(ErrorCode::InvalidInput), "{error}");
    assert_eq!(error.node_id.as_deref(), Some("g"));
    assert!(error.message.contains("at most 4 trained networks"), "{error}");
    assert!(error.result.is_none());
    assert!(provider.requests().is_empty());
}

#[test]
fn a_damaged_local_export_is_refused_before_training_or_writing() {
    if common::chromium().is_none() { return; }
    let provider = Provider::echo();
    let page = concat!(
        r#"<!doctype html><meta http-equiv="Content-Security-Policy" content=""><script id="nanoodle-files">window.art={};</script>"#,
        r#"<script id="nanoodle-files-networks">window.kitNetwork=(()=>{const settings={};const trained=broken;})();</script>"#,
    );
    let data = graph(&[
        node("writer", "llm", json!({"model":"m","prompt":"make a title"})),
        node("n", "trainnet", json!({"model":"m","prompt":"make waves"})),
        node("g", "game", json!({"model":"m","prompt":"add waves","game":page})),
    ], &["n.network > g.trained5"]);
    let error = provider.workflow(data).run(RunOptions::new()).unwrap_err();
    assert_eq!(error.code, Some(ErrorCode::InvalidInput), "{error}");
    assert_eq!(error.node_id.as_deref(), Some("g"));
    assert!(error.message.contains("original Game page"), "{error}");
    assert!(error.result.is_none());
    assert!(provider.requests().is_empty());
}

#[test]
fn blank_and_conditional_network_inputs_wait_for_the_run() {
    let provider = Provider::echo();
    for (ty, wire) in [("game", "t.text > g.trained"), ("trainnet", "t.text > g.network")] {
        // An optional empty Text leaves the data slot free.
        let data = graph(&[
            node("t", "text", json!({"text":"","optional":true})), node("g", ty, json!({"prompt":"make something"})),
        ], &[wire]);
        let error = provider.workflow(data).run(RunOptions::new()).unwrap_err();
        assert_eq!(error.code, Some(ErrorCode::NoModel), "{error}");

        let gated = |branch: &str| graph(&[
            node("t", "text", json!({"text":"bad network"})), node("c", "compare", json!({"op":"at least","value":"7"})),
            node("n", "text", json!({"text":"3"})), node("g", ty, json!({"model":"m","prompt":"make something"})),
        ], &[wire, "n.text > c.text", branch]);
        provider.workflow(gated("c.yes > g.runIf")).run(RunOptions::new()).unwrap();
        let error = provider.workflow(gated("c.no > g.runIf")).run(RunOptions::new()).unwrap_err();
        assert_eq!(error.code, Some(ErrorCode::InvalidInput), "{error}");
        assert!(error.message.contains("not a network from Train Network"), "{error}");
        assert_eq!(error.result.unwrap().errors[0].node_id, "g");
    }
    assert!(provider.requests().is_empty());
}

#[test]
fn a_saved_object_or_array_is_never_a_voice_control() {
    let provider = Provider::echo();
    let first = node("paid", "llm", json!({"model": "m", "prompt": "write one line"}));
    for (ty, field, scalar) in [
        ("game", "voice", json!("")),
        ("lipsync3d", "mode", json!("game")),
        ("lipsync3d", "expression", json!("happy")),
        ("lipsync3d", "blink", json!(true)),
        ("lipsync3d", "take", json!(2)),
        ("lipsync3d", "strength", json!(0.75)),
        ("voicenet", "speaker", json!("warm")),
        ("voicenet", "delivery", json!("upbeat")),
        ("voicenet", "pace", json!(90)),
        ("voicenet", "pronunciations", json!("Nyx = nicks")),
    ] {
        for value in [json!({}), json!({"toString": "3"}), json!([]), json!([null]), json!([scalar])] {
            let mut fields = json!({(field): value});
            if ty == "game" { fields["prompt"] = json!("make a game"); }
            let workflow = provider.workflow(graph(&[first.clone(), node("n", ty, fields)], &[]));
            let error = workflow.run(RunOptions::new()).unwrap_err();
            assert_eq!(error.code, Some(ErrorCode::InvalidSetting), "{ty}.{field} = {value}: {error}");
            assert_eq!(error.node_id.as_deref(), Some("n"));
            assert!(error.result.is_none());
        }
    }
    assert!(provider.requests().is_empty());
}

#[test]
fn empty_voice_controls_keep_defaults_and_wires_replace_stale_values() {
    let provider = Provider::echo();
    for blank in [json!(null), json!(""), json!(" \u{feff}\t")] {
        // Valid controls let preflight reach the missing model or mesh.
        let game = node("g", "game", json!({"prompt": "make a game", "voice": blank}));
        let lips = node("l", "lipsync3d", json!({"mode": blank, "expression": blank, "blink": blank}));
        for (step, expected) in [(game, ErrorCode::NoModel), (lips, ErrorCode::MissingInput)] {
            let err = provider.workflow(graph(&[step], &[])).run(RunOptions::new()).unwrap_err();
            assert_eq!(err.code, Some(expected), "{err}");
        }
    }

    let data = graph(&[
        node("v", "voicenet", json!({"speaker": [], "delivery": null, "pace": " ", "pronunciations": ""})),
        node("speaker", "text", json!({"text": "warm"})),
    ], &["speaker.text > v.speaker"]);
    let run = provider.workflow(data).run(RunOptions::new()).unwrap();
    assert_eq!(run.nodes["v"].out["network"], r#"{"version":1,"kind":"voice","speaker":"warm","delivery":"natural","pace":100}"#);

    let data = graph(&[
        node("l", "lipsync3d", json!({"mode": {}, "expression": ["bad"], "blink": []})),
        node("mode", "llm", json!({"model": "m", "prompt": "pick a mode"})),
        node("mood", "text", json!({"text": "happy"})),
        node("blink", "text", json!({"text": "off"})),
    ], &["mode.text > l.mode", "mood.text > l.expression", "blink.text > l.blink"]);
    let err = provider.workflow(data).run(RunOptions::new()).unwrap_err();
    assert_eq!(err.code, Some(ErrorCode::MissingInput), "{err}");
    assert!(provider.requests().is_empty());
}
