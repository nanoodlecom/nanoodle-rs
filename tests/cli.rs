//! The command line that the JavaScript, Python and Rust executors share.
//! The conformance kit checks most of it; this is what a change here is
//! likeliest to break.

mod common;

use common::{chat, cli, graph, node, wire, Provider, Reply};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::{Command, Output};

const PIXEL: &[u8] = include_bytes!("fixtures/media/pixel.png");

/// A folder of its own, which the command also runs in.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let folder = std::env::temp_dir().join(format!("nanoodle-cli-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        Folder(folder)
    }

    fn file(&self, name: &str, contents: impl AsRef<[u8]>) -> &Self {
        std::fs::write(self.0.join(name), contents).unwrap();
        self
    }

    fn graph(&self, graph: &Value) -> &Self {
        self.file("graph.json", graph.to_string())
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = cli();
        command.current_dir(&self.0).args(args);
        command
    }

    /// `run graph.json --json` against this provider.
    fn run(&self, provider: &Provider, args: &[&str]) -> (i32, Value, String) {
        let output = self.command(&["run", "graph.json", "--json", "--api-key", "secret-key", "--base-url", &provider.url])
            .args(args).output().unwrap();
        let errors = text(&output.stderr);
        assert!(!errors.contains("secret-key"), "{errors}");
        (output.status.code().unwrap(), report(&output), errors)
    }

    /// The names of the files in a folder in here, sorted.
    fn list(&self, name: &str) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(self.0.join(name)) else { return Vec::new() };
        let mut names: Vec<_> = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

fn report(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|e| panic!("{e}: {} {}", text(&output.stdout), text(&output.stderr)))
}

fn named(id: &str, ty: &str, name: &str, fields: Value) -> Value {
    json!({ "id": id, "type": ty, "name": name, "fields": fields })
}

/// Pictures for image steps, and the model's name for chat.
fn studio() -> Provider {
    use base64::Engine;
    let pixel = base64::engine::general_purpose::STANDARD.encode(PIXEL);
    Provider::start(move |request| match request.path.as_str() {
        "/v1/images/generations" => json!({ "data": [{ "b64_json": pixel }], "cost": 0.02 }),
        _ => chat(request.body["model"].as_str().unwrap_or_default(), 0.01),
    })
}

#[test]
fn save_game_network_as_json() {
    let folder = Folder::new("network");
    folder.graph(&graph(&[node("n", "effectsnet", json!({"style": "bloom"}))], &[]));
    let output = folder.command(&["run", "graph.json", "--json", "--save-step", "n"]).output().unwrap();
    let report = report(&output);
    assert!(output.status.success(), "{report}");
    let path = report["stepFiles"]["n"]["network"].as_str().unwrap();
    assert!(path.ends_with(".json"));
    let text = std::fs::read_to_string(folder.0.join(path)).unwrap();
    assert_eq!(text, r#"{"version":1,"kind":"effects","style":"bloom","strength":70,"seed":1}"#);
}

#[test]
fn a_directed_spell_keeps_the_plan_and_sprite_layout_as_json() {
    if common::chromium().is_none() { return; }
    let answer = "--- a/design.json\n+++ b/design.json\n@@ -2 +2 @@\n-  \"spell\": \"portal\",\n+  \"spell\": \"tide\",";
    let provider = Provider::start(move |_| chat(answer, 0.02));
    let folder = Folder::new("design");
    folder.graph(&graph(&[
        node("d", "artdirector", json!({
            "model":"google/gemini-4-helium", "prompt":"A tide.", "target":"spellforge", "plan":{"duration":1.25, "frames":8}
        })),
        // The complete plan replaces these controls.
        node("s", "spellforge", json!({"spell":"unused", "frames":100})),
    ], &["d.plan > s.plan"]));
    let (exit, report, _) = folder.run(&provider, &["--save-step", "d", "--save-step", "s"]);
    assert_eq!(exit, 0, "{report}");
    assert_eq!(provider.requests().len(), 1);
    assert_eq!(report["costUsd"], 0.02);
    let extras = &report["extraOutputs"]["s"];
    let read = |id: &str, port: &str| {
        let path = report["stepFiles"][id][port].as_str().unwrap();
        assert!(path.ends_with(".json"));
        std::fs::read_to_string(folder.0.join(path)).unwrap()
    };
    let edited = read("d", "plan");
    assert_eq!(edited, read("s", "plan"));
    assert_eq!(extras["plan"], edited);
    assert_eq!(serde_json::from_str::<Value>(&edited).unwrap()["spell"], "tide");
    assert_eq!(extras["layout"], read("s", "layout"));
    assert!(extras["sheet"].as_str().unwrap().ends_with(".png"));
}

#[test]
fn the_shared_report_lists_saved_files_and_never_replaces_one() {
    let (folder, provider) = (Folder::new("report"), studio());
    folder.graph(&graph(&[
        named("i", "image", "My → Poster", json!({ "model": "im", "prompt": "a fox" })),
        node("s", "llm", json!({ "model": "m", "prompt": "story" })),
        named("j", "join", "Text", json!({})),
    ], &["s.text > j.a"]));
    let (exit, report, _) = folder.run(&provider, &["--save-step", "s", "--save-step", "i"]);
    assert_eq!(exit, 0, "{report}");
    let node = |cost: Value| json!({ "status": "done", "ms": 0, "costUsd": cost, "error": null, "runId": null });
    let mut shown = report.clone();
    for id in ["i", "s", "j"] {
        assert!(shown["nodes"][id]["ms"].is_u64());
        shown["nodes"][id]["ms"] = json!(0);
    }
    let picture = PathBuf::from("noodle-out").join("My_Poster.png");
    let story = PathBuf::from("noodle-out").join("step-s.txt");
    assert_eq!(shown, json!({
        "contract": 1,
        "outputs": { "My → Poster": picture, "Text": "m" },
        "stepFiles": { "s": { "text": story }, "i": { "image": picture } },
        "costUsd": 0.03, "costExact": true, "remainingBalance": null,
        "errors": [], "gated": [], "promptTrims": [], "payments": [], "warnings": [], "runError": null,
        "nodes": { "i": node(json!(0.02)), "s": node(json!(0.01)), "j": node(Value::Null) },
    }));
    assert_eq!(std::fs::read(folder.0.join(&picture)).unwrap(), PIXEL);

    let (_, second, _) = folder.run(&provider, &[]);
    assert_eq!(second["outputs"]["My → Poster"], json!(PathBuf::from("noodle-out").join("My_Poster_2.png")));
    assert_eq!(folder.list("noodle-out"), ["My_Poster.png", "My_Poster_2.png", "step-s.txt"]);
}

#[test]
fn a_result_that_cannot_be_saved_stays_in_the_report() {
    let folder = Folder::new("unsaved");
    let provider = Provider::start(|request| match request.path.as_str() {
        "/v1/images/generations" => Reply::from(json!({ "data": [{ "url": "http://127.0.0.1:9/signed.png?key=1" }], "cost": 0.02 })),
        _ => Reply::from(chat("fine", 0.01)),
    });
    folder.graph(&graph(&[
        named("i", "image", "Poster", json!({ "model": "im", "prompt": "a fox" })), named("s", "llm", "Text", json!({ "model": "m", "prompt": "p" })),
    ], &[]));
    let (exit, report, _) = folder.run(&provider, &["--out", "files"]);
    assert_eq!(exit, 1);
    assert_eq!(report["outputs"], json!({ "Poster": null, "Text": "fine" }));
    assert_eq!((&report["nodes"]["i"]["status"], &report["costUsd"]), (&json!("done"), &json!(0.03)));
    let error = &report["errors"][0];
    assert_eq!((&error["nodeId"], &error["code"], &error["url"]), (&json!("i"), &json!("output-save-failed"), &json!("http://127.0.0.1:9/signed.png?key=1")));
    assert!(!error["message"].as_str().unwrap().contains("key=1"), "{error}");
    assert_eq!(report["runError"], json!({ "code": "output-save-failed", "message": error["message"] }));
}

#[test]
fn a_provider_link_in_an_input_step_is_opened_once_with_the_key() {
    let folder = Folder::new("input-link");
    let provider = Provider::start(|request| match request.header("authorization") {
        _ if request.method == "POST" => chat("a dot", 0.01).into(),
        Some(_) => Reply::file("image/png", PIXEL),
        None => Reply::status(401),
    });
    let load = |path: &str| {
        let link = format!("{}{path}", provider.url);
        let vision = |id: &str| node(id, "vision", json!({ "model": "m", "q": "What is it?" }));
        folder.graph(&graph(&[named("u", "upload", "Photo", json!({ "image": link })), vision("v"), vision("w")], &["u.image > v.image", "u.image > w.image"]));
        let (exit, report, _) = folder.run(&provider, &["--save-step", "u"]);
        (exit, report, link)
    };
    let (exit, report, _) = load("/api/images/content?id=7");
    assert_eq!((exit, folder.list("noodle-out")), (0, vec!["step-u.png".to_owned()]), "{report}");
    assert_eq!(provider.routes(), ["GET /api/images/content?id=7", "POST /api/v1/chat/completions", "POST /api/v1/chat/completions"]);
    assert!(provider.requests()[1].body.to_string().contains("data:image/png;base64,"));

    let (exit, report, link) = load("/api/v1/models");
    assert_eq!((exit, &report["errors"][0]["code"], &report["errors"][0]["url"]), (1, &json!("download"), &json!(link)), "{report}");
    assert_eq!(provider.requests().len(), 3, "no other address of the provider is asked");

    for text in ["hello", "https://[bad"] {
        folder.graph(&graph(&[node("t", "text", json!({ "text": text })), named("u", "upload", "Photo", json!({}))], &["t.text > u.image"]));
        let (exit, report, _) = folder.run(&provider, &[]);
        assert_eq!((exit, &report["errors"][0]["code"], &report["errors"][0]["url"]), (1, &json!("output-save-failed"), &json!(text)), "{text} is no link: {report}");
    }
}

#[test]
fn a_link_with_a_space_or_an_umlaut_is_opened() {
    let folder = Folder::new("odd-link");
    let provider = Provider::start(|_| Reply::file("image/png", PIXEL));
    let link = format!("{}/my photo ü.png?size=größer", provider.url);
    folder.graph(&graph(&[node("u", "upload", json!({ "image": link })), node("r", "resize", json!({ "width": 1 }))], &["u.image > r.image"]));
    let (exit, report, _) = folder.run(&provider, &[]);
    assert_eq!((exit, provider.routes()), (0, vec!["GET /my%20photo%20%C3%BC.png?size=gr%C3%B6%C3%9Fer".to_owned()]), "{report}");
}

#[test]
fn a_transcription_job_is_not_called_a_video_job() {
    let folder = Folder::new("job-line");
    let provider = Provider::start(|request| match request.path.as_str() {
        "/api/v1/audio/transcriptions" => Reply { status: 202, body: json!({ "runId": "tr-7", "status": "pending", "cost": 0.01 }), ..Reply::default() },
        _ => json!({ "status": "completed", "text": "Good morning." }).into(),
    });
    folder.graph(&graph(&[named("s", "transcribe", "Notes", json!({ "model": "m", "url": "https://files.example/talk.mp3" }))], &[]));
    let (exit, report, errors) = folder.run(&provider, &[]);
    assert_eq!((exit, &report["outputs"]["Notes"]), (0, &json!("Good morning.")), "{report}");
    assert_eq!(errors.trim(), "nanoodle: Notes submitted transcription job tr-7");
}

#[test]
fn what_cannot_work_is_refused_before_anything_is_paid_for() {
    let (folder, provider) = (Folder::new("refused"), studio());
    folder.file("blocker", "a file").file("empty.env", "NANOGPT_API_KEY=\n").file("latin1.txt", b"caf\xe9").file("list.json", "[1]");
    folder.graph(&graph(&[named("i", "image", "Poster", json!({ "model": "im", "prompt": "a fox" }))], &[]));
    for (args, code, step) in [
        (&["--out", "blocker"][..], "output-save-failed", Value::Null),
        (&["--out", "blocker/below"], "output-save-failed", Value::Null),
        (&["--save-step", "nobody"], "invalid-input", Value::Null),
        (&["--input", "Poster=@gone.txt"], "file-not-found", Value::Null),
        (&["--input", "Poster=@."], "file-unreadable", Value::Null),
        (&["--input", "Poster=@latin1.txt"], "invalid-input", json!("i")),
        (&["--set", "i.size=@latin1.txt"], "invalid-setting", json!("i")),
        (&["--set", "i.variations=two"], "invalid-setting", json!("i")),
        (&["--input", "Nothing=@latin1.txt"], "unknown-input", Value::Null),
        (&["--catalog", "gone.json"], "file-not-found", Value::Null),
        (&["--video-models", "list.json"], "invalid-input", Value::Null),
        (&["--api-key", " ", "--env-file", "empty.env"], "no-key", Value::Null),
        (&["--api-key", " ", "--env-file", "gone.env"], "file-not-found", Value::Null),
    ] {
        let (exit, report, errors) = folder.run(&provider, args);
        assert_eq!((exit, &report["runError"]["code"]), (1, &json!(code)), "{args:?}: {report}");
        assert_eq!(report["errors"][0]["nodeId"], step, "{args:?}: {report}");
        assert_eq!((&report["nodes"], &report["costUsd"], &report["costExact"]), (&json!({}), &json!(0), &json!(true)), "{args:?}");
        assert!(errors.contains(report["runError"]["message"].as_str().unwrap()), "{args:?}: {errors}");
    }
    assert_eq!(provider.routes(), [""; 0]);
    assert!(folder.list("noodle-out").is_empty());
}

#[test]
fn the_key_comes_from_the_flag_then_the_file_then_the_environment() {
    let folder = Folder::new("key");
    folder.graph(&graph(&[node("s", "llm", json!({ "model": "m", "prompt": "p" }))], &[])).file("a.env", "export NANOGPT_API_KEY='file-key' # mine\n");
    for (args, sent, warned) in [
        (&["--key", "flag-key", "--env-file", "a.env"][..], "Bearer flag-key", false),
        (&["--env-file", "a.env"], "Bearer file-key", true),
        (&["--api-key="], "Bearer env-key", false),
    ] {
        let provider = Provider::echo();
        let output = folder.command(&["run", "graph.json", "--json"]).args(args)
            .env("NANOGPT_API_KEY", "env-key").env("NANOGPT_BASE_URL", &provider.url).output().unwrap();
        assert_eq!(output.status.code(), Some(0));
        assert_eq!(provider.requests()[0].header("authorization"), Some(sent));
        let errors = text(&output.stderr);
        assert_eq!(errors.contains("warning: using the key from a.env"), warned, "{errors}");
        assert!(!errors.contains("-key,") && !errors.contains("env-key") && !errors.contains("file-key"), "{errors}");
    }
}

#[test]
fn files_are_read_by_what_the_input_takes() {
    let folder = Folder::new("values");
    folder.file("note.png", "just text").file("photo", PIXEL).file("sep", " + ");
    folder.graph(&graph(&[
        named("t", "text", "Note", json!({})), named("a", "text", "At", json!({})),
        named("j", "join", "Both", json!({})), named("u", "upload", "Photo", json!({})),
    ], &["t.text > j.a", "a.text > j.b"]));
    let provider = Provider::echo();
    let (exit, report, _) = folder.run(&provider, &["--input", "Note=@note.png", "--input", "At=@@home", "--input", "u.image=@photo", "--set", "j.sep=@sep"]);
    assert_eq!(exit, 0, "{report}");
    assert_eq!(report["outputs"], json!({ "Both": "just text + @home", "Photo": PathBuf::from("noodle-out").join("Photo.png") }));
}

#[test]
fn inspect_shows_the_interface_as_json_or_text() {
    let folder = Folder::new("inspect");
    let mut nodes = vec![
        named("t", "text", "Topic", json!({ "text": "a fox" })), named("u", "upload", "Photo", json!({})),
        named("i", "image", "Poster", json!({ "model": "im", "locked": true })), json!({ "id": "f", "type": "vframes" }),
    ];
    let mut saved = graph(&nodes, &["t.text > i.prompt"]);
    saved["links"].as_array_mut().unwrap().push(wire("gone.text > f.gap"));
    folder.graph(&saved);
    let output = folder.command(&["inspect", "graph.json", "--json"]).output().unwrap();
    let shown = report(&output);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(shown["contract"], 1);
    assert_eq!(shown["inputs"][0], json!({ "key": "Topic", "nodeId": "t", "field": "text", "kind": "textarea", "label": "Text", "optional": false, "def": "a fox", "title": "Topic" }));
    assert_eq!(shown["outputs"][2], json!({ "key": "Poster", "nodeId": "i", "type": "image", "ports": [{ "name": "image", "type": "image" }] }));
    assert_eq!(shown["nodes"][3], json!({ "id": "f", "type": "vframes", "name": null }));
    let setting = |key: &str| shown["settings"].as_array().unwrap().iter().find(|setting| setting["key"] == key).unwrap().clone();
    assert_eq!(setting("i.model"), json!({ "key": "i.model", "nodeId": "i", "field": "model", "kind": "model", "label": "Model", "def": "im", "title": "Poster", "locked": true }));
    assert_eq!((&setting("f.frames")["min"], &setting("f.frames")["max"]), (&json!(1), &json!(48)));
    assert_eq!(shown["warnings"].as_array().unwrap().len(), 1);
    assert!(shown["warnings"][0]["code"].is_string());

    let output = folder.command(&["inspect", "graph.json"]).output().unwrap();
    let listing = text(&output.stdout);
    for part in [
        "\"Topic\"                    t.text           textarea  required, default: \"a fox\"", "supply: --input \"Photo=@file\"",
        "image → image:image", "current: \"im\", locked", "f     vframes", "warning: ",
    ] {
        assert!(listing.contains(part), "{part}: {listing}");
    }

    // A share link needs no file and no network.
    use base64::Engine;
    nodes.truncate(1);
    let link = format!("https://nanoodle.com/#j={}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(graph(&nodes, &[]).to_string()));
    let output = folder.command(&["run", &link, "--json", "--input", "Topic=a cat"]).output().unwrap();
    assert_eq!(report(&output)["outputs"], json!({ "Topic": "a cat" }));

    let output = folder.command(&["inspect", "gone.json", "--json"]).output().unwrap();
    let failed = report(&output);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!((&failed["runError"]["code"], &failed["nodes"]), (&json!("file-not-found"), &json!([])));
}

#[test]
fn the_older_report_stays_as_it_was_when_files_are_saved_too() {
    let (folder, provider) = (Folder::new("plain"), studio());
    folder.graph(&graph(&[named("i", "image", "Poster", json!({ "model": "im", "prompt": "a fox" }))], &[]));
    let run = |args: &[&str]| {
        folder.command(&["run", "graph.json", "--api-key", "k", "--base-url", &provider.url]).args(args).output().unwrap()
    };
    let before = report(&run(&[]));
    assert_eq!(before.as_object().unwrap().keys().collect::<Vec<_>>(), ["cost", "errors", "loadWarnings", "nodes", "outputs"]);
    assert!(before["outputs"]["i"].as_str().unwrap().starts_with("data:image/png;base64,"));
    assert!(folder.list("noodle-out").is_empty(), "nothing asked for files");

    let output = run(&["--out", "files"]);
    assert_eq!(report(&output), before);
    assert_eq!(folder.list("files"), ["Poster.png"]);
    assert!(text(&output.stderr).contains("✔ Poster (i)"), "{}", text(&output.stderr));
}

#[test]
fn the_older_report_has_the_other_pictures_of_a_batch() {
    let folder = Folder::new("batch");
    let provider = Provider::start(|_| json!({ "data": [{ "b64_json": "iVBORw0KGgoB" }, { "b64_json": "iVBORw0KGgoC" }], "cost": 0.04 }));
    folder.graph(&graph(&[named("i", "image", "Poster", json!({ "model": "im", "prompt": "a fox", "n": 2 }))], &[]));
    let output = folder.command(&["run", "graph.json", "--api-key", "k", "--base-url", &provider.url]).output().unwrap();
    let report = report(&output);
    assert_eq!(report["outputs"]["i"], "data:image/png;base64,iVBORw0KGgoB");
    assert_eq!(report["extraOutputs"], json!({ "i": { "image2": "data:image/png;base64,iVBORw0KGgoC" } }));
}

#[test]
fn wrong_usage_exits_with_2_and_prints_no_report() {
    let folder = Folder::new("usage");
    folder.graph(&graph(&[], &[]));
    for (args, message) in [
        (&[][..], "expected a command"),
        (&["fly", "graph.json"], "unknown command fly"),
        (&["run", "--json"], "run needs a graph"),
        (&["run", "graph.json", "--jso"], "unknown option --jso"),
        (&["run", "graph.json", "--json=1"], "--json takes no value"),
        (&["run", "graph.json", "--input", "Text"], "--input expects key=value"),
        (&["inspect", "graph.json", "--save-step", "a"], "--save-step is a run option"),
    ] {
        let output = folder.command(args).output().unwrap();
        let errors = text(&output.stderr);
        assert_eq!((output.status.code(), output.stdout.len()), (Some(2), 0), "{args:?}: {errors}");
        assert!(errors.starts_with(message) && errors.contains("usage: nanoodle-rs run"), "{args:?}: {errors}");
    }
}

#[cfg(unix)]
#[test]
fn an_interrupt_while_the_graph_loads_still_gives_a_report() {
    let folder = Folder::new("loading");
    // Nobody writes to this pipe, so reading it takes as long as a short
    // link whose lookup hangs.
    assert!(Command::new("mkfifo").arg(folder.0.join("graph.json")).status().unwrap().success());
    let child = folder.command(&["run", "graph.json", "--json"])
        .stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(Command::new("kill").args(["-INT", &child.id().to_string()]).status().unwrap().success());
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(130));
    assert_eq!(report(&output)["runError"]["code"], "cancelled");
}
