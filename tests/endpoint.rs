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
fn the_size_of_a_picture_goes_to_the_endpoint_as_it_is_saved() {
    let server = Provider::start(|_| json!({ "data": [{ "b64_json": "iVBORw0KGgo=" }] }));
    let sizes = [(json!("8x8"), json!("8x8")), (json!(512), json!(512)), (json!([8, 8]), json!([8, 8])), (json!(0), json!("1024x1024"))];
    for (saved, _) in &sizes {
        let mut step = endpoint(&server, "image");
        step["fields"]["size"] = saved.clone();
        server.workflow(graph(&[step], &[])).run(RunOptions::new()).unwrap();
    }
    let sent: Vec<_> = server.requests().iter().map(|request| request.body["size"].clone()).collect();
    assert_eq!(sent, sizes.map(|(_, sent)| sent));
}

#[test]
fn an_endpoint_cannot_choose_what_the_key_opens() {
    let provider = Provider::echo();
    let secret = format!("{}/api/images/content?id=1", provider.url);
    for (mode, answer, port, opened, code) in [
        // The endpoint is on this computer, and so may return a file from it.
        ("image", json!({ "data": [{ "url": secret }] }), "image", true, Some(ErrorCode::Download)),
        // What it says in words is no file, so the link goes into the chat as it is.
        ("chat", chat(&secret, 0.0), "text", false, None),
        ("chat", chat("/api/images/content?id=1", 0.0), "text", false, Some(ErrorCode::InvalidInput)),
    ] {
        let before = provider.requests().len();
        let server = Provider::start(move |_| answer.clone());
        // A local step in between changes nothing.
        let nodes = [endpoint(&server, mode), node("pass", "join", json!({})), node("n", "llm", json!({ "model": "m", "prompt": "p" }))];
        let result = provider.workflow(graph(&nodes, &[&format!("e.{port} > pass.a"), "pass.text > n.img1"])).run(RunOptions::new());
        let requests = &provider.requests()[before..];
        let mut opens = requests.iter().filter(|request| request.method == "GET").peekable();
        assert_eq!(opens.peek().is_some(), opened);
        assert!(opens.all(|request| request.header("authorization").or(request.header("x-api-key")).is_none()));
        assert_eq!(result.err().and_then(|failure| failure.code), code);
    }
}

#[test]
fn a_wired_text_loses_the_white_space_that_javascript_takes_off() {
    let server = Provider::start(|_| chat("ok", 0.0));
    let nodes = [node("t", "text", json!({ "text": "\u{feff}\u{a0}say\u{85}\n" })), endpoint(&server, "chat")];
    server.workflow(graph(&nodes, &["t.text > e.text"])).run(RunOptions::new()).unwrap();
    assert_eq!(server.requests()[0].body.pointer("/messages/0/content").unwrap(), "say\u{85}");
}

#[test]
fn a_key_that_no_header_can_hold_is_named_without_showing_it() {
    let server = Provider::echo();
    let mut step = endpoint(&server, "chat");
    step["fields"]["auth"] = json!("secret\nword");
    let failure = server.workflow(graph(&[step], &[])).run(RunOptions::new()).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::Network));
    assert!(failure.message.contains("holds a line break") && !failure.message.contains("secret"), "{failure}");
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
fn a_sound_can_have_a_name_that_only_the_server_knows() {
    let server = Provider::start(|_| chat("heard", 0.0));
    let names = [
        ("song-7", "wav"), ("take 2.wav", "wav"), ("file:///srv/song.mp3", "wav"), ("[1", "wav"), ("Data: 7, roughly", "wav"),
        ("SUQzBAAAAAAAI1RTU0U", "mp3"),
    ];
    for (name, format) in names {
        let nodes = [node("t", "text", json!({ "text": name })), endpoint(&server, "chat")];
        server.workflow(graph(&nodes, &["t.text > e.audio"])).run(RunOptions::new()).unwrap();
        let sent = server.requests().pop().unwrap().body;
        assert_eq!(sent["messages"][0]["content"][1]["input_audio"], json!({ "data": name, "format": format }), "{name}");
    }
}

#[test]
fn an_answer_is_read_as_a_browser_reads_it() {
    let deep = format!("{}1{}", "[".repeat(200), "]".repeat(200));
    let answers = [
        ("chat", json!({ "choices": [{ "message": { "content": "HALF" } }] }).to_string(), "a\u{fffd}"),
        ("json", json!({ "text": "HALF" }).to_string(), "a\u{fffd}"),
        ("json", format!("{{\"data\":{deep}}}"), "1"),
        ("json", json!({ "data": deep }).to_string(), "1"),
    ];
    for (mode, answer, holds) in answers {
        let body = answer.replace("HALF", r"a\ud83d");
        let server = Provider::start(move |_| Reply::file("application/json", body.clone()));
        let result = server.workflow(graph(&[endpoint(&server, mode)], &[])).run(RunOptions::new()).unwrap();
        let text = result.outputs["e"].as_str().unwrap();
        assert!(text == holds || text.lines().any(|line| line.trim() == holds), "{mode}: {}", &answer[..40]);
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
