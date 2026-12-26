//! The JSON reports that the JavaScript, Python and Rust command lines
//! share: the same keys whether a run finished, failed or never started.

use super::save::Saved;
use nanoodle::{ErrorCode, NanoodleError, Node, NodeRecord, RunResult, Setting, Warning, Workflow};
use serde_json::{json, Map, Value};

const CONTRACT: u32 = 1;

/// Did anybody get it?
pub fn print(report: &Value) -> bool {
    super::print(&serde_json::to_string_pretty(report).expect("a report has only text keys"))
}

fn code_name(code: Option<ErrorCode>) -> &'static str {
    code.map_or("error", ErrorCode::as_str)
}

/// A number, written without `.0` when it is whole.
fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 1e15 { json!(value as i64) } else { json!(value) }
}

fn run_error(error: &NanoodleError) -> Value {
    json!({ "code": code_name(error.code), "message": error.message })
}

fn warnings<'a>(warnings: impl Iterator<Item = &'a Warning>) -> Value {
    warnings.map(|warning| {
        let mut entry = json!({ "code": warning.code.map_or("graph", ErrorCode::as_str), "message": warning.message });
        if let Some(id) = &warning.node_id {
            entry["nodeId"] = json!(id);
        }
        if let Some(url) = &warning.url {
            entry["url"] = json!(url);
        }
        entry
    }).collect()
}

fn node_entry(node: &Node, record: &NodeRecord) -> Value {
    let mut entry = json!({
        "status": record.status.as_str(), "ms": record.ms, "costUsd": record.cost.map(number),
        "error": record.error, "runId": record.run_id,
    });
    if let Some(reason) = record.skip_reason {
        entry["skipReason"] = json!(reason.as_str());
    }
    if let Some(gate) = &record.gate {
        entry["gate"] = json!({ "yes": gate.yes, "message": gate.message });
    }
    if let Some(gate) = &record.gated_by {
        entry["gatedBy"] = json!(gate);
    }
    if let Some(thinking) = record.out.get("thinking").filter(|_| node.ty == "llm") {
        entry["thinking"] = thinking.clone();
    }
    entry
}

/// The report of a run that started. `kept`: what is left for the next one.
/// `error` is what made it fail.
pub fn run_report(workflow: &Workflow, result: &RunResult, saved: Saved, kept: Option<&Warning>, error: Option<&NanoodleError>) -> Value {
    let mut report = json!({ "contract": CONTRACT, "outputs": saved.outputs });
    for (key, files) in [("extraOutputs", saved.extra_outputs), ("frameFiles", saved.frame_files), ("stepFiles", saved.step_files)] {
        if !files.is_empty() {
            report[key] = files.into();
        }
    }
    report["costUsd"] = number(result.cost_usd);
    report["costExact"] = json!(result.cost_exact);
    report["remainingBalance"] = json!(result.remaining_balance.map(number));
    report["errors"] = result.errors.iter()
        .map(|e| {
            let mut entry = json!({ "nodeId": e.node_id, "name": e.name, "code": code_name(e.code), "message": e.message });
            // Not in the message, which ends up in logs: a link can be signed.
            if let Some(url) = &e.url {
                entry["url"] = json!(url);
            }
            entry
        })
        .chain(saved.errors.into_iter().map(|e| {
            let mut entry = json!({ "nodeId": e.node_id, "name": e.name, "code": code_name(Some(ErrorCode::OutputSaveFailed)), "message": e.message });
            let (key, value) = e.unsaved;
            entry[key] = value.into();
            entry
        })).collect();
    report["gated"] = result.gated.iter()
        .map(|g| json!({ "nodeId": g.node_id, "name": g.name, "yes": g.yes, "message": g.message, "skipped": g.skipped })).collect();
    report["promptTrims"] = result.prompt_trims.iter()
        .map(|t| json!({ "nodeId": t.node_id, "name": t.name, "from": t.from, "to": t.to, "cap": t.cap })).collect();
    // This executor pays with an API key only.
    report["payments"] = json!([]);
    report["warnings"] = warnings(workflow.warnings().iter().chain(kept).chain(&result.warnings));
    report["runError"] = json!(error.map(run_error));
    let nodes: Map<String, Value> = workflow.graph().nodes.iter()
        .filter_map(|node| Some((node.id.clone(), node_entry(node, result.nodes.get(&node.id)?)))).collect();
    report["nodes"] = nodes.into();
    report
}

/// The report of a run that was refused before it began: nothing was sent
/// and nothing was billed.
pub fn refused_report(error: &NanoodleError, workflow: Option<&Workflow>) -> Value {
    let blamed = workflow.zip(error.node_id.as_ref())
        .and_then(|(workflow, id)| workflow.graph().nodes.iter().find(|node| node.id == *id));
    json!({
        "contract": CONTRACT, "outputs": {}, "costUsd": 0, "costExact": true, "remainingBalance": null,
        "errors": [{
            "nodeId": error.node_id, "name": blamed.map(|node| node.display_name()),
            "code": code_name(error.code), "message": error.message,
        }],
        "gated": [], "promptTrims": [], "payments": [],
        "warnings": warnings(workflow.iter().flat_map(|workflow| workflow.warnings())),
        "runError": run_error(error), "nodes": {},
    })
}

pub fn inspect_report(workflow: &Workflow) -> Value {
    let inputs: Value = workflow.inputs().into_iter().map(|input| {
        let mut entry = json!({ "key": input.key, "nodeId": input.node_id, "field": input.field, "kind": input.kind.as_str(), "label": input.label });
        entry["optional"] = json!(input.optional);
        if let Some(default) = input.default {
            entry["def"] = default;
        }
        if input.kind == nanoodle::Kind::Choice {
            entry["options"] = json!(input.options);
        }
        entry["title"] = json!(input.title);
        entry
    }).collect();
    let outputs: Value = workflow.outputs().into_iter().map(|output| {
        let ports: Value = output.ports.iter().map(|port| json!({ "name": port.name, "type": port.kind.as_str() })).collect();
        json!({ "key": output.key, "nodeId": output.node_id, "type": output.node_type, "ports": ports })
    }).collect();
    let nodes: Value = workflow.graph().nodes.iter().map(|node| json!({ "id": node.id, "type": node.ty, "name": node.name })).collect();
    json!({
        "contract": CONTRACT, "inputs": inputs, "outputs": outputs,
        "settings": workflow.settings().into_iter().map(setting_entry).collect::<Value>(),
        "nodes": nodes, "warnings": warnings(workflow.warnings().iter()),
    })
}

fn setting_entry(setting: Setting) -> Value {
    let mut entry = json!({ "key": setting.key, "nodeId": setting.node_id, "field": setting.field, "kind": setting.kind.as_str(), "label": setting.label });
    if let Some(default) = setting.default {
        entry["def"] = default;
    }
    if !setting.options.is_empty() {
        entry["options"] = json!(setting.options);
    }
    if setting.open {
        entry["open"] = json!(true);
    }
    for (key, limit) in [("min", setting.min), ("max", setting.max)] {
        if let Some(limit) = limit {
            entry[key] = number(limit);
        }
    }
    if let Some((field, value)) = setting.when {
        entry["when"] = json!([field, value]);
    }
    entry["title"] = json!(setting.title);
    if setting.locked {
        entry["locked"] = json!(true);
    }
    entry
}

/// The same keys when the graph could not be read.
pub fn failed_inspect_report(error: &NanoodleError) -> Value {
    json!({
        "contract": CONTRACT, "inputs": [], "outputs": [], "settings": [], "nodes": [], "warnings": [], "runError": run_error(error),
    })
}
