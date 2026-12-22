//! nanoodle-rs CLI:
//!   nanoodle-rs load <graph.json>  → load-only report (JSON)
//!   nanoodle-rs run  <graph.json> [--base-url <url>] [--api-key <key>]
//!                                  [--catalog <file.json>]
//!                                  → run report (JSON)
//!   nanoodle-rs --help | --version
//! Without --api-key, run reads NANOGPT_API_KEY, and without --base-url
//! NANOGPT_BASE_URL, like the JavaScript CLI.
//! Output shapes match the conformance suite's runner protocol.

mod interrupt;

use nanoodle::{Ctx, ErrorCode, NodeRecord, Outputs, RunOptions, RunResult, Workflow, DEFAULT_BASE_URL};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::process::ExitCode;

const USAGE: &str = "usage: nanoodle-rs load <graph.json>\n       nanoodle-rs run <graph.json> [--base-url <url>] [--api-key <key>] [--catalog <file.json>]";
const KEY_HELP: &str = "Without --api-key, run uses the NANOGPT_API_KEY environment variable.\nWithout --base-url, it uses NANOGPT_BASE_URL.\nExit codes: 0 success, 1 failure, 2 usage error, 130 stopped with Ctrl-C (the report still\nlists finished outputs, their cost and the ids of submitted jobs).";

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
    let from_env = |name: &str| std::env::var(name).ok().map(|value| value.trim().to_owned()).filter(|value| !value.is_empty());
    let base_url = base_url.map(str::to_owned).or_else(|| from_env("NANOGPT_BASE_URL"));
    let api_key = api_key.map(str::to_owned).or_else(|| from_env("NANOGPT_API_KEY"));
    let mut ctx = Ctx::new(base_url.as_deref().unwrap_or(DEFAULT_BASE_URL), &api_key.unwrap_or_default());
    ctx.catalog = catalog;
    Ok(ctx)
}

// The reports. Their keys are in alphabetical order.

#[derive(Serialize)]
struct LoadError {
    #[serde(rename = "loadError")]
    load_error: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LoadReport<'a> {
    load_only: LoadOnly<'a>,
    load_warnings: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LoadOnly<'a> {
    n_warnings: usize,
    node_count: usize,
    types: Vec<&'a str>,
}

#[derive(Serialize)]
struct NodeReport<'a> {
    error: Option<&'a str>,
    status: &'a str,
}

/// Media can be large, so the report borrows it.
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct RunReport<'a> {
    cost: Option<f64>,
    errors: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    extra_outputs: BTreeMap<&'a str, BTreeMap<&'a str, &'a Value>>,
    load_warnings: Vec<String>,
    nodes: BTreeMap<&'a str, NodeReport<'a>>,
    outputs: Outputs,
    #[serde(skip_serializing_if = "Option::is_none")]
    run_error: Option<String>,
}

fn print(report: &impl Serialize) {
    println!("{}", serde_json::to_string(report).expect("a report has only text keys"));
}

/// Media a step makes besides its primary output.
fn extra_outputs<'a>(node_type: &str, record: &'a NodeRecord) -> BTreeMap<&'a str, &'a Value> {
    let listed = |port: &str| match node_type {
        "sprite-stack-render" => port == "video",
        "vframes" => port != "frame1",
        _ => false,
    };
    record.out.iter().filter(|(port, _)| listed(port)).map(|(port, value)| (port.as_str(), value)).collect()
}

fn run_report<'a>(workflow: &'a Workflow, result: &'a RunResult) -> RunReport<'a> {
    let graph = workflow.graph();
    // Output keys include display names. A final step could be named after an
    // intermediate step's ID, so also check the wires.
    let connected: HashSet<_> = graph.links.iter().map(|link| link.from_node.as_str()).collect();
    let mut report = RunReport { cost: Some(result.cost_usd), outputs: result.outputs.clone(), ..RunReport::default() };
    report.errors = result.errors.iter().map(ToString::to_string).collect();
    for node in &graph.nodes {
        let record = &result.nodes[&node.id];
        report.nodes.insert(&node.id, NodeReport { error: record.error.as_deref(), status: record.status.as_str() });
        if !connected.contains(node.id.as_str()) && result.outputs.contains_key(&node.id) {
            let extra = extra_outputs(&node.ty, record);
            if !extra.is_empty() {
                report.extra_outputs.insert(&node.id, extra);
            }
        }
    }
    report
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
    let workflow = match Workflow::load(path) {
        Ok(workflow) => workflow,
        Err(e) => {
            // This report names the problem only: the caller knows the file.
            let load_error = match e.message.split_once(" is not valid JSON — ") {
                Some((_, why)) if e.code == Some(ErrorCode::InvalidJson) => format!("invalid JSON: {why}"),
                _ => e.message,
            };
            print(&LoadError { load_error });
            return ExitCode::FAILURE;
        }
    };
    let load_warnings: Vec<String> = workflow.warnings().iter().map(ToString::to_string).collect();
    let Some(ctx) = ctx else {
        let nodes = &workflow.graph().nodes;
        let mut types: Vec<&str> = nodes.iter().map(|node| node.ty.as_str()).collect();
        types.sort_unstable();
        print(&LoadReport { load_only: LoadOnly { n_warnings: load_warnings.len(), node_count: nodes.len(), types }, load_warnings });
        return ExitCode::SUCCESS;
    };
    let workflow = workflow.with_ctx(ctx);
    // A failed run can include completed sinks. Report them the same way as
    // a successful run, including all frames and sprite animations.
    let cancel = interrupt::cancel_token();
    let (exit, result, run_error) = match workflow.run(RunOptions::new().cancel(&cancel)) {
        Ok(result) => (ExitCode::SUCCESS, Some(result), None),
        Err(failure) => {
            let exit = if cancel.is_cancelled() { ExitCode::from(interrupt::EXIT) } else { ExitCode::FAILURE };
            (exit, failure.result, Some(failure.message))
        }
    };
    let report = result.as_ref().map(|result| run_report(&workflow, result)).unwrap_or_default();
    print(&RunReport { load_warnings, run_error, ..report });
    exit
}
