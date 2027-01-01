//! An application can route a model with the same name as a model on NanoGPT.
mod common;

use common::{graph, node, Provider, Reply};
use nanoodle::{ErrorCode, ModelEndpoint, RunOptions};
use serde_json::{json, Value};

const LIST: &str = "GET /api/v1/image-models";
const IMAGE: &str = "POST /v1/images/generations";
const PNG: &str = "iVBORw0KGgo=";

fn provider() -> Provider {
    Provider::start(|request| match request.route().as_str() {
        LIST => json!({"data":[
            {"id":"shared", "supported_parameters":{
                "fixed_image_count":4, "max_input_images":1, "aspect_ratio":["1:1","3:4"], "quality":["low","high"]
            }},
            {"id":"other", "supported_parameters":{"aspect_ratio":["1:1","3:4"]}},
            {"id":"single", "supported_parameters":{"max_output_images":1}}
        ]})
        .into(),
        IMAGE => json!({"data":[{"b64_json":PNG}], "cost":0.02}).into(),
        _ => Reply::status(400),
    })
}

fn default_picture(model: &str) -> Value {
    node("d", "image", json!({"model":model, "prompt":"default", "aspect":"3:4"}))
}

fn endpoint(server: &Provider) -> ModelEndpoint {
    ModelEndpoint::new(&format!("{}/custom", server.url)).unwrap()
}

#[test]
fn looking_up_a_default_model_does_not_change_the_routed_request_or_price() {
    for (given, expected) in [
        (None, 1),
        (
            Some(json!({"image":[{"id":"shared","supported_parameters":{"fixed_image_count":2}}]})),
            2,
        ),
    ] {
        for mixed in [false, true] {
            let default = provider();
            let host = Provider::start(|r| json!({"png":PNG,"priceUsd":r.body["count"].as_f64().unwrap() * 0.01}));
            let mut ctx = default.ctx();
            ctx.catalog = given.clone();
            ctx.set_model_endpoint(
                "r",
                endpoint(&host)
                    .map_request(|v| {
                        *v = json!({"name":v["model"], "count":v["n"], "text":v["prompt"]});
                        Ok(())
                    })
                    .map_response(|v| {
                        *v = json!({"data":[{"b64_json":v["png"]}], "cost":v["priceUsd"]});
                        Ok(())
                    }),
            );
            let mut nodes = vec![node("r", "image", json!({"model":"shared","prompt":"host"}))];
            if mixed {
                // With a supplied row, a different model still needs a lookup.
                nodes.push(default_picture(if given.is_some() { "other" } else { "shared" }));
            }
            let result = default.workflow(graph(&nodes, &[])).with_ctx(ctx).run(RunOptions::new()).unwrap();
            assert_eq!(host.routes(), ["POST /custom"]);
            assert_eq!(host.requests()[0].body, json!({"name":"shared","count":expected,"text":"host"}));
            assert_eq!(result.nodes["r"].cost, Some(f64::from(expected) * 0.01));
            assert!(result.cost_exact);
            if mixed {
                assert_eq!(default.routes(), [LIST, IMAGE]);
                let request = &default.requests()[1];
                assert_eq!(request.body["aspect_ratio"], "3:4");
                assert_eq!(request.body["n"], if given.is_some() { 1 } else { 4 });
            } else {
                assert!(default.routes().is_empty());
            }
        }
    }
}

#[test]
fn the_default_picture_limit_does_not_reject_a_two_input_edit_elsewhere() {
    let default = provider();
    let host = Provider::start(|_| json!({"data":[{"b64_json":PNG}],"cost":0.01}));
    let mut ctx = default.ctx();
    ctx.set_model_endpoint("r", endpoint(&host));
    let input = |id| node(id, "upload", json!({"image":format!("data:image/png;base64,{PNG}")}));
    let nodes = [
        input("a"),
        input("b"),
        node("r", "edit", json!({"model":"shared","prompt":"host"})),
        default_picture("other"),
    ];
    let wf = graph(&nodes, &["a.image > r.image", "b.image > r.image2"]);
    default.workflow(wf).with_ctx(ctx).run(RunOptions::new()).unwrap();
    assert_eq!(default.routes(), [LIST, IMAGE]);
    assert_eq!(host.requests()[0].body["imageDataUrl"].as_array().unwrap().len(), 2);
}

#[test]
fn a_setting_wire_to_an_endpoint_needs_the_hosts_row_before_other_steps_are_paid() {
    for supplied in [false, true] {
        let default = provider();
        let host = Provider::start(|_| json!({"data":[{"b64_json":PNG}],"cost":0.01}));
        let mut ctx = default.ctx();
        ctx.set_model_endpoint("r", endpoint(&host));
        if supplied {
            ctx.catalog = Some(json!({"image":[{"id":"shared","supported_parameters":{"quality":["low","high"]}}]}));
        }
        let nodes = [
            node("t", "text", json!({"text":"high"})),
            node("r", "image", json!({"model":"shared","prompt":"host"})),
            default_picture("other"),
        ];
        let outcome = default
            .workflow(graph(&nodes, &["t.text > r.modelOpts.quality"]))
            .with_ctx(ctx)
            .run(RunOptions::new());
        if supplied {
            outcome.unwrap();
            assert_eq!(host.requests()[0].body["quality"], "high");
            assert_eq!(default.routes(), [LIST, IMAGE]);
        } else {
            assert_eq!(outcome.unwrap_err().code, Some(ErrorCode::InvalidSetting));
            assert!(host.routes().is_empty());
            assert!(default.routes().is_empty());
        }
    }
}

#[test]
fn a_second_picture_is_checked_with_the_catalog_of_the_step_that_makes_it() {
    let nodes = [
        node("source", "image", json!({"model":"single","prompt":"generate","variations":2})),
        node("target", "edit", json!({"model":"other","prompt":"edit","aspect":"3:4"})),
    ];
    for routed in ["source", "target"] {
        let default = provider();
        let host = Provider::start(|_| json!({"data":[{"b64_json":PNG},{"b64_json":PNG}],"cost":0.02}));
        let mut ctx = default.ctx();
        ctx.set_model_endpoint(routed, endpoint(&host));
        let wf = graph(&nodes, &["source.picture2 > target.image"]);
        let outcome = default.workflow(wf).with_ctx(ctx).run(RunOptions::new());
        if routed == "source" {
            outcome.unwrap();
            assert_eq!(host.requests()[0].body["n"], 2);
            assert_eq!(default.routes(), [LIST, IMAGE]);
        } else {
            assert_eq!(outcome.unwrap_err().code, Some(ErrorCode::MissingInput));
            assert_eq!(default.routes(), [LIST]);
            assert!(host.routes().is_empty());
        }
    }
}

#[test]
fn a_default_audio_lookup_does_not_supply_settings_for_the_routed_voice() {
    let default = Provider::start(|r| {
        if r.method == "GET" {
            json!({"data":[{"id":"same","supported_parameters":{"language":{"values":["en","de"],"default":"de"}}}]}).into()
        } else {
            Reply::file("audio/mpeg", "ID3")
        }
    });
    let host = Provider::start(|_| Reply::file("audio/mpeg", "ID3"));
    let mut ctx = default.ctx();
    ctx.set_model_endpoint("r", endpoint(&host));
    let speech = |id| node(id, "tts", json!({"model":"same","prompt":"hello","language":"en"}));
    default
        .workflow(graph(&[speech("r"), speech("d")], &[]))
        .with_ctx(ctx)
        .run(RunOptions::new())
        .unwrap();
    assert_eq!(default.routes(), ["GET /api/v1/audio-models", "POST /api/v1/audio/speech"]);
    assert_eq!(default.requests()[1].body["language"], "en");
    assert!(host.requests()[0].body.get("language").is_none());
}
