//! Video, lip-sync and 3D jobs: one paid submit, and only what the catalog
//! says the model takes. All providers here are servers on this machine.

mod common;

use common::{graph, node, Provider};
use nanoodle::{ErrorCode, RunFailure, RunOptions, RunResult};
use serde_json::{json, Value};

const PIC: &str = "data:image/png;base64,iVBORw0KGgo=";
const CLIP: &str = "https://files.example.test/in.mp4";
const SOUND: &str = "data:audio/wav;base64,UklGRiQAAABXQVZF";

const VIDEO_INPUTS: [(&str, &[(&str, &str)]); 4] = [
    ("tvideo", &[]), ("ivideo", &[("image", PIC)]), ("vedit", &[("video", CLIP)]), ("lipsync", &[("audio", SOUND), ("image", PIC)]),
];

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
    let fields = |ty: &str, extra: Value| {
        let mut step = step(ty);
        step["fields"].as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        step
    };
    for (ty, wires) in VIDEO_INPUTS {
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

const FABRIC: &str = "veed-fabric-1.0";

fn fabric() -> Value {
    video(json!({
        "id": FABRIC, "architecture": { "input_modalities": ["image", "audio"] },
        "capabilities": { "audio_input": true, "image_to_video": true },
        "supported_parameters": { "parameters": {
            "version": { "type": "select", "default": "1.0", "options": [{ "value": "1.0" }, { "value": "2.0" }] },
            "resolution": { "type": "select", "default": "480p", "options": [
                { "value": "480p" }, { "value": "720p" }, { "value": "1080p" }, { "value": "2k" }
            ] }
        } },
        "pricing": { "default_version": "1.0", "versions": {
            "1.0": { "default_resolution": "480p", "per_second_by_resolution": { "480p": 0.1, "720p": 0.2 } },
            "2.0": { "default_resolution": "720p", "per_second_by_resolution": { "720p": 0.12, "1080p": 0.18, "2k": 0.3 } }
        } }
    }))
}

#[test]
fn fabric_uses_the_selected_versions_default_and_keeps_explicit_settings() {
    let wires = [("image", PIC), ("audio", SOUND)];
    for (fields, expected, warnings) in [
        (json!({}), "480p", 0),
        (json!({ "modelOpts": { "version": "2.0" } }), "720p", 0),
        (json!({ "modelOpts": { "version": "2.0" }, "resolution": null }), "720p", 0),
        (json!({ "modelOpts": { "version": "2.0" }, "resolution": "" }), "720p", 0),
        (json!({ "modelOpts": { "version": "2.0" }, "resolution": "8k" }), "720p", 1),
        (json!({ "modelOpts": { "version": "2.0", "resolution": "1080p" } }), "1080p", 0),
        (json!({ "modelOpts": { "version": "2.0", "resolution": "480p" }, "resolution": "2k" }), "2k", 1),
    ] {
        let mut step = node("n", "lipsync", fields);
        step["fields"]["model"] = FABRIC.into();
        let (body, count) = sent(fabric(), &step, &wires);
        assert_eq!((&body["resolution"], count), (&json!(expected), warnings), "{step}");
        assert_eq!(body.get("version"), step["fields"]["modelOpts"].get("version"));
    }
    let step = node("n", "lipsync", json!({ "model": FABRIC, "modelOpts": { "version": "2.0" } }));
    let mut older = fabric();
    older["video"][0]["pricing"] = json!({});
    assert_eq!(sent(older, &step, &wires).0["resolution"], "480p");
}

#[test]
fn unsupported_fabric_settings_stop_before_the_first_paid_step() {
    let version = "Choose a listed Fabric version.";
    let resolution = "Choose a resolution supported by this Fabric version.";
    for (options, size, reason) in [
        (json!({ "version": "3.0" }), "", version),
        (json!({ "version": 2 }), "", version),
        (json!({ "version": null }), "", version),
        (json!({ "version": "" }), "", version),
        (json!({ "version": "2.0" }), "480p", resolution),
        (json!({ "version": "1.0" }), "1080p", resolution),
        (json!({}), "2k", resolution),
        (json!({ "version": "2.0", "resolution": "8k" }), "", resolution),
    ] {
        let provider = provider();
        let mut ctx = provider.ctx();
        ctx.catalog = Some(fabric());
        let workflow = graph(&[
            node("writer", "llm", json!({ "model": "c1", "prompt": "Describe" })),
            node("photo", "text", json!({ "text": PIC })),
            node("speech", "text", json!({ "text": SOUND })),
            node("n", "lipsync", json!({ "model": FABRIC, "modelOpts": options, "resolution": size })),
        ], &["writer.text > n.prompt", "photo.text > n.image", "speech.text > n.audio"]);
        let error = provider.workflow(workflow).with_ctx(ctx).run(RunOptions::new()).unwrap_err();
        assert_eq!(error.code, Some(ErrorCode::InvalidSetting), "{options} {size}: {error}");
        assert!(error.message.contains(reason), "{error}");
        assert!(provider.requests().is_empty());
    }
}

#[test]
fn fabric_version_wire_wins_over_both_known_and_pending_options() {
    for source in ["fixed", "writer"] {
        for (version, options, accepted) in [("1.0", "2.0", true), ("2.0", "1.0", false)] {
            let text = json!({ "version": options }).to_string();
            let provider = video_writer(&text);
            let mut ctx = provider.ctx();
            ctx.catalog = Some(fabric());
            let workflow = graph(&[
                node("writer", "llm", json!({ "model": "c1", "prompt": "Choose" })),
                node("fixed", "text", json!({ "text": text })),
                node("version", "text", json!({ "text": version })),
                node("photo", "text", json!({ "text": PIC })),
                node("voice", "text", json!({ "text": SOUND })),
                node("n", "lipsync", json!({ "model": FABRIC, "resolution": "480p" })),
            ], &[&format!("{source}.text > n.modelOpts"), "version.text > n.modelOpts.version", "photo.text > n.image", "voice.text > n.audio"]);
            let result = provider.workflow(workflow).with_ctx(ctx).run(RunOptions::new());
            if accepted {
                result.unwrap();
                let submit = provider.requests().into_iter().find(|r| r.path == "/api/generate-video").unwrap();
                assert_eq!(submit.body["version"], version);
            } else {
                assert_eq!(result.unwrap_err().code, Some(ErrorCode::InvalidSetting));
                assert!(provider.requests().is_empty());
            }
        }
    }
}

#[test]
fn a_speaker_wire_wins_over_saved_known_and_pending_options() {
    for (id, key, pair) in [("longcat-avatar-1.6", "generation_mode", "multi"), ("infinitetalk", "people", "two")] {
        let catalog = video(json!({
            "id": id, "capabilities": { "image_to_video": true, "audio_input": true },
            "supported_parameters": { "parameters": {
                key: { "type": "select", "default": "single", "options": [{ "value": "single" }, { "value": pair }] },
                "left_audio": { "type": "string" }, "right_audio": { "type": "string" }
            } }
        }));
        for source in ["saved", "fixed", "writer"] {
            for (selected, second, saved_pair) in [("single", false, false), ("single", true, false), (pair, true, false), (pair, false, false), (pair, false, true)] {
                let mut other = json!({ key: if selected == pair { "single" } else { pair } });
                if saved_pair {
                    other["left_audio"] = "https://files.example.test/left.wav".into();
                    other["right_audio"] = "https://files.example.test/right.wav".into();
                }
                let provider = video_writer(&other.to_string());
                let mut ctx = provider.ctx();
                ctx.catalog = Some(catalog.clone());
                let speaker = format!("speaker.text > n.modelOpts.{key}");
                let options = format!("{source}.text > n.modelOpts");
                let mut links = vec!["photo.text > n.image", "left.text > n.audio", &speaker];
                if second {
                    links.push("right.text > n.audio2");
                }
                if source != "saved" {
                    links.push(&options);
                }
                let workflow = graph(&[
                    node("writer", "llm", json!({ "model": "c1", "prompt": "Choose" })),
                    node("fixed", "text", json!({ "text": other.to_string() })),
                    node("speaker", "text", json!({ "text": selected })),
                    node("photo", "text", json!({ "text": PIC })),
                    node("left", "text", json!({ "text": VOICE })),
                    node("right", "text", json!({ "text": "https://files.example.test/second.wav" })),
                    node("n", "lipsync", json!({ "model": id, "modelOpts": if source == "saved" { other.clone() } else { json!({}) } })),
                ], &links);
                let result = provider.workflow(workflow).with_ctx(ctx).run(RunOptions::new());
                let posts: Vec<_> = provider.requests().into_iter().filter(|r| r.method == "POST").collect();
                if (selected == pair) != (second || saved_pair) {
                    let code = if second { ErrorCode::UnsupportedModelInput } else { ErrorCode::MissingInput };
                    assert_eq!(result.unwrap_err().code, Some(code));
                    // Only a pending object can still supply both saved voices.
                    assert_eq!(posts.len(), usize::from(!second && source == "writer"), "{id} {selected} {source}");
                    assert!(posts.iter().all(|r| r.path == "/api/v1/chat/completions"));
                } else {
                    result.unwrap();
                    let body = &posts.iter().find(|r| r.path == "/api/generate-video").unwrap().body;
                    assert_eq!(body[key], selected);
                    if second {
                        assert_eq!(body["left_audio"], VOICE);
                        assert_eq!(body["right_audio"], "https://files.example.test/second.wav");
                    } else {
                        assert_eq!(body["audioUrl"], VOICE);
                    }
                    if saved_pair {
                        assert_eq!(body["left_audio"], other["left_audio"]);
                        assert_eq!(body["right_audio"], other["right_audio"]);
                    }
                }
            }
        }
    }
}

const MAGIXX: &str = "magixx";
const OLD_MAGIXX: &str = "wavespeed-ai/magixx";
const VOICE: &str = "https://files.example.test/narration.wav";
const MOVIE: &str = "data:video/mp4;base64,AAAAGGZ0eXBpc29tAAAAAGlzb21tcDQyAAAACG1kYXQ=";

/// The settings and aliases of the MAGIXX catalog row. Its mode restrictions
/// are written in the descriptions, not in showWhen.
fn magixx() -> Value {
    let choices = |values: &[&str]| values.iter().map(|value| json!({ "value": value })).collect::<Vec<_>>();
    video(json!({
        "id": MAGIXX, "architecture": { "modality": "text+image+video+audio->video" },
        "capabilities": { "text_to_video": true, "image_to_video": true, "video_to_video": true },
        "supported_parameters": { "max_prompt_characters": 15000,
            "prompt_length": { "status": "known", "unit": "utf16_code_units", "trim_whitespace": true },
            "parameters": {
            "mode": { "type": "string", "default": "auto", "options": choices(&[
                "auto", "text-to-video", "image-to-video", "reference-to-video", "video-edit", "video-extend"
            ]) },
            "task": { "type": "string", "options": choices(&["generate", "edit", "extend"]) },
            "aspect_ratio": { "type": "string", "default": "", "options": choices(&["", "16:9", "1:1", "4:3"]) },
            "duration": { "type": "integer", "min": 4, "max": 30, "default": 5 },
            "resolution": { "type": "string", "default": "720p", "options": choices(&["360p", "720p", "4k"]) },
            "generate_audio": { "type": "boolean", "aliases": ["generateAudio"], "default": true },
            "seed": { "type": "integer", "min": -1, "max": 2147483647, "default": -1 },
            "prompt": { "type": "string", "required": true },
            "imageUrl": { "type": "string", "aliases": ["image", "image_url", "imageDataUrl"] },
            "lastImageUrl": { "type": "string", "aliases": ["last_image", "end_image", "lastImageDataUrl"] },
            "videoUrl": { "type": "string", "aliases": ["video", "video_url", "videoDataUrl"] },
            "reference_images": { "type": "array", "max_items": 10, "aliases": ["referenceImages", "images"] },
            "reference_videos": { "type": "array", "max_items": 3, "aliases": ["referenceVideos", "videos"],
                "description": "HTTPS video URLs or uploaded videos" },
            "reference_audios": { "type": "array", "max_items": 3, "aliases": ["referenceAudios", "audios"],
                "description": "HTTPS audio URLs" }
        } }
    }))
}

fn magixx_step(ty: &str, options: Value) -> Value {
    node("n", ty, json!({ "model": MAGIXX, "prompt": "Scene", "modelOpts": options }))
}

#[test]
fn magixx_sends_the_current_id_with_either_supplied_catalog_and_model_wire() {
    for listed in [MAGIXX, OLD_MAGIXX] {
        let mut catalog = magixx();
        catalog["video"][0]["id"] = listed.into();
        for id in [MAGIXX, OLD_MAGIXX] {
            let mut edit = magixx_step("vedit", json!({ "duration": 16, "aspect_ratio": "4:3", "model": OLD_MAGIXX }));
            edit["fields"]["model"] = id.into();
            edit["fields"]["duration"] = 16.into();
            edit["fields"]["aspect"] = "4:3".into();
            let host = provider();
            run(&host, catalog.clone(), &edit, &[("video", MOVIE), ("modelOpts.generate_audio", "off")]).unwrap();
            let requests = host.requests();
            assert_eq!(requests.len(), 2, "a supplied {listed} row should be sufficient for {id}");
            assert_eq!(requests[0].body, json!({
                "model": MAGIXX, "prompt": "Scene", "mode": "video-edit", "resolution": "720p",
                "generate_audio": false, "videoDataUrl": MOVIE
            }));

            let (body, _) = sent(catalog.clone(), &step("ivideo"), &[("model", id), ("image", PIC), ("refvideo", MOVIE)]);
            assert_eq!(body["model"], MAGIXX);
            assert_eq!(body["mode"], "reference-to-video");
            assert_eq!(body["reference_videos"], json!([MOVIE]));
            let rejected = provider();
            let failure = run(&rejected, catalog.clone(), &step("tvideo"), &[("model", id), ("refaudio", SOUND)]).unwrap_err();
            assert_eq!(failure.code, Some(ErrorCode::InvalidInput));
            assert!(rejected.requests().is_empty());
        }
    }
}

#[test]
fn magixx_prefers_the_new_rows_limits_without_rewriting_the_graph() {
    let mut current = magixx()["video"][0].take();
    current["supported_parameters"]["max_prompt_characters"] = 3.into();
    let mut old = magixx()["video"][0].take();
    old["id"] = OLD_MAGIXX.into();
    for rows in [json!([old, current]), json!([current, old])] {
        let catalog = json!({ "video": rows });
        for id in [OLD_MAGIXX, MAGIXX] {
            assert_eq!(nanoodle::cat_item(&catalog, "video", id), Some(&current));
        }
        let provider = provider();
        let mut ctx = provider.ctx();
        ctx.catalog = Some(catalog);
        let scene = node("n", "tvideo", json!({ "model": OLD_MAGIXX, "prompt": "A🌄!" }));
        let workflow = provider.workflow(graph(&[scene], &[])).with_ctx(ctx);
        let result = workflow.run(RunOptions::new()).unwrap();
        assert_eq!(workflow.graph().nodes[0].fields["model"], OLD_MAGIXX);
        assert_eq!(result.prompt_trims[0].cap, 3);
        assert_eq!(provider.requests()[0].body["prompt"], "A🌄");
        assert_eq!(provider.requests()[0].body["model"], MAGIXX);
    }
}

#[test]
fn magixx_without_a_supplied_catalog_fetches_one_row_before_submitting() {
    for id in [MAGIXX, OLD_MAGIXX] {
        let provider = Provider::start(|request| match request.path.as_str() {
            "/api/v1/video-models" => json!({ "data": magixx()["video"] }),
            "/api/generate-video" => json!({ "runId": "job-1" }),
            _ => json!({ "data": { "status": "COMPLETED", "output": { "video": { "url": CLIP } } } }),
        });
        let workflow = provider.workflow(graph(&[step("tvideo")], &[]));
        workflow.run(RunOptions::new().setting("n.model", id)).unwrap();
        let requests = provider.requests();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[0].route(), "GET /api/v1/video-models");
        assert_eq!(requests[0].header("authorization"), None);
        assert_eq!(requests[1].route(), "POST /api/generate-video");
        assert_eq!(requests[1].body["model"], MAGIXX);
        assert_eq!(workflow.graph().nodes[0].fields["model"], "m");
    }
}

#[test]
fn magixx_checks_for_a_row_before_a_writer_can_supply_the_options() {
    for id in [OLD_MAGIXX, MAGIXX] {
        let provider = Provider::start(|_| json!({ "data": [{ "id": "other/magixx" }] }));
        let workflow = provider.workflow(graph(&[
            node("writer", "llm", json!({ "model": "c1", "prompt": "Choose options" })),
            node("n", "tvideo", json!({ "model": id, "prompt": "Scene" })),
        ], &["writer.text > n.modelOpts"]));
        let error = workflow.run(RunOptions::new()).unwrap_err();
        assert_eq!(error.code, Some(ErrorCode::UnsupportedModelInput));
        assert!(error.message.contains("magixx"));
        assert_eq!(provider.routes(), ["GET /api/v1/video-models"]);
    }
}

#[test]
fn magixx_waits_when_a_writer_can_change_the_model_itself() {
    for (saved, chosen, sent) in [("other", OLD_MAGIXX, MAGIXX), (OLD_MAGIXX, "other", "other")] {
        let provider = Provider::start(move |request| match request.path.as_str() {
            "/api/v1/chat/completions" => json!({ "choices": [{ "message": { "content": chosen } }] }),
            "/api/generate-video" => json!({ "runId": "job-1" }),
            _ => json!({ "data": { "status": "COMPLETED", "output": { "video": { "url": CLIP } } } }),
        });
        let mut ctx = provider.ctx();
        // A supplied nonempty list is final, even if the writer picks a plain model absent from it.
        ctx.catalog = Some(if sent == MAGIXX { magixx() } else { video(json!({ "id": "unrelated" })) });
        let workflow = provider.workflow(graph(&[
            node("writer", "llm", json!({ "model": "c1", "prompt": "Choose a model" })),
            node("n", "tvideo", json!({ "model": saved, "prompt": "Scene" })),
        ], &["writer.text > n.model"])).with_ctx(ctx);
        workflow.run(RunOptions::new()).unwrap();
        let requests = provider.requests();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[0].route(), "POST /api/v1/chat/completions");
        assert_eq!(requests[1].route(), "POST /api/generate-video");
        assert_eq!(requests[1].body["model"], sent);
    }
}

#[test]
fn unresolved_video_models_share_one_list_before_the_writer_runs() {
    let provider = Provider::start(|request| match request.path.as_str() {
        "/api/v1/video-models" => json!({ "data": magixx()["video"] }),
        "/api/v1/chat/completions" => json!({ "choices": [{ "message": { "content": OLD_MAGIXX } }] }),
        "/api/generate-video" => json!({ "runId": request.body["prompt"] }),
        _ => json!({ "data": { "status": "COMPLETED", "output": { "video": { "url": CLIP } } } }),
    });
    let movie = |ty| node(ty, ty, json!({ "model": "plain", "prompt": ty }));
    let workflow = provider.workflow(graph(&[
        node("writer", "llm", json!({ "model": "c1", "prompt": "Choose a model" })),
        node("pic", "text", json!({ "text": PIC })), node("clip", "text", json!({ "text": MOVIE })),
        movie("tvideo"), movie("ivideo"), movie("vedit"),
    ], &[
        "writer.text > tvideo.model", "writer.text > ivideo.model", "writer.text > vedit.model",
        "pic.text > ivideo.image", "clip.text > vedit.video",
    ]));
    let result = workflow.run(RunOptions::new());
    let requests = provider.requests();
    assert_eq!(requests[0].route(), "GET /api/v1/video-models");
    assert!(!requests[0].headers.iter().any(|(_, value)| value.contains("test-key")));
    assert_eq!(requests[1].route(), "POST /api/v1/chat/completions");
    result.unwrap();
    assert_eq!(requests.iter().filter(|r| r.path == "/api/v1/video-models").count(), 1);
    let submits: Vec<_> = requests.iter().filter(|r| r.path == "/api/generate-video").collect();
    assert_eq!(submits.len(), 3);
    assert!(submits.iter().all(|r| r.body["model"] == MAGIXX));
    let edit = submits.iter().find(|r| r.body["prompt"] == "vedit").unwrap();
    assert_eq!(edit.body["mode"], "video-edit");
}

#[test]
fn a_known_plain_video_model_needs_no_list_even_on_a_wire() {
    let host = provider();
    let plain = node("model", "text", json!({ "text": "plain" }));
    let workflow = host.workflow(graph(&[plain, magixx_step("tvideo", json!({}))], &["model.text > n.model"]));
    workflow.run(RunOptions::new()).unwrap();
    let requests = host.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].route(), "POST /api/generate-video");
    assert_eq!(requests[0].body["model"], "plain");
}

#[test]
fn magixx_options_cannot_reselect_the_model_after_an_override() {
    let catalog = json!({ "video": [magixx()["video"][0], pixverse()["video"][0]] });
    for stale in [OLD_MAGIXX, MAGIXX] {
        let host = provider();
        let mut ctx = host.ctx();
        ctx.catalog = Some(catalog.clone());
        let saved = node("n", "tvideo", json!({
            "model": OLD_MAGIXX, "prompt": "Rain", "modelOpts": { "model": stale, "provider": "auto" }
        }));
        let workflow = host.workflow(graph(&[saved], &[])).with_ctx(ctx);
        workflow.run(RunOptions::new().setting("n.model", PIXVERSE)).unwrap();
        assert_eq!(host.requests()[0].body, json!({ "model": PIXVERSE, "prompt": "Rain", "provider": "auto" }));
        assert_eq!(workflow.graph().nodes[0].fields["modelOpts"]["model"], stale);
    }
}

#[test]
fn a_video_options_wire_cannot_select_magixx_on_another_job() {
    for id in [MAGIXX, OLD_MAGIXX, "  magixx  ", " wavespeed-ai/magixx "] {
        let options = json!({ "model": id, "prompt": "Override", "seed": 12 }).to_string();
        for (ty, media) in VIDEO_INPUTS {
            let mut wires = media.to_vec();
            wires.push(("modelOpts", options.as_str()));
            let (body, _) = sent(json!({}), &step(ty), &wires);
            assert_eq!(body["model"], "m", "{ty} {id}");
            assert_eq!(body["prompt"], "Override");
            assert_eq!(body["seed"], 12);
        }
    }
}

#[test]
fn magixx_dispatch_keeps_unrelated_video_and_3d_model_overrides() {
    for (ty, selected, other) in [
        ("tvideo", "v/cheap", "v/dear"), ("tvideo", "v/cheap", "other/magixx"),
        ("tvideo", "v/cheap", "Magixx"), ("model3d", "m/cheap", OLD_MAGIXX), ("model3d", MAGIXX, "m/dear"),
    ] {
        let job = node("n", ty, json!({ "model": selected, "prompt": "Scene", "modelOpts": { "model": other } }));
        let (body, _) = sent(json!({}), &job, &[]);
        assert_eq!(body["model"], other, "{ty} {selected}");
    }
}

#[test]
fn magixx_alias_is_exact_and_video_only() {
    let catalog = json!({ "chat": [{ "id": MAGIXX }, { "id": OLD_MAGIXX }] });
    assert_eq!(nanoodle::cat_item(&catalog, "chat", OLD_MAGIXX).unwrap()["id"], OLD_MAGIXX);
    let chat = node("n", "llm", json!({ "model": OLD_MAGIXX, "prompt": "Hi" }));
    let provider = Provider::echo();
    run(&provider, catalog, &chat, &[]).unwrap();
    assert_eq!(provider.requests()[0].body["model"], OLD_MAGIXX);
    for other in ["wavespeed-ai/magixx-fast", "Magixx", "other/magixx"] {
        let other_step = node("n", "tvideo", json!({ "model": other, "prompt": "Rain" }));
        let (body, _) = sent(magixx(), &other_step, &[]);
        assert_eq!(body, json!({ "model": other, "prompt": "Rain" }));
    }
}

#[test]
fn magixx_uses_the_source_shape_and_only_an_extension_gets_a_length() {
    let mut edit = magixx_step("vedit", json!({
        "mode": "auto", "video_url": CLIP, "duration": 15, "seconds": 12, "aspect_ratio": "4:3", "aspect": "4:3", "generateAudio": "Off", "seed": "0"
    }));
    edit["fields"]["aspect"] = "1:1".into();
    edit["fields"]["duration"] = 30.into();
    edit["fields"]["resolution"] = "4k".into();
    let (body, _) = sent(magixx(), &edit, &[("video", MOVIE), ("ref", PIC)]);
    assert_eq!(body, json!({
        "model": MAGIXX, "prompt": "Scene", "mode": "video-edit", "resolution": "4k",
        "videoDataUrl": MOVIE, "reference_images": [PIC], "generate_audio": false, "seed": 0
    }));
    edit["fields"]["modelOpts"] = json!({ "task": "extend", "audios": [VOICE], "aspect_ratio": "4:3" });
    let (body, _) = sent(magixx(), &edit, &[("video", CLIP)]);
    assert_eq!(body, json!({
        "model": MAGIXX, "prompt": "Scene", "mode": "video-extend", "task": "extend", "resolution": "4k",
        "duration": 30, "videoUrl": CLIP, "reference_audios": [VOICE]
    }));
}

#[test]
fn magixx_counts_the_first_frame_and_wires_replace_saved_media_under_any_alias() {
    let mut still = magixx_step("ivideo", json!({
        "model": "old", "prompt": "old", "image_url": "old", "referenceImages": vec![PIC; 9], "referenceVideos": ["old"],
        "audios": ["old"], "generate_audio": false, "generateAudio": true, "seed": "2147483647"
    }));
    let (body, _) = sent(magixx(), &still, &[("image", PIC), ("refvideo2", MOVIE), ("refvideo", CLIP), ("refaudio", VOICE)]);
    assert_eq!(body, json!({
        "model": MAGIXX, "prompt": "Scene", "mode": "reference-to-video", "resolution": "720p", "duration": "5",
        "imageDataUrl": PIC, "reference_images": vec![PIC; 9], "reference_videos": [CLIP, MOVIE], "reference_audios": [VOICE],
        "generate_audio": false, "seed": 2147483647
    }));
    still["fields"]["modelOpts"] = json!({ "mode": "reference-to-video" });
    let (body, _) = sent(magixx(), &still, &[("image", PIC)]);
    assert_eq!(body["imageDataUrl"], PIC);
    assert!(body.get("reference_images").is_none());
    still["fields"]["modelOpts"] = json!({ "end_image": PIC });
    let (body, _) = sent(magixx(), &still, &[("image", PIC)]);
    assert_eq!(body["lastImageUrl"], PIC);
}

#[test]
fn magixx_refuses_invalid_saved_options_before_a_submit() {
    use ErrorCode::{InvalidInput, InvalidSetting, MissingInput, UnsupportedModelInput};
    for (ty, options, code) in [
        ("lipsync", json!({}), InvalidSetting),
        ("vedit", json!({ "mode": "video-edit", "task": "extend" }), InvalidSetting),
        ("vedit", json!({ "mode": "reference-to-video" }), InvalidSetting),
        ("vedit", json!({ "referenceAudios": [VOICE] }), UnsupportedModelInput),
        ("vedit", json!({ "task": "extend", "videos": [CLIP] }), UnsupportedModelInput),
        ("tvideo", json!({ "task": "edit" }), InvalidSetting),
        ("tvideo", json!({ "mode": "reference-to-video" }), MissingInput),
        ("tvideo", json!({ "mode": "text-to-video", "images": [PIC] }), UnsupportedModelInput),
        ("tvideo", json!({ "videoDataUrl": MOVIE }), UnsupportedModelInput),
        ("ivideo", json!({ "audios": [VOICE], "end_image": PIC }), UnsupportedModelInput),
        ("ivideo", json!({ "images": vec![PIC; 10] }), InvalidSetting),
        ("tvideo", json!({ "referenceVideos": vec![CLIP; 4] }), InvalidSetting),
        ("tvideo", json!({ "reference_images": PIC }), InvalidSetting),
        ("tvideo", json!({ "reference_images": [PIC, "  "] }), InvalidSetting),
        ("tvideo", json!({ "reference_videos": [null] }), InvalidSetting),
        ("tvideo", json!({ "reference_audios": [VOICE, SOUND] }), InvalidInput),
        ("tvideo", json!({ "reference_audios": ["https://localhost/test.wav"] }), InvalidInput),
        ("tvideo", json!({ "images": ["https://name:pass@files.example.test/pic.png"] }), InvalidInput),
        ("tvideo", json!({ "reference_videos": ["data:video/mp4;base64,"] }), InvalidInput),
        ("tvideo", json!({ "reference_videos": ["http://cdn.example.test/clip.mp4"] }), InvalidInput),
        ("tvideo", json!({ "seed": -2 }), InvalidSetting),
        ("tvideo", json!({ "seed": "1.5" }), InvalidSetting),
        ("tvideo", json!({ "seed": true }), InvalidSetting),
        ("tvideo", json!({ "generateAudio": "sometimes" }), InvalidSetting),
    ] {
        let provider = provider();
        let wires = match ty {
            "lipsync" => &[("image", PIC), ("audio", SOUND)][..],
            "vedit" => &[("video", CLIP)],
            "ivideo" => &[("image", PIC)],
            _ => &[],
        };
        let failure = run(&provider, magixx(), &magixx_step(ty, options.clone()), wires).unwrap_err();
        assert_eq!(failure.code, Some(code), "{ty} {options}: {failure}");
        assert!(provider.requests().is_empty(), "{ty} {options}");
    }
}

#[test]
fn magixx_checks_reference_links_before_a_prompt_is_written() {
    let provider = provider();
    let mut ctx = provider.ctx();
    ctx.catalog = Some(magixx());
    let workflow = graph(&[
        node("writer", "llm", json!({ "model": "c1", "prompt": "Describe the scene" })),
        node("clip", "text", json!({ "text": CLIP })),
        node("a", "text", json!({ "text": VOICE })),
        node("b", "text", json!({ "text": "http://cdn.example.test/sound.wav" })),
        magixx_step("vedit", json!({ "task": "extend" })),
    ], &["writer.text > n.prompt", "clip.text > n.video", "a.text > n.refaudio", "b.text > n.refaudio2"]);
    let failure = provider.workflow(workflow).with_ctx(ctx).run(RunOptions::new()).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::InvalidInput), "{failure}");
    assert!(provider.requests().is_empty());
}

#[test]
fn magixx_requires_its_row_but_legacy_magi_does_not() {
    let provider = provider();
    let failure = run(&provider, json!({}), &magixx_step("tvideo", json!({})), &[]).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::UnsupportedModelInput), "{failure}");
    let requests = provider.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!((&*requests[0].method, &*requests[0].path), ("GET", "/api/v1/video-models"));
    for legacy in ["sand-ai/magi-2", "sand-ai/magi-2.5"] {
        let old = node("n", "tvideo", json!({ "model": legacy, "prompt": "Scene", "duration": "8" }));
        let (body, _) = sent(json!({}), &old, &[]);
        assert_eq!(body, json!({ "model": legacy, "prompt": "Scene", "duration": "8" }));
    }
}

#[test]
fn magixx_counts_trimmed_utf16_units_without_splitting_a_character() {
    let mut scene = magixx_step("tvideo", json!({}));
    let start = "a".repeat(14998);
    let fits = format!("{start}🌄");
    for (prompt, expected, trim) in [
        (format!("   {fits}   "), fits.clone(), None),
        (format!("   {fits}!"), fits.clone(), Some((15004, 15000, 15000))),
        (format!("{start}x🌄"), format!("{start}x"), Some((15001, 14999, 15000))),
    ] {
        scene["fields"]["prompt"] = prompt.into();
        let provider = provider();
        let result = run(&provider, magixx(), &scene, &[]).unwrap();
        assert_eq!(result.prompt_trims.first().map(|t| (t.from, t.to, t.cap)), trim);
        assert_eq!(provider.requests()[0].body["prompt"], expected);
    }
    let mut catalog = magixx();
    catalog["video"][0]["supported_parameters"]["prompt_length"]["unit"] = "tokens".into();
    let (body, _) = sent(catalog, &scene, &[]);
    assert_eq!(body["prompt"], scene["fields"]["prompt"]);
}

#[test]
fn magixx_rechecks_a_link_that_is_only_known_at_run_time() {
    let provider = Provider::start(|_| json!({
        "choices": [{ "message": { "content": "https://user@files.example.test/song.wav" } }]
    }));
    let mut ctx = provider.ctx();
    ctx.catalog = Some(magixx());
    let workflow = graph(&[
        node("writer", "llm", json!({ "model": "c1", "prompt": "Give me the sound link" })),
        magixx_step("tvideo", json!({})),
    ], &["writer.text > n.refaudio"]);
    let failure = provider.workflow(workflow).with_ctx(ctx).run(RunOptions::new()).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::InvalidInput), "{failure}");
    let requests = provider.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/api/v1/chat/completions");
}

#[test]
fn incompatible_video_inputs_stop_the_run_even_before_a_model_writes_the_options() {
    let sync = video(json!({
        "architecture": { "modality": "video+audio->video" },
        "capabilities": { "video_to_video": true, "image_to_video": false, "audio_input": true }
    }));
    let text = video(json!({
        "architecture": { "modality": "text->video" },
        "capabilities": { "text_to_video": true, "image_to_video": false, "audio_input": false, "video_to_video": false }
    }));
    for (ty, catalog, why) in [
        ("lipsync", sync.clone(), "This model needs a video. Use it on the Video edit step."),
        ("lipsync", video(json!({
            "architecture": { "modality": "text+image+video->video" }, "capabilities": { "video_to_video": true },
            "supported_parameters": { "parameters": { "videoUrl": { "required": true } } }
        })), "This model needs a video. Use it on the Video edit step."),
        ("ivideo", text.clone(), "This model takes text only. Use it on the Text→Video step."),
        ("lipsync", text.clone(), "This model takes text only. Use it on the Text→Video step."),
        ("vedit", text.clone(), "This model takes text only. Use it on the Text→Video step."),
    ] {
        for pending in [false, true] {
            let provider = provider();
            let mut ctx = provider.ctx();
            ctx.catalog = Some(catalog.clone());
            let mut wires = match ty {
                "vedit" => vec!["clip.text > n.video"],
                "lipsync" => vec!["photo.text > n.image", "voice.text > n.audio"],
                _ => vec!["photo.text > n.image"],
            };
            if pending {
                wires.push("writer.text > n.modelOpts");
            }
            let workflow = graph(&[
                node("writer", "llm", json!({ "model": "c1", "prompt": "Choose video settings" })),
                node("photo", "text", json!({ "text": PIC })), node("voice", "text", json!({ "text": SOUND })),
                node("clip", "text", json!({ "text": CLIP })), step(ty),
            ], &wires);
            let error = provider.workflow(workflow).with_ctx(ctx).run(RunOptions::new()).unwrap_err();
            assert_eq!(error.code, Some(ErrorCode::UnsupportedModelInput), "{ty} {pending}: {error}");
            assert!(error.message.contains(why), "{error}");
            assert!(provider.requests().is_empty());
        }
    }
    let (body, _) = sent(sync, &step("vedit"), &[("video", CLIP), ("audio", SOUND)]);
    assert_eq!(body["videoUrl"], CLIP);
    assert_eq!(body["audioDataUrl"], SOUND);
    let (body, _) = sent(text, &step("tvideo"), &[]);
    assert_eq!(body["prompt"], "p");
}

#[test]
fn magixx_checks_what_a_wire_to_the_options_cannot_change() {
    for (ty, prompt, error) in [
        ("lipsync", "Speak", Some(ErrorCode::InvalidSetting)),
        ("ivideo", "", Some(ErrorCode::MissingInput)),
        ("vedit", "", Some(ErrorCode::MissingInput)),
        ("ivideo", "", None), // both the prompt and the options arrive later
    ] {
        let provider = Provider::start(|request| match request.path.as_str() {
            "/api/v1/chat/completions" => {
                let content = if request.body["model"] == "settings" { "{}" } else { "Sunrise" };
                json!({ "choices": [{ "message": { "content": content } }] })
            }
            "/api/generate-video" => json!({ "runId": "job-1" }),
            _ => json!({ "data": { "status": "COMPLETED", "output": { "video": { "url": CLIP } } } }),
        });
        let mut ctx = provider.ctx();
        let mut catalog = magixx();
        // Even a catalog with too many potential jobs to enumerate must fail early.
        let choices: Vec<_> = (1..=501).map(|value| json!({ "value": value })).collect();
        catalog["video"][0]["supported_parameters"]["parameters"]["people"]["options"] = choices.into();
        ctx.catalog = Some(catalog);
        let mut wires = vec!["writer.text > n.modelOpts"];
        wires.push(if ty == "vedit" { "source.text > n.video" } else { "photo.text > n.image" });
        if ty == "lipsync" {
            wires.push("voice.text > n.audio");
        }
        let mut nodes = vec![
            node("n", ty, json!({ "model": MAGIXX, "prompt": prompt })),
            node("writer", "llm", json!({ "model": "settings", "prompt": "Choose options" })),
            node("photo", "text", json!({ "text": PIC })), node("source", "text", json!({ "text": CLIP })),
            node("voice", "text", json!({ "text": SOUND })),
        ];
        if error.is_none() {
            nodes.push(node("scene", "llm", json!({ "model": "scene", "prompt": "Describe the scene" })));
            wires.push("scene.text > n.prompt");
        }
        let result = provider.workflow(graph(&nodes, &wires)).with_ctx(ctx).run(RunOptions::new());
        if let Some(code) = error {
            assert_eq!(result.unwrap_err().code, Some(code), "{ty}");
            assert!(provider.requests().is_empty(), "{ty}");
        } else {
            assert_eq!(result.unwrap().nodes["n"].run_id.as_deref(), Some("job-1"));
            let submits: Vec<_> = provider.requests().into_iter().filter(|r| r.path == "/api/generate-video").collect();
            assert_eq!(submits.len(), 1);
            assert_eq!(submits[0].body["prompt"], "Sunrise");
        }
    }
}

const PIXVERSE: &str = "pixverse-v7";

fn pixverse() -> Value {
    video(json!({
        "id": PIXVERSE, "supported_parameters": { "parameters": {
            "provider": { "type": "string", "enum": ["auto", "fal"] },
            "mode": { "type": "select", "default": "auto", "options": [
                { "value": "auto" }, { "value": "text-to-video" }, { "value": "image-to-video" }, { "value": "reference-to-video" }
            ] },
            "reference_images": { "type": "array", "aliases": ["images", "image_urls", "referenceImages"] },
            "imageUrl": { "type": "string", "aliases": ["image", "image_url", "imageDataUrl"] }
        } }
    }))
}

fn fal(ty: &str, mut options: Value) -> Value {
    options["provider"] = " FAL ".into();
    node("n", ty, json!({ "model": PIXVERSE, "prompt": "Rain", "modelOpts": options }))
}

#[test]
fn pixverse_fal_rejects_other_inputs_even_without_the_catalog() {
    let empty = json!({ "video": [] });
    for key in [
        "reference_images", "images", "referenceImages", "image_urls",
        "reference_videos", "videos", "referenceVideos", "video_urls", "videoUrl",
        "reference_audios", "audios", "referenceAudios", "audio_urls", "audioUrl",
        "videoDataUrl", "audioDataUrl", "last_image",
    ] {
        refused(empty.clone(), &fal("tvideo", json!({ (key): [CLIP] })), &[]);
    }
    for options in [
        json!({ "mode": "reference-to-video" }), json!({ "task": "edit" }), json!({ "mode": "image-to-video" }),
        json!({ "image": [PIC] }), json!({ "image": PIC, "imageUrl": PIC }), json!({ "image": PIC, "mode": "text-to-video" }),
    ] {
        refused(empty.clone(), &fal("tvideo", options), &[]);
    }
    for (port, input) in [("ref1", PIC), ("refvideo2", CLIP), ("refaudio", VOICE), ("presenter_audio", VOICE)] {
        refused(empty.clone(), &fal("tvideo", json!({})), &[(port, input)]);
    }
    for port in ["endframe", "middle1"] {
        refused(empty.clone(), &fal("ivideo", json!({})), &[("image", PIC), (port, PIC)]);
    }
    refused(empty.clone(), &fal("vedit", json!({})), &[("video", CLIP)]);
    refused(empty, &fal("lipsync", json!({})), &[("audio", SOUND), ("image", PIC)]);
}

#[test]
fn pixverse_fal_sends_one_start_frame_and_only_the_checked_prompt() {
    let start = fal("tvideo", json!({ "image_url": PIC, "mode": " IMAGE-TO-VIDEO ", "task": " Generate " }));
    let (body, _) = sent(pixverse(), &start, &[]);
    assert_eq!(body, json!({
        "model": PIXVERSE, "prompt": "Rain", "provider": "fal", "image_url": PIC, "mode": "image-to-video", "task": "generate"
    }));
    let boundary = "🌟".repeat(512);
    let mut start = fal("ivideo", json!({ "image": CLIP, "imageUrl": CLIP, "model": "old", "prompt": "stale" }));
    start["fields"]["prompt"] = format!("{boundary}!").into();
    let (body, _) = sent(pixverse(), &start, &[("image", PIC), ("prompt", &format!("  {boundary}  "))]);
    assert_eq!(body, json!({ "model": PIXVERSE, "prompt": boundary, "provider": "fal", "imageDataUrl": PIC }));
    refused(pixverse(), &start, &[("image", PIC)]);

    start["fields"]["model"] = "another-model".into();
    start["fields"]["modelOpts"] = json!({ "provider": "fal" });
    let (body, _) = sent(json!({ "video": [] }), &start, &[("image", PIC)]);
    assert_eq!(body["prompt"], format!("{boundary}!"));
}

#[test]
fn pixverse_checks_static_wires_before_an_unrelated_writer() {
    for (port, text, code) in [
        ("prompt", format!("{}!", "🌟".repeat(512)), ErrorCode::UnsupportedModelInput),
        ("prompt", "  ".to_owned(), ErrorCode::MissingInput),
        ("modelOpts", json!({ "provider": "fal", "videos": [CLIP] }).to_string(), ErrorCode::UnsupportedModelInput),
    ] {
        let provider = provider();
        let mut ctx = provider.ctx();
        ctx.catalog = Some(pixverse());
        let workflow = graph(&[
            node("writer", "llm", json!({ "model": "c1", "prompt": "Describe a scene" })),
            node("frame", "text", json!({ "text": PIC })), node("control", "text", json!({ "text": text })),
            fal("ivideo", json!({})),
        ], &["frame.text > n.image", &format!("control.text > n.{port}")]);
        let error = provider.workflow(workflow).with_ctx(ctx).run(RunOptions::new()).unwrap_err();
        assert_eq!(error.code, Some(code), "{port}: {error}");
        assert!(provider.requests().is_empty());
    }
}

fn video_writer(text: &str) -> Provider {
    let content = text.to_owned();
    Provider::start(move |request| match request.path.as_str() {
        "/api/v1/chat/completions" => json!({ "choices": [{ "message": { "content": content } }] }),
        "/api/generate-video" => json!({ "runId": "job-1" }),
        _ => json!({ "data": { "status": "COMPLETED", "output": { "video": { "url": CLIP } } } }),
    })
}

#[test]
fn pixverse_checks_the_final_provider_and_prompt_after_a_writer() {
    let long = format!("{}!", "🌟".repeat(512));
    for (port, written, saved, accepted) in [
        ("modelOpts.provider", "auto", "fal", true), ("modelOpts.provider", "fal", "auto", false),
        ("modelOpts", r#"{"provider":"fal"}"#, "auto", false), ("modelOpts", r#"{"provider":"auto"}"#, "fal", true),
        ("prompt", "Rain", "fal", true), ("prompt", &long, "fal", false),
    ] {
        let provider = video_writer(written);
        let mut ctx = provider.ctx();
        ctx.catalog = Some(pixverse());
        let link = format!("writer.text > n.{port}");
        let mut wires = vec![link.as_str()];
        if port != "prompt" {
            wires.push("frame.text > n.ref1");
        }
        let prompt = if port == "prompt" && accepted { long.as_str() } else { "Rain" };
        let workflow = graph(&[
            node("writer", "llm", json!({ "model": "c1", "prompt": "Choose" })),
            node("frame", "text", json!({ "text": PIC })),
            node("n", "tvideo", json!({ "model": PIXVERSE, "prompt": prompt, "modelOpts": { "provider": saved } })),
        ], &wires);
        let result = provider.workflow(workflow).with_ctx(ctx).run(RunOptions::new());
        let posts: Vec<_> = provider.requests().into_iter().filter(|r| r.method == "POST").collect();
        assert_eq!(posts.len(), 1 + usize::from(accepted), "{port} {saved}");
        assert_eq!(posts[0].path, "/api/v1/chat/completions");
        if accepted {
            assert_eq!(result.unwrap().nodes["n"].run_id.as_deref(), Some("job-1"));
            assert_eq!(posts[1].body["prompt"], "Rain");
            if port != "prompt" {
                assert_eq!(posts[1].body["provider"], "auto");
                assert_eq!(posts[1].body["reference_images"], json!([PIC]));
            }
        } else {
            assert_eq!(result.unwrap_err().code, Some(ErrorCode::UnsupportedModelInput));
        }
    }
}

#[test]
fn pixverse_provider_wire_wins_over_both_known_and_pending_options() {
    for pending in [false, true] {
        for (forced, reference) in [("fal", true), ("auto", true), ("fal", false)] {
            let provider = video_writer(r#"{"provider":"fal"}"#);
            let mut ctx = provider.ctx();
            ctx.catalog = Some(pixverse());
            let options = if forced == "fal" { "auto" } else { "fal" };
            let mut wires = vec!["provider.text > n.modelOpts.provider", if pending { "writer.text > n.modelOpts" } else { "fixed.text > n.modelOpts" }];
            if reference {
                wires.push("frame.text > n.ref1");
            }
            let workflow = graph(&[
                node("writer", "llm", json!({ "model": "c1", "prompt": "Choose settings" })),
                node("fixed", "text", json!({ "text": json!({ "provider": options }).to_string() })),
                node("provider", "text", json!({ "text": forced })), node("frame", "text", json!({ "text": PIC })),
                fal("tvideo", json!({ "task": "edit" })),
            ], &wires);
            let result = provider.workflow(workflow).with_ctx(ctx).run(RunOptions::new());
            if forced == "fal" && reference {
                assert_eq!(result.unwrap_err().code, Some(ErrorCode::UnsupportedModelInput));
                assert!(provider.requests().is_empty(), "pending {pending}");
            } else {
                assert_eq!(result.unwrap().nodes["n"].run_id.as_deref(), Some("job-1"));
                let submit = provider.requests().into_iter().find(|r| r.path == "/api/generate-video").unwrap();
                assert_eq!(submit.body["provider"], forced);
                assert!(submit.body.get("task").is_none());
            }
        }
    }
}
