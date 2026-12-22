//! The saved graph: loading, checking its wires, and ordering its steps.

use crate::branches::BranchPlan;
use crate::spec::{current_type, frame_index, is_never_wired, node_spec, NodeSpec, MAX_FRAMES};
use crate::values::{has_prefix, is_true, number_text, value_text};
use crate::wires::static_competing_wires;
use crate::{ErrorCode, NanoodleError, Result};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt;

/// One step of a graph.
#[derive(Debug, Clone)]
pub struct Node {
    /// Unique in the graph.
    pub id: String,
    /// The type, such as `llm`. An old name is replaced when a graph loads.
    pub ty: String,
    /// The name its author gave it.
    pub name: Option<String>,
    /// The stored settings and inputs.
    pub fields: Map<String, Value>,
    /// This version does not know the step's type, so a run is refused.
    pub unknown: bool,
}

impl Node {
    /// The author's own name for the node, trimmed, if it has one.
    pub(crate) fn own_name(&self) -> Option<&str> {
        self.name.as_deref().map(str::trim).filter(|name| !name.is_empty())
    }

    /// The author's name for the step, or the title of its type.
    pub fn display_name(&self) -> String {
        self.own_name()
            .or_else(|| self.spec().map(|spec| spec.title))
            .unwrap_or(&self.ty)
            .to_owned()
    }

    /// A field as text, when it holds text, a number or a flag.
    pub fn field_str(&self, key: &str) -> Option<String> {
        scalar_text(self.fields.get(key))
    }

    /// The author marked the step's inputs as skippable.
    pub fn optional(&self) -> bool {
        is_true(self.fields.get("optional"))
    }

    /// The author fixed the step's fields, so it offers no inputs.
    pub(crate) fn locked(&self) -> bool {
        is_true(self.fields.get("locked"))
    }

    pub(crate) fn spec(&self) -> Option<&'static NodeSpec> {
        node_spec(&self.ty)
    }

    /// A Decide that sends the run down its Yes or its No wires.
    pub(crate) fn is_branch_decider(&self) -> bool {
        self.ty == "decide" && self.fields.get("branch") == Some(&Value::Bool(true))
    }
}

pub(crate) fn scalar_text(v: Option<&Value>) -> Option<String> {
    match v {
        Some(v @ (Value::String(_) | Value::Number(_) | Value::Bool(_))) => Some(value_text(v)),
        _ => None,
    }
}

/// A wire. An empty node id stands for an end the file left out.
#[derive(Debug, Clone)]
pub struct Link {
    /// The id of the step it leaves.
    pub from_node: String,
    /// The output it leaves from.
    pub from_port: String,
    /// The id of the step it arrives at.
    pub to_node: String,
    /// The input or field it supplies.
    pub to_port: String,
}

impl fmt::Display for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let end = |id: &str| if id.is_empty() { "(missing)".to_owned() } else { id.to_owned() };
        write!(f, "wire {}.{} → {}.{}", end(&self.from_node), self.from_port, end(&self.to_node), self.to_port)
    }
}

/// Something its author should look at: about a graph that still loaded, so
/// that it can be inspected and repaired, or about a run that went ahead.
#[derive(Debug, Clone, PartialEq)]
pub struct Warning {
    /// What to look at.
    pub message: String,
    /// The kind of problem, when it is known.
    pub code: Option<ErrorCode>,
    /// The step it is about, when it is about one.
    pub node_id: Option<String>,
}

impl Warning {
    pub(crate) fn new(code: ErrorCode, message: impl Into<String>, node_id: Option<&str>) -> Self {
        Warning { message: message.into(), code: Some(code), node_id: node_id.map(str::to_owned) }
    }
}

impl From<NanoodleError> for Warning {
    fn from(e: NanoodleError) -> Self {
        Warning { message: e.message, code: e.code, node_id: e.node_id }
    }
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

/// Lets a warning be compared with its message.
impl PartialEq<&str> for Warning {
    fn eq(&self, other: &&str) -> bool {
        self.message == *other
    }
}

/// A loaded graph. The fields are public: a program can build or edit one,
/// and every run checks it again.
#[derive(Debug, Clone)]
pub struct Graph {
    /// The steps, in file order.
    pub nodes: Vec<Node>,
    /// The wires.
    pub links: Vec<Link>,
    /// What the loader noticed.
    pub warnings: Vec<Warning>,
}

/// Is a wire landing on `port` a data input of `node`, rather than a field override?
pub fn is_input_port(node: &Node, port: &str) -> bool {
    node.spec().is_some_and(|spec| spec.is_input_port(port))
}

/// Does this wire set a field of its target, rather than supply one of its data inputs?
pub(crate) fn is_field_wire(target: &Node, link: &Link) -> bool {
    // The editor uses one name for a mesh input and the model picker. A text
    // or Choice wire picks the model; a 3D output supplies the mesh.
    !is_input_port(target, &link.to_port)
        || (target.ty == "model3d" && link.to_port == "model" && link.from_port == "text")
}

/// The first thing wrong with a wire. Loading reports it, running refuses it.
pub(crate) fn wire_issue(graph: &Graph, wiring: &Wiring, link: &Link) -> Option<NanoodleError> {
    let node = |id: &str| wiring.by_id.get(id).map(|&index| &graph.nodes[index]);
    let issue = |code, message| Some(NanoodleError::with_code(code, message));
    let Some(source) = node(&link.from_node) else {
        return issue(ErrorCode::MissingWireNode, format!("{link} references missing source node \"{}\"", link.from_node));
    };
    let Some(target) = node(&link.to_node) else {
        return issue(ErrorCode::MissingWireNode, format!("{link} references missing target node \"{}\"", link.to_node));
    };
    if source.spec().is_some_and(|spec| !spec.emits(&link.from_port)) {
        return issue(ErrorCode::InvalidSourcePort, format!(
            "{link} uses undeclared source port \"{}\" on {}", link.from_port, source.display_name()
        ));
    }
    if is_never_wired(&link.to_port) {
        return issue(ErrorCode::UnsupportedTargetPort, format!(
            "{link} sets \"{}\" on {}, which takes no wire", link.to_port, target.display_name()
        ));
    }
    let spec = target.spec()?;
    if !spec.accepts_wire(&link.to_port) {
        return issue(ErrorCode::InvalidTargetPort, format!(
            "{link} uses undeclared target port \"{}\" on {}", link.to_port, target.display_name()
        ));
    }
    if spec.is_unsupported_input(&link.to_port) {
        return issue(ErrorCode::UnsupportedTargetPort, format!(
            "{link} uses unsupported {} input \"{}\" in the Rust executor", spec.title, link.to_port
        ));
    }
    None
}

/// Where each wire goes, by position in `Graph::nodes` and `Graph::links`.
/// Built once, so that no step has to search the whole graph for its wires.
/// Wires with a missing end are left out.
pub(crate) struct Wiring<'g> {
    pub by_id: HashMap<&'g str, usize>,
    pub inbound: Vec<Vec<usize>>,
    pub outbound: Vec<Vec<usize>>,
}

impl<'g> Wiring<'g> {
    pub fn new(graph: &'g Graph) -> Self {
        let by_id: HashMap<_, _> = graph.nodes.iter().enumerate()
            .filter(|(_, node)| !node.id.is_empty())
            .map(|(index, node)| (node.id.as_str(), index)).collect();
        let mut inbound = vec![Vec::new(); graph.nodes.len()];
        let mut outbound = vec![Vec::new(); graph.nodes.len()];
        for (index, link) in graph.links.iter().enumerate() {
            if let (Some(&from), Some(&to)) = (by_id.get(link.from_node.as_str()), by_id.get(link.to_node.as_str())) {
                outbound[from].push(index);
                inbound[to].push(index);
            }
        }
        Wiring { by_id, inbound, outbound }
    }

    pub fn source(&self, link: &Link) -> usize {
        self.by_id[link.from_node.as_str()]
    }

    pub fn target(&self, link: &Link) -> usize {
        self.by_id[link.to_node.as_str()]
    }

    /// Outgoing frame wires set a minimum on how many stills a step makes.
    pub fn frame_floor(&self, graph: &Graph, node: usize) -> i64 {
        self.outbound[node].iter().filter_map(|&link| frame_index(&graph.links[link].from_port)).max().unwrap_or(1).min(MAX_FRAMES)
    }

    /// Kahn's topological sort. Graph order breaks ties.
    pub fn order(&self, graph: &Graph) -> Result<Vec<usize>> {
        let mut waiting: Vec<usize> = self.inbound.iter().map(Vec::len).collect();
        let mut order: Vec<usize> = (0..waiting.len()).filter(|&node| waiting[node] == 0).collect();
        let mut next = 0;
        while let Some(&node) = order.get(next) {
            next += 1;
            for &link in &self.outbound[node] {
                let target = self.target(&graph.links[link]);
                waiting[target] -= 1;
                if waiting[target] == 0 {
                    order.push(target);
                }
            }
        }
        if order.len() == graph.nodes.len() {
            return Ok(order);
        }
        let cyclic: Vec<_> = graph.nodes.iter().zip(&waiting).filter(|(_, &left)| left > 0)
            .map(|(node, _)| format!("{} ({})", node.display_name(), node.id)).collect();
        Err(NanoodleError::with_code(ErrorCode::Cycle, format!("workflow has a cycle involving: {}", cyclic.join(", "))))
    }
}

/// The node ids in the order their steps can run. Fails when the wires form a loop.
pub fn topo_sort(graph: &Graph) -> Result<Vec<String>> {
    let order = Wiring::new(graph).order(graph)?;
    Ok(order.into_iter().map(|node| graph.nodes[node].id.clone()).collect())
}

/// Turn parsed graph JSON into a graph that can run. Old type and port names
/// become the current ones. What can be repaired is kept with a warning; what
/// has no clear meaning is an error.
///
/// ```
/// let graph = nanoodle::materialize(&serde_json::json!({
///     "nodes": [{"id": "hello", "type": "text", "fields": {"text": "Hello"}}],
///     "links": []
/// }))?;
/// let result = nanoodle::run(&graph, &nanoodle::Ctx::new("", ""))?;
/// assert_eq!(result.outputs["hello"], "Hello");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn materialize(data: &Value) -> Result<Graph> {
    from_value(data.clone())
}

fn not_a_graph(why: &str) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::InvalidGraph, format!("not a nanoodle graph: {why}"))
}

/// [`materialize`] without copying the media stored in the graph.
pub(crate) fn from_value(mut data: Value) -> Result<Graph> {
    let Some(Value::Array(raw_nodes)) = data.get_mut("nodes").map(Value::take) else {
        return Err(not_a_graph("expected an object with a nodes array"));
    };
    let raw_links = match data.get_mut("links").map(Value::take) {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(links)) => links,
        // Reading a keyed or broken list as "no wires" would run, and bill, disconnected steps.
        Some(_) => return Err(not_a_graph("links must be an array")),
    };
    let mut warnings = Vec::new();
    let mut nodes = Vec::with_capacity(raw_nodes.len());
    let mut seen = HashSet::with_capacity(raw_nodes.len());
    for (index, raw) in raw_nodes.into_iter().enumerate() {
        let (mut node, saved_type) = read_node(raw).map_err(|issue| NanoodleError::with_code(
            ErrorCode::InvalidNodeRecord, format!("node at position {} {issue}", index + 1),
        ))?;
        if !seen.insert(node.id.clone()) {
            return Err(NanoodleError::with_code(ErrorCode::InvalidGraph, format!(
                "duplicate node id \"{}\" — every node must have a unique id", node.id
            )));
        }
        if node.unknown {
            warnings.push(Warning::new(ErrorCode::UnknownNodeType, format!(
                "unknown node type \"{saved_type}\" (node {}) — kept, but running this workflow will fail; you may need a newer nanoodle library",
                node.id
            ), Some(&node.id)));
        } else {
            scrub_media_placeholders(&mut node, &mut warnings);
        }
        nodes.push(node);
    }
    let links = raw_links.iter().map(|link| {
        let end = |side: &str, key: &str| link.get(side).and_then(|end| end.get(key)).map(value_text).unwrap_or_default();
        Link { from_node: end("from", "node"), from_port: end("from", "port"), to_node: end("to", "node"), to_port: end("to", "port") }
    }).collect();
    let mut graph = Graph { nodes, links, warnings };
    rename_old_ports(&mut graph);
    let found = check_wires(&graph);
    graph.warnings.extend(found);
    Ok(graph)
}

/// One node record, and its type as the file spells it. The error completes
/// "node at position N …".
fn read_node(raw: Value) -> std::result::Result<(Node, String), &'static str> {
    let Value::Object(mut raw) = raw else { return Err("must be an object") };
    let id = match raw.get("id") {
        Some(Value::String(id)) if !id.trim().is_empty() => id.clone(),
        Some(Value::Number(id)) => id.as_f64().map(number_text).ok_or("has a missing or invalid id (expected a non-empty string or finite number)")?,
        _ => return Err("has a missing or invalid id (expected a non-empty string or finite number)"),
    };
    let saved_type = raw.get("type").and_then(Value::as_str).filter(|ty| !ty.trim().is_empty())
        .ok_or("has a missing or invalid type (expected a non-empty string)")?.to_owned();
    let mut fields = match raw.get_mut("fields").map(Value::take) {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(fields)) => fields,
        Some(_) => return Err("has invalid fields (expected an object)"),
    };
    let (ty, implied) = current_type(&saved_type);
    if let Some(Value::Object(implied)) = implied {
        fields.extend(implied.clone());
    }
    // A numeric name is a name someone typed. Nothing else but text is one.
    let name = raw.get("name").filter(|name| name.is_string() || name.is_number()).map(value_text);
    let node = Node { id, ty: ty.to_owned(), name, fields, unknown: node_spec(ty).is_none() };
    Ok((node, saved_type))
}

fn rename_old_ports(graph: &mut Graph) {
    let specs: HashMap<_, _> = graph.nodes.iter().filter_map(|node| Some((node.id.as_str(), node.spec()?))).collect();
    for link in &mut graph.links {
        if let Some(spec) = specs.get(link.to_node.as_str()) {
            let port = spec.current_port(&link.to_port);
            if port != link.to_port {
                link.to_port = port.to_owned();
            }
        }
    }
}

/// Keep every wire: a user can inspect and repair its target before the next run.
fn check_wires(graph: &Graph) -> Vec<Warning> {
    let wiring = Wiring::new(graph);
    let mut found: Vec<Warning> = graph.links.iter()
        .filter_map(|link| wire_issue(graph, &wiring, link)).map(Warning::from).collect();
    let order = match wiring.order(graph) {
        Ok(order) => order,
        Err(cycle) => {
            found.push(cycle.into());
            return found;
        }
    };
    // A bad route is reported by the run.
    if let Ok(branches) = BranchPlan::new(graph, &wiring, &order) {
        let fields = |node: usize, key: &str| graph.nodes[node].fields.get(key);
        let issues = static_competing_wires(graph, &wiring, &order, &branches, &fields);
        found.extend(issues.into_iter().map(Warning::from));
    }
    found
}

/// Parse a graph file. `source` says where the text came from when it is broken.
pub(crate) fn parse_graph_json(bytes: &[u8], source: &str) -> Result<Value> {
    let broken = |why: String| NanoodleError::with_code(ErrorCode::InvalidJson, format!("{source} is not valid JSON — {why}"));
    let text = std::str::from_utf8(bytes).map_err(|_| broken("it is not UTF-8 text".into()))?;
    // Editors on Windows add a byte-order mark.
    let text = text.trim_start_matches('\u{feff}');
    if text.trim().is_empty() {
        return Err(broken("it is empty".into()));
    }
    parse_nested(text).or_else(|error| match repair_surrogates(text) {
        Cow::Owned(text) => parse_nested(&text),
        Cow::Borrowed(_) => Err(error),
    }).map_err(|error| broken(error.to_string()))
}

/// serde_json stops at 128 levels to protect the stack. JavaScript has no
/// such limit, so go on to a depth that is still safe on a small thread.
fn parse_nested(text: &str) -> serde_json::Result<Value> {
    const MAX_DEPTH: usize = 512;
    serde_json::from_str(text).or_else(|error| {
        if !error.to_string().starts_with("recursion limit") || nesting(text) > MAX_DEPTH {
            return Err(error);
        }
        let mut deserializer = serde_json::Deserializer::from_str(text);
        deserializer.disable_recursion_limit();
        let value = serde::Deserialize::deserialize(&mut deserializer)?;
        deserializer.end()?;
        Ok(value)
    })
}

/// How many brackets are open at once, at most.
fn nesting(text: &str) -> usize {
    let (mut depth, mut deepest, mut in_string, mut escaped) = (0_usize, 0, false, false);
    for byte in text.bytes() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' if in_string => escaped = true,
            b'"' => in_string = !in_string,
            b'[' | b'{' if !in_string => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            b']' | b'}' if !in_string => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}

/// Text cut in the middle of an emoji leaves half of a "\ud83c\udf55" pair.
/// JavaScript keeps it; Rust strings cannot, so it becomes U+FFFD.
fn repair_surrogates(text: &str) -> Cow<'_, str> {
    let bytes = text.as_bytes();
    let unit = |at: usize| (bytes.get(at..at + 2) == Some(b"\\u"))
        .then(|| u16::from_str_radix(text.get(at + 2..at + 6)?, 16).ok()).flatten();
    let mut out = String::new();
    let (mut copied, mut at) = (0, 0);
    while at < bytes.len() {
        if bytes[at] != b'\\' {
            at += 1;
            continue;
        }
        match unit(at) {
            Some(0xD800..=0xDBFF) if matches!(unit(at + 6), Some(0xDC00..=0xDFFF)) => at += 12,
            Some(0xD800..=0xDFFF) => {
                out.push_str(&text[copied..at]);
                out.push_str("\\ufffd");
                at += 6;
                copied = at;
            }
            // Skip the escaped character too: "\\ud83c" is a backslash and plain letters.
            _ => at += 2,
        }
    }
    if copied == 0 {
        return Cow::Borrowed(text);
    }
    out.push_str(&text[copied..]);
    Cow::Owned(out)
}

const MEDIA_FIELD_KEYS: [&str; 4] = ["image", "mask", "audio", "video"];

fn is_media_url(s: &str) -> bool {
    ["data:", "http:", "https:"].iter().any(|scheme| has_prefix(s.trim_start(), scheme))
}

fn scrub_media_placeholders(n: &mut Node, warnings: &mut Vec<Warning>) {
    let mut keys: Vec<&str> = MEDIA_FIELD_KEYS.to_vec();
    if n.ty == "mupload" {
        keys.push("model");
    }
    for k in keys {
        let v = match n.fields.get(k) {
            None | Some(Value::Null) => continue,
            Some(Value::String(s)) if s.is_empty() => continue,
            Some(Value::String(s)) if is_media_url(s) => {
                let url = s.trim();
                if url.len() < s.len() {
                    let url = Value::from(url);
                    n.fields.insert(k.to_owned(), url);
                }
                continue;
            }
            Some(Value::String(s)) if s.strip_prefix("examples/").is_some_and(|path| {
                !path.is_empty() && !path.contains("..") &&
                    path.bytes().all(|b| b.is_ascii_alphanumeric() || b"_./-".contains(&b))
            }) => {
                let url = format!("https://nanoodle.com/{s}");
                n.fields.insert(k.to_owned(), Value::String(url));
                continue;
            }
            Some(v) => v,
        };
        let shown = match v {
            Value::String(s) if s.chars().count() > 60 => {
                format!("\"{}…\"", s.chars().take(57).collect::<String>())
            }
            Value::String(s) => format!("\"{}\"", s),
            Value::Array(_) => "an array".to_string(),
            Value::Object(_) => "an object".to_string(),
            other => format!("a {}", other_type(other)),
        };
        n.fields.insert(k.to_string(), Value::String(String::new()));
        warnings.push(Warning::new(ErrorCode::MediaPlaceholder, format!(
            "node {} ({}): fields.{} held {} — not a data: or http(s) URL, so it was treated as empty.",
            n.id, n.display_name(), k, shown
        ), Some(&n.id)));
    }
}

fn other_type(v: &Value) -> &'static str {
    match v {
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        _ => "value",
    }
}

