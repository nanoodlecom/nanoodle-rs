//! Game, Draw 2D and Build 3D from the command line and the library: chats
//! that stream, and steps that are stopped. What they make is in the shared
//! cases.
#![cfg(target_os = "linux")]

mod common;

use common::{chromium, cli, node, Provider, Reply};
use nanoodle::{Ctx, ErrorCode, Event, Live, RunOptions, Workflow};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const GAME: &str = include_str!("../conformance/fixtures/small-game.html");

#[test]
fn skeleton_text_uses_editor_word_and_space_boundaries() {
    let provider = Provider::echo();
    let invalid = (ErrorCode::InvalidSetting, "Use text for Skeleton’s model and fitting notes. (node fit)");
    let missing = (ErrorCode::MissingInput, "Connect a standing character GLB to Skeleton. (node fit)");
    for (kind, field) in [("localskeleton", "prompt"), ("skeleton", "prompt"), ("skeleton", "model")] {
        for (text, (code, message)) in [
            ("肩部data:image/png;base64,AAAA", invalid),
            ("caféBLOB:local", invalid),
            ("note data:text\u{85},example", invalid),
            ("note data:text\u{feff},example", missing),
            ("Keep metadata:hips, shoulders", missing),
        ] {
            let mut fields = json!({ "model": "mock" });
            fields[field] = json!(text);
            let flow = provider.workflow(common::graph(&[node("fit", kind, fields)], &[]));
            let error = flow.run(RunOptions::new()).unwrap_err();
            assert_eq!(error.code, Some(code), "{kind} {field} {text:?}: {error}");
            assert_eq!(error.message, message);
            assert_eq!(error.node_id.as_deref(), Some("fit"));
            assert!(error.result.is_none());
            assert!(provider.requests().is_empty());
        }
    }
}

#[test]
fn moveset_checks_the_effective_speed_before_the_mesh() {
    let provider = Provider::echo();
    let invalid = (ErrorCode::InvalidSetting, "Choose a Moveset speed from 0.25 to 3. (node moves)");
    let missing = (ErrorCode::MissingInput, "Connect the model from Skeleton to Moveset. (node moves)");
    for (speed, wired, (code, message)) in [
        (json!("0.24"), None, invalid), (json!(4), None, invalid),
        (json!(0.25), None, missing), (json!("3"), None, missing), (Value::Null, None, missing),
        (json!(" "), None, missing), (json!(4), Some("1"), missing), (json!(1), Some("0"), invalid),
    ] {
        let mut nodes = vec![node("moves", "moveset", json!({ "speed": speed }))];
        if let Some(text) = wired { nodes.push(node("rate", "text", json!({ "text": text }))); }
        let wires: &[&str] = if wired.is_some() { &["rate.text > moves.speed"] } else { &[] };
        let error = provider.workflow(common::graph(&nodes, wires)).run(RunOptions::new()).unwrap_err();
        assert_eq!(error.code, Some(code), "{speed} wired={wired:?}: {error}");
        assert_eq!(error.message, message);
        assert!(provider.requests().is_empty());
    }
}

#[test]
fn an_invalid_moveset_take_stops_before_the_skeleton_request() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let provider = Provider::echo();
    let mesh = include_bytes!("../conformance/cases/media/fixtures/standing.glb");
    let url = format!("data:model/gltf-binary;base64,{}", STANDARD.encode(mesh));
    for take in [json!("-1"), json!(9), json!(1.5), json!("bad"), json!(false), json!([])] {
        let nodes = [
            node("body", "mupload", json!({ "model": url })),
            node("fit", "skeleton", json!({ "model": "mock" })),
            node("moves", "moveset", json!({ "take": take })),
        ];
        let flow = provider.workflow(common::graph(&nodes, &["body.model > fit.mesh", "fit.model > moves.mesh"]));
        let error = flow.run(RunOptions::new()).unwrap_err();
        assert_eq!(error.code, Some(ErrorCode::InvalidSetting), "take {take}: {error}");
        assert!(error.result.is_none());
        assert!(provider.requests().is_empty());
    }
}

/// It never comes back from its first frame.
fn hanging_game() -> String {
    let hangs = GAME.replace("function frame(now) {", "function frame(now) { while (scene === \"play\") {}");
    assert_ne!(hangs, GAME);
    hangs
}

fn piece(delta: Value) -> String {
    format!("data: {}\n\n", json!({ "choices": [{ "delta": delta }] }))
}

/// A folder for everything a step writes for a while.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("nm{}-{name}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Folder(path)
    }

    fn files(&self) -> Vec<String> {
        std::fs::read_dir(&self.0).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect()
    }

    /// The programs that name this folder in their command line, by number.
    fn programs(&self) -> BTreeMap<libc::pid_t, String> {
        let name = self.0.to_str().unwrap();
        std::fs::read_dir("/proc").unwrap().filter_map(|entry| {
            let folder = entry.ok()?.path();
            let line = String::from_utf8_lossy(&std::fs::read(folder.join("cmdline")).ok()?).into_owned();
            line.contains(name).then_some((folder.file_name()?.to_str()?.parse().ok()?, line))
        }).collect()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A model whose answers come in these pieces, half a second apart. After the
/// last one it hangs up, or says nothing more without an end.
fn slow_model(pieces: Vec<String>, ends: bool) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || for mut caller in listener.incoming().flatten() {
        let pieces = pieces.clone();
        std::thread::spawn(move || {
            let _ = caller.read(&mut [0; 4096]);
            let _ = caller.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nConnection: close\r\n\r\n");
            for piece in pieces {
                let _ = caller.write_all(piece.as_bytes());
                std::thread::sleep(Duration::from_millis(500));
            }
            if !ends {
                std::thread::sleep(Duration::from_secs(120));
            }
            // Read the rest of the request, or the client gets a reset.
            let _ = caller.set_read_timeout(Some(Duration::from_millis(100)));
            while caller.read(&mut [0; 65536]).is_ok_and(|length| length > 0) {}
        });
    });
    url
}

#[test]
fn a_stop_ends_both_browsers_at_once_and_leaves_nothing_behind() {
    if chromium().is_none() { return; }
    let hangs = Provider::start(|_| common::chat(&format!("```html\n{}\n```", hanging_game()), 0.01));
    let endless = slow_model(vec![piece(json!({ "content": "Here is" }))], false);
    let graph = |fields: Value| json!({ "nodes": [node("g", "game", fields)], "links": [] }).to_string();
    let plain = json!({ "model": "m", "prompt": "walk" });
    let limited = json!({ "model": "m", "prompt": "walk", "timeoutMs": 9000 });
    for (name, url, fields, args, signal, code) in [
        ("int-chat", &endless, &plain, &[][..], Some(libc::SIGINT), "cancelled"),
        ("term-play", &hangs.url, &plain, &[], Some(libc::SIGTERM), "cancelled"),
        ("run-chat", &endless, &plain, &["--timeout-ms", "9000"], None, "timeout"),
        ("step-play", &hangs.url, &limited, &[], None, "timeout"),
    ] {
        let folder = Folder::new(name);
        let file = folder.0.with_extension("json");
        std::fs::write(&file, graph(fields.clone())).unwrap();
        let mut run = cli();
        run.args(["run", file.to_str().unwrap(), "--json", "--key", "test-key", "--base-url", url]).args(args)
            .env("TMPDIR", &folder.0).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = run.spawn().unwrap();
        let began = Instant::now();
        while folder.files().len() < 2 {
            assert!(child.try_wait().unwrap().is_none() && began.elapsed() < Duration::from_secs(60), "{name}: no two browsers");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!folder.programs().is_empty());
        if let Some(signal) = signal {
            std::thread::sleep(Duration::from_secs(3)); // the model writes, or the game hangs
            // SAFETY: a plain system call on a program of this test.
            unsafe { libc::kill(child.id() as libc::pid_t, signal) };
        }
        let since = Instant::now();
        let out = child.wait_with_output().unwrap();
        assert!(since.elapsed() < Duration::from_secs(if signal.is_some() { 5 } else { 14 }), "{name}: {:?}", since.elapsed());
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["nodes"]["g"]["code"].as_str().or(report["runError"]["code"].as_str()), Some(code), "{name}: {report}");
        assert_eq!(folder.files(), Vec::<String>::new(), "{name}");
        assert_eq!(folder.programs(), BTreeMap::new(), "{name}");
        std::fs::remove_file(file).unwrap();
    }
}

#[test]
fn no_repair_is_asked_for_once_the_browser_of_a_game_is_killed() {
    if chromium().is_none() { return; }
    let provider = Provider::start(|_| common::chat(&format!("```html\n{}\n```", hanging_game()), 0.01));
    let (folder, home) = (Folder::new("killed"), Folder::new("killed-home"));
    std::fs::write(home.0.join("g.json"), json!({ "nodes": [node("g", "game", json!({ "model": "m", "prompt": "walk" }))], "links": [] }).to_string()).unwrap();
    let child = cli().args(["run", "g.json", "--json", "--key", "test-key", "--base-url", &provider.url])
        .current_dir(&home.0).env("TMPDIR", &folder.0).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let began = Instant::now();
    while provider.requests().is_empty() {
        assert!(began.elapsed() < Duration::from_secs(60), "nothing was asked");
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_secs(3)); // the game hangs
    let browsers: Vec<_> = folder.programs().into_iter().filter(|(_, line)| line.contains("--headless") && !line.contains("--type=")).collect();
    assert_eq!(browsers.len(), 2, "{browsers:?}");
    // The first one has our own page.
    // SAFETY: a plain system call on a program of this test.
    unsafe { libc::kill(browsers[1].0, libc::SIGKILL) };
    let since = Instant::now();
    let out = child.wait_with_output().unwrap();
    assert!(since.elapsed() < Duration::from_secs(5), "{:?}", since.elapsed());
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((provider.requests().len(), &report["costUsd"], &report["costExact"]), (1, &json!(0.01), &json!(true)), "{report}");
    let said = report["extraOutputs"]["g"]["report"].as_str().unwrap();
    assert!(said.ends_with("\nstopped early: game: Chromium disconnected"), "{said}");
    assert_eq!((folder.files(), folder.programs()), (vec![], BTreeMap::new()));
}

#[test]
fn a_streamed_answer_is_heard_priced_and_counted_when_it_breaks_off() {
    if chromium().is_none() { return; }
    let html = format!("```html\n{GAME}\n```");
    let (first, rest) = html.split_at(html.len() / 2);
    let model = slow_model(vec![
        ": working\n\n".into(), piece(json!({ "reasoning": "a flag to walk to" })), piece(json!({ "content": first })), piece(json!({ "content": rest })),
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"cost\":0.02}\n\ndata: [DONE]\n\n".to_owned(),
    ], true);
    let graph = json!({ "nodes": [node("g", "game", json!({ "model": "m", "prompt": "walk" }))], "links": [] });
    let live = Mutex::new(Vec::new());
    let workflow = Workflow::from_json(&graph.to_string()).unwrap().with_ctx(Ctx::new(&model, "test-key"));
    let result = workflow.run(RunOptions::new().on_progress(|progress| {
        if let Event::NodeLive(report) = &progress.event {
            live.lock().unwrap().push(report.clone());
        }
    })).unwrap();
    assert_eq!((result.cost_usd, result.cost_exact), (0.02, true));
    assert_eq!(result.media("g").unwrap().mime(), Some("text/html"));
    let live = live.into_inner().unwrap();
    let wrote = |report: &Live| report.stage == "write" && report.lines.is_some() && report.code.is_some();
    assert!(live.iter().any(wrote) && live.iter().any(|report| report.thinking == Some(4)), "{} reports", live.len());
    let pictures: Vec<_> = live.iter().filter_map(|report| report.picture.as_deref()).collect();
    assert!(!pictures.is_empty() && pictures.iter().all(|picture| picture.starts_with("data:image/")));

    // It may have been billed, and nobody knows for how much.
    let cut = piece(json!({ "content": "```html\n<canvas>" }));
    let provider = Provider::start(move |_| Reply::file("text/event-stream", cut.clone()));
    let failure = provider.workflow(graph).run(RunOptions::new()).unwrap_err();
    let body = &provider.requests()[0].body;
    assert_eq!((&body["stream"], &body["stream_options"]), (&json!(true), &json!({ "include_usage": true })));
    let result = failure.result.unwrap();
    assert_eq!((failure.code, result.cost_exact, provider.requests().len()), (Some(ErrorCode::Network), false, 1));
    assert!(failure.message.contains("It may have been billed"), "{}", failure.message);
}
