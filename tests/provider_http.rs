//! How requests travel: keys, redirects, retries, limits, and what a failure
//! is called. All providers here are servers on this machine.

mod common;

use common::{chat, graph, node, Provider, Reply};
use nanoodle::{ErrorCode, RunFailure, RunOptions, RunResult};
use serde_json::{json, Value};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n-picture";
const PNG_URL: &str = "data:image/png;base64,iVBORw0KGgotcGljdHVyZQ==";

fn step(ty: &str) -> Value {
    node("n", ty, json!({ "model": "m", "prompt": "p" }))
}

fn run(provider: &Provider, node: Value) -> Result<RunResult, RunFailure> {
    provider.workflow(graph(&[node], &[])).run(RunOptions::new())
}

fn fails(provider: &Provider, node: Value) -> (ErrorCode, String, RunResult) {
    let failure = run(provider, node).unwrap_err();
    let result = *failure.result.unwrap();
    (failure.code.unwrap_or_else(|| panic!("no code: {}", failure.message)), result.errors[0].message.clone(), result)
}

/// Answers a video submit and says it is done with `link`; `rest` answers all else.
fn video(link: impl Into<String>, rest: impl Fn(&common::Request) -> Reply + Send + Sync + 'static) -> Provider {
    let link = link.into();
    Provider::start(move |request| match request.path.split('?').next().unwrap() {
        "/api/generate-video" => json!({ "runId": "run-1", "cost": 0.5 }).into(),
        "/api/video/status" => json!({ "data": { "status": "COMPLETED", "output": { "video": { "url": link } } } }).into(),
        _ => rest(request),
    })
}

#[test]
fn api_requests_carry_both_key_headers_and_name_the_executor() {
    let provider = video("https://files.example.test/v.mp4", |_| Reply::status(404));
    run(&provider, step("tvideo")).unwrap();
    let requests = provider.requests();
    assert_eq!(requests.len(), 2);
    for request in requests {
        assert_eq!(request.header("authorization"), Some("Bearer test-key"));
        assert_eq!(request.header("x-api-key"), Some("test-key"));
        assert_eq!(request.header("user-agent"), Some(concat!("nanoodle-rs/", env!("CARGO_PKG_VERSION"))));
    }
}

#[test]
fn a_redirect_within_the_provider_keeps_the_request_whole() {
    for status in [307, 308] {
        let provider = Provider::start(move |request| match &*request.path {
            "/moved" => chat("hi", 0.01).into(),
            _ => Reply::redirect(status, "/moved"),
        });
        assert_eq!(run(&provider, step("llm")).unwrap().outputs["n"], "hi");
        let [first, second] = &provider.requests()[..] else { panic!("two requests") };
        assert_eq!((&second.method, &second.raw), (&first.method, &first.raw));
        assert_eq!(second.header("x-api-key"), Some("test-key"));
    }
}

#[test]
fn a_redirect_to_another_host_is_refused_and_named() {
    for status in [302, 307] {
        let other = Provider::echo();
        let target = other.url.clone();
        let provider = Provider::start(move |_| Reply::redirect(status, format!("{target}/x?signature=private")));
        let endpoint = node("n", "endpoint", json!({ "url": format!("{}/x", provider.url), "prompt": "p", "auth": "own-token" }));
        for step in [step("llm"), endpoint] {
            let ty = step["type"].clone();
            let (code, message, result) = fails(&provider, step);
            assert_eq!(code, ErrorCode::Redirect);
            assert!(message.contains(&other.url) && !message.contains("private"), "{message}");
            // What the user's own server charges is not part of the run's cost.
            assert_eq!((result.cost_usd, result.cost_exact), (0.0, ty == "endpoint"));
        }
        assert_eq!(provider.requests().len(), 2, "never sent again");
        assert!(other.requests().is_empty());
    }
}

#[test]
fn a_redirect_that_never_ends_or_drops_the_body_for_an_endpoint_is_an_error() {
    for (status, requests, to_endpoint) in [(302, 5, 1), (307, 5, 5)] {
        let provider = Provider::start(move |_| Reply::redirect(status, "/again"));
        assert_eq!(fails(&provider, step("llm")).0, ErrorCode::Redirect);
        assert_eq!(provider.requests().len(), requests);
        let endpoint = node("n", "endpoint", json!({ "url": format!("{}/x", provider.url), "prompt": "p" }));
        assert_eq!(fails(&provider, endpoint).0, ErrorCode::Redirect);
        assert_eq!(provider.requests().len(), requests + to_endpoint);
    }
}

#[test]
fn a_post_that_was_taken_is_answered_by_a_get_with_the_key() {
    for status in [301, 302, 303] {
        let provider = Provider::start(move |request| match &*request.path {
            "/api/v1/chat/completions" => Reply::redirect(status, "/answer").header("x-cost", "0.2"),
            _ => json!({ "choices": [{ "message": { "content": "hi" } }] }).into(),
        });
        let result = run(&provider, step("llm")).unwrap();
        assert_eq!((result.outputs["n"].as_str(), result.cost_usd, result.cost_exact), (Some("hi"), 0.2, true));
        let [_, second] = &provider.requests()[..] else { panic!("two requests") };
        assert_eq!((second.route().as_str(), second.raw.len(), second.header("content-type")), ("GET /answer", 0, None));
        assert_eq!(second.header("x-api-key"), Some("test-key"));
    }
}

#[test]
fn a_status_check_follows_its_host_and_nobody_else() {
    let other = Provider::echo();
    let away = format!("{}/status", other.url);
    let checks = AtomicUsize::new(0);
    let provider = Provider::start(move |request| match request.path.split('?').next().unwrap() {
        "/api/generate-video" => json!({ "runId": "run-1", "cost": 0.5 }).into(),
        "/api/video/status" if checks.fetch_add(1, Ordering::SeqCst) == 0 => Reply::redirect(302, &*away),
        "/api/video/status" => Reply::redirect(302, "/moved"),
        _ => json!({ "status": "COMPLETED", "output": { "url": "https://files.example.test/v.mp4" } }).into(),
    });
    assert_eq!(run(&provider, step("tvideo")).unwrap().outputs["n"], "https://files.example.test/v.mp4");
    assert!(other.requests().is_empty());
    assert_eq!(provider.requests().last().unwrap().header("x-api-key"), Some("test-key"));
}

#[test]
fn passing_errors_on_status_checks_do_not_lose_a_paid_job() {
    let checks = AtomicUsize::new(0);
    let provider = Provider::start(move |request| {
        if request.method == "POST" {
            return json!({ "runId": "run-1", "cost": 0.5 }).into();
        }
        match checks.fetch_add(1, Ordering::SeqCst) {
            0 => Reply::status(408),
            1 => Reply::status(409),
            2 => Reply::status(425),
            3 => Reply::status(429),
            4 => Reply::status(503),
            5 => Reply { drop: true, ..Reply::default() },
            6 => Reply::file("application/json", "{"),
            7 => json!([]).into(),
            _ => json!({ "status": "completed", "url": "https://files.example.test/a.mp3" }).into(),
        }
    });
    let result = run(&provider, step("tts")).unwrap();
    assert_eq!((result.cost_usd, result.cost_exact), (0.5, true));
    assert_eq!(provider.requests().len(), 10, "one submit and nine checks");
}

#[test]
fn a_job_is_given_up_after_sixty_checks_without_news() {
    // An answer that is no JSON, and a status nobody knows.
    for answer in ["busy", r#"{"status":"mystery"}"#] {
        let provider = Provider::start(move |request| match &*request.method {
            "POST" => json!({ "runId": "run-1", "cost": 0.5 }).into(),
            _ => Reply::file("application/json", answer),
        });
        let (code, message, result) = fails(&provider, step("tvideo"));
        assert_eq!(code, ErrorCode::PollTimeout);
        assert!(message.contains("run-1") && message.contains("60"), "{message}");
        assert_eq!((result.cost_usd, result.cost_exact), (0.5, true));
        assert_eq!(provider.requests().len(), 61);
    }
}

#[test]
fn a_failed_job_says_why() {
    for (status, reason) in [
        (json!({ "data": { "status": "FAILED", "error": "too dark" } }), "too dark"),
        (json!({ "data": { "status": "FAILED", "error": { "message": "too dark", "code": 7 } } }), "too dark"),
        (json!({ "data": { "status": "FAILED", "error": "" }, "error": { "message": "blocked" } }), "blocked"),
        (json!({ "status": "error", "message": "no luck" }), "no luck"),
        (json!({ "status": "CONTENT_POLICY_VIOLATION", "error": {} }), "CONTENT_POLICY_VIOLATION"),
    ] {
        for ty in ["tvideo", "tts"] {
            let status = status.clone();
            let provider = Provider::start(move |request| if request.method == "POST" { json!({ "runId": "run-1" }) } else { status.clone() });
            let (code, message, _) = fails(&provider, step(ty));
            assert_eq!(code, ErrorCode::JobFailed);
            assert!(message.to_lowercase().ends_with(&format!("failed: {reason}").to_lowercase()), "{message}");
        }
    }
}

#[test]
fn a_busy_content_link_is_asked_three_times() {
    for (statuses, done) in [(vec![503, 429, 200], true), (vec![409, 425, 408], false), (vec![404], false), (vec![0, 200], true)] {
        let wanted = statuses.len();
        let calls = AtomicUsize::new(0);
        let provider = video("/api/generate-video/content?id=private", move |_| {
            match statuses.get(calls.fetch_add(1, Ordering::SeqCst)) {
                Some(200) => Reply::file("video/mp4", "clip"),
                Some(0) => Reply { drop: true, ..Reply::default() },
                Some(status) => Reply::status(*status),
                None => panic!("asked too often"),
            }
        });
        if done {
            assert_eq!(run(&provider, step("tvideo")).unwrap().outputs["n"], "data:video/mp4;base64,Y2xpcA==");
        } else {
            let (code, message, result) = fails(&provider, step("tvideo"));
            assert_eq!(code, ErrorCode::Download);
            assert!(message.contains("/api/generate-video/content") && message.contains("run-1") && !message.contains("private"), "{message}");
            assert_eq!((result.cost_usd, result.cost_exact), (0.5, true));
        }
        assert_eq!(provider.requests().len(), 2 + wanted);
    }
}

#[test]
fn only_content_paths_are_fetched_with_the_key() {
    for link in ["/api/v1/models", "/api/generate-video/content/extra", "/api/generate-video/content/../../v1/models", "file:///etc/passwd", "C:\\clip.mp4"] {
        let provider = video(link, |_| panic!("fetched"));
        let (code, message, _) = fails(&provider, step("tvideo"));
        assert_eq!(code, ErrorCode::Download, "{link}");
        assert!(message.contains("run-1"), "{message}");
        assert_eq!(provider.requests().len(), 2);
    }
    let provider = video("/v1/media/content?rid=1", |_| Reply::file("video/mp4", "clip"));
    assert_eq!(run(&provider, step("tvideo")).unwrap().outputs["n"], "data:video/mp4;base64,Y2xpcA==");
}

#[test]
fn a_large_result_is_delivered_but_never_sent_on() {
    let clip = vec![7_u8; 5_000_000];
    let provider = video("/api/generate-video/content?id=1", move |_| Reply::file("video/mp4", clip.clone()));
    assert!(run(&provider, step("tvideo")).unwrap().outputs["n"].as_str().unwrap().len() > 6_600_000);

    let nodes = [step("tvideo"), node("next", "vedit", json!({ "model": "m", "prompt": "q" }))];
    let failure = provider.workflow(graph(&nodes, &["n.video > next.video"])).run(RunOptions::new()).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::BodyTooLarge));
    let result = failure.result.unwrap();
    assert_eq!((result.cost_usd, result.cost_exact), (0.5, true));
    assert_eq!(result.nodes["n"].status.as_str(), "done");
    assert_eq!(provider.routes().iter().filter(|route| route.starts_with("POST")).count(), 2, "one for each run");
}

#[test]
fn a_provider_link_that_a_step_is_handed_is_resolved_first() {
    let provider = video("https://files.example.test/v.mp4", |_| Reply::redirect(302, "https://files.example.test/source.mp4?sig=1"));
    let edit = node("n", "vedit", json!({ "model": "m", "prompt": "q" }));
    let source = |text: &str| provider.workflow(graph(&[node("s", "text", json!({ "text": text })), edit.clone()], &["s.text > n.video"]));
    source("/api/generate-video/content?id=9").run(RunOptions::new()).unwrap();
    assert_eq!(provider.requests()[1].body["videoUrl"], "https://files.example.test/source.mp4?sig=1");
    let before = provider.requests().len();
    let failure = source(&format!("{}/api/v1/models", provider.url)).run(RunOptions::new()).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::Download));
    assert_eq!(provider.requests().len(), before);
}

#[test]
fn an_error_answer_has_the_code_for_what_to_do() {
    let page = "<!doctype html><title>Vercel Security Checkpoint</title>";
    for (reply, code) in [
        (Reply::status(401), ErrorCode::Auth),
        (Reply::status(403), ErrorCode::Auth),
        (Reply::status(403).header("x-vercel-mitigated", "challenge"), ErrorCode::Blocked),
        (Reply { status: 403, ..Reply::file("text/html", page) }, ErrorCode::Blocked),
        (Reply::status(402), ErrorCode::Funds),
        (Reply { status: 400, ..Reply::from(json!({ "error": "Insufficient balance" })) }, ErrorCode::Funds),
        (Reply { status: 502, ..Reply::file("text/html", "load balancer") }, ErrorCode::Http),
    ] {
        let reply = std::sync::Mutex::new(Some(reply));
        let provider = Provider::start(move |_| reply.lock().unwrap().take().expect("sent once"));
        assert_eq!(fails(&provider, step("llm")).0, code);
    }
}

#[test]
fn a_refusal_gives_the_reason_of_the_provider_in_full() {
    let long = "x".repeat(2000);
    let reason = |text: &str, length| format!("422: {}", &text[..length]);
    for (body, message) in [
        (json!({ "error": { "message": format!(" Too\n  long.{long}") } }).to_string(), reason(&format!("Too long.{long}"), 1000)),
        (json!({ "error": "", "message": "", "detail": "no such size" }).to_string(), reason("no such size", 12)),
        ("500: {\"title\":\"Upstream is down\"}".into(), reason("Upstream is down", 16)),
        (json!({ "error": { "code": 7 } }).to_string(), "422: {\"error\":{\"code\":7}}".into()),
        (long.clone(), reason(&long, 160)),
    ] {
        let shown = body.chars().take(60).collect::<String>();
        let provider = Provider::start(move |_| Reply { status: 422, ..Reply::file("application/json", body.clone()) });
        assert_eq!(fails(&provider, step("llm")).1, message, "{shown}");
    }
}

#[test]
fn a_price_on_an_error_answer_was_paid() {
    for (status, price, cost, exact) in [(500, true, 0.2, true), (401, true, 0.2, true), (401, false, 0.0, true), (500, false, 0.0, false)] {
        let provider = Provider::start(move |_| {
            let reply = Reply::status(status);
            if price { reply.header("x-cost", "0.2") } else { reply }
        });
        let (_, _, result) = fails(&provider, step("llm"));
        assert_eq!((result.cost_usd, result.cost_exact), (cost, exact), "{status} {price}");
    }
}

#[test]
fn a_plain_cost_header_wins_over_the_pricing_object() {
    let body = json!({ "choices": [{ "message": { "content": "hi" } }] });
    for (names, cost) in [(vec!["x-nanogpt-pricing", "x-nano-cost", "x-cost"], 0.1), (vec!["x-nanogpt-pricing", "x-nano-cost"], 0.2), (vec!["x-nanogpt-pricing"], 0.3)] {
        let body = body.clone();
        let provider = Provider::start(move |_| names.iter().fold(Reply::from(body.clone()), |reply, name| reply.header(name, match *name {
            "x-cost" => "0.1",
            "x-nano-cost" => "0.2",
            _ => r#"{"costUsd":0.3}"#,
        })));
        assert_eq!(run(&provider, step("llm")).unwrap().cost_usd, cost);
    }
}

#[test]
fn an_answer_without_a_result_keeps_its_price() {
    for (ty, answer) in [
        ("llm", json!({ "choices": [] })), ("image", json!({ "data": [{ "url": "" }] })), ("tts", json!({ "url": null })), ("tvideo", json!({})),
        ("llm", json!("words")),
    ] {
        let provider = Provider::start(move |_| Reply::from(answer.clone()).header("x-cost", "0.2"));
        let (code, message, result) = fails(&provider, step(ty));
        assert_eq!(code, ErrorCode::EmptyResult, "{ty}: {message}");
        assert_eq!((result.cost_usd, result.cost_exact), (0.2, true));
    }
    let provider = Provider::start(|_| Reply::file("application/json", "{").header("x-cost", "0.2"));
    assert_eq!(fails(&provider, step("llm")).0, ErrorCode::EmptyResult);
    let provider = video(" ", |_| Reply::status(404));
    let (code, _, result) = fails(&provider, step("tvideo"));
    assert_eq!((code, result.cost_usd), (ErrorCode::EmptyResult, 0.5));
}

#[test]
fn a_body_over_the_limit_is_never_sent() {
    let provider = Provider::echo();
    // Two bytes a letter: the limit counts bytes.
    for prompt in ["p".repeat(4_700_000), "é".repeat(2_400_000)] {
        let (code, _, result) = fails(&provider, node("n", "llm", json!({ "model": "m", "prompt": prompt })));
        assert_eq!((code, result.cost_exact), (ErrorCode::BodyTooLarge, true));
    }
    assert!(provider.requests().is_empty());
}

#[test]
fn a_slow_answer_times_out_once_and_may_have_billed() {
    // What a custom endpoint charges is not part of the run's cost.
    let provider = Provider::start(|_| Reply { delay: Duration::from_secs(5), ..chat("late", 0.1).into() });
    let endpoint = node("n", "endpoint", json!({ "url": format!("{}/x", provider.url), "prompt": "p" }));
    for (step, said, exact) in [(step("llm"), "may have been billed", false), (endpoint, "may have done the work", true)] {
        let mut ctx = provider.ctx();
        ctx.request_timeout = Duration::from_millis(150);
        let start = Instant::now();
        let failure = nanoodle::Workflow::from_json(&graph(&[step], &[]).to_string()).unwrap().with_ctx(ctx).run(RunOptions::new()).unwrap_err();
        assert!(start.elapsed() < Duration::from_secs(3));
        assert_eq!(failure.code, Some(ErrorCode::Timeout));
        assert!(failure.message.contains(said), "{}", failure.message);
        assert_eq!(failure.result.unwrap().cost_exact, exact);
    }
    assert_eq!(provider.requests().len(), 2);
}

#[test]
fn a_refused_connection_costs_nothing_and_a_lost_one_might() {
    let closed = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    };
    let provider = Provider::start(|_| Reply { drop: true, ..Reply::default() });
    let refused = nanoodle::Workflow::from_json(&graph(&[step("llm")], &[]).to_string()).unwrap()
        .with_ctx(nanoodle::Ctx::new(&closed, "test-key")).run(RunOptions::new()).unwrap_err();
    assert_eq!(refused.code, Some(ErrorCode::Network));
    assert!(refused.result.unwrap().cost_exact);
    for url in [&closed, &provider.url] {
        let (code, message, result) = fails(&provider, node("n", "endpoint", json!({ "url": format!("{url}/x"), "prompt": "p" })));
        assert_eq!((code, result.cost_exact), (ErrorCode::Network, true));
        assert!(message.contains(url.as_str()), "{message}");
    }
    let (code, _, result) = fails(&provider, step("llm"));
    assert_eq!((code, result.cost_exact), (ErrorCode::Network, false));
    assert_eq!(provider.requests().len(), 2, "never sent again");
}

#[test]
fn a_connection_is_used_again_but_a_paid_request_is_not() {
    let answered = AtomicUsize::new(0);
    let provider = Provider::start(move |_| match answered.fetch_add(1, Ordering::SeqCst) {
        // The server hangs up on a connection it promised to keep.
        2 => Reply { drop: true, ..Reply::default() },
        _ => Reply { keep_alive: true, ..chat("hi", 0.01).into() },
    });
    let fields = json!({ "model": "m", "prompt": "p" });
    let nodes = [node("a", "llm", fields.clone()), node("b", "llm", fields.clone()), node("c", "llm", fields)];
    let failure = provider.workflow(graph(&nodes, &["a.text > b.system", "b.text > c.system"])).run(RunOptions::new()).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::Network));
    let result = failure.result.unwrap();
    assert_eq!((result.cost_usd, result.cost_exact), (0.02, false));
    let connections: Vec<_> = provider.requests().iter().map(|request| request.connection).collect();
    assert_eq!(connections, [0, 0, 0]);
}

/// A link as a browser spells it, and any other text as it came.
#[test]
fn the_error_about_a_lost_result_names_its_link() {
    for (link, url) in [
        ("/api/images/content?id=ü 1\n", "BASE/api/images/content?id=%C3%BC%201"), ("  no link ", "  no link "),
        ("BASE/api/images/content?id=ü 1", "BASE/api/images/content?id=%C3%BC%201"),
    ] {
        let provider = Provider::start(move |request| match &*request.method {
            "POST" => json!({ "data": [{ "url": link.replace("BASE", &format!("http://{}", request.header("host").unwrap())) }] }).into(),
            _ => Reply::status(404),
        });
        let failure = run(&provider, step("image")).unwrap_err();
        let error = &failure.result.unwrap().errors[0];
        assert_eq!((error.code, error.url.as_deref()), (Some(ErrorCode::Download), Some(&*url.replace("BASE", &provider.url))));
    }
}

#[test]
fn a_picture_link_from_the_provider_is_fetched_with_the_key() {
    let provider = Provider::start(|request| match &*request.method {
        "POST" => json!({ "data": [{ "url": "/api/images/content?id=1" }], "cost": 0.1 }).into(),
        _ => Reply::file("image/png", PNG),
    });
    assert_eq!(run(&provider, step("image")).unwrap().outputs["n"], PNG_URL);
    let requests = provider.requests();
    assert_eq!(requests[1].header("authorization"), Some("Bearer test-key"));
    assert_eq!(requests[1].header("x-api-key"), None, "that header is for the API itself");
}
