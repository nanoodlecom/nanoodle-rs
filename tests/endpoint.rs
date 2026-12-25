//! Custom endpoints: whose links they give, and who gets the key.

mod common;

use common::{chat, graph, node, Provider, Reply};
use nanoodle::{ErrorCode, RunOptions};
use serde_json::{json, Value};

fn endpoint(server: &Provider, mode: &str) -> Value {
    node("e", "endpoint", json!({ "url": format!("{}/run/now", server.url), "mode": mode, "prompt": "p", "auth": "own" }))
}

#[test]
fn a_relative_link_belongs_to_the_endpoint() {
    let server = Provider::start(|_| json!({ "url": "../api/generate-video/content?id=1" }));
    let provider = Provider::echo();
    let result = provider.workflow(graph(&[endpoint(&server, "video")], &[])).run(RunOptions::new()).unwrap();
    assert_eq!(result.outputs["e"], format!("{}/api/generate-video/content?id=1", server.url));
    assert!(server.requests()[0].header("authorization") == Some("Bearer own") && server.requests()[0].header("x-api-key").is_none());
    assert!(provider.requests().is_empty());
}

#[test]
fn an_endpoint_cannot_choose_what_the_key_opens() {
    let provider = Provider::echo();
    let secret = format!("{}/api/images/content?id=1", provider.url);
    for (mode, answer, port) in [
        ("image", json!({ "data": [{ "url": secret }] }), "image"),
        ("chat", chat(&secret, 0.0), "text"),
        ("chat", chat("/api/images/content?id=1", 0.0), "text"),
    ] {
        let before = provider.requests().len();
        let relative = !answer.to_string().contains(&secret);
        let server = Provider::start(move |_| answer.clone());
        // A local step in between changes nothing.
        let nodes = [endpoint(&server, mode), node("pass", "join", json!({})), node("n", "llm", json!({ "model": "m", "prompt": "p" }))];
        let result = provider.workflow(graph(&nodes, &[&format!("e.{port} > pass.a"), "pass.text > n.img1"])).run(RunOptions::new());
        // The endpoint is on this computer, and so may give a link to it.
        let requests = &provider.requests()[before..];
        assert!(requests.iter().all(|request| request.method == "GET" && request.header("authorization").or(request.header("x-api-key")).is_none()));
        assert_eq!(requests.is_empty(), relative);
        assert_eq!(result.unwrap_err().code, Some(if relative { ErrorCode::InvalidInput } else { ErrorCode::Download }));
    }
}

#[test]
fn an_answer_without_a_result_says_so() {
    for (mode, reply, said) in [
        ("chat", json!({ "error": { "message": "model not loaded" } }).into(), "model not loaded"),
        ("chat", json!([1]).into(), "no text"),
        ("image", json!({ "data": [{}] }).into(), "no image"),
        ("json", json!({ "choices": [] }).into(), "json mode expected"),
        ("audio", Reply::file("text/html", "<html>hi"), "no audio"),
        ("audio", Reply::file("audio/wav", ""), "no audio"),
        ("video", Reply::file("text/html", "<html>hi"), "web page"),
    ] {
        let reply = std::sync::Mutex::new(Some(reply));
        let server = Provider::start(move |_| -> Reply { reply.lock().unwrap().take().unwrap() });
        let failure = server.workflow(graph(&[endpoint(&server, mode)], &[])).run(RunOptions::new()).unwrap_err();
        assert_eq!(failure.code, Some(ErrorCode::EmptyResult), "{failure}");
        assert!(failure.message.contains(said), "{failure}");
        let result = failure.result.unwrap();
        assert_eq!((result.cost_usd, result.cost_exact), (0.0, true));
    }
}

#[test]
fn a_hosted_sound_goes_into_a_chat_message_as_bytes() {
    let server = Provider::start(|request| match request.method.as_str() {
        "GET" => Reply::file("audio/wav", "RIFFsound"),
        _ => chat("heard", 0.0).into(),
    });
    let sound = node("a", "text", json!({ "text": format!("{}/a.wav", server.url) }));
    let blank = node("b", "text", json!({ "text": "", "optional": true }));
    let result = server.workflow(graph(&[sound, blank, endpoint(&server, "chat")], &["a.text > e.audio", "b.text > e.image"]))
        .run(RunOptions::new()).unwrap();
    assert_eq!(result.outputs["e"], "heard");
    let requests = server.requests();
    assert!(requests[0].header("authorization").is_none() && requests[0].header("x-api-key").is_none());
    let parts = &requests[1].body["messages"][0]["content"];
    assert_eq!(parts.as_array().unwrap().len(), 2, "the empty picture wire brings nothing");
    assert_eq!(parts[1]["input_audio"]["data"], "UklGRnNvdW5k");
}
