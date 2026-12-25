//! Game, Draw 2D and Build 3D from the command line and the library: chats
//! that stream, and steps that are stopped. What they make is in the shared
//! cases.
#![cfg(target_os = "linux")]

mod common;

use common::{chromium, cli, node, Provider, Reply};
use nanoodle::{Ctx, ErrorCode, Event, Live, RunOptions, Workflow};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const GAME: &str = include_str!("../conformance/fixtures/small-game.html");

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

    /// The programs that name this folder in their command line.
    fn programs(&self) -> Vec<String> {
        let name = self.0.to_str().unwrap();
        let lines = std::fs::read_dir("/proc").unwrap().filter_map(|entry| std::fs::read(entry.ok()?.path().join("cmdline")).ok());
        lines.map(|line| String::from_utf8_lossy(&line).into_owned()).filter(|line| line.contains(name)).collect()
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
    let hangs = GAME.replace("function frame(now) {", "function frame(now) { while (scene === \"play\") {}");
    assert_ne!(hangs, GAME);
    let hangs = Provider::start(move |_| common::chat(&format!("```html\n{hangs}\n```"), 0.01));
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
        assert_eq!(folder.programs(), Vec::<String>::new(), "{name}");
        std::fs::remove_file(file).unwrap();
    }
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
