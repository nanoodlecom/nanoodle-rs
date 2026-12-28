use crate::client::{cost_of, reported_usd_text, Job};
use crate::inputs::Inputs;
use crate::step::Step;
use crate::video_reference::VideoModel;
use crate::{materialize, poll_loop, run, Ctx, PollStep, Polling, RunResult};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::{self, BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

struct NodeFailure {
    message: String,
    cost: Option<f64>,
}

/// Run one node with these port values, as the engine would. Ports that are
/// fields replace the stored value.
fn run_node(node: &crate::Node, values: &HashMap<String, Value>, ctx: &Ctx) -> std::result::Result<crate::nodes::NodeOutcome, NodeFailure> {
    let step = Step::detached(ctx);
    let spec = node.spec().unwrap();
    let (data, fields): (HashMap<_, _>, HashMap<_, _>) = values.clone().into_iter().partition(|(port, _)| spec.is_input_port(port));
    let changes = fields.into_iter().map(|(field, value)| (field, Some(value))).collect();
    let node = crate::preflight::with_changes(node, changes);
    let inputs = Inputs::from(data);
    crate::nodes::run_node(&node, &inputs, &step).map_err(|e| NodeFailure { message: e.message, cost: step.cost() })
}

struct Reply {
    status: u16,
    body: &'static str,
    headers: &'static str,
    length: Option<usize>,
    stall: bool,
}

impl Reply {
    fn json(status: u16, body: &'static str) -> Self {
        Self {
            status,
            body,
            headers: "",
            length: None,
            stall: false,
        }
    }
}

/// The fixture replies at once, so poll it without the real pauses.
fn fixture_ctx(base_url: &str, api_key: &str) -> Ctx {
    let mut ctx = Ctx::new(base_url, api_key);
    ctx.polling = Polling {
        video_interval: Duration::from_millis(10),
        video_timeout: Some(Duration::from_secs(120)),
        model3d_timeout: Duration::from_secs(120),
        audio_interval: Duration::from_millis(10),
        audio_timeout: Duration::from_secs(120),
        transcribe_interval: Duration::from_millis(10),
        transcribe_timeout: Duration::from_secs(120),
        max_failed_polls: 10,
    };
    ctx
}

fn with_provider(replies: Vec<Reply>, check: impl FnOnce(&Ctx)) -> Vec<String> {
    with_provider_requests(replies, check).into_iter().map(|(route, _)| route).collect()
}

fn with_provider_requests(replies: Vec<Reply>, check: impl FnOnce(&Ctx)) -> Vec<(String, Vec<u8>)> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let ctx = fixture_ctx(
        &format!("http://{}", listener.local_addr().unwrap()),
        "fixture",
    );
    thread::scope(|scope| {
        let (keep_serving, stop) = mpsc::channel::<()>();
        let server = scope.spawn(move || {
            let mut requests = Vec::new();
            for reply in replies {
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            if stop.recv_timeout(Duration::from_millis(3)) == Err(RecvTimeoutError::Disconnected) {
                                return requests;
                            }
                        }
                        Err(e) => panic!("{e}"),
                    }
                };
                stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut request = String::new();
                reader.read_line(&mut request).unwrap();
                let route = request.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
                let mut length = 0;
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap();
                    if header.trim().is_empty() {
                        break;
                    }
                    if let Some((name, value)) = header.split_once(':') {
                        if route.starts_with("GET /files/") || route == "GET /api/v1/audio-models" {
                            assert!(!name.eq_ignore_ascii_case("authorization"));
                            assert!(!name.eq_ignore_ascii_case("x-api-key"));
                        }
                        if name.eq_ignore_ascii_case("content-length") {
                            length = value.trim().parse().unwrap();
                        }
                    }
                }
                let mut body = Vec::new();
                reader.take(length).read_to_end(&mut body).unwrap();
                requests.push((route, body));
                let mime = if reply.headers.starts_with("Content-Type:") { "" } else { "Content-Type: application/json\r\n" };
                let sent = write!(stream, "HTTP/1.1 {} Fixture\r\n{mime}Content-Length: {}\r\nConnection: close\r\n{}\r\n{}",
                    reply.status, reply.length.unwrap_or(reply.body.len()), reply.headers, reply.body);
                // A run whose time is up may hang up before the answer.
                if let Err(e) = sent {
                    assert!(matches!(e.kind(), io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset), "{e}");
                }
                if reply.stall {
                    let _ = stop.recv_timeout(Duration::from_secs(2));
                }
            }
            requests
        });
        check(&ctx);
        drop(keep_serving);
        server.join().unwrap()
    })
}

fn node_run(node_type: &str, ctx: &Ctx) -> std::result::Result<RunResult, super::RunFailure> {
    let graph = materialize(&json!({
        "nodes": [{"id": "work", "type": node_type, "fields": {"model": "test", "prompt": "hello"}}],
        "links": []
    })).unwrap();
    run(&graph, ctx)
}

#[test]
fn a_paid_request_does_not_use_a_connection_that_the_server_is_about_to_close() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let ctx = fixture_ctx(&format!("http://{}", listener.local_addr().unwrap()), "fixture");
    // Each connection answers for 4 seconds only.
    thread::spawn(move || for stream in listener.incoming() {
        let (mut stream, since) = (stream.unwrap(), Instant::now());
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        loop {
            let mut head = String::new();
            while !head.ends_with("\r\n\r\n") && reader.read_line(&mut head).is_ok_and(|read| read > 0) {}
            if head.is_empty() || since.elapsed() > Duration::from_secs(4) {
                break;
            }
            let length = head.to_ascii_lowercase().split("content-length: ").nth(1).map_or(0, |rest| rest.lines().next().unwrap().parse().unwrap());
            reader.by_ref().take(length).read_to_end(&mut Vec::new()).unwrap();
            let answer = r#"{"choices":[{"message":{"content":"hi"}}],"cost":0.01}"#;
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{answer}", answer.len()).unwrap();
        }
    });
    for wait in [4200, 0] {
        let result = node_run("llm", &ctx).unwrap_or_else(|error| panic!("{}", error.message));
        assert_eq!(result.outputs["work"], "hi");
        thread::sleep(Duration::from_millis(wait));
    }
}

#[test]
fn custom_endpoint_prompt_can_be_supplied_by_a_text_wire() {
    let reply = r#"{"choices":[{"message":{"content":"offline reply"}}]}"#;
    for port in ["text", "prompt"] {
        let requests = with_provider_requests(vec![Reply::json(200, reply)], |ctx| {
            let graph = materialize(&json!({
                "nodes":[
                    {"id":"source","type":"text","fields":{"text":"wired request"}},
                    {"id":"sink","type":"endpoint","fields":{"url":format!("{}/generate", ctx.base_url),"mode":"chat"}},
                ],
                "links":[{"from":{"node":"source","port":"text"},"to":{"node":"sink","port":port}}],
            })).unwrap();
            let result = run(&graph, ctx).unwrap_or_else(|error| panic!("{}", error.message));
            assert_eq!(result.outputs["sink"], "offline reply");
        });
        let [(route, body)] = requests.as_slice() else {
            panic!("expected one request, got {}", requests.len());
        };
        assert_eq!(route, "POST /generate");
        let payload: Value = serde_json::from_slice(body).unwrap();
        assert_eq!(payload["messages"][0], json!({"role":"user","content":"wired request"}));
    }

    let requests = with_provider(vec![Reply::json(200, reply)], |ctx| {
        let graph = materialize(&json!({
            "nodes":[{"id":"sink","type":"endpoint","fields":{"url":format!("{}/generate", ctx.base_url)}}],
        })).unwrap();
        let failure = run(&graph, ctx).unwrap_err();
        assert!(failure.message.contains("missing required input"), "{}", failure.message);
    });
    assert!(requests.is_empty(), "{requests:?}");
}

#[test]
fn provider_errors_retain_known_cost() {
    let pricing = "x-nanogpt-pricing: {\"costUsd\":0.21}\r\n";
    let cases = [
        (
            "llm",
            "invalid JSON response",
            Some(0.21),
            Reply {
                headers: pricing,
                ..Reply::json(200, "{")
            },
        ),
        (
            "llm",
            "response read failed",
            Some(0.21),
            Reply {
                headers: pricing,
                length: Some(80),
                ..Reply::json(200, "{")
            },
        ),
        (
            "llm",
            "no text in response",
            Some(0.25),
            Reply {
                headers: pricing,
                ..Reply::json(200, r#"{"choices":[],"cost":0.25}"#)
            },
        ),
        (
            "image",
            "no image in response",
            Some(0.27),
            Reply {
                headers: pricing,
                ..Reply::json(200, r#"{"data":[],"cost":0.27}"#)
            },
        ),
        (
            "tts",
            "invalid JSON response",
            Some(0.22),
            Reply {
                headers: "x-cost: 0.22\r\n",
                ..Reply::json(200, "{")
            },
        ),
        (
            "llm",
            "API key rejected",
            // A stated price was charged, whatever the status says.
            Some(0.21),
            Reply {
                headers: pricing,
                ..Reply::json(401, "unauthorized")
            },
        ),
    ];
    for (node_type, expected_error, cost, reply) in cases {
        let requests = with_provider(vec![reply], |ctx| {
            let error = node_run(node_type, ctx).unwrap_err();
            assert!(error.message.contains(expected_error), "{}", error.message);
            let result = error.result.unwrap();
            assert_eq!(result.nodes["work"].cost, cost);
            assert_eq!(result.cost_usd, cost.unwrap_or_default());
        });
        assert_eq!(requests.len(), 1);
    }
}

#[test]
fn a_paid_image_larger_than_ten_megabytes_is_kept() {
    // Twelve megabytes of base64 is an ordinary answer for a batch of
    // large images. Reading stopped at ureq's 10 MB default after billing.
    let picture = format!("iVBORw0KGgo{}", "A".repeat(12 * 1024 * 1024));
    let body: &'static str = Box::leak(format!(r#"{{"data":[{{"b64_json":"{picture}"}}]}}"#).into_boxed_str());
    let reply = Reply {
        headers: "x-cost: 0.04\r\n",
        ..Reply::json(200, body)
    };
    let requests = with_provider(vec![reply], |ctx| {
        let result = node_run("image", ctx).unwrap_or_else(|error| panic!("{}", error.message));
        let image = result.outputs["work"].as_str().unwrap();
        assert_eq!(image, format!("data:image/png;base64,{picture}"));
        assert_eq!(result.cost_usd, 0.04);
    });
    assert_eq!(requests, ["POST /v1/images/generations"]);
}

#[test]
fn audio_auth_refusal_stops_polling_and_keeps_the_submit_charge() {
    for status in [401, 402, 403] {
        let mut submit = Reply::json(
            200,
            r#"{"runId":"job id","cost":0.21,"paymentSource":"fixture source","isApiRequest":true}"#,
        );
        submit.headers = "x-nanogpt-pricing: {\"costUsd\":0.9}\r\n";
        let refusal = Reply {
            length: Some(100),
            ..Reply::json(status, "bad")
        };
        let later = Reply::json(
            200,
            r#"{"status":"completed","url":"https://fixture.invalid/audio.mp3"}"#,
        );
        let requests = with_provider(vec![submit, refusal, later], |ctx| {
            let error = node_run("tts", ctx).unwrap_err();
            let message = if status == 402 {
                "out of balance"
            } else {
                "API key rejected"
            };
            assert!(error.message.contains(message), "{}", error.message);
            let result = error.result.unwrap();
            assert_eq!(result.nodes["work"].cost, Some(0.21));
            assert_eq!(result.cost_usd, 0.21);
        });
        assert_eq!(requests, [
            "POST /api/v1/audio/speech",
            "GET /api/tts/status?runId=job+id&model=test&cost=0.21&paymentSource=fixture+source&isApiRequest=true",
        ]);
    }
}

#[test]
fn video_3d_and_lipsync_keep_submit_cost_when_poll_auth_is_rejected() {
    let inputs = std::collections::HashMap::from([
        (
            "image".into(),
            json!("https://fixture.invalid/portrait.png"),
        ),
        ("audio".into(), json!("https://fixture.invalid/audio.mp3")),
    ]);
    for node_type in ["tvideo", "model3d", "lipsync"] {
        let graph = materialize(&json!({
            "nodes": [{"id": "work", "type": node_type, "fields": {"model": "test", "prompt": "hello"}}]
        })).unwrap();
        let submit = Reply {
            headers: "x-nanogpt-pricing: {\"costUsd\":0.21}\r\n",
            ..Reply::json(200, r#"{"runId":"job"}"#)
        };
        let refusal = Reply {
            length: Some(100),
            ..Reply::json(403, "bad")
        };
        let later = Reply::json(
            200,
            r#"{"status":"completed","output":{"url":"https://fixture.invalid/video.mp4"}}"#,
        );
        let requests = with_provider(vec![submit, refusal, later], |ctx| {
            let error = run_node(&graph.nodes[0], &inputs, ctx)
                .err()
                .expect("polling should fail");
            assert!(
                error.message.contains("API key rejected"),
                "{node_type}: {}",
                error.message
            );
            assert_eq!(error.cost, Some(0.21));
        });
        assert_eq!(
            requests,
            [
                "POST /api/generate-video",
                "GET /api/video/status?requestId=job"
            ]
        );
    }
}

#[test]
fn lipsync_uses_the_catalog_to_choose_whether_to_send_a_portrait() {
    let model = "fixture-avatar";
    let audio = "https://fixture.invalid/line.wav";
    let image = "https://fixture.invalid/portrait.png";
    let mut data = json!({
        "nodes": [
            {"id":"audio","type":"aupload","fields":{"audio":audio}},
            {"id":"avatar","type":"lipsync","fields":{"model":model}},
        ],
        "links":[{"from":{"node":"audio","port":"audio"},"to":{"node":"avatar","port":"audio"}}],
    });
    let audio_only = materialize(&data).unwrap();
    data["nodes"].as_array_mut().unwrap().push(json!({"id":"image","type":"upload","fields":{"image":image}}));
    data["links"].as_array_mut().unwrap().push(json!({
        "from":{"node":"image","port":"image"},"to":{"node":"avatar","port":"image"},
    }));
    let with_portrait = materialize(&data).unwrap();

    let preset = json!({"video":[{"id":model,"capabilities":{"image_to_video":false}}]});
    let normalized = json!({"video":[{"id":model,"i2v":false}]});
    // It says nothing about portraits, so the picture is left out, not refused.
    let silent = json!({"video":[{"id":model}]});
    let image_required = json!({"video":[{"id":model,"capabilities":{"image_to_video":true}}]});
    for (graph, catalog, portrait) in [
        (&audio_only, &preset, None),
        (&with_portrait, &silent, None),
        (&audio_only, &normalized, None),
        (&with_portrait, &image_required, Some(image)),
    ] {
        let submit = Reply {
            headers: "x-nanogpt-pricing: {\"costUsd\":0.4}\r\n",
            ..Reply::json(200, r#"{"runId":"job"}"#)
        };
        let status = Reply::json(200, r#"{"status":"completed","output":{"url":"https://fixture.invalid/video.mp4"}}"#);
        let requests = with_provider_requests(vec![submit, status], |ctx| {
            let mut configured = fixture_ctx(&ctx.base_url, &ctx.api_key);
            configured.catalog = Some(catalog.clone());
            let result = run(graph, &configured).unwrap_or_else(|error| panic!("{}", error.message));
            assert_eq!(result.outputs["avatar"], "https://fixture.invalid/video.mp4");
            assert_eq!(result.cost_usd, 0.4);
        });
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].0, "POST /api/generate-video");
        assert_eq!(requests[1].0, "GET /api/video/status?requestId=job");
        let payload: Value = serde_json::from_slice(&requests[0].1).unwrap();
        assert_eq!(payload["audioUrl"], audio);
        assert_eq!(payload.get("imageDataUrl").and_then(Value::as_str), portrait);
    }

    for catalog in [None, Some(json!({"video":[]})), Some(image_required)] {
        let requests = with_provider(vec![Reply::json(400, "unexpected request")], |ctx| {
            let mut configured = fixture_ctx(&ctx.base_url, &ctx.api_key);
            configured.catalog = catalog;
            let failure = run(&audio_only, &configured).unwrap_err();
            assert_eq!(failure.message, "no image input (node avatar)");
            assert!(failure.result.is_none());
        });
        assert!(requests.is_empty(), "{requests:?}");
    }
}

#[test]
fn vedit_uses_the_catalog_to_choose_whether_a_keyframe_can_go_out() {
    let model = "fixture-shot-edit";
    let plain = "fixture-plain-v2v";
    let video = "https://fixture.invalid/clip.mp4";
    let still = "https://fixture.invalid/key.png";
    let graph_for = |m: &str, has_wire: bool| {
        let mut graph = materialize(&json!({
            "nodes": [
                {"id":"clip","type":"vupload","fields":{"video":video}},
                {"id":"still","type":"upload","fields":{"image":still}},
                {"id":"edit","type":"vedit","fields":{"model":m,"prompt":"make it gingerbread","keyframeTime":3,
                    "modelOpts":{"keyframes":[{"time":0,"image_url":"https://fixture.invalid/stale.jpg"}],"effect_strength":1}}},
            ],
            "links":[
                {"from":{"node":"clip","port":"video"},"to":{"node":"edit","port":"video"}},
                {"from":{"node":"still","port":"image"},"to":{"node":"edit","port":"keyframe"}},
            ],
        }))
        .unwrap();
        graph.links.truncate(if has_wire { 2 } else { 1 });
        graph
    };
    let with_param = json!({"video":[
        {"id":model,"supported_parameters":{"parameters":{"keyframes":{"type":"array","required":true}}}},
        {"id":plain,"supported_parameters":{"parameters":{"prompt":{"type":"string"}}}},
    ]});
    let refused = with_provider(vec![Reply::json(400, "unexpected request")], |ctx| {
        let mut configured = fixture_ctx(&ctx.base_url, &ctx.api_key);
        configured.catalog = Some(with_param.clone());
        let failure = run(&graph_for(plain, true), &configured).unwrap_err();
        assert!(failure.message.contains("can’t send “keyframe” to fixture-plain-v2v"), "{}", failure.message);
    });
    assert!(refused.is_empty());
    // Without the wire, a list that an earlier model left in the saved options
    // stays here.
    for (m, catalog, expect) in [
        (model, Some(with_param.clone()), Some(json!([{"time":3,"image_url":still}]))),
        (plain, Some(with_param.clone()), None),
        // catalog miss → the wire was authored deliberately, send it
        (model, None, Some(json!([{"time":3,"image_url":still}]))),
    ] {
        let submit = Reply::json(200, r#"{"runId":"job"}"#);
        let status = Reply::json(200, r#"{"status":"completed","output":{"url":"https://fixture.invalid/edited.mp4"}}"#);
        let requests = with_provider_requests(vec![submit, status], |ctx| {
            let mut configured = fixture_ctx(&ctx.base_url, &ctx.api_key);
            configured.catalog = catalog;
            let graph = graph_for(m, expect.is_some());
            let result = run(&graph, &configured).unwrap_or_else(|error| panic!("{}", error.message));
            assert_eq!(result.outputs["edit"], "https://fixture.invalid/edited.mp4");
        });
        assert_eq!(requests[0].0, "POST /api/generate-video");
        let payload: Value = serde_json::from_slice(&requests[0].1).unwrap();
        assert_eq!(payload["videoUrl"], video);
        assert_eq!(payload.get("keyframes"), expect.as_ref());
        assert_eq!(payload["effect_strength"], 1);
    }
}

#[test]
fn transient_audio_polls_retry_without_counting_poll_cost() {
    let replies = vec![
        Reply {
            headers: "x-nanogpt-pricing: {\"costUsd\":0.21}\r\n",
            ..Reply::json(200, r#"{"runId":"job"}"#)
        },
        Reply::json(503, "insufficient funds"),
        Reply::json(429, "try again"),
        Reply::json(408, "try again"),
        Reply::json(200, "{"),
        Reply::json(
            200,
            r#"{"status":"completed","url":"https://fixture.invalid/audio.mp3","cost":0.21}"#,
        ),
    ];
    let requests = with_provider(replies, |ctx| {
        let result = node_run("tts", ctx).unwrap_or_else(|error| panic!("{}", error.message));
        assert_eq!(result.outputs["work"], "https://fixture.invalid/audio.mp3");
        assert_eq!(result.nodes["work"].cost, Some(0.21));
        assert_eq!(result.cost_usd, 0.21);
    });
    assert_eq!(requests.len(), 6);
}

#[test]
fn provider_jobs_poll_like_the_javascript_runner_and_wait_for_video() {
    // The runner used to check every 10 ms and give up on a paid video or
    // 3D job after two minutes, which most real renders outlast. A video
    // still has a deadline: the CLI has no --timeout, and a job that never
    // ends must not hold a run forever.
    assert_eq!(Ctx::new("", "").polling, Polling {
        video_interval: Duration::from_secs(5),
        video_timeout: Some(Duration::from_secs(3600)),
        model3d_timeout: Duration::from_secs(25 * 60),
        audio_interval: Duration::from_secs(3),
        audio_timeout: Duration::from_secs(300),
        transcribe_interval: Duration::from_secs(3),
        transcribe_timeout: Duration::from_secs(1800),
        max_failed_polls: 60,
    });
}

#[test]
fn a_job_whose_status_checks_keep_failing_stops_and_names_its_request_id() {
    // A transport error or a 5xx used to count as "still running", so with no
    // deadline a job whose status endpoint was gone was polled forever.
    for (node_type, label) in [("tvideo", "video"), ("model3d", "3D"), ("tts", "audio")] {
        let submit = Reply {
            headers: "x-cost: 0.5\r\n",
            ..Reply::json(200, r#"{"runId":"job-9"}"#)
        };
        let down = || Reply::json(503, r#"{"error":"unavailable"}"#);
        let requests = with_provider(vec![submit, down(), down(), down()], |ctx| {
            let mut ctx = fixture_ctx(&ctx.base_url, &ctx.api_key);
            ctx.polling.video_timeout = None;
            ctx.polling.max_failed_polls = 3;
            let error = node_run(node_type, &ctx).unwrap_err();
            assert!(
                error.message.contains(&format!("{label} status checks failed 3 times in a row (last: HTTP 503)")),
                "{}", error.message
            );
            assert!(error.message.ends_with("(request ID job-9)"), "{}", error.message);
            assert_eq!(error.result.unwrap().cost_usd, 0.5);
        });
        assert_eq!(requests.len(), 4);
    }
}

#[test]
fn an_answered_status_check_resets_the_failure_count() {
    let submit = Reply {
        headers: "x-cost: 0.5\r\n",
        ..Reply::json(200, r#"{"runId":"job"}"#)
    };
    let down = || Reply::json(502, "bad gateway");
    let pending = Reply::json(200, r#"{"data":{"status":"IN_PROGRESS"}}"#);
    let done = Reply::json(200, r#"{"status":"COMPLETED","output":{"video":{"url":"https://fixture.invalid/v.mp4"}}}"#);
    let requests = with_provider(vec![submit, down(), down(), pending, down(), down(), done], |ctx| {
        let mut ctx = fixture_ctx(&ctx.base_url, &ctx.api_key);
        ctx.polling.max_failed_polls = 3;
        let result = node_run("tvideo", &ctx).unwrap_or_else(|error| panic!("{}", error.message));
        assert_eq!(result.outputs["work"], "https://fixture.invalid/v.mp4");
    });
    assert_eq!(requests.len(), 7);
}

#[test]
fn a_video_without_a_deadline_is_polled_until_it_finishes() {
    let submit = Reply {
        headers: "x-cost: 0.5\r\n",
        ..Reply::json(200, r#"{"runId":"job"}"#)
    };
    let pending = || Reply::json(200, r#"{"data":{"status":"IN_PROGRESS"}}"#);
    let done = Reply::json(200, r#"{"status":"COMPLETED","output":{"video":{"url":"https://fixture.invalid/v.mp4"}}}"#);
    let requests = with_provider(vec![submit, pending(), pending(), pending(), done], |ctx| {
        let mut ctx = fixture_ctx(&ctx.base_url, &ctx.api_key);
        ctx.polling.video_timeout = None;
        let result = node_run("tvideo", &ctx).unwrap_or_else(|error| panic!("{}", error.message));
        assert_eq!(result.outputs["work"], "https://fixture.invalid/v.mp4");
        assert_eq!(result.cost_usd, 0.5);
    });
    assert_eq!(requests.len(), 5);
}

#[test]
fn a_job_the_runner_stops_waiting_for_names_its_request_id() {
    for (node_type, label) in [("tvideo", "video"), ("model3d", "3D"), ("tts", "audio")] {
        let submit = Reply {
            headers: "x-cost: 0.5\r\n",
            ..Reply::json(200, r#"{"runId":"job-42"}"#)
        };
        let pending = Reply::json(200, r#"{"status":"IN_PROGRESS"}"#);
        with_provider(vec![submit, pending], |ctx| {
            let mut ctx = fixture_ctx(&ctx.base_url, &ctx.api_key);
            ctx.polling.video_timeout = Some(Duration::from_millis(200));
            ctx.polling.model3d_timeout = Duration::from_millis(200);
            ctx.polling.audio_timeout = Duration::from_millis(200);
            // The fixture stops answering after one reply: let the deadline end it.
            ctx.polling.max_failed_polls = u32::MAX;
            let error = node_run(node_type, &ctx).unwrap_err();
            assert!(error.message.contains(&format!("{label} timed out (0s)")), "{}", error.message);
            assert!(error.message.ends_with("(request ID job-42)"), "{}", error.message);
            assert_eq!(error.result.unwrap().cost_usd, 0.5);
        });
    }
}

#[test]
fn poll_limit_clamps_sleep_and_rejects_a_late_success() {
    let start = Instant::now();
    let err = poll_loop::<()>(
        Duration::from_secs(2),
        Duration::from_millis(10),
        "timeout".into(),
        || panic!("the initial wait consumes the poll budget"),
    )
    .unwrap_err();
    assert_eq!(err.message, "timeout");
    assert!(start.elapsed() < Duration::from_secs(1));

    let mut ran_step = false;
    let err = poll_loop(
        Duration::ZERO,
        Duration::from_millis(150),
        "timeout".into(),
        || {
            ran_step = true;
            thread::sleep(Duration::from_millis(175));
            Ok(PollStep::Done("late"))
        },
    )
    .unwrap_err();
    assert!(ran_step);
    assert_eq!(err.message, "timeout");
}

#[test]
fn poll_limit_bounds_the_blocking_response_body_read() {
    let reply = Reply {
        length: Some(200),
        stall: true,
        ..Reply::json(200, "{")
    };
    let requests = with_provider(vec![reply], |ctx| {
        let start = Instant::now();
        let err = ctx
            .poll_json::<()>(
                &Job::new("video", "job", "/status", Duration::ZERO, Some(Duration::from_millis(150))),
                |_, _| panic!("incomplete body reached the classifier"),
            )
            .unwrap_err();
        assert!(err.message.starts_with("video timed out"), "{}", err.message);
        assert!(start.elapsed() < Duration::from_secs(1));
    });
    assert_eq!(requests, ["GET /status"]);
}

#[test]
fn video_examples_keep_their_image_and_dimensions() {
    let beach = "https://nanoodle.com/examples/field-notes/media/11-background.png";
    let clip = "https://nanoodle.com/examples/field-notes/media/11-clip.mp4";
    let song = "https://nanoodle.com/examples/field-notes/media/02-song.wav";
    let make_edit = |format: &str, image: &str| {
        materialize(&json!({
            "nodes":[
                {"id":"clip","type":"vupload","fields":{"video":clip}},
                {"id":"bg","type":"upload","fields":{"image":image}},
                {"id":"swap","type":"vedit","fields":{"model":"remover","modelOpts":{
                    "background_image":"https://fixture.invalid/stale.jpg","output_format":format
                }}}
            ],
            "links":[
                {"from":{"node":"bg","port":"image"},"to":{"node":"swap","port":"background"}},
                {"from":{"node":"clip","port":"video"},"to":{"node":"swap","port":"video"}}
            ]
        })).unwrap()
    };
    let submit = |graph: &super::Graph, catalog| {
        assert!(graph.warnings.is_empty(), "{:?}", graph.warnings);
        let replies = vec![
            Reply::json(200, r#"{"runId":"job"}"#),
            Reply::json(200, r#"{"status":"completed","output":{"url":"https://fixture.invalid/edited.mp4"}}"#),
        ];
        let requests = with_provider_requests(replies, |ctx| {
            let mut configured = fixture_ctx(&ctx.base_url, &ctx.api_key);
            configured.catalog = catalog;
            run(graph, &configured).unwrap_or_else(|error| panic!("{}", error.message));
        });
        assert_eq!(requests[0].0, "POST /api/generate-video");
        serde_json::from_slice::<Value>(&requests[0].1).unwrap()
    };

    let swap = make_edit("mp4", beach);
    let supported = json!({"video":[{"id":"remover","supported_parameters":{"parameters":{"background_image":{"type":"string"}}}}]});
    for catalog in [None, Some(supported)] {
        let payload = submit(&swap, catalog);
        assert_eq!(payload["videoUrl"], clip);
        assert_eq!(payload["background_image"], beach);
        assert_eq!(payload["output_format"], "mp4");
    }
    let plain = json!({"video":[{"id":"remover"}]});
    let unwired = super::Graph { links: swap.links[1..].to_vec(), ..swap.clone() };
    assert!(submit(&unwired, Some(plain.clone())).get("background_image").is_none());

    for (graph, catalog, reason) in [
        (swap, Some(plain), "can’t send “background” to remover"),
        (make_edit("webm", beach), None, "MP4"),
        (make_edit("mp4", "http://fixture.invalid/unsafe.png"), None, "HTTPS"),
    ] {
        let requests = with_provider(vec![Reply::json(400, "unexpected request")], |ctx| {
            let mut configured = fixture_ctx(&ctx.base_url, &ctx.api_key);
            configured.catalog = catalog;
            let failure = run(&graph, &configured).unwrap_err();
            assert!(failure.message.contains(reason), "{}", failure.message);
        });
        assert!(requests.is_empty());
    }

    let music_video = materialize(&json!({
        "nodes":[
            {"id":"audio","type":"aupload","fields":{"audio":song}},
            {"id":"mv","type":"lipsync","fields":{"model":"music-video","resolution":"720p",
              "aspect":"16:9","duration":5,"modelOpts":{"style":"Woolen Felt","resolution":"360p"}}}
        ],
        "links":[{"from":{"node":"audio","port":"audio"},"to":{"node":"mv","port":"audio"}}]
    })).unwrap();
    let payload = submit(&music_video, Some(json!({"video":[{"id":"music-video",
        "capabilities":{"image_to_video":false},
        "supported_parameters":{"parameters":{"aspect_ratio":{},"resolution":{}}}
    }]})));
    assert_eq!(payload["audioUrl"], song);
    assert_eq!(payload["style"], "Woolen Felt");
    assert_eq!(payload["resolution"], "720p");
    assert_eq!(payload["aspect_ratio"], "16:9");
    assert!(payload.get("duration").is_none());
}

#[test]
fn minimax_cover_matches_the_editor_source_field() {
    let hosted = "https://fixture.invalid/song.mp3";
    let saved = "https://fixture.invalid/other.mp3";
    let inline = "data:audio/mpeg;base64,U1JD";
    let cover = "minimax/music-cover";
    for (model, src, extra, field, expected) in [
        (cover, hosted, json!({}), "audio_url", hosted),
        (cover, hosted, json!({"audio_url": saved, "audio": "unused"}), "audio_url", saved),
        (cover, inline, json!({"audio_url": saved}), "audio_url", saved),
        (cover, hosted, json!({"audio_url": " "}), "audio_url", hosted),
        // It takes only a link, also when no catalog says so.
        (cover, inline, json!({}), "", ""),
        ("ace-step-cover", hosted, json!({}), "audio", hosted),
    ] {
        let graph = materialize(&json!({
            "nodes": [
                {"id":"song","type":"aupload","fields":{"audio":src}},
                {"id":"cover","type":"remix","fields":{
                    "model": model, "prompt":"try jazz", "extraJson":extra.to_string()
                }}
            ],
            "links":[{"from":{"node":"song","port":"audio"},"to":{"node":"cover","port":"audio"}}]
        })).unwrap();
        if field.is_empty() {
            let requests = with_provider(vec![Reply::json(400, "unexpected request")], |ctx| {
                assert!(run(&graph, ctx).unwrap_err().message.contains("needs a hosted track"));
            });
            assert!(requests.is_empty());
            continue;
        }
        let reply = Reply::json(200, r#"{"url":"https://fixture.invalid/result.mp3"}"#);
        // MiniMax is known to read audio_url. Other cover models look up
        // the track field first, falling back to audio without an entry.
        let replies = if model == cover { vec![reply] } else { vec![Reply::json(200, "[]"), reply] };
        let requests = with_provider_requests(replies, |ctx| {
            run(&graph, ctx).unwrap_or_else(|error| panic!("{}", error.message));
        });
        let (submit, lookups) = requests.split_last().unwrap();
        if model == cover {
            assert!(lookups.is_empty());
        } else {
            assert_eq!(lookups, [("GET /api/v1/audio-models".to_owned(), Vec::new())]);
        }
        assert_eq!(submit.0, "POST /api/v1/audio/speech");
        let body: Value = serde_json::from_slice(&submit.1).unwrap();
        assert_eq!(body, json!({"model":model,"input":"try jazz",(field):expected}));
    }
}

#[test]
fn conversion_and_enlargement_use_the_image_without_a_text_instruction() {
    let photo = "data:image/png;base64,iVBORw0KGgo=";
    for (model, operation, allowed) in [
        ("ideogram/vector", "convert", true),
        ("ideogram/vector", "generate", false),
        ("ideogram/vector-other", "convert", false),
        ("pruna-ai/p-image/upscale", "", true),
        ("topaz-image-upscale", "", true),
        ("ordinary-edit", "", false),
    ] {
        let reply = r#"{"data":[{"b64_json":"PHN2Zy8+"}],"cost":0.02}"#;
        let calls = with_provider_requests(vec![Reply::json(200, reply)], |ctx| {
            let graph = materialize(&json!({
                "nodes":[
                    {"id":"drawing","type":"upload","fields":{"image":photo}},
                    {"id":"convert","type":"edit","fields":{"model":model,"prompt":" ",
                        "modelOpts":{"vector_operation": operation, "mode":"default",
                                     "prompt":"ignored", "imageDataUrl":"ignored", "model":"wrong",
                                     "n":9, "response_format":"wrong", "api_key":"unused"}}},
                ],
                "links":[{"from":{"node":"drawing","port":"image"},"to":{"node":"convert","port":"image"}}]
            })).unwrap();
            if allowed {
                let result = run(&graph, ctx).unwrap_or_else(|error| panic!("{model}: {}", error.message));
                assert_eq!(result.outputs["convert"], "data:image/svg+xml;base64,PHN2Zy8+");
                assert_eq!(result.cost_usd, 0.02);
            } else {
                assert!(run(&graph, ctx).unwrap_err().message.contains("no edit instruction"));
            }
        });
        if allowed {
            assert_eq!(calls.len(), 1);
            let payload: Value = serde_json::from_slice(&calls[0].1).unwrap();
            assert_eq!(payload, json!({
                "model":model, "imageDataUrl":photo, "n":1, "response_format":"b64_json",
                "vector_operation":operation, "mode":"default", "size":"1024x1024"
            }));
        } else {
            assert!(calls.is_empty());
        }
    }
}

#[test]
fn chained_edits_use_the_redirect_then_the_returned_clip_bytes() {
    let job = r#"{"runId":"boat","cost":0.1}"#;
    let relative = r#"{"status":"COMPLETED","output":{"video":{"url":"/api/generate-video/content?runId=boat"}}}"#;
    let finished = r#"{"status":"COMPLETED","output":{"video":{"url":"https://example.test/final.mp4"}}}"#;
    let calls = with_provider_requests(vec![
        Reply::json(200, job),
        Reply::json(200, relative),
        Reply { headers: "Location: https://example.test/first.mp4?take=1\r\n", ..Reply::json(307, "") },
        Reply::json(200, job),
        Reply::json(200, relative),
        Reply { headers: "Content-Type: video/mp4\r\n", ..Reply::json(200, "clip") },
        Reply::json(200, job),
        Reply::json(200, finished),
    ], |ctx| {
        let graph = materialize(&json!({
            "nodes":[
                {"id":"open","type":"tvideo","fields":{"model":"grok-imagine-video-1.5-lite","prompt":"a boat"}},
                {"id":"step","type":"vedit","fields":{"model":"minimax/h3-max-turbo/extend-video","prompt":"down a step",
                  "modelOpts":{"output":"extended"}}},
                {"id":"puddle","type":"vedit","fields":{"model":"minimax/h3-max-turbo/extend-video","prompt":"into a puddle",
                  "modelOpts":{"output":"extended"}}}
            ],
            "links":[
                {"from":{"node":"open","port":"video"},"to":{"node":"step","port":"video"}},
                {"from":{"node":"step","port":"video"},"to":{"node":"puddle","port":"video"}}
            ]
        })).unwrap();
        let result = run(&graph, ctx).unwrap_or_else(|error| panic!("{}", error.message));
        assert_eq!(result.outputs["puddle"], "https://example.test/final.mp4");
        assert!((result.cost_usd - 0.3).abs() < 1e-9);
    });
    assert_eq!(calls.len(), 8);
    assert_eq!(calls[2].0, "GET /api/generate-video/content?runId=boat");
    assert_eq!(calls[5].0, calls[2].0);
    let first: Value = serde_json::from_slice(&calls[3].1).unwrap();
    let second: Value = serde_json::from_slice(&calls[6].1).unwrap();
    assert_eq!(first["videoUrl"], "https://example.test/first.mp4?take=1");
    assert!(first.get("videoDataUrl").is_none());
    assert_eq!(second["videoDataUrl"], "data:video/mp4;base64,Y2xpcA==");
    assert!(second.get("videoUrl").is_none());
    assert_eq!(first["output"], "extended");
    assert_eq!(second["output"], "extended");
}

#[test]
fn selected_image_and_image_batch_share_one_download_after_a_relative_redirect() {
    let job = r#"{"data":[{"url":"/api/images/content?job=drawing"}],"cost":0.05}"#;
    let calls = with_provider(vec![
        Reply::json(200, job),
        Reply { headers: "Location: ?job=vector\r\n", ..Reply::json(302, "") },
        Reply { headers: "Content-Type: application/octet-stream\r\n", ..Reply::json(200, "<svg/>") },
    ], |ctx| {
        let result = node_run("image", ctx).unwrap_or_else(|error| panic!("{}", error.message));
        let svg = "data:image/svg+xml;base64,PHN2Zy8+";
        assert_eq!(result.outputs["work"], svg);
        assert_eq!(result.nodes["work"].out["images"], json!([svg]));
    });
    assert_eq!(calls, [
        "POST /v1/images/generations",
        "GET /api/images/content?job=drawing",
        "GET /api/images/content?job=vector"
    ]);
}

#[test]
fn failed_content_download_keeps_the_charge_without_exposing_credentials_or_links() {
    let job = r#"{"data":[{"url":"/api/images/content?signature=private"}],"cost":0.05}"#;
    for (reply, explanation) in [
        (Reply::json(404, "fixture private"), "HTTP 404"),
        (Reply::json(200, ""), "empty"),
        (Reply::json(200, r#"{"error":"fixture"}"#), "instead of a media file"),
        (Reply { headers: "Content-Type: text/html\r\n", ..Reply::json(200, "<h1>private</h1>") }, "instead of a media file"),
        (Reply::json(206, "partial"), "HTTP 206"),
        (Reply::json(302, ""), "no usable location"),
        (Reply { headers: "Location: /api/images/content/extra?private\r\n", ..Reply::json(307, "") }, "not a provider content file"),
        (Reply { headers: "Location: /v1/models\r\n", ..Reply::json(302, "") }, "not a provider content file"),
        (Reply { headers: "Location: file:///private\r\n", ..Reply::json(307, "") }, "HTTP or HTTPS"),
        (Reply { headers: "Location: https://fixture:private@example.test/x\r\n", ..Reply::json(302, "") }, "HTTP or HTTPS"),
    ] {
        let calls = with_provider(vec![Reply::json(200, job), reply], |ctx| {
            let failure = node_run("image", ctx).unwrap_err();
            assert!(failure.message.contains(explanation), "{}", failure.message);
            assert!(!failure.message.contains("fixture") && !failure.message.contains("private"));
            let partial = failure.result.unwrap();
            assert_eq!(partial.cost_usd, 0.05);
            assert_eq!(partial.nodes["work"].cost, Some(0.05));
        });
        assert_eq!(calls.len(), 2);
    }
}

#[test]
fn only_provider_media_ports_are_resolved() {
    let calls = with_provider(vec![Reply {
        headers: "Content-Type: Audio/Wav; rate=24000\r\n", ..Reply::json(200, "wave")
    }], |ctx| {
        let file = "/v1/audio/content?job=3";
        let hosted = "https://files.example.test/api/images/content?a=%2B%20%2f";
        let mut out = json!({
            "text":file, "audio":file, "layers":[file], "model2":"/static/side.glb",
            "image":hosted, "depth":"data:image/png;base64,AA=="
        }).as_object().unwrap().clone();
        for ty in ["endpoint", "resize", "text"] {
            super::provider_media::resolve_outputs(&crate::result_files::ResultFiles::new(&crate::step::Step::detached(ctx)), ty, &mut out).unwrap();
            assert_eq!(out["audio"], file);
        }
        for ty in ["model3d", "music", "image"] {
            super::provider_media::resolve_outputs(&crate::result_files::ResultFiles::new(&crate::step::Step::detached(ctx)), ty, &mut out).unwrap();
        }
        assert_eq!(out["text"], file);
        assert_eq!(out["layers"], json!([file]));
        assert_eq!(out["audio"], "data:audio/wav;base64,d2F2ZQ==");
        assert_eq!(out["model2"], format!("{}/static/side.glb", ctx.base_url));
        assert_eq!(out["image"], hosted);
        assert_eq!(out["depth"], "data:image/png;base64,AA==");
    });
    assert_eq!(calls, ["GET /v1/audio/content?job=3"]);
}

#[test]
fn a_download_that_stands_still_ends() {
    let stalled = || Reply { length: Some(200), stall: true, ..Reply::json(200, "{") };
    let start = Instant::now();
    with_provider((0..2).map(|_| stalled()).collect(), |ctx| {
        let link = format!("{}/files/clip.mp4", ctx.base_url);
        let error = crate::MediaRef::new(link.as_str()).unwrap().read().unwrap_err();
        assert_eq!((error.code, error.url.as_deref()), (Some(crate::ErrorCode::Download), Some(&*link)));
        assert!(error.message.contains("no data arrived for"), "{error}");
        assert!(crate::Workflow::load(format!("{}/s/abc", ctx.base_url)).is_err());
    });
    assert!(start.elapsed() < Duration::from_secs(20), "{:?}", start.elapsed());
}

fn listen_graph(recording: &str) -> super::Graph {
    materialize(&json!({
        "nodes":[
            {"id":"song","type":"aupload","fields":{"audio":recording}},
            {"id":"cover","type":"upload","fields":{"image":"data:image/png;base64,YQ=="}},
            {"id":"review","type":"llm","fields":{"model":"listener","prompt":"Describe the mood."}}
        ],
        "links":[
            {"from":{"node":"song","port":"audio"},"to":{"node":"review","port":"audio"}},
            {"from":{"node":"cover","port":"image"},"to":{"node":"review","port":"img1"}}
        ]
    })).unwrap()
}

#[test]
fn chat_audio_carries_the_recording_after_the_image_without_forwarding_the_key() {
    for hosted in [false, true] {
        let mut replies = vec![];
        if hosted {
            replies.push(Reply { headers: "Location: /files/new.mp3?signature=test\r\n", ..Reply::json(302, "") });
            replies.push(Reply { headers: "Content-Type: audio/mpeg; codec=mp3\r\n", ..Reply::json(200, "ID3") });
        }
        replies.push(Reply::json(200, r#"{"choices":[{"message":{"content":"Hopeful"}}],"cost":0.01}"#));
        let requests = with_provider_requests(replies, |ctx| {
            let clip = if hosted {
                format!("{}/files/original", ctx.base_url)
            } else {
                "data:audio/x-wav;base64,YWJj".into()
            };
            let result = run(&listen_graph(&clip), ctx).unwrap_or_else(|e| panic!("{}", e.message));
            assert_eq!(result.outputs["review"], "Hopeful");
            assert_eq!(result.cost_usd, 0.01);
        });
        assert_eq!(requests.len(), if hosted { 3 } else { 1 });
        let (route, raw) = requests.last().unwrap();
        assert_eq!(route, "POST /api/v1/chat/completions");
        let request: Value = serde_json::from_slice(raw).unwrap();
        assert_eq!(request["messages"][1]["content"], json!([
            {"type":"text","text":"Describe the mood."},
            {"type":"image_url","image_url":{"url":"data:image/png;base64,YQ=="}},
            {"type":"input_audio","input_audio":{
                "data":if hosted { "SUQz" } else { "YWJj" }, "format":if hosted { "mp3" } else { "wav" }
            }}
        ]));
    }
}

#[test]
fn chat_audio_rejects_invalid_or_oversized_clips_before_the_chat_request() {
    let too_big = "data:audio/mp3;base64,".to_owned() + &"A".repeat(super::media::MEDIA_INLINE_MAX);
    for (url, issue) in [
        ("data:image/png;base64,YWJj", "what kind of audio"),
        ("https://user:fixture@example.test/song", "HTTP"),
        (too_big.as_str(), "too large"),
    ] {
        let calls = with_provider(vec![Reply::json(500, "")], |ctx| {
            let failure = run(&listen_graph(url), ctx).unwrap_err();
            assert!(failure.message.contains(issue), "{}", failure.message);
        });
        assert!(calls.is_empty());
    }
}

#[test]
fn chat_audio_model_check_precedes_generation_and_respects_wired_overrides() {
    let mut graph = listen_graph("data:audio/wav;base64,YWJj");
    graph.nodes[0].ty = "music".into();
    graph.nodes[0].fields = json!({"model":"composer","prompt":"a tune"}).as_object().unwrap().clone();
    let requests = with_provider(vec![Reply::json(500, "")], |base| {
        let mut ctx = fixture_ctx(&base.base_url, "fixture");
        ctx.catalog = Some(json!({"chat":[
            {"id":"listener", "capabilities":{"audio_input":false,"vision":true}},
            {"id":"ears", "capabilities":{"audio_input":true,"vision":true}}
        ]}));
        let failure = run(&graph, &ctx).unwrap_err();
        assert!(failure.message.contains("listener") && failure.message.contains("audio"), "{}", failure.message);
        assert!(failure.result.is_none());
    });
    assert!(requests.is_empty());
    let mut graph = listen_graph("data:audio/wav;base64,YWJj");
    let override_graph = materialize(&json!({
        "nodes":[{"id":"pick","type":"text","fields":{"text":"ears"}},
                 {"id":"review","type":"llm","fields":{"model":"listener"}}],
        "links":[{"from":{"node":"pick","port":"text"},"to":{"node":"review","port":"model"}}]
    })).unwrap();
    graph.nodes.push(override_graph.nodes[0].clone());
    graph.links.extend(override_graph.links);
    let requests = with_provider_requests(vec![Reply::json(200, r#"{"choices":[{"message":{"content":"Hopeful"}}]}"#)], |base| {
        let mut ctx = fixture_ctx(&base.base_url, "fixture");
        ctx.catalog = Some(json!({"chat":[
            {"id":"listener","capabilities":{"audio_input":false}},
            {"id":"ears","capabilities":{"audio_input":true,"vision":true}}
        ]}));
        run(&graph, &ctx).unwrap_or_else(|e| panic!("{}", e.message));
    });
    let request: Value = serde_json::from_slice(&requests[0].1).unwrap();
    assert_eq!(request["model"], "ears");
}

// ------------------------------------------------ settings left empty

const PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
const WAV: &str = "data:audio/wav;base64,UklGRiQAAABXQVZF";

/// Public catalog snapshot, not a payment receipt, plus shapes it does not
/// cover: a length list with no default under the "seconds" wire name, a
/// pricing-block default only, models with no length parameter, lengths the
/// catalog itself spells as text, and per-second music models.
fn settings_catalog() -> Value {
    let mut catalog: Value =
        serde_json::from_str(include_str!("../tests/fixtures/unset-settings-catalog.json")).unwrap();
    catalog["video"].as_array_mut().unwrap().extend([
        json!({"id":"test/seconds-no-default","supported_parameters":{"parameters":{"seconds":{"type":"select","options":["4","8","12"]}}},
            "pricing":{"per_second":0.1}}),
        json!({"id":"test/pricing-default","supported_parameters":{"parameters":{"duration":{"type":"integer","min":2,"max":20}}},
            "pricing":{"per_second":0.05,"default_duration":6}}),
        json!({"id":"test/no-length-param","supported_parameters":{"parameters":{"resolution":{"type":"select","default":"720p","options":["720p"]}}},
            "pricing":{"per_second":0.1}}),
        json!({"id":"test/flat-no-length-param","supported_parameters":{"parameters":{}},"pricing":{"per_video":0.3}}),
        json!({"id":"test/spelt-lengths","supported_parameters":{"parameters":{"duration":{"type":"select","default":"5s",
            "options":[{"value":"5s"},{"value":"10s"}]}}},"pricing":{"per_second":0.1}}),
    ]);
    catalog["audio"].as_array_mut().unwrap().extend([
        json!({"id":"test/music-per-second","supported_parameters":{"min_duration":5,"max_duration":300},"pricing":{"per_second":0.01,"minimum":0}}),
        json!({"id":"test/remix-per-second","supported_parameters":{"min_duration":5,"max_duration":120},"pricing":{"per_second":0.02,"minimum":0}}),
    ]);
    catalog
}

fn model_ids(catalog: &Value, kind: &str) -> Vec<String> {
    catalog[kind].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap().to_owned()).collect()
}

fn inputs(pairs: &[(&str, &str)]) -> HashMap<String, Value> {
    pairs.iter().map(|(port, value)| (port.to_string(), json!(value))).collect()
}

fn with_field(node: &Value, field: &str, value: Option<&Value>) -> Value {
    let mut node = node.clone();
    let fields = node["fields"].as_object_mut().unwrap();
    match value {
        Some(v) => fields.insert(field.into(), v.clone()),
        None => fields.remove(field),
    };
    node
}

/// Stops the refusing provider even when a case panics, so the test fails instead of hanging.
struct StopOnDrop(SocketAddr);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        let _ = TcpStream::connect(self.0).and_then(|mut s| s.write_all(b"GET /stop HTTP/1.1\r\n\r\n"));
    }
}

/// The JSON body each node's run sends, or None when it sends nothing. The
/// provider refuses every request, so nothing is billed and each run sends
/// at most one; the cases run one after another against it.
fn refused_bodies(catalog: &Value, cases: &[(Value, HashMap<String, Value>)]) -> Vec<Option<Value>> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let mut ctx = fixture_ctx(&format!("http://{addr}"), "fixture");
    ctx.catalog = Some(catalog.clone());
    let (sent, received) = mpsc::channel::<Value>();
    thread::scope(|scope| {
        scope.spawn(move || loop {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            if request.starts_with("GET /stop ") {
                return;
            }
            let mut length = 0;
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).unwrap();
                if header.trim().is_empty() {
                    break;
                }
                if let Some((name, value)) = header.split_once(':') {
                    if name.eq_ignore_ascii_case("content-length") {
                        length = value.trim().parse().unwrap();
                    }
                }
            }
            let mut body = Vec::new();
            reader.take(length).read_to_end(&mut body).unwrap();
            // Recorded before the reply, so the run that sent it finds it on return.
            sent.send(serde_json::from_slice(&body).unwrap()).unwrap();
            let refusal = r#"{"error":"test stops here"}"#;
            write!(stream, "HTTP/1.1 400 Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{refusal}",
                refusal.len()).unwrap();
        });
        let _stop = StopOnDrop(addr);
        cases.iter().map(|(node, inputs)| {
            let graph = materialize(&json!({"nodes": [node]})).unwrap();
            let _ = run_node(&graph.nodes[0], inputs, &ctx);
            received.try_recv().ok()
        }).collect()
    })
}

/// For each value, the runner sends exactly the request it sends with the
/// field left out. Returns how many values were checked.
fn assert_sent_as_absent(catalog: &Value, groups: &[(Value, &str, HashMap<String, Value>)], values: &[Value]) -> usize {
    let mut cases = Vec::new();
    for (node, field, inputs) in groups {
        cases.push((with_field(node, field, None), inputs.clone()));
        cases.extend(values.iter().map(|v| (with_field(node, field, Some(v)), inputs.clone())));
    }
    let bodies = refused_bodies(catalog, &cases);
    assert_eq!(bodies.len(), cases.len());
    let mut checked = 0;
    for ((node, field, _), sent) in groups.iter().zip(bodies.chunks(values.len() + 1)) {
        let what = format!("{} {} {field}", node["type"], node["fields"]["model"]);
        let absent = sent[0].as_ref().unwrap_or_else(|| panic!("{what}: the runner sent a request"));
        for (v, body) in values.iter().zip(&sent[1..]) {
            assert_eq!(body.as_ref(), Some(absent), "{what}={v}: the runner sends what it sends for an empty field");
            checked += 1;
        }
    }
    checked
}

fn video_node(catalog: &Value, ty: &str, model: &str) -> (Value, HashMap<String, Value>) {
    let node = json!({"id":"v","type":ty,"fields":{"model":model,"prompt":"a fox"}});
    let inputs = match ty {
        "ivideo" => inputs(&[("image", PNG)]),
        // Lip-sync models need a sound. The others refuse it.
        "vedit" => {
            let hears = VideoModel::new(ty, Some(catalog), model).check_ports(&Default::default(), &["audio"]).is_ok();
            let wired = [("video", "https://media.invalid/in.mp4"), ("audio", "https://media.invalid/voice.mp3")];
            inputs(&wired[..if hears { 2 } else { 1 }])
        }
        "lipsync" => inputs(&[("image", PNG), ("audio", "https://media.invalid/voice.mp3")]),
        _ => HashMap::new(),
    };
    (node, inputs)
}

#[test]
fn every_empty_video_duration_resolution_and_aspect_is_sent_as_an_empty_field() {
    let catalog = settings_catalog();
    let values = super::unset::unset_values();
    let models = model_ids(&catalog, "video");
    let mut groups = Vec::new();
    for model in &models {
        for ty in ["tvideo", "ivideo"] {
            let (node, inputs) = video_node(&catalog, ty, model);
            for field in ["duration", "resolution", "aspect"] {
                groups.push((node.clone(), field, inputs.clone()));
            }
        }
    }
    let checked = assert_sent_as_absent(&catalog, &groups, &values);
    assert_eq!(checked, models.len() * 2 * 3 * values.len());
}

#[test]
fn an_empty_video_edit_or_avatar_length_is_sent_as_an_empty_field() {
    let catalog = settings_catalog();
    let values = super::unset::unset_values();
    let models = model_ids(&catalog, "video");
    let mut groups = Vec::new();
    for model in &models {
        for ty in ["vedit", "lipsync"] {
            let (node, inputs) = video_node(&catalog, ty, model);
            groups.push((node, "duration", inputs));
        }
    }
    let checked = assert_sent_as_absent(&catalog, &groups, &values);
    assert_eq!(checked, models.len() * 2 * values.len());
}

#[test]
fn a_video_edit_or_avatar_step_sends_no_length_to_a_model_without_one() {
    let catalog = settings_catalog();
    let mut cases = Vec::new();
    for model in catalog["video"].as_array().unwrap() {
        let params = &model["supported_parameters"]["parameters"];
        if !params["duration"].is_null() || !params["seconds"].is_null() || model["pricing"]["unit"] == "input_video_second" {
            continue;
        }
        for ty in ["vedit", "lipsync"] {
            let (node, inputs) = video_node(&catalog, ty, model["id"].as_str().unwrap());
            for d in ["1", "3", "10"] {
                cases.push((with_field(&node, "duration", Some(&json!(d))), inputs.clone()));
            }
        }
    }
    assert!(cases.len() >= 6, "{}", cases.len());
    for ((node, _), body) in cases.iter().zip(refused_bodies(&catalog, &cases)) {
        let body = body.unwrap_or_else(|| panic!("{node}: the runner sent a request"));
        assert!(body.get("duration").is_none(), "{node}: no length is sent");
    }
}

#[test]
fn a_length_goes_out_to_a_model_that_lists_no_duration_parameter() {
    // Text/Image→Video sends the node's length anyway; the provider may ignore a parameter it does not list.
    let catalog = settings_catalog();
    let cases: Vec<_> = ["tvideo", "ivideo"].iter().map(|ty| {
        let (node, inputs) = video_node(&catalog, ty, "test/no-length-param");
        (with_field(&node, "duration", Some(&json!("1"))), inputs)
    }).collect();
    for body in refused_bodies(&catalog, &cases) {
        assert_eq!(body.unwrap()["duration"], "1");
    }
}

#[test]
fn a_zero_video_duration_sends_the_default_length() {
    // Each was sent as written (0, "0", …) while the provider billed its own default.
    let catalog = settings_catalog();
    let zeros = [json!(0), json!(-0.0), json!("0"), json!("00"), json!(" 0 "), json!(false)];
    let mut cases = Vec::new();
    let mut wanted = Vec::new();
    for (model, wire) in [
        ("google/gemini-omni-flash/v1.1", json!("8")),
        ("pruna-ai/p-video-2/text-to-video", json!("5")),
        ("kling-4.0", json!("5")),
        ("sand-ai/magi-2", json!("5")),
        ("copycat/interview", json!("15")),
    ] {
        for zero in &zeros {
            let (node, inputs) = video_node(&catalog, "tvideo", model);
            cases.push((with_field(&node, "duration", Some(zero)), inputs));
            wanted.push((format!("{model} {zero}"), wire.clone()));
        }
    }
    for ((what, wire), body) in wanted.iter().zip(refused_bodies(&catalog, &cases)) {
        assert_eq!(body.unwrap()["duration"], *wire, "{what}: the runner sends the default length");
    }
}

#[test]
fn a_length_in_a_list_or_another_value_that_is_not_text_or_a_number_is_not_sent() {
    let catalog = settings_catalog();
    // Music: [0] went out as duration 0.
    let music = json!({"id":"a","type":"music","fields":{"model":"mirelo-ai/sfx2.0","prompt":"a song"}});
    let odd = [json!([0]), json!(["0"]), json!([" 0 "]), json!([[0]]), json!(["00"]), json!([]), json!([""]), json!(["30"]), json!(true)];
    let cases: Vec<_> = odd.iter().map(|v| (with_field(&music, "duration", Some(v)), HashMap::new())).collect();
    for (v, body) in odd.iter().zip(refused_bodies(&catalog, &cases)) {
        assert!(body.unwrap().get("duration").is_none(), "music {v}: no length is sent");
    }
    // Video: a list went out as written; now the default length goes out.
    let odd = [json!([0]), json!(["0"]), json!(["4"]), json!([]), json!([""]), json!(true), json!({})];
    let mut cases = Vec::new();
    for model in ["kling-4.0", "kling-v30-std"] {
        let (node, inputs) = video_node(&catalog, "tvideo", model);
        cases.extend(odd.iter().map(|v| (with_field(&node, "duration", Some(v)), inputs.clone())));
    }
    for ((node, _), body) in cases.iter().zip(refused_bodies(&catalog, &cases)) {
        assert_eq!(body.unwrap()["duration"], "5", "{node}: the runner sends the default length");
    }
}

#[test]
fn a_video_length_in_other_text_goes_out_as_written_when_none_is_listed() {
    let catalog = settings_catalog();
    let spelt = [
        json!("5s"), json!("0s"), json!("-5"), json!(-5), json!("0:0"), json!("1e-9"), json!("0x5"), json!("null"),
        json!("NaN"), json!("off"), json!("Infinity"), json!("\u{ff15}"), json!("auto"), json!("\u{85}0"),
    ];
    let mut cases = Vec::new();
    for ty in ["tvideo", "ivideo"] {
        let (node, inputs) = video_node(&catalog, ty, "test/no-length-param");
        cases.extend(spelt.iter().map(|v| (with_field(&node, "duration", Some(v)), inputs.clone())));
    }
    for ((node, _), body) in cases.iter().zip(refused_bodies(&catalog, &cases)) {
        assert_eq!(body.unwrap()["duration"], node["fields"]["duration"], "{node}: sent as written");
    }
    // A Music length goes out as a number, read from text as JavaScript reads it and held to the model's range.
    let music = json!({"id":"a","type":"music","fields":{"model":"test/music-per-second","prompt":"x"}});
    let lengths = [(json!("-5"), 5.0), (json!(-5), 5.0), (json!("-0.5"), 5.0), (json!(" 30 "), 30.0), (json!("0x1e"), 30.0),
        (json!("0x8000000000000401"), 300.0)];
    let cases: Vec<_> = lengths.iter().map(|(v, _)| (with_field(&music, "duration", Some(v)), HashMap::new())).collect();
    for ((v, want), body) in lengths.iter().zip(refused_bodies(&catalog, &cases)) {
        assert_eq!(body.unwrap()["duration"].as_f64(), Some(*want), "music {v}");
    }
}

#[test]
fn an_empty_image_size_or_variation_count_is_sent_as_an_empty_field() {
    let catalog = settings_catalog();
    let values = super::unset::unset_values();
    let models = model_ids(&catalog, "image");
    let mut sized = Vec::new();
    for model in &models {
        let image = json!({"id":"i","type":"image","fields":{"model":model,"prompt":"a fox"}});
        sized.push((image.clone(), "size", HashMap::new()));
        sized.push((json!({"id":"i","type":"edit","fields":{"model":model,"prompt":"a fox"}}), "size",
            inputs(&[("image", PNG)])));
        sized.push((json!({"id":"i","type":"inpaint","fields":{"model":model,"prompt":"a fox"}}), "size",
            inputs(&[("image", PNG), ("mask", PNG)])));
    }
    let checked = assert_sent_as_absent(&catalog, &sized, &values);
    assert_eq!(checked, models.len() * 3 * values.len());
    // The variation count reads as a whole number; none of these asks for more than one image.
    let counted: Vec<_> = models.iter().map(|model| {
        (json!({"id":"i","type":"image","fields":{"model":model,"prompt":"a fox"}}), "variations", HashMap::new())
    }).collect();
    let counts: Vec<Value> = values.into_iter().filter(|v| *v != json!([5]) && *v != json!(["5"])).collect();
    assert_eq!(assert_sent_as_absent(&catalog, &counted, &counts), models.len() * counts.len());
    // A size that is set goes out as written, text or number, when nothing lists the sizes.
    let image = json!({"id":"i","type":"image","fields":{"model":"in-no-catalog","prompt":"a fox"}});
    let sizes = [json!("512x512"), json!(" 0x1 "), json!(512), json!("auto")];
    let cases: Vec<_> = sizes.iter().map(|v| (with_field(&image, "size", Some(v)), HashMap::new())).collect();
    for (v, body) in sizes.iter().zip(refused_bodies(&catalog, &cases)) {
        assert_eq!(body.unwrap()["size"], *v);
    }
}

#[test]
fn an_empty_music_or_remix_length_is_sent_as_an_empty_field() {
    let catalog = settings_catalog();
    let values = super::unset::unset_values();
    let models = model_ids(&catalog, "audio");
    let mut groups = Vec::new();
    for model in &models {
        groups.push((json!({"id":"a","type":"music","fields":{"model":model,"prompt":"a song","lyrics":"la"}}), "duration", HashMap::new()));
        groups.push((json!({"id":"a","type":"remix","fields":{"model":model,"prompt":"a cover","lyrics":"la"}}), "duration",
            inputs(&[("audio", WAV)])));
    }
    let checked = assert_sent_as_absent(&catalog, &groups, &values);
    assert_eq!(checked, models.len() * 2 * values.len());
    // A length the runner cannot read as a number ("30s") is not sent.
    let unread = [json!("30s"), json!("inf"), json!("1_0")];
    let groups = [
        (json!({"id":"a","type":"music","fields":{"model":"test/music-per-second","prompt":"x"}}), "duration", HashMap::new()),
        (json!({"id":"a","type":"remix","fields":{"model":"test/remix-per-second","prompt":"x"}}), "duration", inputs(&[("audio", WAV)])),
    ];
    assert_eq!(assert_sent_as_absent(&catalog, &groups, &unread), 2 * unread.len());
}

#[test]
fn a_music_seed_or_speech_speed_of_only_a_byte_order_mark_is_not_sent() {
    // JavaScript's trim() removes U+FEFF and Rust's keeps it. Text made only
    // of it is blank, so it is not sent, although Number() would read it as 0.
    let catalog = settings_catalog();
    let groups = [
        (json!({"id":"a","type":"music","fields":{"model":"test/music-per-second","prompt":"x"}}), "seed", HashMap::new()),
        (json!({"id":"a","type":"tts","fields":{"model":"mirelo-ai/sfx2.0","prompt":"x"}}), "speed", HashMap::new()),
    ];
    let blank = [json!("\u{feff}"), json!("\u{feff}\u{feff}"), json!(" \u{feff} ")];
    assert_eq!(assert_sent_as_absent(&catalog, &groups, &blank), groups.len() * blank.len());
    // A seed or speed that is set still goes out, read as JavaScript reads it.
    let set = [(json!("\u{feff}5"), 5.0), (json!("0x10"), 16.0), (json!(" 2 "), 2.0)];
    for (node, field, _) in &groups {
        let cases: Vec<_> = set.iter().map(|(v, _)| (with_field(node, field, Some(v)), HashMap::new())).collect();
        for ((v, want), body) in set.iter().zip(refused_bodies(&catalog, &cases)) {
            assert_eq!(body.unwrap()[*field].as_f64(), Some(*want), "{} {field} {v}", node["type"]);
        }
    }
}

#[test]
fn an_empty_llm_token_cap_sends_none() {
    let catalog = settings_catalog();
    let values = super::unset::unset_values();
    let models = model_ids(&catalog, "chat");
    let groups: Vec<_> = models.iter().map(|model| {
        (json!({"id":"c","type":"llm","fields":{"model":model,"prompt":"hi"}}), "maxTokens", HashMap::new())
    }).collect();
    assert_eq!(assert_sent_as_absent(&catalog, &groups, &values), models.len() * values.len());
    // Text that is no finite number sends no cap either.
    let unread = [json!("inf"), json!("Infinity"), json!("1e400"), json!("12abc")];
    assert_eq!(assert_sent_as_absent(&catalog, &groups, &unread), models.len() * unread.len());
    // A set cap goes out as its whole-number part, read as JavaScript reads it.
    let llm = &groups[0].0;
    let caps = [(json!("0.5"), 0), (json!("-5"), -5), (json!(-100000), -100000), (json!("-0.9"), 0),
        (json!(" 7 "), 7), (json!("0x10"), 16), (json!("1e3"), 1000), (json!(300), 300),
        (json!("0x200000000000011"), 144_115_188_075_855_904_i64)];
    let cases: Vec<_> = caps.iter().map(|(v, _)| (with_field(llm, "maxTokens", Some(v)), HashMap::new())).collect();
    for ((v, want), body) in caps.iter().zip(refused_bodies(&catalog, &cases)) {
        // The digits are JavaScript's, so compare the number they stand for.
        assert_eq!(body.unwrap()["max_tokens"].as_f64(), Some(*want as f64), "maxTokens {v}");
    }
}

// ------------------------------------------------ reported costs

#[test]
fn a_reported_cost_that_is_not_money_is_unknown_and_the_next_source_is_read() {
    // Negative, infinite and blank figures are unknown, not money.
    for j in [
        json!({"x_nanogpt_pricing":{"costUsd":-0.005}}),
        json!({"x_nanogpt_pricing":{"cost":"-1"}}),
        json!({"x_nanogpt_pricing":{"amount":""}}),
        json!({"x_nanogpt_pricing":{"amount":"  "}}),
        json!({"x_nanogpt_pricing":{"costUsd":"Infinity"}}),
        json!({"x_nanogpt_pricing":{"costUsd":"1e400"}}),
        json!({"metadata":{"cost":-2}}),
        json!({"cost":-0.5}),
        json!({"x_nanogpt_pricing":{"costUsd":true}}),
        json!({"x_nanogpt_pricing":{"costUsd":[0.1]}}),
        json!({"x_nanogpt_pricing":{"costUsd":"0x10"}}),
        json!({"metadata":{"cost":"1e3e"}}),
    ] {
        assert_eq!(cost_of(&j, None), None, "{j}");
    }
    // A bad figure falls through to the next source, as a missing one does.
    assert_eq!(cost_of(&json!({"x_nanogpt_pricing":{"costUsd":-0.005},"metadata":{"cost":0.002}}), None), Some(0.002));
    assert_eq!(cost_of(&json!({"cost":-1,"x_nanogpt_pricing":{"amount":"0.004"}}), None), Some(0.004));
    assert_eq!(cost_of(&json!({"x_nanogpt_pricing":{"costUsd":"bad","cost":0.003}}), None), Some(0.003));
    assert_eq!(cost_of(&json!({"cost":-1}), Some(0.02)), Some(0.02));
    // Honest figures are unchanged: zero is still known-free, and decimal text reads.
    assert_eq!(cost_of(&json!({"cost":0}), None), Some(0.0));
    assert_eq!(cost_of(&json!({"x_nanogpt_pricing":{"amount":"0.004"}}), None), Some(0.004));
    assert_eq!(cost_of(&json!({"x_nanogpt_pricing":{"costUsd":0}}), None), Some(0.0));
    assert_eq!(cost_of(&json!({"x_nanogpt_pricing":{"costUsd":"+0.25"}}), None), Some(0.25));
    assert_eq!(cost_of(&json!({"metadata":{"cost":" .5 "}}), None), Some(0.5));
}

#[test]
fn a_long_cost_string_is_read_in_linear_time() {
    // Only the sizes are built here; a failure prints none of the strings.
    let digits = "9".repeat(40_000);
    let start = Instant::now();
    assert_eq!(reported_usd_text(&(digits.clone() + "x")), None);
    assert_eq!(cost_of(&json!({"x_nanogpt_pricing":{"costUsd":digits.clone() + "x"}}), None), None);
    assert_eq!(cost_of(&json!({"metadata":{"cost":format!("1e{digits}x")}}), None), None);
    assert_eq!(reported_usd_text(&format!("1{}x", " ".repeat(40_000))), None);
    assert!(start.elapsed() < Duration::from_millis(1500), "{:?}", start.elapsed());
}

#[test]
fn a_bad_cost_header_is_unknown_and_falls_through_to_the_next() {
    let reply = r#"{"choices":[{"message":{"content":"ok"}}]}"#;
    for (headers, cost) in [
        ("x-cost: -0.01\r\n", None),
        ("x-cost: Infinity\r\n", None),
        ("x-nano-cost: -3\r\n", None),
        ("x-cost: 0x10\r\n", None),
        ("x-cost: 12abc\r\n", None),
        ("x-cost: 0.01,0.02\r\n", None),
        ("x-cost: 0\r\n", Some(0.0)),
        ("x-cost:  0.01 \r\n", Some(0.01)),
        ("x-nano-cost: 1.5e-3\r\n", Some(0.0015)),
        ("x-cost: .5\r\n", Some(0.5)),
        ("x-cost: bad\r\nx-nano-cost: 0.01\r\n", Some(0.01)),
        ("x-cost: -1\r\nx-nano-cost: 0.01\r\n", Some(0.01)),
        ("x-cost: \r\nx-nano-cost: 0.01\r\n", Some(0.01)),
        ("x-cost: 0.02\r\nx-nano-cost: 0.01\r\n", Some(0.02)),
        ("x-cost: bad\r\nx-nano-cost: -3\r\n", None),
        ("x-nanogpt-pricing: {\"costUsd\":-1}\r\nx-cost: 0.02\r\n", Some(0.02)),
        // A header sent on several lines reads as the lines joined by ", "
        // (as fetch reads it), which is no plain decimal, so the next is read.
        ("x-cost: 0.01\r\nx-cost: 0.02\r\nx-nano-cost: 0.05\r\n", Some(0.05)),
        ("X-Cost: 0.01\r\nx-cost: 0.02\r\nx-nano-cost: 0.05\r\n", Some(0.05)),
        ("x-cost: 0.01\r\nx-cost: 0.01\r\n", None),
        ("x-cost: \r\nx-cost: 0.01\r\n", None),
        ("x-cost: 0.01\r\nx-cost: \r\n", None),
        ("x-cost: \r\nx-cost: \r\nx-nano-cost: 0.03\r\n", Some(0.03)),
        ("x-nano-cost: 0.01\r\nx-nano-cost: 0.02\r\n", None),
        ("x-cost: 0.04\r\nx-nano-cost: 0.01\r\nx-nano-cost: 0.02\r\n", Some(0.04)),
    ] {
        with_provider(vec![Reply { headers, ..Reply::json(200, reply) }], |ctx| {
            let result = node_run("llm", ctx).unwrap_or_else(|error| panic!("{}", error.message));
            assert_eq!(result.nodes["work"].cost, cost, "{headers:?}");
            assert_eq!(result.cost_usd, cost.unwrap_or_default(), "{headers:?}");
        });
    }
    // A bad JSON figure no longer hides a good header figure.
    with_provider(vec![Reply {
        headers: "x-cost: 0.02\r\n",
        ..Reply::json(200, r#"{"choices":[{"message":{"content":"ok"}}],"x_nanogpt_pricing":{"costUsd":-1}}"#)
    }], |ctx| {
        let result = node_run("llm", ctx).unwrap_or_else(|error| panic!("{}", error.message));
        assert_eq!(result.nodes["work"].cost, Some(0.02));
    });
}

#[test]
fn a_negative_per_call_cost_never_lowers_the_run_total() {
    // A chat call reports a negative cost and an image call a positive one.
    let chat = Reply::json(200, r#"{"choices":[{"message":{"content":"a red fox"}}],"x_nanogpt_pricing":{"costUsd":-0.005}}"#);
    let image = Reply::json(200, r#"{"data":[{"b64_json":"iVBORw0KGgo="}],"x_nanogpt_pricing":{"costUsd":0.009}}"#);
    let requests = with_provider(vec![chat, image], |ctx| {
        let graph = materialize(&json!({
            "nodes":[
                {"id":"t","type":"llm","fields":{"model":"chat-model","prompt":"describe a fox"}},
                {"id":"i","type":"image","fields":{"model":"image-model","size":"1024x1024"}}
            ],
            "links":[{"from":{"node":"t","port":"text"},"to":{"node":"i","port":"prompt"}}]
        })).unwrap();
        let result = run(&graph, ctx).unwrap_or_else(|error| panic!("{}", error.message));
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(result.cost_usd, 0.009);
        assert_eq!(result.nodes["t"].cost, None);
        assert_eq!(result.nodes["i"].cost, Some(0.009));
    });
    assert_eq!(requests, ["POST /api/v1/chat/completions", "POST /v1/images/generations"]);
}

#[test]
fn a_node_cost_that_adds_up_past_the_largest_number_is_kept_in_the_run_total() {
    // A pick asks twice, and each call reports a finite cost. Their sum is
    // too large for a number and comes out infinite. That is still money the
    // node spent, so it counts, as the JavaScript engine counts it; leaving
    // it out would make the node look free and the run cheaper than it was.
    for (body, spent) in [
        (r#"{"answers":{"answer":{"type":"choice","probabilities":{"image_1":0.7,"image_2":0.3}}},"usage":{"cost":1e308}}"#, f64::INFINITY),
        (r#"{"answers":{"answer":{"type":"choice","probabilities":{"image_1":0.7,"image_2":0.3}}},"usage":{"cost":0.25}}"#, 0.5),
    ] {
        let requests = with_provider(vec![Reply::json(200, body), Reply::json(200, body)], |ctx| {
            let graph = materialize(&json!({
                "nodes":[
                    {"id":"a","type":"upload","fields":{"image":PNG}},
                    {"id":"b","type":"upload","fields":{"image":PNG}},
                    {"id":"d","type":"decide","fields":{"model":"decider","mode":"pick"}}
                ],
                "links":[
                    {"from":{"node":"a","port":"image"},"to":{"node":"d","port":"img1"}},
                    {"from":{"node":"b","port":"image"},"to":{"node":"d","port":"img2"}}
                ]
            })).unwrap();
            let result = run(&graph, ctx).unwrap_or_else(|error| panic!("{}", error.message));
            assert!(result.errors.is_empty(), "{:?}", result.errors);
            assert_eq!(result.nodes["d"].cost, Some(spent), "{body}");
            assert_eq!(result.cost_usd, spent, "{body}");
        });
        assert_eq!(requests, ["POST /api/v1/decisions", "POST /api/v1/decisions"]);
    }
}
