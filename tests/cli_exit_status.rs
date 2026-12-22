mod common;

use serde_json::{json, Value};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::PathBuf,
    process::{Command, Output},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::Duration,
};

#[test]
fn static_sprite_has_a_poster_and_no_movie() {
    let mut graph: Value =
        serde_json::from_str(include_str!("fixtures/sprite-stack.json")).unwrap();
    graph["nodes"][2]["fields"]["turntable"] = Value::Bool(false);
    let file = GraphFile::new("still", &graph.to_string());
    let (status, report) = file.invoke("run");
    assert_eq!(status, 0);
    assert!(report["outputs"]["r"]
        .as_str()
        .unwrap()
        .starts_with("data:image/png;base64,"));
    assert!(report.get("extraOutputs").is_none());
}

#[test]
fn frame_report_keeps_every_still_but_no_intermediate_video() {
    if ["ffmpeg", "ffprobe"]
        .iter()
        .any(|bin| Command::new(bin).arg("-version").output().is_err())
    {
        return;
    }
    let mut data: Value = serde_json::from_str(include_str!("fixtures/sprite-stack.json")).unwrap();
    data["nodes"][2]["fields"]["yawEnd"] = json!(270);
    // The name "r" duplicates the intermediate renderer ID. Its MP4
    // must stay out of the report when the requested result is stills.
    data["nodes"].as_array_mut().unwrap().push(json!({
        "id":"stills", "name":"r", "type":"vframes",
        "fields":{"frames":4, "dir":"start", "gap":0.125}
    }));
    data["links"].as_array_mut().unwrap().push(json!({
        "from":{"node":"r","port":"video"}, "to":{"node":"stills","port":"video"}
    }));
    let file = GraphFile::new("frames", &data.to_string());
    let (status, report) = file.invoke("run");
    assert_eq!(status, 0, "{}", report["errors"]);
    assert_eq!(report["outputs"]["r"], report["outputs"]["stills"]);
    assert!(report["outputs"]["stills"]
        .as_str()
        .unwrap()
        .starts_with("data:image/jpeg;base64,"));
    let extras = report["extraOutputs"].as_object().unwrap();
    assert_eq!(extras.len(), 1);
    let images = extras["stills"].as_object().unwrap();
    assert_eq!(images.len(), 3);
    for frame in ["frame2", "frame3", "frame4"] {
        assert!(images[frame]
            .as_str()
            .unwrap()
            .starts_with("data:image/jpeg;base64,"));
    }

    data["nodes"][3]["fields"]["frames"] = json!(1);
    let file = GraphFile::new("single-frame", &data.to_string());
    let (status, report) = file.invoke("run");
    assert_eq!(status, 0);
    assert!(report.get("extraOutputs").is_none());
}

struct GraphFile(PathBuf);

impl GraphFile {
    fn new(name: &str, contents: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "nanoodle-cli-test-{}-{name}.json",
            std::process::id()
        ));
        fs::write(&path, contents).unwrap();
        Self(path)
    }

    fn command(&self, mode: &str) -> Command {
        let mut command = common::cli();
        command.arg(mode).arg(&self.0);
        command
    }

    fn invoke(&self, mode: &str) -> (i32, Value) {
        let output = self.command(mode).output().unwrap();
        let report = serde_json::from_slice(&output.stdout).unwrap_or_else(|err| {
            panic!(
                "could not parse {mode} report: {err}; stdout: {:?}",
                output.stdout
            );
        });
        (output.status.code().unwrap(), report)
    }
}

fn assert_usage_error(output: Output, message: &str) {
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(output.stdout.is_empty(), "{:?}", output.stdout);
    assert!(stderr.contains(message), "{stderr}");
}

#[test]
fn rejects_unknown_arguments_and_missing_option_values() {
    let graph = GraphFile::new("options", "{\"nodes\":[]}");
    for (mode, args, expected) in [
        ("run", &["--unknown"][..], "unknown option --unknown"),
        ("run", &["extra"][..], "unexpected argument"),
        ("run", &["--base-url"][..], "--base-url requires a value"),
        ("run", &["--api-key"][..], "--api-key requires a value"),
        ("run", &["--out", ""][..], "--out requires a value"),
        ("run", &["--catalog"][..], "--catalog requires a value"),
        (
            "run",
            &["--catalog", "--api-key", "fixture"][..],
            "--catalog requires a value",
        ),
        (
            "load",
            &["--catalog", "catalog.json"][..],
            "load takes no options",
        ),
    ] {
        assert_usage_error(graph.command(mode).args(args).output().unwrap(), expected);
    }
}

fn with_chat_provider(check: impl FnOnce(&str)) -> Option<String> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    thread::scope(|scope| {
        let (keep_serving, stop) = mpsc::channel::<()>();
        let server = scope.spawn(move || {
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                        if stop.recv_timeout(Duration::from_millis(5)) == Err(RecvTimeoutError::Disconnected) {
                            return None;
                        }
                    }
                    Err(err) => panic!("{err}"),
                }
            };
            stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut headers = String::new();
            let mut content_length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                if let Some((name, value)) = line.split_once(':') {
                    if name.eq_ignore_ascii_case("content-length") {
                        content_length = value.trim().parse().unwrap();
                    }
                }
                headers.push_str(&line);
            }
            let mut request_body = String::new();
            reader.take(content_length).read_to_string(&mut request_body).unwrap();
            let body = r#"{"choices":[{"message":{"content":"provider output"}}]}"#;
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            Some(format!("{headers}\r\n{request_body}"))
        });
        check(&base_url);
        drop(keep_serving);
        server.join().unwrap()
    })
}

fn chat_graph(name: &str) -> GraphFile {
    GraphFile::new(
        name,
        r#"{"nodes":[{"id":"chat","type":"llm","name":"Result","fields":{"model":"fixture","prompt":"hello"}}]}"#,
    )
}

#[test]
fn rejects_bad_catalogs_before_calling_a_provider() {
    let graph = chat_graph("model-with-invalid-catalog");
    let missing = GraphFile::new("missing-catalog", "{}");
    fs::remove_file(&missing.0).unwrap();
    let invalid = GraphFile::new("invalid-catalog", "{");
    let array = GraphFile::new("array-catalog", "[]");
    let bad_section = GraphFile::new("bad-catalog-section", r#"{"chat":{}}"#);
    for (catalog, message) in [
        (missing, "cannot read --catalog"),
        (invalid, "invalid JSON in --catalog"),
        (array, "expected a JSON object"),
        (bad_section, "catalog section 'chat' must be an array"),
    ] {
        let request = with_chat_provider(|base_url| {
            let output = graph
                .command("run")
                .args(["--base-url", base_url, "--api-key", "fixture", "--catalog"])
                .arg(&catalog.0)
                .output()
                .unwrap();
            // The command was typed right, so this is a failed run and not
            // wrong usage.
            assert_eq!(output.status.code(), Some(1));
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert!(report["loadError"].as_str().unwrap().contains(message), "{report}");
        });
        assert!(
            request.is_none(),
            "unexpected provider request: {request:?}"
        );
    }
}

#[test]
fn run_accepts_the_documented_provider_options() {
    let graph = chat_graph("model-with-valid-catalog");
    let catalog = GraphFile::new("catalog", r#"{"chat":[{"id":"fixture"}],"metadata":{}}"#);
    let request = with_chat_provider(|base_url| {
        let output = graph
            .command("run")
            .args(["--api-key", "fixture", "--base-url", base_url, "--catalog"])
            .arg(&catalog.0)
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["outputs"]["Result"], "provider output");
    })
    .unwrap();
    assert!(request.starts_with("POST /api/v1/chat/completions HTTP/1.1\r\n"));
    assert!(request
        .to_ascii_lowercase()
        .contains("\r\nauthorization: bearer fixture\r\n"));
}

#[test]
fn help_and_version_print_to_stdout_and_succeed() {
    for flag in ["--help", "-h", "help"] {
        let output = common::cli().arg(flag).output().unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(0), "{flag}");
        assert!(output.stderr.is_empty(), "{flag}: {:?}", output.stderr);
        for part in ["usage: nanoodle-rs run <graph.json", "nanoodle-rs inspect <graph.json", "nanoodle-rs load <graph.json>\n"] {
            assert!(stdout.contains(part), "{part}: {stdout}");
        }
        assert!(stdout.contains("NANOGPT_API_KEY"), "{stdout}");
    }
    for flag in ["--version", "-V"] {
        let output = common::cli().arg(flag).output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{flag}");
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!("nanoodle-rs {}\n", env!("CARGO_PKG_VERSION"))
        );
    }
}

#[test]
fn run_reads_the_key_from_the_environment_or_an_equals_option() {
    let graph = chat_graph("model-with-key-sources");
    for (args, env_key, sent) in [
        (&[][..], Some("from-env"), "from-env"),
        (&["--api-key", "from-flag"][..], Some("from-env"), "from-flag"),
        (&["--api-key=from-equals"][..], None, "from-equals"),
    ] {
        let request = with_chat_provider(|base_url| {
            let mut command = graph.command("run");
            command.arg(format!("--base-url={base_url}")).args(args).env_remove("NANOGPT_API_KEY");
            if let Some(key) = env_key {
                command.env("NANOGPT_API_KEY", key);
            }
            let output = command.output().unwrap();
            assert!(output.status.success(), "{:?}", String::from_utf8_lossy(&output.stderr));
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(report["outputs"]["Result"], "provider output");
        })
        .unwrap();
        assert!(
            request.to_ascii_lowercase().contains(&format!("\r\nauthorization: bearer {sent}\r\n")),
            "{request}"
        );
    }
    // A blank key is no key, wherever it comes from.
    let output = graph.command("run").arg("--api-key=").env("NANOGPT_API_KEY", " ").output().unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(report["runError"].as_str().unwrap().starts_with("no API key"), "{report}");
    assert_usage_error(graph.command("run").arg("--catalog= ").output().unwrap(), "--catalog requires a value");
    assert_usage_error(
        graph.command("run").arg("--unknown=1").output().unwrap(),
        "unknown option --unknown",
    );
}

#[test]
fn malformed_wires_are_reported_before_a_provider_can_use_the_fallback() {
    let mut data = json!({
        "nodes": [
            {"id":"source","type":"text","fields":{"text":"wired prompt"}},
            {"id":"chat","type":"llm","fields":{
                "model":"fixture", "prompt":"stored fallback", "promtp":"also not a supported field"
            }},
        ],
        "links": [],
    });
    for (name, source, target, port, diagnostic) in [
        ("missing-source", "absent", "chat", "prompt",
            "wire absent.text → chat.prompt references missing source node \"absent\""),
        ("missing-target", "source", "absent", "prompt",
            "wire source.text → absent.prompt references missing target node \"absent\""),
        ("target-typo", "source", "chat", "promtp",
            "wire source.text → chat.promtp uses undeclared target port \"promtp\" on LLM"),
    ] {
        data["links"] = json!([{
            "from": {"node":source,"port":"text"}, "to": {"node":target,"port":port},
        }]);
        let file = GraphFile::new(name, &data.to_string());
        let (status, report) = file.invoke("load");
        assert_eq!(status, 0);
        assert_eq!(report["loadWarnings"], json!([diagnostic]));

        let request = with_chat_provider(|base_url| {
            let output = file.command("run").args(["--base-url", base_url, "--api-key", "fixture"])
                .output().unwrap();
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(output.status.code(), Some(1), "{report}");
            assert_eq!(report["runError"], diagnostic);
            assert_eq!(report["nodes"], json!({}));
            assert_eq!(report["cost"], Value::Null);
        });
        assert!(request.is_none(), "unexpected provider request: {request:?}");
    }

    data["links"] = json!([{
        "from": {"node":"source","port":"text"}, "to": {"node":"chat","port":"prompt"},
    }]);
    let file = GraphFile::new("valid-prompt-wire", &data.to_string());
    let request = with_chat_provider(|base_url| {
        let output = file.command("run").args(["--base-url", base_url, "--api-key", "fixture"])
            .output().unwrap();
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(output.status.success(), "{report}");
        assert_eq!(report["outputs"]["chat"], "provider output");
    }).expect("the valid graph should request the provider");
    let (_, body) = request.split_once("\r\n\r\n").unwrap();
    let body: Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["messages"][1]["content"], "wired prompt");
}

#[test]
fn competing_prompt_wires_fail_before_the_provider_in_either_order() {
    let mut graph = json!({
        "nodes": [
            {"id":"source","type":"text","fields":{"text":"source value"}},
            {"id":"other","type":"text","fields":{"text":"other value"}},
            {"id":"request","type":"llm","fields":{"model":"fixture","prompt":"stored fallback"}},
        ],
        "links": [
            {"from":{"node":"source","port":"text"},"to":{"node":"request","port":"prompt"}},
            {"from":{"node":"other","port":"text"},"to":{"node":"request","port":"prompt"}},
        ],
    });
    let diagnostic = "input request.prompt has competing wires from other.text, source.text. Leave one active wire for this input.";
    for name in ["competing-inputs", "competing-inputs-reversed"] {
        let file = GraphFile::new(name, &graph.to_string());
        let (status, report) = file.invoke("load");
        assert_eq!(status, 0);
        assert_eq!(report["loadWarnings"], json!([diagnostic]));
        let request = with_chat_provider(|base_url| {
            let output = file.command("run").args(["--base-url", base_url, "--api-key", "fixture"])
                .output().unwrap();
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(output.status.code(), Some(1), "{report}");
            assert_eq!(report["runError"], diagnostic);
            assert_eq!(report["nodes"], json!({}));
            assert_eq!(report["cost"], Value::Null);
        });
        assert!(request.is_none(), "unexpected provider request: {request:?}");
        graph["links"].as_array_mut().unwrap().reverse();
    }

    graph["links"][1] = graph["links"][0].clone();
    let file = GraphFile::new("repeated-same-source", &graph.to_string());
    let (_, report) = file.invoke("load");
    assert_eq!(report["loadWarnings"], json!([]));
    let request = with_chat_provider(|base_url| {
        let output = file.command("run").args(["--base-url", base_url, "--api-key", "fixture"])
            .output().unwrap();
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(output.status.success(), "{report}");
        assert_eq!(report["outputs"]["request"], "provider output");
    }).expect("repeated wires from the same source should send one request");
    let (_, body) = request.split_once("\r\n\r\n").unwrap();
    let body: Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["messages"][1]["content"], "source value");
}

#[test]
fn distinct_image_handles_are_collected_as_separate_inputs() {
    let file = GraphFile::new("distinct-image-inputs", &json!({
        "nodes": [
            {"id":"first","type":"upload","fields":{"image":"data:image/png;base64,YQ=="}},
            {"id":"second","type":"upload","fields":{"image":"data:image/png;base64,Yg=="}},
            {"id":"chat","type":"llm","fields":{"model":"fixture","prompt":"what is shown?"}},
        ],
        "links": [
            {"from":{"node":"first","port":"image"},"to":{"node":"chat","port":"img"}},
            {"from":{"node":"second","port":"image"},"to":{"node":"chat","port":"img1"}},
        ],
    }).to_string());
    let request = with_chat_provider(|base_url| {
        let output = file.command("run").args(["--base-url", base_url, "--api-key", "fixture"])
            .output().unwrap();
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(output.status.success(), "{report}");
        assert_eq!(report["loadWarnings"], json!([]));
    }).unwrap();
    let (_, body) = request.split_once("\r\n\r\n").unwrap();
    let body: Value = serde_json::from_str(body).unwrap();
    let mut images: Vec<_> = body["messages"][1]["content"].as_array().unwrap().iter()
        .filter_map(|part| part["image_url"]["url"].as_str()).collect();
    images.sort_unstable();
    assert_eq!(images, ["data:image/png;base64,YQ==", "data:image/png;base64,Yg=="]);
}

#[test]
fn a_later_step_with_no_model_stops_the_run_before_any_charge() {
    let chain = |image: Value| GraphFile::new("no-model-after-chat", &json!({
        "nodes": [
            {"id":"idea","type":"text","fields":{"text":"a cat"}},
            {"id":"chat","type":"llm","fields":{"model":"fixture"}},
            image,
        ],
        "links": [
            {"from":{"node":"idea","port":"text"},"to":{"node":"chat","port":"prompt"}},
            {"from":{"node":"chat","port":"text"},"to":{"node":"picture","port":"prompt"}},
        ],
    }).to_string());
    for image in [
        json!({"id":"picture","type":"image","fields":{}}),
        json!({"id":"picture","type":"image","fields":{"model":"  "}}),
    ] {
        let graph = chain(image);
        let request = with_chat_provider(|base_url| {
            let output = graph
                .command("run")
                .args(["--base-url", base_url, "--api-key", "fixture"])
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(1));
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(report["runError"], "pick a model first (node picture)");
            assert_eq!(report["cost"], Value::Null);
        });
        assert!(request.is_none(), "the chat step was billed: {request:?}");
    }

    // A model that arrives on a wire is checked when the step runs.
    let wired = GraphFile::new("wired-model", &json!({
        "nodes": [
            {"id":"choice","type":"text","fields":{"text":"fixture"}},
            {"id":"chat","type":"llm","name":"Result","fields":{"prompt":"hello"}},
        ],
        "links": [{"from":{"node":"choice","port":"text"},"to":{"node":"chat","port":"model"}}],
    }).to_string());
    let request = with_chat_provider(|base_url| {
        let output = wired
            .command("run")
            .args(["--base-url", base_url, "--api-key", "fixture"])
            .output()
            .unwrap();
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["outputs"]["Result"], "provider output", "{report}");
    })
    .unwrap();
    let body: Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(body["model"], "fixture");
}

#[test]
fn unsupported_llm_media_wires_are_inspectable_and_stop_before_a_provider_call() {
    let catalog = GraphFile::new("text-only", r#"{"chat":[{"id":"fixture","capabilities":{"audio_input":false}}]}"#);
    for (source_type, port, media) in [
        ("aupload", "audio", "data:audio/wav;base64,AAAA"),
        ("vupload", "video", "data:video/mp4;base64,AAAA"),
    ] {
        let data = json!({
            "nodes": [
                {"id":"source","type":source_type,"fields":{(port):media}},
                {"id":"chat","type":"llm","fields":{"model":"fixture","prompt":"authored prompt"}},
            ],
            "links": [{
                "from":{"node":"source","port":port}, "to":{"node":"chat","port":port},
            }],
        });
        let file = GraphFile::new(port, &data.to_string());
        let (status, report) = file.invoke("load");
        assert_eq!(status, 0);
        let unsupported = "wire source.video → chat.video uses unsupported LLM input \"video\" in the Rust executor";
        assert_eq!(report["loadWarnings"], if port == "video" { json!([unsupported]) } else { json!([]) });

        let request = with_chat_provider(|base_url| {
            let output = file.command("run").args(["--base-url", base_url, "--api-key", "fixture", "--catalog"])
                .arg(&catalog.0).output().unwrap();
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(output.status.code(), Some(1), "{report}");
            if port == "audio" {
                assert!(report["runError"].as_str().unwrap().contains("fixture cannot hear audio"));
            } else {
                assert_eq!(report["runError"], unsupported);
            }
            assert_eq!(report["nodes"], json!({}));
            assert_eq!(report["cost"], Value::Null);
        });
        assert!(request.is_none(), "unexpected provider request: {request:?}");
    }
}

impl Drop for GraphFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[test]
fn invalid_file_exits_with_failure_and_reports_the_load_error() {
    for (name, contents, expected_message) in [
        ("invalid-json", "{", "invalid JSON:"),
        ("invalid-graph", "[]", "not a nanoodle graph:"),
    ] {
        let file = GraphFile::new(name, contents);
        for mode in ["load", "run"] {
            let (status, report) = file.invoke(mode);
            let error = report["loadError"].as_str().unwrap();
            assert!(error.starts_with(expected_message), "{report}");
            assert_eq!(report, json!({"loadError": error}));
            assert_eq!(status, 1, "{mode} {name}: {report}");
        }
    }
}

#[test]
fn malformed_node_records_report_their_position_before_any_provider_request() {
    let invalid_record = "must be an object";
    let invalid_id = "has a missing or invalid id (expected a non-empty string or finite number)";
    let invalid_type = "has a missing or invalid type (expected a non-empty string)";
    for (name, node, reason) in [
        ("null-record", Value::Null, invalid_record),
        ("array-record", json!([]), invalid_record),
        ("scalar-record", json!("Text"), invalid_record),
        ("missing-id", json!({"type":"text"}), invalid_id),
        ("null-id", json!({"id":null,"type":"text"}), invalid_id),
        ("boolean-id", json!({"id":false,"type":"text"}), invalid_id),
        ("object-id", json!({"id":{},"type":"text"}), invalid_id),
        ("array-id", json!({"id":[],"type":"text"}), invalid_id),
        ("blank-id", json!({"id":" \t ","type":"text"}), invalid_id),
        ("missing-type", json!({"id":"damaged"}), invalid_type),
        ("null-type", json!({"id":"damaged","type":null}), invalid_type),
        ("number-type", json!({"id":"damaged","type":37}), invalid_type),
        ("blank-type", json!({"id":"damaged","type":" \n "}), invalid_type),
    ] {
        let file = GraphFile::new(name, &json!({
            "nodes": [
                {"id":"request","type":"llm","fields":{"model":"fixture","prompt":"valid sibling"}},
                node,
            ],
        }).to_string());
        let diagnostic = format!("node at position 2 {reason}");
        let expected = json!({"loadError":diagnostic});
        assert_eq!(file.invoke("load"), (1, expected.clone()), "{name}");
        let request = with_chat_provider(|base_url| {
            let output = file.command("run").args(["--base-url", base_url, "--api-key", "fixture"])
                .output().unwrap();
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(output.status.code(), Some(1), "{name}: {report}");
            assert_eq!(report, expected, "{name}");
        });
        assert!(request.is_none(), "{name}: unexpected provider request: {request:?}");
    }
}

#[test]
fn well_formed_unknown_node_types_remain_inspectable() {
    for ty in ["future-node-fixture", "constructor"] {
        let file = GraphFile::new(ty, &json!({
            "nodes": [
                {"id":"unknown","type":ty},
                {"id":"request","type":"llm","fields":{"model":"fixture","prompt":"valid sibling"}},
            ],
        }).to_string());
        let (status, report) = file.invoke("load");
        assert_eq!(status, 0, "{report}");
        assert_eq!(report["loadOnly"]["nodeCount"], 2);
        assert_eq!(report["loadOnly"]["nWarnings"], 1);
        assert!(report["loadWarnings"][0].as_str().unwrap().contains(ty));
        let request = with_chat_provider(|base_url| {
            let output = file.command("run").args(["--base-url", base_url, "--api-key", "fixture"])
                .output().unwrap();
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(output.status.code(), Some(1), "{report}");
            assert!(report["runError"].as_str().unwrap().contains(&format!("unknown node type '{ty}'")));
        });
        assert!(request.is_none(), "unexpected provider request: {request:?}");
    }
}

#[test]
fn failed_run_exits_with_failure_and_keeps_partial_results() {
    let file = GraphFile::new(
        "failed-resize",
        r#"{
            "nodes": [
                {"id": "photo", "type": "text", "fields": {"text": "photo.png"}},
                {"id": "resize", "type": "resize", "name": "Resize", "fields": {"width": 10}},
                {"id": "message", "type": "text", "name": "Result", "fields": {"text": "hello"}}
            ],
            "links": [{"from": {"node": "photo", "port": "text"}, "to": {"node": "resize", "port": "image"}}]
        }"#,
    );
    let (status, report) = file.invoke("run");
    assert_eq!(
        report,
        json!({
            "loadWarnings": [],
            "runError": "run failed — \"Resize\": the image port needs a link to a file or the file itself, but Text gave something else",
            "outputs": {"message": "hello", "Result": "hello"},
            "nodes": {
                "photo": {"status": "done", "error": null},
                "resize": {"status": "error", "error": "the image port needs a link to a file or the file itself, but Text gave something else"},
                "message": {"status": "done", "error": null},
            },
            "cost": 0.0,
            "errors": ["node resize: the image port needs a link to a file or the file itself, but Text gave something else"],
        })
    );
    assert_eq!(status, 1);
}

#[test]
fn successful_load_and_run_exit_with_success() {
    let file = GraphFile::new(
        "text",
        r#"{
            "nodes": [{"id": "message", "type": "text", "name": "Result", "fields": {"text": "hello"}}],
            "links": []
        }"#,
    );
    let (status, report) = file.invoke("load");
    assert_eq!(status, 0);
    assert_eq!(
        report,
        json!({"loadWarnings": [], "loadOnly": {"nodeCount": 1, "types": ["text"], "nWarnings": 0}})
    );

    let (status, report) = file.invoke("run");
    assert_eq!(status, 0);
    assert_eq!(
        report,
        json!({
            "loadWarnings": [],
            "outputs": {"message": "hello", "Result": "hello"},
            "nodes": {"message": {"status": "done", "error": null}},
            "cost": 0.0,
            "errors": [],
        })
    );
}

#[test]
fn readme_greeting_works_before_and_after_an_edit() {
    let example = include_str!("../examples/greeting.json");
    let file = GraphFile::new("greeting", example);
    let (status, load) = file.invoke("load");
    assert_eq!(status, 0);
    assert_eq!(load["loadOnly"]["nodeCount"], 3);
    assert_eq!(load["loadWarnings"], json!([]));

    for (text, expected) in [("world!", "Hello, world!"), ("reader!", "Hello, reader!")] {
        let mut graph: Value = serde_json::from_str(example).unwrap();
        assert_eq!(graph["nodes"][1]["id"], "n2");
        assert_eq!(graph["nodes"][1]["fields"]["text"], "world!");
        graph["nodes"][1]["fields"]["text"] = json!(text);
        fs::write(&file.0, graph.to_string()).unwrap();
        let (status, report) = file.invoke("run");
        assert_eq!(status, 0);
        assert_eq!(report["outputs"]["Greeting"], expected);
        assert_eq!(report["cost"], 0.0);
        assert_eq!(report["errors"], json!([]));
    }
}

#[test]
fn a_submitted_video_job_is_named_on_stderr_before_the_run_waits_for_it() {
    // If the program is killed while it waits, the request ID printed at
    // submit is the only way to find the paid job.
    use std::process::Stdio;
    let graph = GraphFile::new(
        "video-job",
        r#"{"nodes":[{"id":"clip","type":"tvideo","name":"Teaser","fields":{"model":"fixture","prompt":"hello"}}]}"#,
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut reader = BufReader::new(&mut stream);
        let mut request = String::new();
        reader.read_line(&mut request).unwrap();
        let mut content_length = 0;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line.trim().is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                if name.eq_ignore_ascii_case("content-length") {
                    content_length = value.trim().parse().unwrap();
                }
            }
        }
        reader.take(content_length).read_to_end(&mut Vec::new()).unwrap();
        let body = r#"{"runId":"job-7"}"#;
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        request
    });
    let mut child = graph
        .command("run")
        .args(["--base-url", &base_url, "--api-key", "fixture"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (line_tx, line_rx) = mpsc::channel();
    let stderr = child.stderr.take().unwrap();
    thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(io::Result::ok) {
            if line_tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut seen = Vec::new();
    let found = loop {
        match line_rx.recv_timeout(Duration::from_secs(10)) {
            Ok(line) if line == "nanoodle: Teaser submitted video job job-7" => break true,
            Ok(line) => seen.push(line),
            Err(_) => break false,
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    assert!(found, "stderr: {seen:?}");
    assert!(server.join().unwrap().starts_with("POST /api/generate-video "));
}
