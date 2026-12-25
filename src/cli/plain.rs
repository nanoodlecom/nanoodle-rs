//! The reports this command line had first: `load`, and `run` without
//! `--json`. Programs read them, so their keys do not change. Media stays in
//! them as `data:` URLs, and each output also goes by its step id.

use super::save::{step_results, Saved};
use nanoodle::{ErrorCode, NanoodleError, Outputs, RunResult, Workflow};
use serde::Serialize;
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::process::ExitCode;

// Their keys are in alphabetical order.

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LoadError<'a> {
    load_error: &'a str,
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
#[serde(rename_all = "camelCase")]
struct NodeReport<'a> {
    error: Option<&'a str>,
    /// Links to results that were paid for but not fetched, only when there
    /// are some. They can be signed, so no message has them.
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    lost_urls: &'a [String],
    /// Pictures of a stopped step, only when there are some.
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    salvaged: &'a [String],
    status: &'a str,
}

/// Media can be large, so the report borrows it.
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct RunReport<'a> {
    cost: Option<f64>,
    errors: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    extra_outputs: BTreeMap<&'a str, BTreeMap<String, Cow<'a, Value>>>,
    load_warnings: Vec<String>,
    nodes: BTreeMap<&'a str, NodeReport<'a>>,
    outputs: Outputs,
    #[serde(skip_serializing_if = "Option::is_none")]
    run_error: Option<&'a str>,
    /// Only with `--save-step`.
    #[serde(skip_serializing_if = "Map::is_empty")]
    step_files: Map<String, Value>,
}

/// Did anybody get it?
fn print(report: &impl Serialize) -> bool {
    super::print(&serde_json::to_string(report).expect("a report has only text keys"))
}

fn load_warnings(workflow: &Workflow) -> Vec<String> {
    workflow.warnings().iter().map(ToString::to_string).collect()
}

pub fn load(path: &str) -> ExitCode {
    let workflow = match Workflow::load(path) {
        Ok(workflow) => workflow,
        Err(error) => {
            print_load_error(&error);
            return ExitCode::FAILURE;
        }
    };
    let load_warnings = load_warnings(&workflow);
    let nodes = &workflow.graph().nodes;
    let mut types: Vec<&str> = nodes.iter().map(|node| node.ty.as_str()).collect();
    types.sort_unstable();
    print(&LoadReport { load_only: LoadOnly { n_warnings: load_warnings.len(), node_count: nodes.len(), types }, load_warnings });
    ExitCode::SUCCESS
}

/// This report names the problem only: the caller knows the file.
fn print_load_error(error: &NanoodleError) {
    let why = error.message.split_once(" is not valid JSON — ").filter(|_| error.code == Some(ErrorCode::InvalidJson));
    let load_error = why.map_or_else(|| error.message.clone(), |(_, why)| format!("invalid JSON: {why}"));
    print(&LoadError { load_error: &load_error });
}

/// A run that never started. Without a workflow, loading it failed.
pub fn print_refused(error: &NanoodleError, workflow: Option<&Workflow>) {
    match workflow {
        None => print_load_error(error),
        Some(workflow) => {
            print(&RunReport { load_warnings: load_warnings(workflow), run_error: Some(&error.message), ..RunReport::default() });
        }
    }
}

pub fn print_run(workflow: &Workflow, result: &RunResult, saved: Saved, error: Option<&NanoodleError>) -> bool {
    let graph = workflow.graph();
    // Output keys include display names. A final step could be named after an
    // intermediate step's ID, so also check the wires.
    let connected: HashSet<_> = graph.links.iter().map(|link| link.from_node.as_str()).collect();
    let mut report = RunReport {
        cost: Some(result.cost_usd),
        errors: result.errors.iter().map(ToString::to_string)
            .chain(saved.errors.iter().map(|e| format!("node {}: {}", e.node_id, e.message))).collect(),
        load_warnings: load_warnings(workflow),
        outputs: result.outputs.clone(),
        run_error: error.map(|error| error.message.as_str()),
        step_files: saved.step_files,
        ..RunReport::default()
    };
    for node in &graph.nodes {
        let record = &result.nodes[&node.id];
        report.nodes.insert(&node.id, NodeReport {
            error: record.error.as_deref(), lost_urls: &record.unfetched, salvaged: &record.salvaged, status: record.status.as_str(),
        });
        if !connected.contains(node.id.as_str()) && result.outputs.contains_key(&node.id) {
            let beside: BTreeMap<_, _> = step_results(node, record).into_iter().skip(1).map(|found| (found.port, found.value)).collect();
            if !beside.is_empty() {
                report.extra_outputs.insert(&node.id, beside);
            }
        }
    }
    print(&report)
}
