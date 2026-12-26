//! `inspect`: what a workflow takes and gives, as text for people or with
//! `--json` for programs.

use super::args::Options;
use super::load::load_workflow;
use super::report;
use nanoodle::{Input, Kind, MediaRef, PaidParts, Workflow};
use serde_json::Value;
use std::process::ExitCode;

pub fn inspect(options: &Options) -> ExitCode {
    match load_workflow(options, PaidParts::default()) {
        Ok(workflow) => {
            if options.json {
                report::print(&report::inspect_report(&workflow));
            } else {
                super::print(&describe(&workflow));
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            super::note(&format!("error: {error}"));
            if options.json {
                report::print(&report::failed_inspect_report(&error));
            }
            ExitCode::FAILURE
        }
    }
}

fn describe(workflow: &Workflow) -> String {
    let mut lines = Vec::new();
    let mut section = |title: &str, rows: Vec<String>| {
        lines.push(format!("{title}:"));
        if rows.is_empty() {
            lines.push("  (none)".into());
        }
        lines.extend(rows.into_iter().map(|row| format!("  {}", row.trim_end())));
    };
    section("Inputs", workflow.inputs().iter().map(|input| {
        let name = format!("\"{}\"", input.key);
        let address = format!("{}.{}", input.node_id, input.field);
        format!("{name:<26} {address:<16} {:<9} {}", input.kind.as_str(), input_notes(input))
    }).collect());
    section("Outputs", workflow.outputs().iter().map(|output| {
        let name = format!("\"{}\"", output.key);
        let ports: Vec<_> = output.ports.iter().map(|port| format!("{}:{}", port.name, port.kind.as_str())).collect();
        format!("{name:<26} {:<16} {} → {}", output.node_id, output.node_type, ports.join(", "))
    }).collect());
    section("Settings", workflow.settings().iter().map(|setting| {
        let current = setting.default.as_ref().filter(|value| !value.is_null() && **value != "");
        let notes = [
            current.map(|value| format!("current: {value}")),
            (!setting.options.is_empty())
                .then(|| format!("{}: {}", if setting.open { "suggested" } else { "options" }, setting.options.join(" | "))),
            setting.locked.then(|| "locked".to_owned()),
        ];
        format!("{:<26} {:<9} {}", setting.key, setting.kind.as_str(), join(notes))
    }).collect());
    section("Nodes", workflow.graph().nodes.iter().map(|node| {
        let name = node.name.as_ref().filter(|name| !name.is_empty()).map(|name| format!("\"{name}\"")).unwrap_or_default();
        format!("{:<5} {:<13} {name}", node.id, node.ty)
    }).collect());
    lines.extend(workflow.warnings().iter().map(|warning| format!("warning: {warning}")));
    lines.join("\n")
}

fn join(notes: impl IntoIterator<Item = Option<String>>) -> String {
    notes.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

fn input_notes(input: &Input) -> String {
    let media = input.kind.is_media();
    let default = input.default.as_ref().map(|value| if media { media_note(value, input.kind.as_str()) } else { format!("default: {value}") });
    let missing = media && default.is_none();
    join([
        Some(if input.optional { "optional" } else { "required" }.to_owned()),
        default,
        (input.kind == Kind::Choice && !input.options.is_empty()).then(|| format!("options: {}", input.options.join(" | "))),
        missing.then(|| format!("supply: --input \"{}=@file\"", input.key)),
    ])
}

/// A stored file can be megabytes of base64, so say only what it is.
fn media_note(value: &Value, kind: &str) -> String {
    let Some(text) = value.as_str() else { return "prefilled: a Texture maker picture, drawn when the step runs".into() };
    match MediaRef::new(text).filter(|media| !media.is_hosted()) {
        Some(media) if text.len() >= 1 << 20 => format!("prefilled: inline {} ({:.1} MB)", media.mime().unwrap_or(kind), text.len() as f64 / 1_048_576.0),
        Some(media) => format!("prefilled: inline {} ({} KB)", media.mime().unwrap_or(kind), ((text.len() + 512) / 1024).max(1)),
        None if text.chars().count() > 60 => format!("prefilled: {}…", text.chars().take(57).collect::<String>()),
        None => format!("prefilled: {text}"),
    }
}
