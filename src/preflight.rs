//! Everything that can be settled before a run sends its first request: the
//! graph's shape, every name and value the caller gave, and whether a step is
//! already certain to fail.

use crate::branches::BranchPlan;
use crate::graph::{is_field_wire, wire_issue, Wiring};
use crate::io::{derive_settings, input_entries, input_value, setting_value, InputEntry, InputNames, SettingNames};
use crate::media::MEDIA_INLINE_MAX;
use crate::requirements::{check_requirements, normal_field, Given};
use crate::spec::{Kind, Runs};
use crate::values::{is_blank, number};
use crate::wires::{conditional_nodes, foreign_nodes, static_competing_wires};
use crate::{local_media, render3d, Ctx, ErrorCode, Graph, NanoodleError, Node, Result};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// What the caller supplies for one run.
pub(crate) struct Supplied {
    pub inputs: Vec<(String, Value)>,
    pub settings: Vec<(String, Value)>,
    /// Fill the inputs nobody supplied with their defaults.
    pub defaults: bool,
}

/// A graph that is ready to run. Nodes are known by their position in it.
pub(crate) struct Plan<'g> {
    pub graph: &'g Graph,
    pub wiring: Wiring<'g>,
    pub order: Vec<usize>,
    pub branches: BranchPlan,
    /// Each node with the fields it runs with. Borrowed unless one changed,
    /// because a stored picture can be large.
    pub nodes: Vec<Cow<'g, Node>>,
    /// Which nodes put out what a custom endpoint wrote.
    pub foreign: Vec<bool>,
}

/// New values for some fields of a node. None removes the field.
pub(crate) type Changes = HashMap<String, Option<Value>>;

/// The node with those fields. Fields that change are not copied first.
pub(crate) fn with_changes<'n>(node: &'n Node, changes: Changes) -> Cow<'n, Node> {
    if changes.is_empty() {
        return Cow::Borrowed(node);
    }
    let kept = node.fields.iter().filter(|(field, _)| !changes.contains_key(*field)).map(|(field, value)| (field.clone(), value.clone()));
    let mut fields: serde_json::Map<String, Value> = kept.collect();
    fields.extend(changes.into_iter().filter_map(|(field, value)| Some((field, value?))));
    Cow::Owned(Node { fields, id: node.id.clone(), ty: node.ty.clone(), name: node.name.clone(), unknown: node.unknown })
}

/// A step's own time limit. None or zero is no limit.
pub(crate) fn step_limit(node: &Node) -> Result<Option<Duration>> {
    const MAX_MS: f64 = 2_147_483_647.0;
    let limit = match node.fields.get("timeoutMs") {
        None | Some(Value::Null | Value::Bool(false)) => Some(0.0),
        value if is_blank(value) => Some(0.0),
        // Text such as "1e-400" is not zero, but rounds to it.
        Some(Value::String(text)) if text.split(['e', 'E']).next().unwrap_or_default().contains(|c| ('1'..='9').contains(&c)) => {
            number(&Value::from(text.as_str())).filter(|ms| *ms != 0.0)
        }
        Some(value) => number(value),
    };
    match limit.filter(|ms| (0.0..=MAX_MS).contains(ms)) {
        Some(0.0) => Ok(None),
        Some(ms) => Ok(Some(Duration::from_secs_f64(ms / 1000.0))),
        None => Err(NanoodleError::with_code(
            ErrorCode::InvalidTimeout, format!("timeoutMs expects milliseconds between 0 and {MAX_MS}"),
        ).at_node(&node.id)),
    }
}

/// Check everything, then return what the engine needs.
pub(crate) fn plan<'g>(graph: &'g Graph, ctx: &Ctx, supplied: Supplied) -> Result<Plan<'g>> {
    check_nodes(graph)?;
    let wiring = Wiring::new(graph);
    if let Some(issue) = graph.links.iter().find_map(|link| wire_issue(graph, &wiring, link)) {
        return Err(issue);
    }

    // Resolve every name before anything else, so that a typo is the error.
    let catalog = ctx.catalog.as_ref();
    let mut entries = input_entries(graph, catalog);
    let inputs = resolve_inputs(graph, catalog, &mut entries, supplied.inputs)?;
    let settings = resolve_settings(graph, &wiring, supplied.settings)?;

    let order = wiring.order(graph)?;
    let branches = BranchPlan::new(graph, &wiring, &order)?;
    let mut changes: Vec<Changes> = vec![Changes::new(); graph.nodes.len()];
    for (node, field, value) in settings {
        changes[node].insert(field, value);
    }
    let conditional = {
        let field = |node: usize, field: &str| field_of(graph, &changes, node, field);
        if let Some(issue) = static_competing_wires(graph, &wiring, &order, &branches, &field).into_iter().next() {
            return Err(issue);
        }
        conditional_nodes(graph, &wiring, &order, &branches, &field)
    };

    let has_network = graph.nodes.iter().any(|node| node.spec().is_some_and(|spec| spec.runs == Runs::Network));
    let mut explicit = HashSet::new();
    for (index, value) in inputs {
        let entry = &entries[index];
        let value = input_value(entry, value)?;
        if has_network && !is_trimmed_audio(graph, &wiring, entry) {
            check_inline_size(entry, &value)?;
        }
        changes[entry.node].insert(entry.field.to_owned(), Some(value));
        explicit.insert(index);
    }

    let pending: Vec<Vec<&str>> = graph.nodes.iter().zip(&wiring.inbound).map(|(node, inbound)| {
        inbound.iter().map(|&link| &graph.links[link]).filter(|link| is_field_wire(node, link)).map(|link| link.to_port.as_str()).collect()
    }).collect();
    for (index, node) in graph.nodes.iter().enumerate() {
        for (field, is_number) in node.spec().into_iter().flat_map(|spec| spec.scalar_fields()) {
            // A wired field's value is decided upstream.
            if pending[index].contains(&field) {
                continue;
            }
            let normal = match field_of(graph, &changes, index, field) {
                Some(value) => normal_field(&node.id, field, is_number, value)?,
                None => None,
            };
            if let Some(value) = normal {
                changes[index].insert(field.to_owned(), value);
            }
        }
    }
    fill_inputs(graph, &mut changes, &pending, entries, &explicit, supplied.defaults)?;

    let nodes: Vec<Cow<Node>> = graph.nodes.iter().zip(changes).map(|(node, changes)| with_changes(node, changes)).collect();
    for (node, pending) in nodes.iter().zip(&pending) {
        if !pending.contains(&"timeoutMs") {
            step_limit(node)?;
        }
    }
    check_certain_steps(graph, &wiring, &nodes, &pending, &conditional, catalog)?;
    if has_network && ctx.api_key.trim().is_empty() {
        return Err(NanoodleError::with_code(
            ErrorCode::NoKey, "no API key — pass one or set NANOGPT_API_KEY (this workflow calls the NanoGPT API)",
        ));
    }
    let foreign = foreign_nodes(graph, &wiring, &order);
    Ok(Plan { graph, wiring, order, branches, nodes, foreign })
}

fn field_of<'a>(graph: &'a Graph, changes: &'a [Changes], node: usize, field: &str) -> Option<&'a Value> {
    match changes[node].get(field) {
        Some(changed) => changed.as_ref(),
        None => graph.nodes[node].fields.get(field),
    }
}

/// A program can edit a graph after it was loaded.
fn check_nodes(graph: &Graph) -> Result<()> {
    let mut seen = HashSet::with_capacity(graph.nodes.len());
    for (index, node) in graph.nodes.iter().enumerate() {
        if node.id.trim().is_empty() {
            return Err(NanoodleError::with_code(ErrorCode::InvalidNodeRecord, format!("node at position {} has no id", index + 1)));
        }
        if !seen.insert(node.id.as_str()) {
            return Err(NanoodleError::with_code(ErrorCode::InvalidGraph, format!(
                "duplicate node id \"{}\" — every node must have a unique id", node.id
            )));
        }
        if node.unknown || node.spec().is_none() {
            return Err(NanoodleError::with_code(ErrorCode::UnknownNodeType, format!(
                "node {}: unknown node type '{}' — this graph needs a newer nanoodle library", node.id, node.ty
            )));
        }
    }
    Ok(())
}

fn resolve_inputs<'g>(
    graph: &'g Graph,
    catalog: Option<&Value>,
    entries: &mut Vec<InputEntry<'g>>,
    supplied: Vec<(String, Value)>,
) -> Result<Vec<(usize, Value)>> {
    if supplied.is_empty() {
        return Ok(Vec::new());
    }
    let mut unlisted = Vec::new();
    let mut resolved = Vec::with_capacity(supplied.len());
    {
        let names = InputNames::new(graph, entries);
        for (name, value) in supplied {
            let index = match names.unlisted_image(&name, catalog) {
                Some(node) => {
                    unlisted.push(InputEntry {
                        node, field: "image", key: name, label: "Image", kind: Kind::Image, optional: true, default: None, options: Vec::new(),
                    });
                    entries.len() + unlisted.len() - 1
                }
                None => names.find(&name)?,
            };
            resolved.push((index, value));
        }
    }
    entries.extend(unlisted);
    Ok(resolved)
}

/// Checked now: a step ignores a number it cannot parse, so a typo would
/// otherwise run, and bill, with the graph's own value.
fn resolve_settings(graph: &Graph, wiring: &Wiring, supplied: Vec<(String, Value)>) -> Result<Vec<(usize, String, Option<Value>)>> {
    if supplied.is_empty() {
        return Ok(Vec::new());
    }
    let settings = derive_settings(graph);
    let names = SettingNames::new(graph, wiring, &settings);
    let (mut resolved, mut problems) = (Vec::new(), Vec::new());
    for (name, value) in supplied {
        let setting = &settings[names.find(&name)?];
        let node = wiring.by_id[setting.node_id.as_str()];
        if setting.locked {
            return Err(NanoodleError::with_code(ErrorCode::Locked, format!(
                "setting \"{name}\" targets locked node {} ({}) — a locked node always runs with its stored fields, so settings can't override {}",
                setting.node_id, setting.title, setting.key
            )));
        }
        match setting_value(setting, &value, graph.nodes[node].fields.get(&setting.field)) {
            Ok(value) => resolved.push((node, setting.field.clone(), Some(value).filter(|value| !value.is_null()))),
            Err(problem) => problems.push(problem),
        }
    }
    match problems.as_slice() {
        [] => Ok(resolved),
        [problem] => Err(NanoodleError::with_code(ErrorCode::InvalidSetting, problem.as_str())),
        several => Err(NanoodleError::with_code(ErrorCode::InvalidSetting, format!(
            "{} settings are invalid — {}", several.len(), several.join("; ")
        ))),
    }
}

/// Fill inputs with their defaults and refuse a required one that is empty.
fn fill_inputs(
    graph: &Graph,
    changes: &mut [Changes],
    pending: &[Vec<&str>],
    entries: Vec<InputEntry>,
    explicit: &HashSet<usize>,
    defaults: bool,
) -> Result<()> {
    for (index, entry) in entries.into_iter().enumerate() {
        if !is_blank(field_of(graph, changes, entry.node, entry.field)) {
            continue;
        }
        // An empty value given on purpose clears an optional input, such as
        // a system prompt.
        if entry.optional && (explicit.contains(&index) || !defaults) {
            continue;
        }
        match entry.default.filter(|default| defaults && **default != "") {
            Some(default) => {
                changes[entry.node].insert(entry.field.to_owned(), Some(default.into_owned()));
            }
            None if entry.optional => {}
            // The options to pick from arrive on a wire.
            None if entry.kind == Kind::Choice && pending[entry.node].contains(&"options") => {}
            None => {
                let node = &graph.nodes[entry.node].id;
                let message = format!("missing required input \"{}\" ({node}.{})", entry.key, entry.field);
                return Err(NanoodleError { node_id: Some(node.clone()), ..NanoodleError::with_code(ErrorCode::MissingInput, message) });
            }
        }
    }
    Ok(())
}

/// Does this clip only feed Trim steps? Then just the trimmed sound can
/// reach a request.
fn is_trimmed_audio(graph: &Graph, wiring: &Wiring, entry: &InputEntry) -> bool {
    let uses = &wiring.outbound[entry.node];
    graph.nodes[entry.node].ty == "aupload" && !uses.is_empty() && uses.iter().all(|&link| {
        let link = &graph.links[link];
        link.to_port == "audio" && graph.nodes[wiring.target(link)].ty == "trim"
    })
}

/// Pictures may shrink before they are sent, and a 3D file can stay local.
fn check_inline_size(entry: &InputEntry, value: &Value) -> Result<()> {
    let inline = value.as_str().filter(|url| crate::values::has_prefix(url, "data:"));
    if matches!(entry.kind, Kind::Audio | Kind::Video) && inline.is_some_and(|url| url.len() > MEDIA_INLINE_MAX) {
        return Err(NanoodleError::with_code(ErrorCode::BodyTooLarge, format!(
            "input \"{}\": media is too large to send inline (~4 MB max). nanoodle sends media as base64 in the request body (NanoGPT has no upload endpoint) — use a smaller file.",
            entry.key
        )));
    }
    Ok(())
}

/// The programs that a step cannot do without.
fn programs(node: &Node) -> &'static [&'static str] {
    match node.ty.as_str() {
        "vframes" => &["ffmpeg", "ffprobe"],
        "soundtrack" | "extractaudio" => &["ffmpeg"],
        "combine" if local_media::trims_seams(node) => &["ffmpeg", "ffprobe"],
        _ => &[],
    }
}

/// A step that is sure to run and whose failure is sure to fail the run
/// often fails only after earlier steps have billed. Find it first. A step
/// that a Decide can switch off, or that skips its own failure, is checked
/// when it runs.
fn check_certain_steps(
    graph: &Graph,
    wiring: &Wiring,
    nodes: &[Cow<Node>],
    pending: &[Vec<&str>],
    conditional: &[bool],
    catalog: Option<&Value>,
) -> Result<()> {
    let certain = || nodes.iter().enumerate().filter(|(index, node)| !conditional[*index] && !skips_failure(node));
    for (index, node) in certain() {
        // Data ports count as filled: only the run can tell what they carry.
        let ports: Vec<_> = wiring.inbound[index].iter().map(|&link| &graph.links[link])
            .filter(|link| !is_field_wire(node, link)).map(|link| (link.to_port.as_str(), true)).collect();
        // One port with several suppliers still counts once.
        let ports: Vec<_> = ports.into_iter().collect::<HashMap<_, _>>().into_iter().collect();
        check_requirements(node, &Given { ports: &ports, pending: &pending[index], catalog }).map_err(|e| e.at_node(&node.id))?;
    }
    let mut found = HashSet::new();
    for (index, node) in certain() {
        // A wire can still turn off what needs the program.
        let needed: &[&str] = if pending[index].contains(&"dedup") { &[] } else { programs(node) };
        for program in needed {
            if found.insert(*program) {
                local_media::missing_program(program).map_or(Ok(()), |e| Err(e.at_node(&node.id)))?;
            }
        }
        if node.ty == "render3d" && found.insert("chromium") {
            render3d::missing_chromium().map_or(Ok(()), |e| Err(e.at_node(&node.id)))?;
        }
    }
    Ok(())
}

/// The author chose to go on without this step when it fails.
pub(crate) fn skips_failure(node: &Node) -> bool {
    node.fields.get("onError").and_then(Value::as_str) == Some("skip")
}
