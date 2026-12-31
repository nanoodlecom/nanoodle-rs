//! What a workflow asks for and makes, and how files and links are read.

mod common;

use common::{chat, graph, node, Provider};
use nanoodle::{media_from_file, ErrorCode, Kind, RunOptions, Workflow};
use serde_json::{json, Value};

const PIC: &str = "data:image/png;base64,iVBORw0KGgo=";

fn load(graph: Value) -> Workflow {
    Workflow::from_json(&graph.to_string()).unwrap()
}

fn code(json: &str) -> Option<ErrorCode> {
    Workflow::from_json(json).unwrap_err().code
}

#[test]
fn inputs_and_settings_reach_the_request() {
    let provider = Provider::start(|_| chat("ok", 0.01));
    let nodes = [
        json!({ "id": "t", "type": "text", "name": "Topic", "fields": { "text": "a fox" } }),
        json!({ "id": "n", "type": "llm", "name": "Poem", "fields": { "model": "m", "temperature": "0.5" } }),
    ];
    let workflow = provider.workflow(graph(&nodes, &["t.text > n.prompt"]));
    let input = &workflow.inputs()[0];
    assert_eq!((input.key.as_str(), input.kind, &input.default), ("Topic", Kind::Textarea, &Some(json!("a fox"))));
    assert!(workflow.settings().iter().any(|setting| setting.key == "n.model"));

    // A key, a node id and "Step name.field" all work, and numbers become text.
    workflow.run(RunOptions::new().input("Topic", 7).setting("Poem.model", "other").setting("n.temperature", " 0.25 ")).unwrap();
    workflow.run(RunOptions::new().input("t", "a cat")).unwrap();
    let bodies: Vec<_> = provider.requests().into_iter().map(|request| request.body).collect();
    let prompt = |body: &Value| body["messages"].as_array().unwrap().last().unwrap()["content"].clone();
    assert_eq!((&bodies[0]["model"], &bodies[0]["temperature"], prompt(&bodies[0])), (&json!("other"), &json!(0.25), json!("7")));
    assert_eq!((&bodies[1]["model"], &bodies[1]["temperature"], prompt(&bodies[1])), (&json!("m"), &json!(0.5), json!("a cat")));
}

#[test]
fn a_saved_empty_list_is_no_value() {
    for empty in [json!([]), json!([null])] {
        let workflow = load(graph(&[node("n", "llm", json!({ "model": "m", "prompt": empty, "temperature": empty }))], &[]));
        assert_eq!(workflow.inputs()[0].default, None);
        assert_eq!(workflow.find_setting("n.temperature").unwrap().default, Some(json!("0.8")));
    }
}

#[test]
fn only_a_stored_scalar_can_be_repeated_by_a_setting_override() {
    let network = |style: Value| load(graph(&[node("c", "collisionnet", json!({ "style": style }))], &[]));
    let options = |value: &str| RunOptions::new().setting("c.style", value);
    for saved in [json!(["bad"]), json!({})] {
        let workflow = network(saved.clone());
        let result = workflow.run(options("stone")).unwrap();
        assert_eq!(result.nodes["c"].out["network"], r#"{"version":1,"kind":"collision","style":"stone","strength":70,"seed":1}"#);
        let bad = workflow.run(options(&saved.to_string())).unwrap_err();
        assert_eq!(bad.code, Some(ErrorCode::InvalidSetting));
        assert_eq!(bad.node_id.as_deref(), Some("c"));
        assert_eq!(workflow.run(RunOptions::new()).unwrap_err().code, Some(ErrorCode::InvalidInput));
    }
    let repeated = network(json!("bad")).run(options("bad")).unwrap_err();
    assert_eq!(repeated.code, Some(ErrorCode::InvalidInput));
}

#[test]
fn a_sound_has_its_settings_also_when_the_step_that_brings_it_is_gone() {
    let workflow = load(graph(&[node("m", "mixaudio", json!({}))], &["gone.audio > m.audio2"]));
    let keys: Vec<_> = workflow.settings().into_iter().map(|setting| setting.key).collect();
    assert_eq!(keys, ["m.mode", "m.volume2", "m.start2"]);
}

/// JavaScript drops the mark at the start of a file, but not U+0085.
#[test]
fn a_name_loses_the_white_space_that_javascript_drops() {
    for (saved, shown) in [("\u{feff}Topic ", "Topic"), ("\u{85}", "\u{85}"), ("\u{feff}", "Text")] {
        let input = &load(graph(&[json!({ "id": "t", "type": "text", "name": saved })], &[])).inputs()[0];
        assert_eq!((&*input.key, &*input.title), (shown, shown));
    }
}

/// JavaScript keeps half of an emoji. A Rust text shows U+FFFD.
#[test]
fn choices_and_ports_cut_in_an_emoji_are_shown_with_a_replacement_character() {
    let nodes = [node("c", "choice", json!({ "options": "CUT" })), node("s", "split", json!({ "names": "CUT" })), node("j", "join", json!({}))];
    let json = graph(&nodes, &["c.text > s.text", "s.CUT > j.a"]).to_string().replace("CUT", r"\ud83d");
    let workflow = Workflow::from_json(&json).unwrap();
    assert_eq!(workflow.inputs()[0].options, ["\u{fffd}"]);
    assert_eq!(workflow.graph().nodes[1].outputs()[0].name, "\u{fffd}");
    assert!(workflow.warnings().is_empty(), "{:?}", workflow.warnings());
}

#[test]
fn a_wired_number_must_be_one() {
    let provider = Provider::echo();
    let run = |text: &str| {
        let nodes = [node("t", "text", json!({ "text": text })), node("n", "llm", json!({ "model": "m", "prompt": "p" }))];
        provider.workflow(graph(&nodes, &["t.text > n.temperature"])).run(RunOptions::new())
    };
    for text in ["warm", "1 or 2", "50%"] {
        assert_eq!(run(text).unwrap_err().code, Some(ErrorCode::InvalidSetting), "{text}");
    }
    assert!(provider.requests().is_empty());

    // A stored value that is not a number counts as not set.
    for fields in [json!({ "model": "m", "prompt": "p", "temperature": "50px" }), json!({ "model": "m", "prompt": "p" })] {
        provider.workflow(graph(&[node("n", "llm", fields)], &[])).run(RunOptions::new()).unwrap();
    }
    assert_eq!(provider.requests()[0].body, provider.requests()[1].body);

    // One number in a text is read, and moved into the limits.
    run("50px").unwrap();
    assert_eq!(provider.requests()[2].body["temperature"], 2);
}

#[test]
fn several_bad_settings_name_their_step_if_it_is_one() {
    let provider = Provider::echo();
    let nodes = ["a", "b"].map(|id| node(id, "llm", json!({ "model": "m", "prompt": "p" })));
    for (second, step) in [("a.maxTokens", Some("a")), ("b.temperature", None)] {
        let options = RunOptions::new().setting("a.temperature", "warm").setting(second, "many");
        let failure = provider.workflow(graph(&nodes, &[])).run(options).unwrap_err();
        assert_eq!((failure.code, failure.node_id.as_deref()), (Some(ErrorCode::InvalidSetting), step), "{failure}");
    }
}

#[test]
fn a_wire_can_pick_the_model_of_a_3d_step() {
    let provider = Provider::start(|request| match request.path.as_str() {
        "/api/generate-video" => json!({ "runId": "run-1", "cost": 0.4 }),
        _ => json!({ "data": { "status": "COMPLETED", "output": { "video": { "url": "https://example.invalid/a.glb" } } } }),
    });
    let mut ctx = provider.ctx();
    ctx.polling.video_interval = std::time::Duration::from_millis(1);
    let nodes = [node("t", "text", json!({ "text": "maker/v2" })), node("n", "model3d", json!({ "prompt": "a chair" }))];
    let workflow = provider.workflow(graph(&nodes, &["t.text > n.model"])).with_ctx(ctx);
    let _ = workflow.run(RunOptions::new());
    assert!(provider.requests()[0].body.to_string().contains("maker/v2"), "{:?}", provider.requests()[0]);
}

#[test]
fn values_keep_the_spelling_of_the_saved_graph() {
    let nodes = [
        node("a", "text", json!({ "text": 1.0 })),
        json!({ "id": 2.0, "type": "text", "name": 7, "fields": { "text": true } }),
        node("j", "join", json!({ "sep": "/" })),
    ];
    let workflow = load(graph(&nodes, &["a.text > j.a", "2.text > j.b"]));
    assert_eq!(workflow.graph().nodes[1].id, "2");
    assert_eq!(workflow.inputs()[1].key, "7");
    let result = workflow.run(RunOptions::new()).unwrap();
    assert_eq!(result.text("j").unwrap(), "1/true");
    assert_eq!(result.text("JOIN").unwrap(), "1/true");
    assert!(result.get("nope").unwrap_err().message.contains("available outputs"));
}

#[test]
fn a_file_that_is_not_a_graph_says_why() {
    assert_eq!(code("nodes"), Some(ErrorCode::InvalidJson));
    assert_eq!(code(r#"{"nodes":[{"id":"t","type":"text","fields":{"text":NaN}}]}"#), Some(ErrorCode::InvalidJson));
    assert_eq!(code(r#"{"nodes":[],"links":{}}"#), Some(ErrorCode::InvalidGraph));
    assert_eq!(code(r#"{"nodes":[{"id":"t","type":"text"},{"id":"t","type":"text"}]}"#), Some(ErrorCode::InvalidGraph));
    assert_eq!(code(r#"{"nodes":[{"id":"t","type":"text","fields":[1]}]}"#), Some(ErrorCode::InvalidNodeRecord));
    assert_eq!(Workflow::load("tests/no-such-file.json").unwrap_err().code, Some(ErrorCode::FileNotFound));
    assert_eq!(Workflow::load("tests").unwrap_err().code, Some(ErrorCode::FileUnreadable));
}

#[test]
fn json_that_javascript_reads_is_read() {
    let deep = |levels: usize| {
        format!("\u{feff}{{\"view\":{}{},\"nodes\":[{{\"id\":\"t\",\"type\":\"text\",\"fields\":{{\"text\":\"cut \\ud83c\"}}}}]}}", "[".repeat(levels), "]".repeat(levels))
    };
    let result = Workflow::from_json(&deep(400)).unwrap().run(RunOptions::new()).unwrap();
    assert_eq!(result.outputs["t"], "cut \u{fffd}");
    // Far deeper would exhaust the stack.
    assert_eq!(code(&deep(100_000)), Some(ErrorCode::InvalidJson));
}

#[test]
fn share_links_open_like_files() {
    // The graph {nodes: [t: "héllo"], links: []} in its three forms.
    let text = r#"{"nodes":[{"id":"t","type":"text","fields":{"text":"héllo"}}],"links":[],"view":{"x":1}}"#;
    let encoded = |text: &str| {
        // base64url without a dependency: three bytes make four letters.
        const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        text.as_bytes().chunks(3).flat_map(|chunk| {
            let bits = chunk.iter().fold(0_u32, |bits, byte| bits << 8 | u32::from(*byte)) << (8 * (3 - chunk.len()));
            (0..=chunk.len()).map(move |i| LETTERS[(bits >> (18 - 6 * i)) as usize & 63] as char)
        }).collect::<String>()
    };
    let app = format!(r#"{{"title":"x","graph":{text}}}"#);
    for link in [
        format!("https://nanoodle.com/#j={}", encoded(text)),
        format!("#j={}", encoded(text)),
        format!("https://nanoodle.com/app#a=u{}", encoded(&app)),
    ] {
        let workflow = Workflow::load(&link).unwrap();
        assert!(workflow.warnings().is_empty());
        assert_eq!(workflow.run(RunOptions::new()).unwrap().outputs["t"], "héllo");
    }
    // Cut after the wires: everything a run needs is still there.
    let whole = encoded(text);
    for cut in 1..8 {
        let workflow = Workflow::load(format!("#j={}", &whole[..whole.len() - cut])).unwrap();
        assert_eq!(workflow.warnings()[0].code, Some(ErrorCode::ShareLinkRecovered));
    }
    assert_eq!(Workflow::load("#j=%%%").unwrap_err().code, Some(ErrorCode::InvalidGraph));
}

#[test]
fn a_saved_file_is_listed_as_it_is_and_handed_on_without_the_space_around_it() {
    let saved = format!("\n{PIC} ");
    let workflow = load(graph(&[node("u", "upload", json!({ "image": saved }))], &[]));
    assert_eq!(workflow.inputs()[0].default, Some(json!(saved)));
    assert_eq!(workflow.run(RunOptions::new()).unwrap().outputs["u"], PIC);
}

#[test]
fn media_goes_in_and_out_as_files() {
    let nodes = [json!({ "id": "u", "type": "upload", "name": "Photo", "fields": {} })];
    let workflow = load(graph(&nodes, &[]));
    let failure = workflow.run(RunOptions::new()).unwrap_err();
    assert_eq!((failure.code, failure.message.contains("\"Photo\"")), (Some(ErrorCode::MissingInput), true), "{failure}");

    let photo = "tests/fixtures/media/pixel.png";
    let result = workflow.run(RunOptions::new().input("Photo", media_from_file(photo).unwrap())).unwrap();
    let media = result.media("Photo").unwrap();
    let folder = std::env::temp_dir().join(format!("nanoodle-media-test-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let saved = media.save(folder.join("out")).unwrap();
    assert_eq!(saved.extension().unwrap(), "png");
    assert_eq!(std::fs::read(&saved).unwrap(), std::fs::read(photo).unwrap());
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_wrong_wire_is_a_warning_until_the_run() {
    let nodes = [
        node("v", "vupload", json!({ "video": "https://example.invalid/a.mp4" })),
        node("n", "llm", json!({ "model": "m", "prompt": "p" })),
    ];
    let provider = Provider::echo();
    for (wire, code) in [
        ("v.video > n.onError", ErrorCode::UnsupportedTargetPort),
        ("v.nope > n.prompt", ErrorCode::InvalidSourcePort),
        ("v.video > n.nope", ErrorCode::InvalidTargetPort),
        ("v.video > n.branch", ErrorCode::InvalidTargetPort),
        ("gone.text > n.prompt", ErrorCode::MissingWireNode),
    ] {
        let workflow = provider.workflow(graph(&nodes, &[wire]));
        assert_eq!(workflow.warnings()[0].code, Some(code), "{wire}");
        assert_eq!(workflow.run(RunOptions::new()).unwrap_err().code, Some(code), "{wire}");
    }
    assert!(provider.requests().is_empty());
}

#[test]
fn a_name_finds_its_input_or_setting_before_a_run() {
    let nodes = [
        json!({ "id": "t", "type": "text", "name": "Topic" }),
        json!({ "id": "m", "type": "model3d", "fields": { "model": "any" } }),
        json!({ "id": "x", "type": "text", "name": "Fixed", "fields": { "text": "kept", "locked": true } }),
        json!({ "id": "j", "type": "join", "name": "Glue" }),
    ];
    let workflow = load(graph(&nodes, &["t.text > j.a"]));
    assert_eq!(workflow.find_input("topic").unwrap().kind, Kind::Textarea);
    // A text-or-image 3D step takes a picture without listing it.
    assert_eq!(workflow.find_input("m.image").unwrap().kind, Kind::Image);
    assert_eq!(workflow.find_setting("Glue.sep").unwrap().key, "j.sep");

    let locked = workflow.find_input("Fixed").unwrap_err();
    assert_eq!((locked.code, locked.node_id.as_deref()), (Some(ErrorCode::Locked), Some("x")));
    for error in [workflow.find_input("Nobody").unwrap_err(), load(graph(&nodes[..1], &[])).find_input("Nobody").unwrap_err()] {
        assert_eq!((error.code, error.node_id), (Some(ErrorCode::UnknownInput), None));
    }
}

#[test]
fn a_blank_value_clears_an_optional_picture_and_keeps_a_required_one() {
    let picture = "data:image/png;base64,iVBORw0KGgo=";
    let run = |fields: Value| {
        let workflow = load(graph(&[node("u", "upload", fields)], &[]));
        workflow.run(RunOptions::new().input("Image", " "))
    };
    assert_eq!(run(json!({ "image": picture })).unwrap().text("u").unwrap(), picture);
    let cleared = run(json!({ "image": picture, "optional": true })).unwrap();
    assert_eq!(cleared.text("u").unwrap_or_default(), "");
}

#[test]
fn a_choice_can_be_made_when_its_options_arrive_on_a_wire() {
    let nodes = [node("o", "text", json!({ "text": "a\nb" })), json!({ "id": "c", "type": "choice", "name": "Pick", "fields": { "selected": "b" } })];
    let workflow = load(graph(&nodes, &["o.text > c.options"]));
    let input = workflow.find_input("Pick").unwrap();
    assert_eq!((input.optional, input.options), (true, Vec::new()));
    let pick = |options: RunOptions| workflow.run(options).unwrap().text("Pick").unwrap().to_owned();
    assert_eq!(pick(RunOptions::new()), "b");
    assert_eq!(pick(RunOptions::new().input("Pick", "a")), "a");
}
