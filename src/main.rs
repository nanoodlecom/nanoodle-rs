//! nanoodle-rs CLI:
//!   nanoodle-rs load <graph.json>  → load-only report (JSON)
//!   nanoodle-rs run  <graph.json> [--base-url <url>] [--api-key <key>]
//!                                  [--catalog <file.json>]
//!                                  → run report (JSON)
//!   nanoodle-rs --help | --version
//! Without --api-key, run reads NANOGPT_API_KEY, like the JavaScript CLI.
//! Output shapes match the conformance suite's runner protocol.

use nanoodle::{materialize, run, Ctx, Graph};
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::process::ExitCode;

const USAGE: &str = "usage: nanoodle-rs load <graph.json>\n       nanoodle-rs run <graph.json> [--base-url <url>] [--api-key <key>] [--catalog <file.json>]";
const KEY_HELP: &str = "Without --api-key, run uses the NANOGPT_API_KEY environment variable.";

fn usage_error(message: &str) -> ExitCode {
    eprintln!("{message}\n{USAGE}");
    ExitCode::from(2)
}

fn positional_value(value: &str) -> bool {
    !value.starts_with('-') && !value.trim().is_empty()
}

fn read_catalog(path: &str) -> Result<Value, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|err| format!("cannot read --catalog {path:?}: {err}"))?;
    let catalog: Value = serde_json::from_str(&text)
        .map_err(|err| format!("invalid JSON in --catalog {path:?}: {err}"))?;
    let sections = catalog
        .as_object()
        .ok_or_else(|| format!("invalid --catalog {path:?}: expected a JSON object"))?;
    for name in ["chat", "image", "video", "audio", "model3d"] {
        if sections
            .get(name)
            .is_some_and(|section| !section.is_array())
        {
            return Err(format!(
                "invalid --catalog {path:?}: catalog section '{name}' must be an array"
            ));
        }
    }
    Ok(catalog)
}

fn run_context(options: &[String]) -> Result<Ctx, String> {
    let mut base_url = None;
    let mut api_key = None;
    let mut catalog_path = None;
    let mut args = options.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        // Accept both "--name value" and "--name=value".
        let (option, inline) = match arg.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value)),
            _ => (arg, None),
        };
        let target = match option {
            "--base-url" => &mut base_url,
            "--api-key" => &mut api_key,
            "--catalog" => &mut catalog_path,
            _ if option.starts_with('-') => return Err(format!("unknown option {option}")),
            _ => return Err("unexpected argument after the graph path".into()),
        };
        let value = match inline {
            Some(value) => Some(value).filter(|value| !value.trim().is_empty()),
            None => args.next().filter(|value| positional_value(value)),
        }
        .ok_or_else(|| format!("{option} requires a value"))?;
        *target = Some(value);
    }
    let catalog = catalog_path.map(read_catalog).transpose()?;
    let env_key = std::env::var("NANOGPT_API_KEY").ok();
    let env_key = env_key.as_deref().map(str::trim).filter(|key| !key.is_empty());
    let mut ctx = Ctx::new(
        base_url.unwrap_or("https://nano-gpt.com"),
        api_key.or(env_key).unwrap_or(""),
    );
    ctx.catalog = catalog;
    Ok(ctx)
}

fn load_graph(path: &str) -> Result<(Value, Graph), String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {}", path, e))?;
    let data: Value = serde_json::from_str(&text).map_err(|e| format!("invalid JSON: {}", e))?;
    let g = materialize(&data).map_err(|e| e.0)?;
    Ok((data, g))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--help" | "-h" | "help") => {
            println!("{USAGE}\n{KEY_HELP}");
            return ExitCode::SUCCESS;
        }
        Some("--version" | "-V") => {
            println!("nanoodle-rs {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    let [mode, path, options @ ..] = args.as_slice() else {
        return usage_error("expected a command and graph file");
    };
    if !positional_value(path) {
        return usage_error("expected a graph file after the command");
    }
    let ctx = match mode.as_str() {
        "load" if options.is_empty() => None,
        "load" => return usage_error("load takes no options"),
        "run" => match run_context(options) {
            Ok(ctx) => Some(ctx),
            Err(message) => return usage_error(&message),
        },
        _ => return usage_error("expected the load or run command"),
    };
    let (_data, graph) = match load_graph(path) {
        Ok(v) => v,
        Err(msg) => {
            println!("{}", json!({ "loadError": msg }).to_string());
            return ExitCode::FAILURE;
        }
    };
    let warnings: Vec<Value> = graph.warnings.iter().map(|w| json!(w)).collect();
    let Some(ctx) = ctx else {
        let mut types: Vec<&str> = graph.nodes.iter().map(|n| n.ty.as_str()).collect();
        types.sort();
        println!(
            "{}",
            json!({
                "loadWarnings": warnings,
                "loadOnly": {
                    "nodeCount": graph.nodes.len(),
                    "types": types,
                    "nWarnings": graph.warnings.len(),
                }
            })
            .to_string()
        );
        return ExitCode::SUCCESS;
    };
    // A failed run can include completed sinks. Report them the same way as
    // a successful run, including all frames and sprite animations.
    let (exit, result, failure) = match run(&graph, &ctx) {
        Ok(result) => (ExitCode::SUCCESS, Some(result), None),
        Err(f) => (ExitCode::FAILURE, f.result, Some(f.message)),
    };
    let mut report = json!({
        "loadWarnings": warnings,
        "outputs": {},
        "nodes": {},
        "cost": null,
        "errors": [],
    });
    if let Some(mut result) = result {
        let mut nodes = Map::new();
        let mut extras = Map::new();
        // Output keys include display names. A final step could be named
        // after an intermediate step's ID, so also check the wires.
        let connected: HashSet<_> = graph.links.iter().map(|l| l.from_node.as_str()).collect();
        for n in &graph.nodes {
            if let Some(rec) = result.nodes.get_mut(&n.id) {
                nodes.insert(
                    n.id.clone(),
                    json!({ "status": rec.status, "error": rec.error }),
                );
                if connected.contains(n.id.as_str()) || !result.outputs.contains_key(&n.id) {
                    continue;
                }
                // Keep the original primary output and move the remaining
                // media ports into the report without copying their bytes.
                match n.ty.as_str() {
                    "sprite-stack-render" => {
                        if let Some(video) = rec.out.remove("video") {
                            extras.insert(n.id.clone(), json!({ "video": video }));
                        }
                    }
                    "vframes" => {
                        rec.out.remove("frame1");
                        if !rec.out.is_empty() {
                            extras
                                .insert(n.id.clone(), Value::Object(std::mem::take(&mut rec.out)));
                        }
                    }
                    _ => {}
                }
            }
        }
        if !extras.is_empty() {
            report["extraOutputs"] = Value::Object(extras);
        }
        report["outputs"] = Value::Object(result.outputs);
        report["nodes"] = Value::Object(nodes);
        report["cost"] = json!(result.cost_usd);
        report["errors"] = json!(result.errors);
    }
    if let Some(message) = failure {
        report["runError"] = json!(message);
    }
    println!("{report}");
    exit
}
