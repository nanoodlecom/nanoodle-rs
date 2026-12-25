//! The docs against the program: schema, codes, links, examples and the
//! commands that cost nothing.
//!
//! nanoodle-js checks the shared specs against `nodes.json`. This checks what
//! can only be seen here.

mod common;
mod embed {
    include!("../examples/embed.rs");
    pub fn start() {
        main().unwrap();
    }
}
mod greeting {
    include!("../examples/greeting.rs");
    pub fn start() {
        main().unwrap();
    }
}

use common::{chat, cli, graph, node, wire, Provider, Reply};
use nanoodle::{node_type_names, Ctx, ErrorCode, Polling, Workflow};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");
const OWN_DOCS: [&str; 3] = ["README.md", "AGENTS.md", "docs/DESIGN.md"];
const GREETING: &str = include_str!("../examples/greeting.json");

fn read(path: &str) -> String {
    std::fs::read_to_string(Path::new(ROOT).join(path)).unwrap_or_else(|e| panic!("{path}: {e}")).replace("\r\n", "\n")
}

/// The code blocks of a document in this language.
fn blocks(document: &str, language: &str) -> Vec<String> {
    let start = format!("\n```{language}\n");
    document.split(&start).skip(1).map(|rest| rest.split("\n```").next().unwrap().to_owned()).collect()
}

fn without_blocks(document: &str) -> String {
    document.split("\n```").step_by(2).collect::<Vec<_>>().join("\n")
}

/// The text between two marks.
fn between<'t>(text: &'t str, from: &str, to: &str) -> &'t str {
    let rest = text.split_once(from).unwrap_or_else(|| panic!("no {from:?}")).1;
    rest.split_once(to).map_or(rest, |(part, _)| part)
}

/// Everything in `backticks`.
fn quoted(text: &str) -> BTreeSet<String> {
    text.lines().flat_map(|line| line.split('`').skip(1).step_by(2)).map(str::to_owned).collect()
}

/// An empty folder with the greeting in it. Gone when dropped.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let folder = std::env::temp_dir().join(format!("nanoodle-docs-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("greeting.json"), GREETING).unwrap();
        Folder(folder)
    }

    fn graph(&self, name: &str, graph: &Value) {
        std::fs::write(self.0.join(name), graph.to_string()).unwrap();
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ---------------------------------------------------------------- the report and its schema

fn schema() -> Value {
    serde_json::from_str(&read("docs/report.schema.json")).unwrap()
}

/// What in `value` breaks `rule`. Knows the keywords the schema uses, and
/// panics on another one instead of passing over it.
fn violations(root: &Value, rule: &Value, value: &Value, at: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut bad = |what: String| found.push(format!("{at}: {what}, got {value}"));
    let number = |key: &str| rule[key].as_f64().unwrap();
    for (key, wanted) in rule.as_object().unwrap() {
        match key.as_str() {
            "$ref" => {
                let target = root.pointer(wanted.as_str().unwrap().trim_start_matches('#')).unwrap();
                return violations(root, target, value, at);
            }
            "type" => {
                let actual = match value {
                    Value::Null => "null",
                    Value::Bool(_) => "boolean",
                    Value::Number(_) => "number",
                    Value::String(_) => "string",
                    Value::Array(_) => "array",
                    Value::Object(_) => "object",
                };
                if wanted != actual && !wanted.as_array().is_some_and(|all| all.iter().any(|one| one == actual)) {
                    bad(format!("expected {wanted}"));
                }
            }
            "const" if wanted != value => bad(format!("expected {wanted}")),
            "enum" if !wanted.as_array().unwrap().contains(value) => bad(format!("expected one of {wanted}")),
            "anyOf" if !wanted.as_array().unwrap().iter().any(|one| violations(root, one, value, at).is_empty()) => {
                bad(format!("fits none of {wanted}"));
            }
            "minimum" if value.as_f64().is_some_and(|n| n < number(key)) => bad(format!("expected at least {wanted}")),
            "minLength" if value.as_str().is_some_and(|text| text.chars().count() < number(key) as usize) => bad("expected text".into()),
            "pattern" => {
                assert_eq!(wanted, "^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$", "the checker knows one pattern");
                let word = |word: &str| !word.is_empty() && word.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
                if value.as_str().is_some_and(|text| !text.starts_with(|c: char| c.is_ascii_lowercase()) || !text.split('-').all(word)) {
                    bad("expected a code".into());
                }
            }
            "required" => for key in wanted.as_array().unwrap() {
                if value.as_object().is_some_and(|object| !object.contains_key(key.as_str().unwrap())) {
                    bad(format!("no {key}"));
                }
            },
            "const" | "enum" | "anyOf" | "minimum" | "minLength" => {}
            "properties" | "additionalProperties" | "items" | "title" | "description" => {}
            _ => panic!("the checker does not know {key:?}"),
        }
    }
    for (key, item) in value.as_object().into_iter().flatten() {
        let next = rule["properties"].get(key).or_else(|| rule.get("additionalProperties"));
        if let Some(next) = next {
            found.extend(violations(root, next, item, &format!("{at}.{key}")));
        }
    }
    if let (Some(next), Some(items)) = (rule.get("items"), value.as_array()) {
        for (index, item) in items.iter().enumerate() {
            found.extend(violations(root, next, item, &format!("{at}[{index}]")));
        }
    }
    found
}

fn misfits(kind: &str, report: &Value) -> Vec<String> {
    let schema = schema();
    violations(&schema, &schema["$defs"][kind], report, kind)
}

#[test]
fn the_schema_tells_a_good_report_from_a_broken_one() {
    let examples = blocks(&read("docs/SPEC-report.md"), "json");
    assert!(examples.len() >= 7, "{}", examples.len());
    for example in &examples {
        let report: Value = serde_json::from_str(example).unwrap();
        let kind = if report["nodes"].is_array() { "inspect" } else { "run" };
        assert_eq!(misfits(kind, &report), [""; 0]);
    }
    let good: Value = serde_json::from_str(&examples[0]).unwrap();
    let mut extra = good.clone();
    extra["somethingNew"] = json!(1);
    assert_eq!(misfits("run", &extra), [""; 0], "extra keys are allowed");
    for (path, value, expected) in [
        ("/costExact", json!("yes"), "run.costExact: expected"),
        ("/costUsd", json!(-1), "run.costUsd: expected at least 0"),
        ("/errors", json!([{ "nodeId": "a", "name": "A", "message": "x" }]), "no \"code\""),
        ("/runError", json!({ "code": "ENOENT", "message": "x" }), "run.runError: fits none"),
        ("/nodes/n1/status", json!("ok"), "run.nodes.n1.status: expected one of"),
    ] {
        let mut broken = good.clone();
        *broken.pointer_mut(path).unwrap() = value;
        let found = misfits("run", &broken).join("\n");
        assert!(found.contains(expected), "{path}: {found}");
    }
}

#[test]
fn the_reports_of_real_runs_fit_the_schema() {
    let provider = Provider::start(|request| -> Reply {
        match (request.path.as_str(), request.body["model"].as_str().unwrap()) {
            ("/api/v1/decisions", _) => json!({ "answers": { "answer": { "type": "noul", "noul": 0.1 } }, "usage": { "cost": 0.002 } }).into(),
            (_, "busy") => Reply { body: json!({ "error": "busy" }), ..Reply::status(503) },
            _ => chat("fine", 0.01).into(),
        }
    });
    let ask = |model: &str| graph(&[node("t", "text", json!({ "text": "hi" })), node("a", "llm", json!({ "model": model }))], &["t.text > a.prompt"]);
    let folder = Folder::new("schema");
    folder.graph("ask.json", &ask("m1"));
    folder.graph("busy.json", &ask("busy"));
    folder.graph("no-model.json", &ask(""));
    folder.graph("odd-wire.json", &json!({ "nodes": [node("t", "text", json!({ "text": "hi" }))], "links": [wire("t.text > gone.a")] }));
    folder.graph("gate.json", &graph(&[
        node("t", "text", json!({ "text": "hi" })),
        node("d", "decide", json!({ "model": "judge", "mode": "yesno", "question": "Kind?", "gate": true })),
        node("a", "llm", json!({ "model": "m1" })),
    ], &["t.text > d.text", "d.text > a.prompt"]));
    std::fs::write(folder.0.join("broken.json"), "{").unwrap();

    let check = |kind: &str, status: i32, args: &str| -> Value {
        let output = cli().current_dir(&folder.0).args([kind]).args(args.split(' ')).args(["--json", "--base-url", &provider.url, "--api-key", "test-key"])
            .output().unwrap();
        assert_eq!(output.status.code(), Some(status), "{args}\n{}", String::from_utf8_lossy(&output.stderr));
        let report = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(misfits(kind, &report), [""; 0], "{args}");
        report
    };
    assert!(check("run", 0, "greeting.json --save-step n2 --out out")["stepFiles"]["n2"]["text"].is_string());
    assert_eq!(check("run", 0, "ask.json")["outputs"]["LLM"], "fine");
    let failed = check("run", 1, "busy.json");
    assert_eq!((&failed["runError"]["code"], &failed["costExact"]), (&json!("http"), &json!(false)));
    assert_eq!(check("run", 0, "gate.json")["gated"][0]["skipped"], json!(["a"]));
    let sent = provider.requests().len();
    assert_eq!(sent, 3);
    assert_eq!(check("run", 1, "no-model.json")["runError"]["code"], "no-model");
    assert_eq!(check("run", 1, "missing.json")["runError"]["code"], "file-not-found");
    assert_eq!(check("inspect", 0, "gate.json")["nodes"].as_array().unwrap().len(), 3);
    assert_eq!(check("inspect", 0, "odd-wire.json")["warnings"][0]["code"], "missing-wire-node");
    assert_eq!(check("inspect", 1, "broken.json")["runError"]["code"], "invalid-json");
    assert_eq!(provider.requests().len(), sent, "a refused run and inspect send nothing");
}

#[test]
fn every_code_is_documented() {
    let spec = read("docs/SPEC-report.md");
    let documented = quoted(between(&spec, "\n## Error codes\n", "\n## Progress events\n"));
    let codes: BTreeSet<_> = ErrorCode::ALL.iter().map(|code| code.as_str().to_owned()).collect();
    let missing: Vec<_> = codes.difference(&documented).collect();
    assert!(missing.is_empty(), "not in SPEC-report.md: {missing:?}");
    // What the report writes when there is no code.
    let report = read("src/cli/report.rs");
    let fallbacks: Vec<_> = report.split("map_or(\"").skip(1).filter_map(|rest| rest.split_once("\", ErrorCode::as_str")).map(|(word, _)| word).collect();
    assert_eq!(fallbacks, ["error", "graph"]);
    assert!(fallbacks.iter().all(|word| documented.contains(*word)));

    // The first column of the tables. DESIGN.md names those Rust never uses.
    let table = between(&spec, "\n## Error codes\n", "\n## Warning codes\n");
    let mut absent: BTreeSet<_> = table.lines().filter_map(|line| line.strip_prefix("| `")?.split_once('`')).map(|(code, _)| code.to_owned())
        .filter(|code| !codes.contains(code)).collect();
    absent.insert("aborted".into());
    let design = read("docs/DESIGN.md");
    assert_eq!(quoted(between(&design, "Rust has no ", ".")), absent);
}

// ---------------------------------------------------------------- links and files

/// GitHub's anchor for a heading.
fn slug(heading: &str) -> String {
    let mut text = String::new();
    let mut rest = heading;
    while let Some((before, link)) = rest.split_once('[') {
        let Some((label, after)) = link.split_once("](") else { break };
        text.push_str(before);
        text.push_str(label);
        rest = after.split_once(')').map_or("", |(_, after)| after);
    }
    text.push_str(rest);
    text.trim().to_lowercase().chars().filter(|c| c.is_alphanumeric() || " _-".contains(*c)).map(|c| if c == ' ' { '-' } else { c }).collect()
}

fn anchors(document: &str) -> BTreeSet<String> {
    without_blocks(document).lines().filter(|line| line.starts_with('#')).map(|line| slug(line.trim_start_matches('#'))).collect()
}

/// `docs/../src/x.rs` is `src/x.rs`.
fn tidy(path: &Path) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.components() {
        match part {
            Component::ParentDir => drop(parts.pop()),
            Component::Normal(name) => parts.push(name.to_str().unwrap()),
            _ => {}
        }
    }
    parts.join("/")
}

/// The files `cargo publish` would send.
fn packaged() -> BTreeSet<String> {
    let output = Command::new(env!("CARGO")).args(["package", "--list", "--allow-dirty", "--locked", "--offline"]).current_dir(ROOT).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().lines().map(|line| line.replace('\\', "/")).collect()
}

#[test]
fn links_lead_somewhere_also_in_the_crate() {
    let packaged = packaged();
    let mut documents: Vec<_> = OWN_DOCS.map(str::to_owned).to_vec();
    documents.extend(packaged.iter().filter(|path| path.starts_with("docs/SPEC-")).cloned());
    assert_eq!(documents.len(), 3 + 4);
    documents.push("src/lib.rs".into()); // the front page on docs.rs
    let mut bad = Vec::new();
    let mut seen = 0;
    for document in &documents {
        assert!(packaged.contains(document), "{document} is not in the crate");
        for link in without_blocks(&read(document)).split("](").skip(1) {
            let target = link.split_once(')').unwrap().0;
            let own = target.strip_prefix("https://github.com/nanoodlecom/nanoodle-rs/blob/main/");
            if own.is_none() && target.contains(':') {
                continue;
            }
            seen += 1;
            if ["README.md", "src/lib.rs"].contains(&document.as_str()) && own.is_none() {
                bad.push(format!("{document}: {target} breaks on docs.rs, write the whole address"));
            }
            let (path, anchor) = own.unwrap_or(target).split_once('#').unwrap_or((own.unwrap_or(target), ""));
            let file = match own {
                Some(_) => path.to_owned(),
                None if path.is_empty() => document.clone(),
                None => tidy(&Path::new(document).parent().unwrap().join(path)),
            };
            if !packaged.contains(&file) {
                bad.push(format!("{document}: {target} is not in the crate"));
            } else if !anchor.is_empty() && !anchors(&read(&file)).contains(anchor) {
                bad.push(format!("{document}: no heading for {target}"));
            }
        }
    }
    assert!(seen > 60, "{seen}");
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    for file in ["CHANGELOG.md", "LICENSE", "docs/report.schema.json", "conformance/nodes.json", "examples/greeting.json"] {
        assert!(packaged.contains(file), "{file} is not in the crate");
    }
    assert!(!packaged.iter().any(|path| path.starts_with("conformance/cases/") || path.starts_with("tests/")));
}

#[test]
fn the_guides_for_agents_name_files_that_exist() {
    assert_eq!(read("CLAUDE.md"), "@AGENTS.md\n");
    let agents = read("AGENTS.md");
    assert!(agents.lines().count() <= 120);
    let folders = ["src/", "tests/", "docs/", "conformance/"];
    for path in quoted(&without_blocks(&agents)).iter().filter(|path| folders.iter().any(|folder| path.starts_with(folder)) && !path.contains('*')) {
        assert!(Path::new(ROOT).join(path).exists(), "AGENTS.md: {path}");
    }
    // The table of files names every module.
    let table = quoted(between(&read("docs/DESIGN.md"), "| Files in `src/` | Task |", "\n\nIn `src/cli/`"));
    let command = quoted(between(&read("docs/DESIGN.md"), "\n\nIn `src/cli/`", "\n\n"));
    let list = |folder: &str| -> Vec<(String, bool)> {
        std::fs::read_dir(Path::new(ROOT).join(folder)).unwrap().map(|entry| entry.unwrap())
            .map(|entry| (entry.file_name().into_string().unwrap(), entry.path().is_dir())).collect()
    };
    let expected: BTreeSet<_> = list("src").into_iter().filter(|(name, _)| name != "cli")
        .map(|(name, folder)| if folder { name + "/" } else { name.trim_end_matches(".rs").to_owned() }).collect();
    assert_eq!(table, expected);
    for (name, _) in list("src/cli") {
        assert!(command.contains(name.trim_end_matches(".rs")), "DESIGN.md: src/cli/{name}");
    }
}

#[test]
fn the_readme_keeps_what_the_website_reads() {
    let readme = read("README.md");
    for heading in ["At a glance", "Install", "Quickstart (library)", "Quickstart (CLI)", "Supported nodes", "Try a saved example"] {
        assert!(readme.contains(&format!("\n## {heading}\n")), "{heading}");
    }
    for anchor in ["try-a-saved-example", "watch-a-fox-walk", "look-at-four-stills"] {
        assert!(anchors(&readme).contains(anchor), "{anchor}");
    }
    let section = between(&readme, "\n## Supported nodes\n", "\n## ");
    let table = between(section, "| runs | node types |\n", "\n\n");
    assert_eq!(table.lines().count(), 1 + 5);
    // Every type is there, and "tts" is not found in another word.
    let words: BTreeSet<_> = section.split(|c: char| !c.is_ascii_alphanumeric() && c != '-').collect();
    for name in node_type_names().into_iter().filter(|name| !["aupload", "vupload"].contains(name)) {
        // These are not in this executor yet.
        if ["mask", "mixaudio", "qr", "trimvideo"].contains(&name) {
            continue;
        }
        assert!(words.contains(name), "README.md: {name}");
    }
}

// ---------------------------------------------------------------- the command and the examples

#[test]
fn help_and_the_specs_list_the_same_flags() {
    let output = cli().arg("--help").output().unwrap();
    let help = String::from_utf8(output.stdout).unwrap();
    let docs = help.lines().last().unwrap().strip_prefix("Docs: ").unwrap();
    let (folder, address) = docs.split_once(" and ").unwrap();
    assert!(Path::new(folder).join("SPEC-report.md").is_file(), "{folder}");
    assert!(address.starts_with("https://github.com/nanoodlecom/nanoodle-rs"));

    let flags = |text: &str| -> BTreeSet<String> {
        text.split(|c: char| !c.is_ascii_lowercase() && c != '-').filter(|word| word.starts_with("--") && word.len() > 3).map(str::to_owned)
            .filter(|flag| flag != "--flag").collect()
    };
    let spec = read("docs/SPEC-report.md");
    let shared = flags(between(&spec, "\n## Commands\n", "\n## Exit codes\n"));
    assert!(shared.len() > 15);
    assert_eq!(flags(&help), shared);
    let own = flags(&read("README.md"));
    let others = ["--locked", "--git", "--example"].map(str::to_owned);
    assert!(own.iter().all(|flag| shared.contains(flag) || others.contains(flag)), "{own:?}");
}

/// Splits a command as a shell would. Knows double quotes and comments.
fn words(line: &str) -> Vec<String> {
    let (mut words, mut quoted, mut fresh) = (Vec::<String>::new(), false, true);
    for c in line.chars() {
        match c {
            '"' => quoted = !quoted,
            '#' if fresh && !quoted => break,
            ' ' if !quoted => fresh = true,
            _ => {
                if std::mem::take(&mut fresh) {
                    words.push(String::new());
                }
                words.last_mut().unwrap().push(c);
            }
        }
    }
    words
}

#[test]
fn the_free_commands_run() {
    let folder = Folder::new("commands");
    let run = |place: &Path, args: &[String]| {
        let output = cli().current_dir(place).args(args).output().unwrap();
        assert!(output.status.success(), "{args:?}\n{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap()
    };
    let mut greeted = 0;
    let mut ran = 0;
    for document in OWN_DOCS {
        for line in blocks(&read(document), "sh").iter().flat_map(|block| block.lines()) {
            let mut args = words(line);
            let place = if line.starts_with("cargo run --locked -- ") {
                args.drain(..4);
                Path::new(ROOT)
            } else if line.starts_with("nanoodle-rs ") && (line.contains(" greeting.json") || line.ends_with(" --help")) {
                args.remove(0);
                &folder.0
            } else {
                continue;
            };
            ran += 1;
            greeted += usize::from(run(place, &args).contains("\"Greeting\": \"Hello, reader!\""));
        }
    }
    // Three in AGENTS.md, two in DESIGN.md, four in README.md.
    assert_eq!((ran, greeted), (9, 3));
}

/// The examples print what the docs say. They read `greeting.json` where they
/// are started, so each runs in a process of its own.
#[test]
fn the_programs_in_the_docs_run() {
    for (document, file, text, test, expected) in [
        ("README.md", "examples/greeting.rs", include_str!("../examples/greeting.rs"), "run_greeting", "Hello, reader!\n".to_owned()),
        ("docs/DESIGN.md", "examples/embed.rs", include_str!("../examples/embed.rs"), "run_embed", blocks(&read("docs/DESIGN.md"), "text").remove(0)),
    ] {
        assert_eq!(blocks(&read(document), "rust"), [text.replace("\r\n", "\n").trim_end()], "{document} and {file} differ");
        let folder = Folder::new(test);
        let output = Command::new(std::env::current_exe().unwrap()).args([test, "--exact", "--ignored", "--nocapture", "--test-threads=1"])
            .current_dir(&folder.0).env_remove("NANOGPT_API_KEY").output().unwrap();
        let printed = String::from_utf8(output.stdout).unwrap().replace("\r\n", "\n");
        assert!(output.status.success() && printed.contains(&expected), "{file}:\n{printed}\n{}", String::from_utf8_lossy(&output.stderr));
    }
}

#[test]
#[ignore = "started by the_programs_in_the_docs_run"]
fn run_greeting() {
    println!();
    greeting::start();
}

#[test]
#[ignore = "started by the_programs_in_the_docs_run"]
fn run_embed() {
    // Its first argument is a path, and here that is the name of the test.
    std::fs::copy("greeting.json", std::env::args().nth(1).unwrap()).unwrap();
    println!();
    embed::start();
}

#[test]
fn the_client_options_are_as_documented() {
    let design = read("docs/DESIGN.md");
    #[rustfmt::skip]
    fn snippet() -> nanoodle::Result<Workflow> {
        let mut ctx = Ctx::new("https://nano-gpt.com", "my key"); // an empty key is no key
        ctx.polling.video_timeout = None;
        let workflow = Workflow::load("film.json")?.with_ctx(ctx);
        Ok(workflow)
    }
    assert!(snippet().is_err(), "there is no film.json");
    let source = include_str!("docs.rs");
    for line in blocks(&design, "rust,ignore")[0].lines() {
        assert!(source.contains(&format!("        {line}\n")) || source.contains(&format!("        {line}\r\n")), "not compiled here: {line}");
    }

    let ctx = Ctx::new("https://nano-gpt.com", "");
    let Polling { video_interval, video_timeout, model3d_timeout, audio_interval, audio_timeout, max_failed_polls, .. } = ctx.polling;
    for (field, documented) in [
        ("request_timeout", format!("{} minutes", ctx.request_timeout.as_secs() / 60)),
        ("polling.video_interval", format!("{} s", video_interval.as_secs())),
        ("polling.video_timeout", format!("{} minutes", video_timeout.unwrap().as_secs() / 60)),
        ("polling.model3d_timeout", format!("{} minutes", model3d_timeout.as_secs() / 60)),
        ("polling.audio_interval", format!("{} s", audio_interval.as_secs())),
        ("polling.audio_timeout", format!("{} minutes", audio_timeout.as_secs() / 60)),
        ("polling.max_failed_polls", max_failed_polls.to_string()),
    ] {
        assert!(design.contains(&format!("\n| `{field}` | {documented} |")), "DESIGN.md: {field} is {documented}");
    }
    assert!(design.contains(&format!("\n| `max_concurrency(n)` | {} |", nanoodle::DEFAULT_MAX_CONCURRENCY)));
}
