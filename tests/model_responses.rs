//! Synchronous model calls selected by the host application.
mod common;

use common::{graph, node, Provider, Reply};
use nanoodle::{Ctx, ErrorCode, Event, ModelEndpoint, NanoodleError, RunFailure, RunOptions, RunResult};
use serde_json::{json, Value};

fn at(server: &Provider) -> ModelEndpoint {
    ModelEndpoint::new(&format!("{}/model", server.url)).unwrap()
}

fn run(ty: &str, server: &Provider, endpoint: ModelEndpoint, options: RunOptions<'_>) -> Result<RunResult, RunFailure> {
    let default = Provider::echo();
    let mut ctx = Ctx::new(&default.url, "");
    ctx.set_model_endpoint("n", endpoint);
    let step = node("n", ty, json!({"model":"m", "prompt":"hello"}));
    let workflow = if ty == "transcribe" {
        let clip = node("a", "aupload", json!({"audio":"data:audio/wav;base64,UklGRiQAAABXQVZF"}));
        graph(&[clip, step], &["a.audio > n.audio"])
    } else {
        graph(&[step], &[])
    };
    let result = default.workflow(workflow).with_ctx(ctx).run(options);
    assert!(default.routes().is_empty());
    assert_eq!(server.routes(), ["POST /model"]);
    result
}

#[test]
fn a_chat_stream_is_assembled_before_conversion_without_a_progress_listener() {
    let stream = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"one\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\" two\"}}]}\n\n",
        "data: {\"choices\":[],\"cost\":0.03}\n\n",
        "data: [DONE]\n\n",
    );
    for ask in [false, true] {
        let server = Provider::start(move |_| Reply::file("text/event-stream; charset=utf-8", stream));
        let mut endpoint = at(&server).map_response(|v| {
            let text = &mut v["choices"][0]["message"]["content"];
            *text = format!("{}!", text.as_str().unwrap()).into();
            Ok(())
        });
        if ask {
            endpoint = endpoint.map_request(|v| {
                v["stream"] = true.into();
                Ok(())
            });
        }
        let result = run("llm", &server, endpoint, RunOptions::new()).unwrap();
        assert_eq!(result.text("n").unwrap(), "one two!");
        assert_eq!((result.cost_usd, result.cost_exact), (0.03, true));
        assert_eq!(server.requests()[0].body.get("stream"), ask.then_some(&Value::Bool(true)));
    }
}

#[test]
fn a_failed_chat_stream_keeps_its_price_and_does_not_echo_the_error() {
    for (end, code) in [
        ("", ErrorCode::Network),
        ("data: {\"error\":{\"message\":\"private detail\"}}\n\n", ErrorCode::Http),
    ] {
        let first = json!({"cost":0.05, "choices":[{"delta":{"content":"partial"}}]});
        let body = format!("data: {first}\n\n{end}");
        let server = Provider::start(move |_| Reply::file("text/event-stream", body.clone()));
        let endpoint = at(&server).map_response(|_| panic!("a failed stream is not a successful JSON answer"));
        let failure = run("llm", &server, endpoint, RunOptions::new()).unwrap_err();
        assert_eq!(failure.code, Some(code));
        assert!(!failure.message.contains("private detail"));
        let result = failure.result.unwrap();
        assert_eq!((result.cost_usd, result.cost_exact), (0.05, true));
        assert!(result.outputs.is_empty());
    }
}

#[test]
fn a_converted_price_only_fills_in_a_missing_one() {
    for (wire, header, expected) in [
        (json!({"priceUsd":0.12}), None, Some(0.12)),
        (json!({"priceUsd":0}), None, Some(0.0)),
        (json!({"priceUsd":-1}), None, None),
        (json!({"cost":0.20, "priceUsd":0.12}), None, Some(0.20)),
        (json!({"cost":0, "priceUsd":0.12}), None, Some(0.0)),
        (json!({"priceUsd":0.12}), Some("0.08"), Some(0.08)),
        (json!({"cost":0.09}), None, Some(0.09)),
    ] {
        let server = Provider::start(move |_| {
            let reply = Reply::from(wire.clone());
            match header {
                Some(usd) => reply.header("x-cost", usd),
                None => reply,
            }
        });
        let endpoint = at(&server).map_response(|v| {
            *v = json!({"cost":v["priceUsd"],"data":[{"b64_json":"iVBORw0KGgo="}]});
            Ok(())
        });
        let result = run("image", &server, endpoint, RunOptions::new()).unwrap();
        assert_eq!(result.text("n").unwrap(), "data:image/png;base64,iVBORw0KGgo=");
        assert_eq!(result.nodes["n"].cost, expected);
        assert_eq!(
            (result.cost_usd, result.cost_exact),
            (expected.unwrap_or_default(), expected.is_some())
        );
    }
}

#[test]
fn a_failed_conversion_cannot_erase_a_reported_price() {
    let server = Provider::start(|_| json!({"cost":0.15}));
    let endpoint = at(&server).map_response(|_| Err(NanoodleError::new("conversion failed")));
    let failure = run("llm", &server, endpoint, RunOptions::new()).unwrap_err();
    assert!(failure.message.contains("conversion failed"));
    let result = failure.result.unwrap();
    assert_eq!((result.cost_usd, result.cost_exact), (0.15, true));
}

#[test]
fn an_unexpected_audio_job_keeps_its_id_without_being_polled() {
    for (ty, field) in [("tts", "runId"), ("transcribe", "run_id")] {
        let server = Provider::start(move |_| Reply {
            status: 202,
            body: json!({field:"paid-job", "cost":0.09}),
            ..Reply::default()
        });
        let mut ids = Vec::new();
        let options = RunOptions::new().on_progress(|progress| {
            if let Event::NodeRunId { run_id } = &progress.event {
                ids.push(run_id.clone());
            }
        });
        let failure = run(ty, &server, at(&server), options).unwrap_err();
        assert_eq!(failure.code, Some(ErrorCode::JobFailed));
        let result = failure.result.unwrap();
        assert_eq!((result.cost_usd, result.cost_exact), (0.09, true));
        assert_eq!(result.nodes["n"].run_id.as_deref(), Some("paid-job"));
        assert_eq!(ids, ["paid-job"]);
    }
}

#[test]
fn binary_speech_keeps_header_pricing_and_bypasses_json_conversion() {
    let server = Provider::start(|_| Reply::file("audio/mpeg", b"ID3".to_vec()).header("x-cost", "0.06"));
    let endpoint = at(&server).map_response(|_| panic!("unexpected JSON conversion"));
    let result = run("tts", &server, endpoint, RunOptions::new()).unwrap();
    assert_eq!(result.text("n").unwrap(), "data:audio/mpeg;base64,SUQz");
    assert_eq!((result.cost_usd, result.cost_exact), (0.06, true));
}

#[test]
fn a_converted_price_counts_even_if_the_transcript_is_missing() {
    let server = Provider::start(|_| json!({"priceUsd":0.07}));
    let endpoint = at(&server).map_response(|v| {
        *v = json!({"metadata":{"cost":v["priceUsd"]}});
        Ok(())
    });
    let failure = run("transcribe", &server, endpoint, RunOptions::new()).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::EmptyResult));
    let result = failure.result.unwrap();
    assert_eq!((result.cost_usd, result.cost_exact), (0.07, true));
}
