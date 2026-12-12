use super::{materialize, poll_loop, run, run_node, Ctx, PollStep, RunResult};
use serde_json::{json, Value};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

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

fn with_provider(replies: Vec<Reply>, check: impl FnOnce(&Ctx)) -> Vec<String> {
    with_provider_requests(replies, check).into_iter().map(|(route, _)| route).collect()
}

fn with_provider_requests(replies: Vec<Reply>, check: impl FnOnce(&Ctx)) -> Vec<(String, Vec<u8>)> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let ctx = Ctx::new(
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
                        if route.starts_with("GET /files/") {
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
                write!(stream, "HTTP/1.1 {} Fixture\r\n{mime}Content-Length: {}\r\nConnection: close\r\n{}\r\n{}",
                    reply.status, reply.length.unwrap_or(reply.body.len()), reply.headers, reply.body).unwrap();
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
fn provider_errors_retain_known_cost_without_billing_rejected_requests() {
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
            None,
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
    let image_required = json!({"video":[{"id":model,"capabilities":{"image_to_video":true}}]});
    for (graph, catalog, portrait) in [
        (&audio_only, &preset, None),
        (&with_portrait, &preset, None),
        (&audio_only, &normalized, None),
        (&with_portrait, &image_required, Some(image)),
    ] {
        let submit = Reply {
            headers: "x-nanogpt-pricing: {\"costUsd\":0.4}\r\n",
            ..Reply::json(200, r#"{"runId":"job"}"#)
        };
        let status = Reply::json(200, r#"{"status":"completed","output":{"url":"https://fixture.invalid/video.mp4"}}"#);
        let requests = with_provider_requests(vec![submit, status], |ctx| {
            let mut configured = Ctx::new(&ctx.base_url, &ctx.api_key);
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
            let mut configured = Ctx::new(&ctx.base_url, &ctx.api_key);
            configured.catalog = catalog;
            let failure = run(&audio_only, &configured).unwrap_err();
            assert_eq!(failure.result.unwrap().nodes["avatar"].error.as_deref(), Some("no image input"));
        });
        assert!(requests.is_empty(), "{requests:?}");
    }
}

#[test]
fn vedit_uses_the_catalog_to_choose_whether_to_send_a_keyframe() {
    let model = "fixture-shot-edit";
    let plain = "fixture-plain-v2v";
    let video = "https://fixture.invalid/clip.mp4";
    let still = "https://fixture.invalid/key.png";
    let graph_for = |m: &str| {
        materialize(&json!({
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
        .unwrap()
    };
    let with_param = json!({"video":[
        {"id":model,"supported_parameters":{"parameters":{"keyframes":{"type":"array","required":true}}}},
        {"id":plain,"supported_parameters":{"parameters":{"prompt":{"type":"string"}}}},
    ]});
    for (m, catalog, expect) in [
        (model, Some(with_param.clone()), Some(json!([{"time":3,"image_url":still}]))),
        (plain, Some(with_param), None),
        // catalog miss → the wire was authored deliberately, send it
        (model, None, Some(json!([{"time":3,"image_url":still}]))),
    ] {
        let submit = Reply::json(200, r#"{"runId":"job"}"#);
        let status = Reply::json(200, r#"{"status":"completed","output":{"url":"https://fixture.invalid/edited.mp4"}}"#);
        let requests = with_provider_requests(vec![submit, status], |ctx| {
            let mut configured = Ctx::new(&ctx.base_url, &ctx.api_key);
            configured.catalog = catalog;
            let graph = graph_for(m);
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
fn poll_limit_clamps_sleep_and_rejects_a_late_success() {
    let start = Instant::now();
    let err = poll_loop::<()>(
        Duration::from_secs(2),
        Duration::from_millis(10),
        "timeout".into(),
        || panic!("the initial wait consumes the poll budget"),
    )
    .unwrap_err();
    assert_eq!(err.0, "timeout");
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
    assert_eq!(err.0, "timeout");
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
                "/status",
                Duration::ZERO,
                Duration::from_millis(150),
                "timeout".into(),
                |_| panic!("incomplete body reached the classifier"),
            )
            .unwrap_err();
        assert_eq!(err.0, "timeout");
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
            let mut configured = Ctx::new(&ctx.base_url, &ctx.api_key);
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
    let plain = submit(&swap, Some(json!({"video":[{"id":"remover"}]})));
    assert!(plain.get("background_image").is_none());

    for (graph, reason) in [
        (make_edit("webm", beach), "MP4"),
        (make_edit("mp4", "http://fixture.invalid/unsafe.png"), "HTTPS"),
    ] {
        let requests = with_provider(vec![Reply::json(400, "unexpected request")], |ctx| {
            let failure = run(&graph, ctx).unwrap_err();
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
        (cover, inline, json!({}), "audio", inline),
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
        let reply = Reply::json(200, r#"{"url":"https://fixture.invalid/result.mp3"}"#);
        let requests = with_provider_requests(vec![reply], |ctx| {
            run(&graph, ctx).unwrap_or_else(|error| panic!("{}", error.message));
        });
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].0, "POST /api/v1/audio/speech");
        let body: Value = serde_json::from_slice(&requests[0].1).unwrap();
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
        (Reply { length: Some(10_000_000), ..Reply::json(200, "") }, "too large"),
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
        for ty in ["endpoint", "upload", "text"] {
            super::provider_media::resolve_outputs(ctx, ty, &mut out).unwrap();
            assert_eq!(out["audio"], file);
        }
        super::provider_media::resolve_outputs(ctx, "model3d", &mut out).unwrap();
        assert_eq!(out["text"], file);
        assert_eq!(out["layers"], json!([file]));
        assert_eq!(out["audio"], "data:audio/wav;base64,d2F2ZQ==");
        assert_eq!(out["model2"], format!("{}/static/side.glb", ctx.base_url));
        assert_eq!(out["image"], hosted);
        assert_eq!(out["depth"], "data:image/png;base64,AA==");
    });
    assert_eq!(calls, ["GET /v1/audio/content?job=3"]);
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
    let too_big = "data:audio/mp3;base64,".to_owned() + &"A".repeat(super::local_media::MEDIA_INLINE_MAX);
    for (url, issue) in [
        ("data:audio/mp3;base64,", "empty"),
        ("data:audio/mp3;base64,!?", "base64"),
        ("data:image/png;base64,YWJj", "audio"),
        ("https://user:fixture@example.test/song", "HTTP"),
        ("data:audio/mp3;base64,A", "base64"),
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
        let mut ctx = Ctx::new(&base.base_url, "fixture");
        ctx.catalog = Some(json!({"chat":[
            {"id":"listener", "capabilities":{"audio_input":false}},
            {"id":"ears", "capabilities":{"audio_input":true}}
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
        let mut ctx = Ctx::new(&base.base_url, "fixture");
        ctx.catalog = Some(json!({"chat":[
            {"id":"listener","capabilities":{"audio_input":false}},
            {"id":"ears","capabilities":{"audio_input":true}}
        ]}));
        run(&graph, &ctx).unwrap_or_else(|e| panic!("{}", e.message));
    });
    let request: Value = serde_json::from_slice(&requests[0].1).unwrap();
    assert_eq!(request["model"], "ears");
}
