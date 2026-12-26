//! Video, lip-sync and 3D jobs: one paid submit, and only what the catalog
//! says the model takes. All providers here are servers on this machine.

mod common;

use common::{graph, node, Provider};
use nanoodle::{ErrorCode, RunFailure, RunOptions, RunResult};
use serde_json::{json, Value};

const PIC: &str = "data:image/png;base64,iVBORw0KGgo=";
const CLIP: &str = "https://files.example.test/in.mp4";
const SOUND: &str = "data:audio/wav;base64,UklGRiQAAABXQVZF";

/// Accepts any job, and has it finished at the first status check.
fn provider() -> Provider {
    Provider::start(|request| match request.path.as_str() {
        "/api/generate-video" => json!({ "runId": "job-1", "cost": 0.5 }),
        _ => json!({ "data": { "status": "COMPLETED", "output": {
            "kind": "3d", "video": { "url": "https://files.example.test/out" }
        } } }),
    })
}

fn run(provider: &Provider, catalog: Value, step: &Value, wires: &[(&str, &str)]) -> Result<RunResult, RunFailure> {
    let mut nodes = vec![step.clone()];
    let mut links = Vec::new();
    for (i, (port, value)) in wires.iter().enumerate() {
        nodes.push(node(&format!("t{i}"), "text", json!({ "text": value })));
        links.push(format!("t{i}.text > n.{port}"));
    }
    let links: Vec<&str> = links.iter().map(String::as_str).collect();
    let mut ctx = provider.ctx();
    ctx.catalog = Some(catalog);
    provider.workflow(graph(&nodes, &links)).with_ctx(ctx).run(RunOptions::new())
}

/// The step is refused before anything is paid.
fn refused(catalog: Value, step: &Value, wires: &[(&str, &str)]) {
    let provider = provider();
    let failure = run(&provider, catalog.clone(), step, wires).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::UnsupportedModelInput), "{step} {catalog}: {failure}");
    assert!(provider.requests().is_empty(), "{step} {catalog}");
}

/// The body of the one submit, and how many warnings there are.
fn sent(catalog: Value, step: &Value, wires: &[(&str, &str)]) -> (Value, usize) {
    let provider = provider();
    let result = run(&provider, catalog, step, wires).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(result.nodes["n"].run_id.as_deref(), Some("job-1"));
    let submits: Vec<_> = provider.requests().into_iter().filter(|request| request.method == "POST").collect();
    let [submit] = &submits[..] else { panic!("one submit") };
    assert!(result.warnings.iter().all(|w| matches!(w.code, Some(ErrorCode::InputDropped | ErrorCode::SettingDropped)) && w.node_id.as_deref() == Some("n")));
    (submit.body.clone(), result.warnings.len())
}

fn step(ty: &str) -> Value {
    node("n", ty, json!({ "model": "m", "prompt": "p" }))
}

fn video(row: Value) -> Value {
    let mut all = json!({ "id": "m" });
    all.as_object_mut().unwrap().extend(row.as_object().unwrap().clone());
    json!({ "video": [all] })
}

#[test]
fn reference_pictures_go_out_under_the_models_own_name_and_limit() {
    let refs = [("ref2", "https://a.test/2"), ("ref", "https://a.test/1"), ("ref3", "https://a.test/3")];
    // How many it takes of those three.
    for (row, key, limit) in [
        (json!({ "supported_parameters": { "parameters": { "reference_image_urls": { "max": 2 } } } }), "reference_image_urls", 2),
        (json!({ "supported_parameters": { "referenceImages": { "maxItems": "5" } } }), "referenceImages", 3),
        (json!({ "supported_parameters": { "referenceImages": { "max": 2.9 } } }), "referenceImages", 2),
        (json!({ "supported_parameters": { "referenceImages": { "max": 0.5, "description": "Up to 0 images" } } }), "referenceImages", 3),
        (json!({ "pricing": { "included_reference_images": 2 } }), "reference_images", 2),
        (json!({ "pricing": { "per_second_by_mode": { "reference_to_video": 0.1 } } }), "reference_images", 3),
        (json!({ "supported_parameters": { "mode": { "options": [{ "value": "Reference to video" }] } } }), "reference_images", 3),
        (json!({ "supported_parameters": { "mode": { "options": [{ "value": "referenced" }] } } }), "", 0),
        (json!({ "supported_parameters": { "parameters": {} } }), "", 0),
    ] {
        for (ty, extra) in [("tvideo", None), ("vedit", Some(("video", CLIP)))] {
            let wires = |count: usize| -> Vec<_> { refs[..count].iter().copied().chain(extra).collect() };
            if limit > 0 {
                let (body, warnings) = sent(video(row.clone()), &step(ty), &wires(limit));
                let expected: Vec<String> = (1..=limit).map(|number| format!("https://a.test/{number}")).collect();
                assert_eq!((&body[key], warnings), (&json!(expected), 0), "{ty} {row}");
            }
            if limit < refs.len() {
                refused(video(row.clone()), &step(ty), &wires(limit + 1));
            }
        }
    }
    // Nothing is known about a model that the catalog does not list.
    let many: Vec<(String, String)> = (1..=5).map(|i| (format!("ref{i}"), format!("https://a.test/{i}"))).collect();
    let many: Vec<(&str, &str)> = many.iter().map(|(port, url)| (&**port, &**url)).collect();
    let (body, warnings) = sent(json!({ "video": [] }), &step("tvideo"), &many);
    assert_eq!((body["reference_images"].as_array().unwrap().len(), warnings), (4, 1));
}

#[test]
fn a_frame_rate_goes_out_under_the_models_own_name() {
    let row = |listed: Value| video(json!({ "i2v": true, "supported_parameters": { "parameters": listed } }));
    let steps: [(&str, &[(&str, &str)]); 4] = [
        ("tvideo", &[]), ("ivideo", &[("image", PIC)]), ("vedit", &[("video", CLIP)]), ("lipsync", &[("audio", SOUND), ("image", PIC)]),
    ];
    let fields = |ty: &str, extra: Value| {
        let mut step = step(ty);
        step["fields"].as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        step
    };
    for (ty, wires) in steps {
        for (listed, stored, sent_as) in [
            (json!({ "fps": { "default": 25 } }), json!({ "fps": "50" }), json!({ "fps": "50" })),
            (json!({ "frames_per_second": {} }), json!({ "fps": 60 }), json!({ "frames_per_second": 60 })),
            (json!({ "fps": {}, "frames_per_second": {} }), json!({ "fps": "source" }), json!({ "fps": "source" })),
            // A blank one is the default, unless modelOpts has one.
            (json!({ "fps": { "default": 25 } }), json!({ "fps": "0" }), json!({ "fps": 25 })),
            (json!({ "fps": { "default": 25 } }), json!({ "modelOpts": { "fps": 30 } }), json!({ "fps": 30 })),
            (json!({ "num_frames": {} }), json!({ "fps": 60 }), json!({})),
            // The step's own wins, with a warning.
            (json!({ "fps": {} }), json!({ "fps": 60, "modelOpts": { "fps": 24 } }), json!({ "fps": 60 })),
        ] {
            let (body, warnings) = sent(row(listed.clone()), &fields(ty, stored.clone()), wires);
            let rates: Value = body.as_object().unwrap().iter().filter(|(key, _)| ["fps", "frames_per_second", "num_frames"].contains(&key.as_str()))
                .map(|(key, value)| (key.clone(), value.clone())).collect();
            assert_eq!(rates, sent_as, "{ty} {listed} {stored}");
            let gave_way = stored["fps"] == 60 && stored.get("modelOpts").is_some();
            assert_eq!(warnings, usize::from(gave_way), "{ty} {listed} {stored}");
        }
        let (body, warnings) = sent(json!({ "video": [] }), &fields(ty, json!({ "fps": 60 })), wires);
        assert!(body.get("fps").is_none() && warnings == 1, "{ty} without a row");
    }
}

#[test]
fn an_edit_model_gets_only_the_pictures_it_can_use() {
    let wires = [("video", CLIP), ("image", PIC), ("keyframe", PIC)];
    let mods = |mods: Value| video(json!({ "architecture": { "input_modalities": mods }, "supported_parameters": { "parameters": {} } }));
    let (body, warnings) = sent(mods(json!(["image", "video"])), &step("vedit"), &wires[..2]);
    assert_eq!((&body["imageDataUrl"], warnings), (&json!(PIC), 0));
    refused(mods(json!(["image", "video"])), &step("vedit"), &wires);
    // It would make a new video from the picture and forget the clip.
    refused(mods(json!(["text", "image", "video"])), &step("vedit"), &wires[..2]);
    let (body, warnings) = sent(json!({ "video": [] }), &step("vedit"), &wires);
    assert_eq!((&body["imageDataUrl"], &body["keyframes"][0]["image_url"], warnings), (&json!(PIC), &json!(PIC), 0));
}

#[test]
fn a_picture_the_catalog_rules_out_is_refused_before_paying() {
    let mods = json!({ "input_modalities": ["text", "video"] });
    for (catalog, ty, wires) in [
        (video(json!({ "architecture": mods })), "vedit", &[("video", CLIP), ("image", PIC)][..]),
        (video(json!({ "architecture": { "modality": "text+video->video" } })), "vedit", &[("video", CLIP), ("image", PIC)]),
        (json!({ "model3d": [{ "id": "m", "modalities": ["text"] }] }), "model3d", &[("image2", PIC)]),
    ] {
        refused(catalog, &step(ty), wires);
    }
    // A talking picture works without its picture, so that is only told.
    for row in [json!({}), json!({ "i2v": false }), json!({ "capabilities": { "image_to_video": false } })] {
        let (body, warnings) = sent(video(row), &step("lipsync"), &[("audio", SOUND), ("image", PIC)]);
        assert_eq!((&body["imageDataUrl"], warnings), (&Value::Null, 1));
    }
}
