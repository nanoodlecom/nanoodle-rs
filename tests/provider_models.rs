//! What each kind of model is sent: its own knobs, its limits, and what the
//! catalog says it takes. All providers here are servers on this machine.

mod common;

use common::{chat, data_url, graph, node, noise, Provider, Reply};
use nanoodle::{ErrorCode, RunFailure, RunOptions, RunResult, Workflow};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

const PIC: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
const CLIP: &str = "data:audio/wav;base64,UklGRiQAAABXQVZF";

/// Answers any generation request well.
fn provider() -> Provider {
    Provider::start(|request| match request.path.as_str() {
        "/v1/images/generations" => json!({ "data": [{ "b64_json": "iVBORw0KGgo=" }], "cost": 0.02 }),
        "/api/v1/audio/speech" => json!({ "url": "https://files.example.test/a.mp3", "cost": 0.02 }),
        "/api/v1/audio/transcriptions" => json!({ "text": "words", "cost": 0.02 }),
        "/api/v1/chat/completions" => chat("words", 0.02),
        "/api/v1/image-models" | "/api/v1/audio-models" => json!({ "data": [] }),
        other => panic!("unexpected {other}"),
    })
}

/// Run one step with media on its ports.
fn run(provider: &Provider, catalog: Value, step: Value, wires: &[(&str, &str)]) -> Result<RunResult, RunFailure> {
    let mut nodes = vec![step];
    let mut links = Vec::new();
    for (i, (port, value)) in wires.iter().enumerate() {
        let (ty, field) = if value.starts_with("data:audio") { ("aupload", "audio") } else { ("upload", "image") };
        nodes.push(node(&format!("u{i}"), ty, json!({ field: value })));
        links.push(format!("u{i}.{field} > n.{port}"));
    }
    let links: Vec<&str> = links.iter().map(String::as_str).collect();
    let mut ctx = provider.ctx();
    ctx.catalog = Some(catalog);
    Workflow::from_json(&graph(&nodes, &links).to_string()).unwrap().with_ctx(ctx).run(RunOptions::new())
}

/// A GIF of noise in 255 colors and see-through spots.
fn noise_gif(width: u16, height: u16) -> String {
    let mut seed = 1_u32;
    let mut random = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 24) as u8
    };
    let size = [width.to_le_bytes(), height.to_le_bytes()].concat();
    let mut gif = [b"GIF89a", &size[..], &[0xf7, 0, 0]].concat();
    gif.extend((0..768).map(|_| random()));
    gif.extend([&[0x21, 0xf9, 4, 1, 0, 0, 0, 0, 0x2c, 0, 0, 0, 0], &size[..], &[0, 8]].concat());
    // Codes of 9 bits. Code 256 clears the table before they get longer.
    let (mut bits, mut held, mut data) = (0_u32, 0, Vec::new());
    let mut put = |code: u32| {
        bits |= code << held;
        held += 9;
        while held >= 8 {
            data.push(bits as u8);
            bits >>= 8;
            held -= 8;
        }
    };
    for at in 0..u32::from(width) * u32::from(height) {
        if at % 200 == 0 { put(256) }
        put(random().into());
    }
    put(257);
    put(0);
    for block in data.chunks(255) {
        gif.push(block.len() as u8);
        gif.extend(block);
    }
    gif.extend([0, 0x3b]);
    data_url("image/gif", &gif)
}

fn step(ty: &str, fields: Value) -> Value {
    let mut all = json!({ "model": "m", "prompt": "p" });
    all.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
    node("n", ty, all)
}

/// The body of the only request this step makes.
fn sent(catalog: Value, step: Value, wires: &[(&str, &str)]) -> Value {
    let provider = provider();
    run(&provider, catalog, step, wires).unwrap_or_else(|e| panic!("{}", e.message));
    let paid: Vec<_> = provider.requests().into_iter().filter(|request| request.method == "POST").collect();
    let [request] = &paid[..] else { panic!("one request") };
    request.body.clone()
}

/// The code of a step that is refused before anything is sent.
fn refused(catalog: Value, step: Value, wires: &[(&str, &str)]) -> ErrorCode {
    let provider = provider();
    let failure = run(&provider, catalog, step, wires).unwrap_err();
    assert!(provider.requests().is_empty(), "nothing was sent");
    assert!(failure.result.is_none_or(|result| result.cost_exact));
    failure.code.unwrap_or_else(|| panic!("no code: {}", failure.message))
}

#[test]
fn image_steps_send_loras_in_the_form_their_model_takes() {
    let file = |name: &str| format!("https://files.example.test/{name}.safetensors");
    let loras = json!([{ "url": file("a"), "strength": "0.5" }, { "url": " " }, { "url": file("b"), "strength": "much" }]);
    let fields = |model: &str| json!({ "model": model, "loras": loras });
    let numbered = json!({ "lora_url_1": file("a"), "lora_scale_1": 0.5, "lora_url_2": file("b"), "lora_scale_2": 1 });
    let single = json!({ "lora_url": file("a"), "lora_strength": 0.5 });
    let source: &[(&str, &str)] = &[("image", PIC)];
    for (ty, wires, model, keys) in [
        ("image", &[][..], " flux-2-klein-9b ", &numbered),
        ("edit", source, "flux-2-klein-9b", &numbered),
        ("inpaint", &[("image", PIC), ("mask", PIC)], "flux-lora", &single),
        ("image", &[], "flux-lora", &single),
        ("image", &[], "p-image-lora", &json!({ "lora_weights": file("a"), "lora_scale": 0.5 })),
        // These would refuse the parameters.
        ("image", &[], "flux-2-pro", &json!({})),
        ("image", &[], "flux-lora-inpaint", &json!({})),
        ("image", &[], "plain", &json!({})),
    ] {
        let body = sent(json!({}), step(ty, fields(model)), wires);
        let got: Value = body.as_object().unwrap().iter().filter(|(key, _)| key.starts_with("lora")).map(|(k, v)| (k.clone(), v.clone())).collect();
        assert_eq!(&got, keys, "{ty} {model}");
    }
    let old = json!({ "model": "flux-lora", "loraUrl": "https://huggingface.co/a/b/blob/main/x.safetensors", "loraStrength": 0.7 });
    let body = sent(json!({}), step("image", old), &[]);
    assert_eq!((&body["lora_url"], &body["lora_strength"]), (&json!("https://huggingface.co/a/b/resolve/main/x.safetensors"), &json!(0.7)));
}

#[test]
fn a_lora_the_provider_cannot_open_is_refused_before_paying() {
    for url in ["https://civitai.com/models/1", "someone/some-lora", "ftp://x/y.safetensors", "https://huggingface.co/a/b"] {
        for (ty, wires) in [("image", &[][..]), ("edit", &[("image", PIC)])] {
            assert_eq!(refused(json!({}), step(ty, json!({ "model": "flux-lora", "loraUrl": url })), wires), ErrorCode::InvalidSetting);
        }
    }
}

#[test]
fn a_model_chosen_by_its_air_is_sent_with_its_negative_prompt() {
    for (air, want, negative) in [
        (" civitai:12@34 ", "civitai:12@34", true),
        ("12@34", "civitai:12@34", true),
        ("CivitAI:12@34", "civitai:12@34", true),
        ("PERSONA:1@2", "persona:1@2", true),
        ("https://civitai.com/models/12/name?modelVersionId=34", "civitai:12@34", true),
        ("runware:97@3", "runware:97@3", true),
        ("runware:101@1", "runware:101@1", false),
    ] {
        let fields = json!({ "model": "custom-civitai", "customCivitaiAir": air, "negativePrompt": " blur " });
        let body = sent(json!({}), step("image", fields), &[]);
        assert_eq!(body["customCivitaiAir"], want);
        assert_eq!(body.get("negative_prompt"), negative.then(|| json!("blur")).as_ref(), "{air}");
    }
    for air in ["", "civitai:12", "12", "https://civitai.com/models/12", "civitai:12@34 x", "runware:a b@1"] {
        assert_eq!(refused(json!({}), step("image", json!({ "model": "custom-civitai", "customCivitaiAir": air })), &[]), ErrorCode::InvalidSetting, "{air}");
    }
    // An AIR as the model itself. Other models never get the field.
    let fields = json!({ "model": "persona:1@2", "negativePrompt": "blur", "modelOpts": { "negative_prompt": "old" } });
    assert_eq!(sent(json!({}), step("image", fields), &[])["negative_prompt"], "blur");
    assert!(sent(json!({}), step("image", json!({ "negativePrompt": "blur" })), &[]).get("negative_prompt").is_none());
}

#[test]
fn without_a_catalog_only_fibo_takes_its_shape_as_an_aspect_ratio() {
    let model = "bria/fibo-generate-1.5/text-to-image";
    for (fields, ratio) in [
        (json!({ "model": model, "aspect": "16:9" }), json!("16:9")),
        (json!({ "model": model, "aspect": " " }), json!("1:1")),
        (json!({ "model": model, "aspect": "16:9", "modelOpts": { "aspect_ratio": "4:5" } }), json!("16:9")),
        (json!({ "model": model, "aspect": "", "modelOpts": { "aspect_ratio": "4:5" } }), json!("4:5")),
        (json!({ "aspect": "16:9" }), json!(null)),
    ] {
        assert_eq!(sent(json!({}), step("image", fields), &[])["aspect_ratio"], ratio);
    }
}

#[test]
fn a_shape_goes_to_models_that_list_ratios_beside_their_sizes() {
    let catalog = |listed: Value| json!({ "image": [{ "id": "m", "supported_parameters": { "resolutions": ["1k", "2k", "4:3", "3:4"], "aspect_ratio": listed } }] });
    let wide = json!({ "size": "2k", "aspect": "16:9" });
    let ratios = json!(["", "1:1", "16:9"]);
    for (ty, wires) in [("image", &[][..]), ("edit", &[("image", PIC)]), ("inpaint", &[("image", PIC), ("mask", PIC)])] {
        let body = sent(catalog(ratios.clone()), step(ty, wide.clone()), wires);
        assert_eq!((&body["size"], &body["aspect_ratio"]), (&json!("2k"), &json!("16:9")), "{ty}");
    }
    for (listed, fields, ratio) in [
        (&ratios, json!({ "aspect": "0" }), json!("1:1")),
        (&ratios, json!({ "aspect": "16:9", "modelOpts": { "aspect_ratio": "9:16" } }), json!("16:9")),
        (&ratios, json!({ "aspect": "0", "modelOpts": { "aspect_ratio": "9:16" } }), json!("9:16")),
        (&ratios, json!({ "aspect": "16:9", "modelOpts": { "aspect_ratio": " " } }), json!("16:9")),
        (&json!(["", "16:9"]), wide.clone(), json!(null)),
        (&json!(["4:3", "3:4"]), wide.clone(), json!(null)),
        (&json!({ "min": 0.1, "max": 8 }), wide.clone(), json!(null)),
    ] {
        assert_eq!(sent(catalog(listed.clone()), step("image", fields.clone()), &[]).get("aspect_ratio").unwrap_or(&Value::Null), &ratio, "{listed} {fields}");
    }
}

#[test]
fn a_language_goes_out_unless_the_editor_may_have_filled_it_in() {
    let row = |language: Value| json!({ "audio": [{ "id": "m", "supported_parameters": { "language": language } }] });
    let hey = json!({ "values": ["ar", "en", "Auto"] });
    let detects = json!({ "values": ["ar", "en"], "default": "en", "autodetect_when_omitted": true });
    let plain = json!({ "values": ["en", "de"], "default": "de" });
    for (listed, language, goes_out, warned) in [
        (&hey, " en ", true, false), (&hey, "ar", false, true), (&hey, "EN", false, true), (&hey, "auto", false, false), (&hey, " ", false, false),
        (&detects, "ar", false, true), (&detects, "en", false, false),
        (&plain, "en", true, false), (&plain, "de", false, false),
        (&json!({ "values": [] }), "en", false, false), (&json!({ "default": "" }), "en", false, false),
    ] {
        let provider = provider();
        let result = run(&provider, row(listed.clone()), step("tts", json!({ "language": language })), &[]).unwrap();
        let expected = if goes_out { json!(language.trim()) } else { Value::Null };
        assert_eq!(provider.requests()[0].body["language"], expected, "{listed} {language}");
        let codes: Vec<_> = result.warnings.iter().map(|warning| warning.code.unwrap()).collect();
        assert_eq!(codes, vec![ErrorCode::SettingDropped; usize::from(warned)], "{listed} {language}");
    }
    // Somebody picked it: the editor's mark or a wire says so.
    let marked = |mark: Value| json!({ "language": "ar", "languagePicked": mark });
    for (listed, fields, wired, language, warned) in [
        (&hey, marked(json!("ar")), None, json!("ar"), false),
        (&hey, marked(json!(" ar ")), None, json!("ar"), false),
        (&detects, marked(json!("ar")), None, json!("ar"), false),
        (&hey, json!({ "language": "en" }), Some("ar"), json!("ar"), false),
        (&hey, json!({ "language": "ar" }), Some(" ar "), json!("ar"), false),
        // A mark for another language, or none, is no choice of this one.
        (&hey, marked(json!("en")), None, Value::Null, true),
        (&hey, marked(json!("")), None, Value::Null, true),
        (&hey, marked(Value::Null), None, Value::Null, true),
        // What was picked must still be on the list, and Auto stays Auto.
        (&json!({ "values": ["en", "de"] }), marked(json!("ar")), None, Value::Null, true),
        (&hey, marked(json!("ar")), Some("auto"), json!("Auto"), false),
    ] {
        let provider = provider();
        let shown = format!("{listed} {fields} {wired:?}");
        let mut nodes = vec![step("tts", fields)];
        nodes.extend(wired.map(|text| node("t", "text", json!({ "text": text }))));
        let links: &[&str] = if wired.is_some() { &["t.text > n.language"] } else { &[] };
        let mut ctx = provider.ctx();
        ctx.catalog = Some(row(listed.clone()));
        let workflow = Workflow::from_json(&graph(&nodes, links).to_string()).unwrap().with_ctx(ctx);
        let result = workflow.run(RunOptions::new()).unwrap();
        assert_eq!(provider.requests()[0].body["language"], language, "{shown}");
        assert_eq!(result.warnings.len(), usize::from(warned), "{shown}");
    }
    // By hand it always goes out, and nobody is warned.
    let provider = provider();
    let by_hand = json!({ "language": "ar", "extraJson": r#"{"language":"ar"}"# });
    let result = run(&provider, row(hey), step("tts", by_hand), &[]).unwrap();
    assert_eq!((&provider.requests()[0].body["language"], result.warnings.len()), (&json!("ar"), 0));
    assert_eq!(sent(json!({}), step("tts", json!({ "language": "en" })), &[])["language"], Value::Null, "no catalog");
}

#[test]
fn false_zero_and_a_list_of_nothing_are_no_extra_keys() {
    let plain = sent(json!({}), step("tts", json!({})), &[]);
    for nothing in [json!(false), json!(0), json!([]), json!([null])] {
        assert_eq!(sent(json!({}), step("tts", json!({ "extraJson": nothing })), &[]), plain, "{nothing}");
    }
}

#[test]
fn the_catalog_limits_how_many_pictures_go_out_and_come_back() {
    let catalog = |limits: Value| json!({ "image": [{ "id": "m", "supported_parameters": limits }] });
    for (catalog, n) in [(json!({}), 4), (catalog(json!({ "max_output_images": 2 })), 2), (catalog(json!({})), 1), (json!({ "image": [{ "id": "m" }] }), 1)] {
        assert_eq!(sent(catalog, step("image", json!({ "variations": 4 })), &[])["n"], n);
    }
    let sources = [("image", PIC), ("image2", PIC), ("image3", PIC)];
    for (catalog, limit) in [(json!({}), 3), (catalog(json!({ "max_input_images": 2 })), 2), (catalog(json!({})), 1)] {
        let source = &sent(catalog.clone(), step("edit", json!({})), &sources[..limit])["imageDataUrl"];
        assert_eq!(source.as_array().map_or(1, Vec::len), limit);
        if limit < 3 {
            assert_eq!(refused(catalog, step("edit", json!({})), &sources[..=limit]), ErrorCode::UnsupportedModelInput);
        }
    }
}

#[test]
fn a_model_known_to_lack_something_is_not_paid_to_fail() {
    let row = |capabilities: Value| json!({ "chat": [{ "id": "m", "capabilities": capabilities }] });
    let image: &[(&str, &str)] = &[("img1", PIC)];
    let audio: &[(&str, &str)] = &[("audio", CLIP)];
    for (capabilities, wires) in [(json!({ "vision": false }), image), (json!({}), image), (json!({ "vision": true }), audio)] {
        assert_eq!(refused(row(capabilities), step("llm", json!({})), wires), ErrorCode::UnsupportedModelInput);
    }
    for ty in ["vision", "game", "draw2d", "build3d", "trainnet"] {
        assert_eq!(refused(row(json!({})), step(ty, json!({})), &[("image", PIC)]), ErrorCode::UnsupportedModelInput);
    }

    // A row that lists no capabilities says nothing.
    let unknown = json!({ "chat": [{ "id": "m" }] });
    let both = [image[0], audio[0]];
    let fields = json!({ "format": "JSON" });
    let body = sent(unknown, step("llm", fields.clone()), &both);
    let question = body["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(question["content"].as_array().unwrap().len(), 3);
    assert_eq!(body["response_format"]["type"], "json_object");
    let body = sent(row(json!({ "structured_output": false })), step("llm", fields), &[]);
    assert!(body.get("response_format").is_none());
}

#[test]
fn audio_settings_follow_the_catalog_row() {
    let with = |ty: &str, row: Value, fields: Value| {
        let mut item = json!({ "id": "m" });
        item.as_object_mut().unwrap().extend(row.as_object().unwrap().clone());
        let wires: &[(&str, &str)] = if ty == "remix" { &[("audio", CLIP)] } else { &[] };
        let mut body = sent(json!({ "audio": [item] }), step(ty, fields), wires);
        for key in ["model", "input", "audio"] {
            body.as_object_mut().unwrap().remove(key);
        }
        body
    };
    let formats = |values: Value| json!({ "supported_parameters": { "output_format": values } });
    let wav = json!({ "response_format": "wav" });
    let mp3 = json!({ "response_format": "mp3" });
    let none = json!({});
    for ty in ["music", "tts", "remix"] {
        assert_eq!(with(ty, formats(json!({ "values": ["mp3", "wav"] })), wav.clone()), json!({ "output_format": "wav" }));
        assert_eq!(with(ty, formats(json!({ "values": ["mp3", "wav"] })), mp3.clone()), none);
        assert_eq!(with(ty, formats(json!({ "values": ["mp3", "wav"], "default": "wav" })), wav.clone()), none);
        assert_eq!(with(ty, formats(json!({ "values": ["mp3", "wav"], "default": "wav" })), mp3.clone()), json!({ "output_format": "mp3" }));
        assert_eq!(with(ty, formats(json!({ "values": ["flac"] })), wav.clone()), none);
        // A row without the block: only a cover model is known to take none.
        let plain = with(ty, json!({ "supported_parameters": { "voices": [] } }), wav.clone());
        assert_eq!(plain, if ty == "remix" { none.clone() } else { wav.clone() });
        assert_eq!(with(ty, json!({}), wav.clone()), wav);
    }
    let voice = json!({ "voice": "ada" });
    assert_eq!(with("tts", json!({ "supported_parameters": { "voices": ["ada"] } }), voice.clone()), voice);
    assert_eq!(with("tts", json!({ "supported_parameters": {} }), voice), none);
    let length = json!({ "duration": 30 });
    let range = json!({ "min_duration": 5, "max_duration": 60 });
    assert_eq!(with("music", json!({ "supported_parameters": range }), length.clone()), length);
    assert_eq!(with("music", json!({ "supported_parameters": {} }), length.clone()), none);
    assert_eq!(with("remix", json!({ "supported_parameters": range, "pricing": { "per_second": 0.01 } }), length.clone()), length);
    assert_eq!(with("remix", json!({ "supported_parameters": range, "pricing": { "per_run": 0.2 } }), length), none);
}

#[test]
fn speech_options_use_the_declared_format_and_speed_even_for_mp3_and_default_speed() {
    let row = json!({ "audio": [{ "id": "m", "supported_parameters": {
        "response_format": { "values": ["wav", "mp3"], "default": "wav" },
        "speed": { "min": 0.5, "max": 2, "default": 1.25 }
    } }] });
    for (format, speed, sent_format, sent_speed, warnings) in [
        ("mp3", 0.32, json!("mp3"), json!(0.5), 1),
        ("flac", 2.3, Value::Null, json!(2), 2),
        ("wav", 1.25, Value::Null, Value::Null, 0),
        ("mp3", 1.0, json!("mp3"), json!(1), 0),
    ] {
        let provider = provider();
        let voice = step("tts", json!({ "response_format": format, "speed": speed }));
        let result = run(&provider, row.clone(), voice, &[]).unwrap();
        let body = &provider.requests()[0].body;
        assert_eq!((&body["response_format"], &body["speed"]), (&sent_format, &sent_speed));
        assert_eq!(result.warnings.len(), warnings);
        assert!(result.warnings.iter().all(|warning| warning.code == Some(ErrorCode::SettingDropped)));
    }
    let provider = provider();
    let voice = step("tts", json!({ "response_format": "flac", "speed": 3, "extraJson": { "response_format": "ogg", "speed": 4 } }));
    assert!(run(&provider, row, voice, &[]).unwrap().warnings.is_empty());
    assert_eq!(provider.requests()[0].body, json!({ "model": "m", "input": "p", "response_format": "ogg", "speed": 4 }));
}

#[test]
fn speech_options_use_the_same_limits_for_wires_and_refuse_bad_values_before_payment() {
    let row = json!({ "id": "qwen-audio-4-tts", "supported_parameters": {
        "response_format": { "values": ["wav", "mp3"], "default": "wav" },
        "speed": { "min": "0.5", "max": "2", "default": "1" },
        "instructions": { "max_length": "100", "alias": "instruction" }
    } });
    for (format, instructions, valid) in [("mp3", "😀".repeat(100), true), ("flac", "hi".into(), false), ("wav", "😀".repeat(101), false)] {
        let provider = provider();
        let mut ctx = provider.ctx();
        ctx.catalog = Some(json!({ "audio": [row] }));
        let workflow = provider.workflow(graph(&[
            node("prior", "llm", json!({ "model": "m", "prompt": "hi" })),
            node("f", "text", json!({ "text": format })),
            node("s", "text", json!({ "text": "0.32" })),
            node("i", "text", json!({ "text": instructions })),
            step("tts", json!({ "model": "qwen-audio-4-tts", "instructions": "x".repeat(101) })),
        ], &["f.text > n.response_format", "s.text > n.speed", "i.text > n.instructions"])).with_ctx(ctx);
        let result = workflow.run(RunOptions::new());
        if valid {
            assert!(result.unwrap().warnings.is_empty());
            let requests = provider.requests();
            let body = &requests.iter().find(|request| request.path.ends_with("/speech")).unwrap().body;
            assert_eq!(body, &json!({ "model": "qwen-audio-4-tts", "input": "p", "response_format": "mp3", "speed": 0.5, "instructions": instructions }));
        } else {
            assert_eq!(result.unwrap_err().code, Some(ErrorCode::InvalidSetting));
            assert!(provider.requests().is_empty());
        }
    }
    let catalog = json!({ "audio": [row] });
    let model = "qwen-audio-4-tts";
    for key in ["instructions", "instruction"] {
        let voice = step("tts", json!({ "model": model, "extraJson": { key: format!("{} ", "a".repeat(100)) } }));
        assert_eq!(refused(catalog.clone(), voice, &[]), ErrorCode::InvalidSetting);
    }
    let voice = step("tts", json!({ "model": model, "instructions": "x".repeat(101), "extraJson": { "instructions": "short" } }));
    assert_eq!(sent(catalog, voice, &[])["instructions"], "short");
}

#[test]
fn speech_options_read_numeric_strings_but_ignore_invalid_numbers() {
    let catalog = |min: Value, default: Value, limit: Value| json!({ "audio": [{ "id": "m", "supported_parameters": {
        "speed": { "min": min, "max": " 2 ", "default": default }, "instructions": { "max_length": limit }
    } }] });
    let row = catalog(json!("0.5"), json!("1.25"), json!("1"));
    let voice = |speed, text: &str| step("tts", json!({ "speed": speed, "instructions": text }));
    assert_eq!(sent(row.clone(), voice(0.32, "😀"), &[])["speed"], 0.5);
    assert_eq!(sent(row.clone(), voice(2.5, "😀"), &[])["speed"], 2);
    assert!(sent(row.clone(), voice(1.25, "😀"), &[]).get("speed").is_none());
    assert_eq!(refused(row, voice(1.0, "😀a"), &[]), ErrorCode::InvalidSetting);
    for bad in [Value::Null, json!(true), json!([1]), json!({}), json!(" "), json!("1x"), json!("Infinity"), json!("-1")] {
        let row = catalog(bad.clone(), json!(1.25), bad.clone());
        assert_eq!(sent(row, voice(0.32, "hi"), &[])["speed"], 0.32, "{bad}");
        let row = catalog(json!(0.5), bad.clone(), json!("1.5"));
        assert!(sent(row, voice(1.0, "hi"), &[]).get("speed").is_none(), "{bad}");
    }
}

#[test]
fn speech_options_ignore_malformed_limits_without_guessing_a_format_default() {
    let row = |formats: Value| json!({ "audio": [{ "id": "m", "supported_parameters": {
        "response_format": formats, "speed": { "min": 2, "max": 0.5 }, "instructions": { "max_length": "bad" }
    } }] });
    let voice = step("tts", json!({ "response_format": "mp3", "speed": 0.32, "instructions": "hi" }));
    let body = sent(row(json!({ "values": ["mp3", "wav"], "default": "ogg" })), voice.clone(), &[]);
    assert_eq!(body, json!({ "model": "m", "input": "p", "response_format": "mp3", "speed": 0.32, "instructions": "hi" }));
    for bad in [json!(false), json!("  "), Value::Null] {
        assert!(sent(row(json!({ "values": ["mp3", bad] })), voice.clone(), &[]).get("response_format").is_none());
    }
}

#[test]
fn speech_options_are_checked_when_a_later_wire_first_needs_the_row() {
    let provider = Provider::start(|request| match request.path.as_str() {
        "/api/v1/chat/completions" => chat(&"x".repeat(101), 0.02),
        "/api/v1/audio-models" => json!({ "data": [{ "id": "qwen-audio-4-tts", "supported_parameters": { "instructions": { "max_length": 100 } } }] }),
        "/api/v1/audio/speech" => json!({ "url": "https://files.example.test/a.mp3", "cost": 0.02 }),
        other => panic!("unexpected {other}"),
    });
    let workflow = provider.workflow(graph(&[
        node("writer", "llm", json!({ "model": "m", "prompt": "hi" })),
        step("tts", json!({ "model": "qwen-audio-4-tts" })),
    ], &["writer.text > n.instructions"]));
    let err = workflow.run(RunOptions::new()).unwrap_err();
    assert_eq!(err.code, Some(ErrorCode::InvalidSetting));
    assert!(err.message.contains("Voice instructions can be at most 100 characters."));
    assert_eq!(provider.routes(), ["POST /api/v1/chat/completions", "GET /api/v1/audio-models"]);
}

#[test]
fn speech_options_do_not_split_on_an_input_that_the_song_model_discards() {
    for (model, key) in [("minimax/music-3", "prompt"), ("yue2-3b/text-to-music", "style")] {
        let row = json!({ "audio": [{ "id": model, "supported_parameters": { "max_chars": 3 } }] });
        let voice = step("tts", json!({ "model": model, "prompt": "hi", "extraJson": { "input": "longer", "lyrics": "la" } }));
        let provider = Provider::start(|_| Reply::file("audio/mpeg", b"ID3").header("x-cost", "0.01"));
        run(&provider, row, voice, &[]).unwrap();
        assert_eq!(provider.requests().len(), 1);
        assert_eq!(provider.requests()[0].body, json!({ "model": model, key: "hi", "lyrics": "la" }));
    }
}

#[test]
fn a_prompt_over_the_models_limit_is_cut_and_reported() {
    let run_with = |catalog: Value, ty: &str, model: &str, prompt: String| {
        let provider = provider();
        let wires: &[(&str, &str)] = if ty == "edit" { &[("image", PIC)] } else { &[] };
        let result = run(&provider, catalog, step(ty, json!({ "model": model, "prompt": prompt })), wires).unwrap();
        let body = &provider.requests()[0].body;
        let text = body.get("input").unwrap_or(&body["prompt"]).as_str().unwrap().to_owned();
        let trims: Vec<_> = result.prompt_trims.iter().map(|trim| (trim.from, trim.to, trim.cap)).collect();
        (text, trims)
    };
    let sentence = "One two three. ".repeat(60);
    let (text, trims) = run_with(json!({}), "image", " qwen-image-3 ", sentence.clone());
    assert!(text.ends_with("three.") && text.len() <= 800, "{text}");
    assert_eq!(trims, [(900, text.len(), 800)]);
    let (text, _) = run_with(json!({}), "edit", "step-image-edit-2", "word ".repeat(150));
    assert!(text.ends_with(" word") && text.len() > 500);
    // JavaScript counts an emoji as two, and half of one is no character.
    let (text, trims) = run_with(json!({}), "image", "qwen-image-3", format!("a{}", "\u{1f600}".repeat(500)));
    assert_eq!((text.chars().count(), &trims[..]), (400, &[(1001, 799, 800)][..]));
    // A text to speak goes on in the next request.
    let speech = json!({ "audio": [{ "id": "m", "supported_parameters": { "max_chars": 100 } }] });
    let (text, trims) = run_with(speech, "tts", "m", sentence);
    assert_eq!((text.len(), trims.len()), (89, 0));
    let (text, trims) = run_with(json!({}), "image", "m", "x".repeat(900));
    assert_eq!((text.len(), trims.len()), (900, 0));
}

#[test]
fn a_limit_the_provider_tells_is_kept_for_the_next_run() {
    let provider = Provider::start(|request| {
        if request.body["prompt"].as_str().unwrap().len() > 60 {
            let error = "Prompt too long. Please shorten it to 60 characters or less (current: 90 characters).";
            return Reply { status: 400, ..json!({ "error": error, "code": "prompt_too_long" }).into() };
        }
        json!({ "data": [{ "b64_json": "iVBORw0KGgo=" }] }).into()
    });
    let workflow = provider.workflow(graph(&[step("image", json!({ "prompt": "ten chars ".repeat(9) }))], &[]));
    let failure = workflow.run(RunOptions::new()).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::Http));
    assert!(failure.message.contains("running again should succeed"), "{}", failure.message);
    let result = workflow.run(RunOptions::new()).unwrap();
    assert_eq!(result.prompt_trims[0].cap, 60);
    assert_eq!(provider.requests().len(), 2, "never sent again by itself");
}

#[test]
fn a_picture_over_the_send_limit_is_made_smaller() {
    // Noise does not compress, so this is a file of over 4 MB.
    let (width, height) = (1600_u32, 1200_u32);
    let mut seed = 1_u32;
    let noise: Vec<u8> = (0..width * height * 3).map(|_| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 24) as u8
    }).collect();
    let dir = std::env::temp_dir().join(format!("nanoodle-noise-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, picture) = (dir.join("noise.rgb"), dir.join("noise.jpg"));
    std::fs::write(&raw, noise).unwrap();
    let made = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", &format!("{width}x{height}"), "-i"])
        .arg(&raw).args(["-q:v", "1", "-qmin", "1"]).arg(&picture).status().unwrap();
    assert!(made.success());
    let photo = String::from(serde_json::Value::from(nanoodle::media_from_file(&picture).unwrap()).as_str().unwrap());
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(photo.len() > 4_613_734);
    for (ty, port, place) in [
        ("llm", "img1", "/messages/1/content/1/image_url/url"),
        ("vision", "image", "/messages/0/content/1/image_url/url"),
        ("edit", "image", "/imageDataUrl"),
    ] {
        let body = sent(json!({}), step(ty, json!({})), &[(port, &photo)]);
        let url = body.pointer(place).unwrap().as_str().unwrap();
        assert!(url.starts_with("data:image/") && url.len() < 4_613_734, "{ty}");
    }
}

#[test]
fn pictures_that_fit_one_by_one_share_the_room() {
    // Every pixel is a little see-through, so the pictures stay PNGs.
    let photo = noise(800, 700, 254);
    assert!((2_500_000..4_400_000).contains(&photo.len()));
    let provider = provider();
    let result = run(&provider, json!({}), step("edit", json!({})), &[("image", &photo), ("image2", PIC), ("image3", &photo)]).unwrap();
    let body = &provider.requests()[0].body;
    let urls: Vec<&str> = body["imageDataUrl"].as_array().unwrap().iter().map(|url| url.as_str().unwrap()).collect();
    assert!(urls[1] == PIC, "a small one stays as it is");
    let long = urls[0].len();
    assert!(urls[0].starts_with("data:image/png") && urls[2].len() == long && 2 * long < 4_482_662, "{long}");
    let warnings: Vec<_> = result.warnings.iter().map(|warning| (warning.code.unwrap(), warning.message.as_str())).collect();
    let resized = (ErrorCode::ImageResized, "source image made smaller to fit the ~4 MB send limit: 724×634 instead of 800×700");
    assert_eq!(warnings, [resized; 2]);
}

#[test]
fn pictures_that_cannot_be_made_to_fit_are_refused() {
    let unreadable = format!("data:image/png;base64,{}", "A".repeat(2_400_000));
    assert_eq!(refused(json!({}), step("edit", json!({})), &[("image", &unreadable), ("image2", &unreadable)]), ErrorCode::BodyTooLarge);
}

/// The size in the header of a PNG.
fn png_size(url: &Value) -> [u32; 2] {
    let (_, bytes) = url.as_str().unwrap().split_once("base64,").unwrap();
    let bytes = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, bytes).unwrap();
    [16, 20].map(|at| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()))
}

#[test]
fn a_redrawn_picture_that_has_to_lose_pixels_takes_its_mask_along() {
    if std::process::Command::new("ffmpeg").arg("-version").output().is_err() { return; }
    // There is room for this GIF twice, but not for the PNG it becomes. It is
    // see-through, so it cannot become a JPEG.
    let picture = noise_gif(1250, 1000);
    assert!(2 * picture.len() < 4_400_000);
    let provider = provider();
    let result = run(&provider, json!({}), step("inpaint", json!({ "mask": picture })), &[("image", &picture)]).unwrap();
    let [request] = &provider.requests()[..] else { panic!("one request") };
    let size = png_size(&request.body["imageDataUrl"]);
    assert_eq!(size, png_size(&request.body["maskDataUrl"]));
    assert!(size[0] < 1250 && request.raw.len() < 4_500_000, "{size:?}, {} bytes", request.raw.len());
    let codes: Vec<_> = result.warnings.iter().map(|warning| warning.code.unwrap()).collect();
    assert_eq!(codes, [ErrorCode::ImageResized]);
}

#[test]
fn a_slow_link_does_not_hold_up_an_edit_once_the_run_is_stopped() {
    let host = Provider::start(|_| Reply { delay: Duration::from_secs(5), ..Reply::status(404) });
    let provider = provider();
    let mut ctx = provider.ctx();
    ctx.catalog = Some(json!({ "image": [{ "id": "m", "supported_parameters": { "resolutions": ["1:1", "16:9"] } }] }));
    let nodes = [node("u", "upload", json!({ "image": format!("{}/a.png", host.url) })), step("edit", json!({ "prompt": "p", "matchSource": true }))];
    let workflow = Workflow::from_json(&graph(&nodes, &["u.image > n.image"]).to_string()).unwrap().with_ctx(ctx);
    let start = Instant::now();
    let failure = workflow.run(RunOptions::new().timeout(Duration::from_millis(600))).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::Timeout));
    assert!(start.elapsed() < Duration::from_secs(4) && host.requests().len() == 1 && provider.requests().is_empty());
}

#[test]
fn pick_asks_both_orders_at_once_and_counts_both() {
    let decision = |first: f64| json!({
        "answers": { "answer": { "type": "choice", "choice": "image_1", "probabilities": { "image_1": first, "image_2": 1.0 - first } } },
        "cost": 0.9, "usage": { "cost": 0.01 }
    });
    let pictures = [("img1", PIC), ("img2", PIC)];
    // Each answer waits until the other question is there as well.
    let (arrived, all_here) = (Mutex::new(0), Condvar::new());
    let provider = Provider::start(move |_| {
        let mut count = arrived.lock().unwrap();
        *count += 1;
        all_here.notify_all();
        let (_count, timeout) = all_here.wait_timeout_while(count, Duration::from_secs(5), |count| *count < 2).unwrap();
        if timeout.timed_out() { Reply::status(500) } else { decision(0.5).into() }
    });
    let result = run(&provider, json!({}), step("decide", json!({ "mode": "pick" })), &pictures).unwrap();
    assert_eq!((result.cost_usd, result.cost_exact), (0.02, true));

    // One fails at once. The other answers, and bills, later.
    let count = std::sync::atomic::AtomicUsize::new(0);
    let provider = Provider::start(move |_| match count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
        0 => Reply::status(401),
        _ => Reply { delay: Duration::from_millis(200), ..decision(0.5).into() },
    });
    let failure = run(&provider, json!({}), step("decide", json!({ "mode": "pick" })), &pictures).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::Auth));
    let result = failure.result.unwrap();
    assert_eq!((result.cost_usd, result.cost_exact), (0.01, true));
}

#[test]
fn a_pick_without_a_single_probability_is_no_answer() {
    for chances in [json!({}), json!({ "image_1": "x" }), json!({ "image_1": null, "image_2": " " })] {
        let answer = json!({ "answers": { "answer": { "type": "choice", "choice": "image_2", "probabilities": chances } }, "usage": { "cost": 0.01 } });
        let provider = Provider::start(move |_| answer.clone());
        let failure = run(&provider, json!({}), step("decide", json!({ "mode": "pick" })), &[("img1", PIC), ("img2", PIC)]).unwrap_err();
        assert_eq!((failure.code, failure.result.unwrap().cost_usd), (Some(ErrorCode::EmptyResult), 0.02));
    }
}

#[test]
fn a_refusal_with_a_price_tells_the_balance_too() {
    for ty in ["llm", "tvideo", "music"] {
        let refusal = json!({ "error": "no", "x_nanogpt_pricing": { "costUsd": 0.02, "remainingBalance": 4 } });
        let provider = Provider::start(move |_| Reply { status: 500, body: refusal.clone(), ..Reply::default() });
        let result = run(&provider, json!({}), step(ty, json!({ "prompt": "p" })), &[]).unwrap_err().result.unwrap();
        assert_eq!((result.cost_usd, result.remaining_balance), (0.02, Some(4.0)), "{ty}");
    }
}

#[test]
fn a_half_score_rounds_up_as_in_the_editor() {
    let provider = Provider::start(|_| json!({ "answers": { "answer": { "type": "score", "score": -3.125, "probabilities": {} } } }));
    let result = run(&provider, json!({}), step("decide", json!({ "mode": "score", "question": "q" })), &[]).unwrap();
    assert_eq!(result.outputs["n"], "-2.12");
}

#[test]
fn a_number_as_the_answer_marks_its_label_as_the_winner() {
    let answer = json!({ "answers": { "answer": { "type": "choice", "choice": 2, "probabilities": { "1": 0.2, "2": 0.8 } } } });
    let provider = Provider::start(move |_| answer.clone());
    let result = run(&provider, json!({}), step("decide", json!({ "mode": "choose", "question": "q", "options": "1\n2" })), &[]).unwrap();
    assert_eq!(result.outputs["n"], "2");
    let rows = result.nodes["n"].out["decision"]["rows"].as_array().unwrap();
    assert_eq!(rows.iter().map(|row| (&row["label"], &row["win"])).collect::<Vec<_>>(), [(&json!("1"), &json!(false)), (&json!("2"), &json!(true))]);
}

#[test]
fn a_model_that_always_makes_the_same_number_is_asked_for_it() {
    let count = |supported: Value| sent(json!({ "image": [{ "id": "m", "supported_parameters": supported }] }), step("image", json!({ "variations": 3 })), &[])["n"].clone();
    assert_eq!(count(json!({ "fixed_image_count": 4, "max_output_images": 1 })), 4);
    assert_eq!(count(json!({ "fixed_image_count": 1, "max_output_images": 2 })), 2);
    assert_eq!(count(json!({})), 1);
}

#[test]
fn an_empty_language_means_auto_and_lists_read_as_text() {
    for language in [json!(""), json!(" "), json!(null)] {
        let provider = Provider::start(|_| json!({ "transcription": ["one", "two"], "cost": 0.02 }));
        let result = run(&provider, json!({}), step("transcribe", json!({ "language": language })), &[("audio", CLIP)]).unwrap();
        assert_eq!(result.outputs["n"], "one,two");
        let form = String::from_utf8_lossy(&provider.requests()[0].raw).into_owned();
        assert!(form.contains("name=\"language\"\r\n\r\nauto\r\n"), "{form}");
    }
    let provider = Provider::start(|_| json!({ "choices": [{ "message": { "content": "a", "reasoning": ["r", "s"] } }] }));
    let result = run(&provider, json!({}), step("llm", json!({ "showThinking": true })), &[]).unwrap();
    assert_eq!((&result.outputs["n"], &result.nodes["n"].out["thinking"]), (&json!("a"), &json!("rs")));
}

#[test]
fn a_reworded_clean_voice_refusal_keeps_its_code() {
    let provider = Provider::start(|_| Reply { status: 400, ..json!({ "error": "Could not verify the source audio duration" }).into() });
    let failure = run(&provider, json!({}), node("n", "cleanvoice", json!({ "url": "https://files.example.test/a.ogg" })), &[]).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::Http));
    assert!(failure.message.contains("couldn't read this file's length"), "{}", failure.message);
}

#[test]
fn a_hosted_clip_is_asked_for_again_while_its_host_is_busy() {
    for ty in ["transcribe", "llm"] {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let host = Provider::start(move |_| match calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
            0 => Reply::status(503),
            1 => Reply::status(429),
            _ => Reply::file("audio/mpeg", "ID3"),
        });
        let provider = provider();
        let nodes = [node("s", "text", json!({ "text": format!("{}/a.mp3", host.url) })), step(ty, json!({}))];
        provider.workflow(graph(&nodes, &["s.text > n.audio"])).run(RunOptions::new()).unwrap();
        assert_eq!(host.requests().len(), 3);
        assert!(host.requests().iter().all(|request| request.header("authorization").is_none() && request.header("x-api-key").is_none()));
        assert_eq!(provider.requests().len(), 1);
    }
}

/// Silence as a WAV with 16 bits per sample.
fn silence(seconds: u32, rate: u32) -> String {
    let samples = seconds * rate * 2;
    let mut wav = Vec::from(*b"RIFF");
    wav.extend((36 + samples).to_le_bytes());
    wav.extend(*b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend(rate.to_le_bytes());
    wav.extend((rate * 2).to_le_bytes());
    wav.extend(*b"\x02\0\x10\0data");
    wav.extend(samples.to_le_bytes());
    wav.resize(wav.len() + samples as usize, 0);
    data_url("audio/wav", &wav)
}

#[test]
fn the_chances_of_a_score_are_read_from_a_list_or_an_object() {
    for chances in [json!([0.1, 0.2, "0.7"]), json!({ "0": 0.1, "1": 0.2, "2": "0.7" })] {
        let answer = json!({ "answers": { "answer": { "type": "score", "score": 1.6, "probabilities": chances } }, "usage": { "cost": 0.01 } });
        let provider = Provider::start(move |_| answer.clone());
        let result = run(&provider, json!({}), step("decide", json!({ "mode": "score", "levels": "poor\nokay\ngood" })), &[("img1", PIC)]).unwrap();
        assert_eq!(result.nodes["n"].out["text"], "2.6");
        assert_eq!(result.nodes["n"].out["decision"]["rows"], json!([
            { "label": "1 · poor", "p": 0.1, "win": false }, { "label": "2 · okay", "p": 0.2, "win": false }, { "label": "3 · good", "p": 0.7, "win": true },
        ]));
    }
}

#[test]
fn the_notes_about_layers_come_with_an_edit_only() {
    let provider = Provider::start(|_| json!({ "data": [{ "url": PIC }, { "url": PIC, "layer": { "name": "sky" } }], "cost": 0.01 }));
    for (ty, layers) in [("image", None), ("edit", Some(json!([null, { "name": "sky" }]))), ("inpaint", Some(json!([null, { "name": "sky" }])))] {
        let wires: &[_] = match ty { "image" => &[], "edit" => &[("image", PIC)], _ => &[("image", PIC), ("mask", PIC)] };
        let result = run(&provider, json!({}), step(ty, json!({})), wires).unwrap();
        assert_eq!(result.nodes["n"].out.get("layers"), layers.as_ref(), "{ty}");
        assert_eq!(result.nodes["n"].out["images"], json!([PIC, PIC]), "{ty}");
    }
}

#[test]
fn a_picture_counts_only_where_the_contract_has_it() {
    let provider = Provider::start(|_| json!({ "url": PIC, "image_url": PIC, "data": [], "cost": 0.01 }));
    let failure = run(&provider, json!({}), step("image", json!({})), &[]).unwrap_err();
    assert_eq!((failure.code, failure.result.unwrap().cost_usd), (Some(ErrorCode::EmptyResult), 0.01));
}

/// Answers a submit like this, then finishes any job.
fn avatar_provider(submit: impl Fn(usize) -> Reply + Send + Sync + 'static) -> Provider {
    let submits = AtomicUsize::new(0);
    Provider::start(move |request| match request.method.as_str() {
        "POST" => submit(submits.fetch_add(1, Ordering::SeqCst)),
        // An empty output does not hide the one beside it.
        _ => json!({ "data": { "output": "" }, "status": "COMPLETED", "output": { "url": "https://files.example.test/v.mp4" } }).into(),
    })
}

/// The bodies of the submits: the picture and the sound, inline or as links.
fn submitted(provider: &Provider) -> Vec<(String, String)> {
    provider.requests().iter().filter(|request| request.method == "POST").map(|request| {
        let text = |keys: [&str; 2]| keys.iter().find_map(|key| request.body[*key].as_str()).unwrap_or_default().to_owned();
        (text(["imageDataUrl", "imageUrl"]), text(["audioDataUrl", "audioUrl"]))
    }).collect()
}

#[test]
fn fabric_checks_audio_against_the_version_that_will_run() {
    let model = "veed-fabric-1.0";
    let catalog = json!({ "video": [{
        "id": model, "capabilities": { "audio_input": true, "image_to_video": true },
        "supported_parameters": { "parameters": {
            "version": { "type": "select", "options": [{ "value": "1.0" }, { "value": "2.0" }] }
        } },
        "pricing": { "default_version": "1.0", "versions": {
            "1.0": { "maximum_duration": 120 }, "2.0": { "maximum_duration": 300 }
        } }
    }] });
    let portrait = |options: Value| step("lipsync", json!({ "model": model, "modelOpts": options }));
    for (options, limit) in [(json!({}), 120), (json!({ "version": "2.0" }), 300)] {
        let provider = avatar_provider(|_| json!({ "runId": "run-1", "cost": 0.5 }).into());
        run(&provider, catalog.clone(), portrait(options.clone()), &[("image", PIC), ("audio", &silence(limit, 100))]).unwrap();
        assert_eq!(submitted(&provider).len(), 1);
        let code = refused(catalog.clone(), portrait(options), &[("image", PIC), ("audio", &silence(limit + 1, 100))]);
        assert_eq!(code, ErrorCode::UnsupportedModelInput);
    }
    // An individual version wire wins even when a writer will supply the
    // options object. The writer itself should never have to run.
    let provider = provider();
    let mut ctx = provider.ctx();
    ctx.catalog = Some(catalog.clone());
    let workflow = graph(&[
        node("writer", "llm", json!({ "model": "c1", "prompt": "Choose" })),
        node("version", "text", json!({ "text": "1.0" })),
        node("photo", "upload", json!({ "image": PIC })),
        node("voice", "choice", json!({ "options": silence(121, 100) })),
        portrait(json!({ "version": "2.0" })),
    ], &["writer.text > n.modelOpts", "version.text > n.modelOpts.version", "photo.image > n.image", "voice.text > n.audio"]);
    let error = provider.workflow(workflow).with_ctx(ctx).run(RunOptions::new()).unwrap_err();
    assert_eq!(error.code, Some(ErrorCode::UnsupportedModelInput));
    assert!(provider.requests().is_empty());
    // A writer can replace both a too-short limit and a too-long one.
    for (port, answer, saved, accepted) in [
        ("modelOpts.version", "2.0", "1.0", true), ("modelOpts.version", "1.0", "2.0", false),
        ("modelOpts", r#"{"version":"2.0"}"#, "1.0", true), ("modelOpts", r#"{"version":"1.0"}"#, "2.0", false),
    ] {
        let provider = Provider::start(move |request| match request.path.as_str() {
            "/api/v1/chat/completions" => chat(answer, 0.02),
            "/api/generate-video" => json!({ "runId": "job-1" }),
            _ => json!({ "status": "COMPLETED", "output": { "url": "https://files.example.test/v.mp4" } }),
        });
        let mut ctx = provider.ctx();
        ctx.catalog = Some(catalog.clone());
        let workflow = graph(&[
            node("writer", "llm", json!({ "model": "c1", "prompt": "Choose" })),
            node("photo", "upload", json!({ "image": PIC })),
            node("voice", "aupload", json!({ "audio": silence(121, 100) })),
            portrait(json!({ "version": saved })),
        ], &[&format!("writer.text > n.{port}"), "photo.image > n.image", "voice.audio > n.audio"]);
        let result = provider.workflow(workflow).with_ctx(ctx).run(RunOptions::new());
        let posts: Vec<_> = provider.requests().into_iter().filter(|r| r.method == "POST").collect();
        assert_eq!(posts.len(), 1 + usize::from(accepted), "{port} {answer}");
        assert_eq!(posts[0].path, "/api/v1/chat/completions");
        if accepted {
            result.unwrap();
            assert_eq!(posts[1].body["version"], "2.0");
        } else {
            assert_eq!(result.unwrap_err().code, Some(ErrorCode::UnsupportedModelInput));
        }
    }
}

#[test]
fn a_pending_fabric_version_can_only_rule_out_audio_beyond_every_known_limit() {
    let model = "veed-fabric-1.0";
    for (port, answer) in [("modelOpts.version", "2.0"), ("modelOpts", r#"{"version":"2.0"}"#)] {
        let workflow = graph(&[
            node("writer", "llm", json!({ "model": "c1", "prompt": "Choose" })),
            node("photo", "upload", json!({ "image": PIC })),
            node("voice", "aupload", json!({ "audio": silence(301, 100) })),
            step("lipsync", json!({ "model": model, "modelOpts": { "version": "1.0" } })),
        ], &[&format!("writer.text > n.{port}"), "photo.image > n.image", "voice.audio > n.audio"]);
        for cap in [json!(120), json!(null), json!(0), json!(-1), json!("120"), json!(true)] {
            let provider = Provider::start(move |_| chat(answer, 0.02));
            let mut ctx = provider.ctx();
            let first = if cap.is_null() { json!({}) } else { json!({ "maximum_duration": cap }) };
            ctx.catalog = Some(json!({ "video": [{
                "id": model, "capabilities": { "audio_input": true, "image_to_video": true },
                "supported_parameters": { "parameters": {
                    "version": { "type": "select", "options": [{ "value": "1.0" }, { "value": "2.0" }] }
                } },
                "pricing": { "versions": { "1.0": first, "2.0": { "maximum_duration": 300 } } }
            }] }));
            let failure = provider.workflow(workflow.clone()).with_ctx(ctx).run(RunOptions::new()).unwrap_err();
            assert_eq!(failure.code, Some(ErrorCode::UnsupportedModelInput), "{port} {cap}: {failure}");
            assert!(failure.message.contains("takes up to 300 s"));
            let requests = provider.requests();
            assert_eq!(requests.len(), usize::from(cap != 120), "{port} {cap}");
            assert!(requests.iter().all(|request| request.path == "/api/v1/chat/completions"));
        }
    }
}

#[test]
fn longcat_receives_the_whole_recording_to_trim_itself() {
    let model = "longcat-avatar-1.6";
    let catalog = json!({ "video": [{
        "id": model, "capabilities": { "audio_input": true, "image_to_video": true },
        "description": "Clips are limited to 64 seconds; longer audio is trimmed.",
        "pricing": { "maximum_billable_duration": 64, "billing": "Longer audio is trimmed." },
        "supported_parameters": { "parameters": {
            "generation_mode": { "type": "select", "default": "single", "options": [{ "value": "single" }, { "value": "multi" }] },
            "left_audio": { "type": "string" }, "right_audio": { "type": "string" }
        } }
    }] });
    let (left, right) = (silence(65, 100), silence(70, 100));
    let wires = [("image", PIC), ("audio", left.as_str()), ("audio2", right.as_str())];
    for (mode, count) in [("single", 2), ("multi", 3)] {
        let provider = avatar_provider(|_| json!({ "runId": "run-1", "cost": 0.5 }).into());
        let portrait = step("lipsync", json!({ "model": model, "modelOpts": { "generation_mode": mode } }));
        run(&provider, catalog.clone(), portrait, &wires[..count]).unwrap();
        let posts: Vec<_> = provider.requests().into_iter().filter(|request| request.method == "POST").collect();
        assert_eq!(posts.len(), 1);
        let body = &posts[0].body;
        if mode == "single" {
            assert_eq!(body["audioDataUrl"], left);
        } else {
            assert_eq!(body["left_audio"], left);
            assert_eq!(body["right_audio"], right);
        }
    }
}

#[test]
fn a_portraits_audio_limit_also_covers_recordings_held_in_text_and_choice() {
    for (model, limit, parameters) in [
        ("heygen/avatar-6", 8, json!({})),
        ("heygen/avatar-6/turbo", 8, json!({})),
        ("pixverse/music-video/vibemv", 360, json!({ "audio_url": { "description": "MP3 or WAV, 10 seconds to 6 minutes." } })),
        ("pruna-ai/p-video-2-pro/text-to-video", 180, json!({ "audio": { "description": "Talking Avatar follows the audio for 1–180 seconds." } })),
    ] {
        let pricing = if model.starts_with("heygen/") { json!({ "maximum_input_audio_seconds": 8 }) } else { json!({}) };
        let catalog = json!({ "video": [{
            "id": model, "capabilities": { "audio_input": true }, "pricing": pricing, "supported_parameters": { "parameters": parameters }
        }] });
        for (source, field) in [("text", "text"), ("choice", "options")] {
            let provider = provider();
            let mut ctx = provider.ctx();
            ctx.catalog = Some(catalog.clone());
            let workflow = graph(&[
                node("writer", "llm", json!({ "model": "c1", "prompt": "Describe" })),
                node("voice", source, json!({ field: silence(limit + 1, 100) })),
                step("lipsync", json!({ "model": model })),
            ], &["voice.text > n.audio"]);
            let error = provider.workflow(workflow).with_ctx(ctx).run(RunOptions::new()).unwrap_err();
            assert_eq!(error.code, Some(ErrorCode::UnsupportedModelInput), "{model} {source}: {error}");
            assert!(error.message.contains(&format!("takes up to {limit} s")), "{error}");
            assert!(provider.requests().is_empty(), "{model} {source}");
        }
    }
}

#[test]
fn an_avatar_recording_that_no_request_can_carry_is_refused_with_the_seconds_that_fit() {
    let clip = silence(60, 48_000);
    assert!(clip.len() > 4_613_734);
    let photo = noise(900, 600, 255);
    for (picture, seconds) in [(PIC, 105), ("https://files.example.test/i.png", 105), (&*photo, 92)] {
        let provider = avatar_provider(|_| json!({ "runId": "run-1", "cost": 0.5 }).into());
        let failure = run(&provider, json!({}), step("lipsync", json!({})), &[("image", picture), ("audio", &clip)]).unwrap_err();
        assert_eq!((failure.code, failure.node_id.as_deref()), (Some(ErrorCode::BodyTooLarge), Some("n")));
        assert!(failure.message.contains(&format!("About {seconds} seconds fit")), "{failure}");
        assert!(failure.result.is_none() && provider.requests().is_empty(), "before anything is sent");
    }
    // What the message asks for does go out: a Trim step makes 16 kHz.
    for (picture, seconds) in [(PIC, 105), (&*photo, 92)] {
        let clip = silence(seconds, 16_000);
        let provider = avatar_provider(|_| json!({ "runId": "run-1", "cost": 0.5 }).into());
        run(&provider, json!({}), step("lipsync", json!({})), &[("image", picture), ("audio", &clip)]).unwrap();
        let sent = submitted(&provider);
        assert!(sent.len() == 1 && sent[0].1 == clip, "the sound is whole");
    }
}

#[test]
fn a_portrait_gives_way_to_the_sound() {
    let (photo, clip) = (noise(900, 600, 255), silence(70, 16_000));
    assert!(photo.len() + clip.len() > 4_613_734);
    let provider = avatar_provider(|_| json!({ "runId": "run-1", "cost": 0.5 }).into());
    let result = run(&provider, json!({}), step("lipsync", json!({})), &[("image", &photo), ("audio", &clip)]).unwrap();
    let sent = submitted(&provider);
    assert!(sent.len() == 1 && sent[0].1 == clip && sent[0].0.starts_with("data:image/jpeg"));
    assert!(result.warnings.is_empty() && result.cost_exact, "it lost no pixels: {:?}", result.warnings);
}

#[test]
fn a_sound_is_cut_only_to_a_length_the_provider_names() {
    let refusal = |cap: u32| Reply { status: 400, ..json!({ "error": format!("INVALID_AUDIO_DURATION: audio may be up to {cap} seconds") }).into() };
    let clip = silence(100, 16_000);
    for (cap, seconds, said) in [
        (30, 29.9, "only the first 29.9 s of the audio were used: the provider takes at most 30 s for this model"),
        (80, 60.0, "only the first 60 s of the audio were used: the provider takes at most 80 s for this model, and about 60 s fit into a request"),
    ] {
        let provider = avatar_provider(move |submit| if submit == 0 { refusal(cap) } else { json!({ "runId": "run-1", "cost": 0.5 }).into() });
        let result = run(&provider, json!({}), step("lipsync", json!({})), &[("image", PIC), ("audio", &clip)]).unwrap();
        let sent = submitted(&provider);
        assert!(sent.len() == 2 && sent[0].1 == clip && sent[1].0 == PIC);
        // 16 bits at 24 kHz are 64,000 characters a second.
        assert_eq!(sent[1].1.len() / 6400, (seconds * 10.0) as usize);
        let [warning] = &result.warnings[..] else { panic!("one warning: {:?}", result.warnings) };
        assert_eq!((warning.code, warning.message.as_str()), (Some(ErrorCode::AudioTrimmed), said));
    }
    // A second refusal is final, and so is one that names no length.
    let provider = avatar_provider(move |_| refusal(30));
    let failure = run(&provider, json!({}), step("lipsync", json!({})), &[("image", PIC), ("audio", &clip)]).unwrap_err();
    assert_eq!((failure.code, submitted(&provider).len()), (Some(ErrorCode::Http), 2));
    let provider = avatar_provider(|_| Reply { status: 413, ..json!({ "error": "audio too large" }).into() });
    let failure = run(&provider, json!({}), step("lipsync", json!({})), &[("image", PIC), ("audio", &clip)]).unwrap_err();
    assert_eq!((failure.code, submitted(&provider).len()), (Some(ErrorCode::Http), 1));
}
