//! The saved graph: loading, checking its wires, and ordering its steps.

use crate::branches::{is_run_if, BranchPlan};
use crate::nodes::successor;
use crate::shared_inputs::static_competing_wires;
use crate::split_text::split_names;
use crate::spec::{current_type, frame_index, is_never_wired, node_spec, Kind, NodeSpec, MAX_FRAMES};
use crate::unset::js_trim;
use crate::values::{compact_json, has_prefix, is_true, number_text, value_text};
use crate::wires::{conditional_nodes, Known};
use crate::{json_text, ErrorCode, NanoodleError, Result};
use serde_json::{Map, Value};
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
        self.name.as_deref().map(js_trim).filter(|name| !name.is_empty())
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

    /// Could this port carry a value in some mode of the step? The outputs of
    /// a Split text step are called like what it takes.
    pub(crate) fn emits(&self, port: &str) -> bool {
        self.spec().is_some_and(|spec| spec.emits(port)) || self.ty == "split" && split_names(&self.fields).iter().any(|name| name == port)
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

fn end(id: &str) -> &str {
    if id.is_empty() { "(missing)" } else { id }
}

impl fmt::Display for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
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
    /// The link of a file that was left out. It can be signed, so it is not
    /// in the message.
    pub url: Option<String>,
}

impl Warning {
    pub(crate) fn new(code: ErrorCode, message: impl Into<String>, node_id: Option<&str>) -> Self {
        Warning { message: message.into(), code: Some(code), node_id: node_id.map(str::to_owned), url: None }
    }
}

impl From<NanoodleError> for Warning {
    fn from(e: NanoodleError) -> Self {
        Warning { message: e.message, code: e.code, node_id: e.node_id, url: e.url }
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
pub(crate) fn is_field_wire(target: &Node, link: &Link, source: &Node) -> bool {
    // The editor uses one name for a mesh input and the model picker. A text
    // or Choice wire picks the model; a 3D output supplies the mesh. Every
    // output of these three is text, whatever it is called.
    !is_input_port(target, &link.to_port)
        || (target.ty == "model3d" && link.to_port == "model" && (link.from_port == "text" || matches!(source.ty.as_str(), "split" | "decide" | "compare")))
}

/// A text setting on a motion step must never turn a file into a prompt.
/// The source port has already been checked, including named Split outputs
/// and the numbered picture and frame families.
fn motion_output(source: &Node, spec: &NodeSpec, port: &str) -> Option<Kind> {
    if source.ty == "split" {
        return Some(Kind::Text);
    }
    if let Some(output) = spec.outputs.iter().find(|output| output.name == port) {
        return Some(output.kind);
    }
    match port {
        "video" if source.ty == "endpoint" => Some(Kind::Video),
        "audio" if source.ty == "endpoint" => Some(Kind::Audio),
        _ if source.ty == "model3d" && crate::spec::port_number(port, "model").is_some() => Some(Kind::Model3d),
        "decision" | "yes" | "no" => Some(Kind::Text),
        "image" | "images" | "layers" => Some(Kind::Image),
        _ if port.starts_with("picture") || port.starts_with("frame") => Some(Kind::Image),
        _ => None,
    }
}

/// The first thing wrong with a wire. Loading reports it, running refuses it.
pub(crate) fn wire_issue(graph: &Graph, wiring: &Wiring, link: &Link) -> Option<NanoodleError> {
    let node = |id: &str| wiring.by_id.get(id).map(|&index| &graph.nodes[index]);
    let issue = |code, message| Some(NanoodleError::with_code(code, message));
    let (src, dst) = (end(&link.from_node), end(&link.to_node));
    let Some(source) = node(&link.from_node) else {
        return issue(ErrorCode::MissingWireNode, format!(
            "Wire to node \"{dst}\" references missing source node \"{src}\". Reconnect or remove the wire."
        ));
    };
    let Some(target) = node(&link.to_node) else {
        return issue(ErrorCode::MissingWireNode, format!(
            "Wire from node \"{src}\" references missing target node \"{dst}\". Reconnect or remove the wire."
        ));
    };
    if source.spec().is_some() && !source.emits(&link.from_port) {
        return issue(ErrorCode::InvalidSourcePort, format!(
            "Node \"{src}\" has no output port \"{}\". Reconnect its wire to node \"{dst}\".", end(&link.from_port)
        ));
    }
    let spec = target.spec()?;
    let controls_planning = match link.to_port.as_str() {
        "branch" => target.ty == "decide",
        "target" => matches!(target.ty.as_str(), "motiondirector" | "artdirector"),
        field => is_never_wired(field),
    };
    if controls_planning {
        return issue(ErrorCode::UnsupportedTargetPort, format!(
            "{link} uses unsupported target port \"{}\" — it has to be fixed in the graph and cannot come from a wire", link.to_port
        ));
    }
    if !spec.accepts_wire(&link.to_port) {
        return issue(ErrorCode::InvalidTargetPort, format!(
            "Node \"{dst}\" has no input port \"{}\". Reconnect its wire from node \"{src}\".", end(&link.to_port)
        ));
    }
    let output = source.spec()?;
    if target.ty == "game" {
        if let Some(expected) = crate::game_networks::step_for(&link.to_port) {
            if source.ty != expected || link.from_port != "network" {
                let title = node_spec(expected).expect("registered Game network").title;
                return issue(ErrorCode::InvalidTargetPort, format!("{link}: {} takes only the network output of {title}", link.to_port));
            }
        } else if link.from_port == "network" && crate::game_networks::is_step(&source.ty) && spec.is_input_port(&link.to_port)
            && !crate::game_networks::is_trained(&link.to_port) {
            return issue(ErrorCode::InvalidTargetPort, format!("{link}: connect this network to Network on Game."));
        }
    }
    let trained = source.ty == "trainnet" && link.from_port == "network";
    let plays = target.ty == "game" && crate::game_networks::is_trained(&link.to_port);
    let learns = target.ty == "trainnet" && link.to_port == "network";
    let title = || node_spec("trainnet").expect("registered step").title;
    // A Text step can hold a network that was saved.
    if (learns || plays) && !trained && source.ty != "text" {
        return issue(ErrorCode::InvalidTargetPort, format!("{link}: {} takes only the network output of {}", link.to_port, title()));
    }
    if target.ty == "game" && source.ty == "trainnet" && !(trained && plays) && (trained || link.from_port == "preview") {
        return issue(ErrorCode::InvalidTargetPort, format!("{link}: connect the network output of {} to trained on Game.", title()));
    }
    let design = crate::asset_design::is_step(&target.ty);
    let network = crate::game_networks::is_step(&target.ty);
    if (design || network || crate::spec::is_motion_step(&target.ty) || matches!(target.ty.as_str(), "transitionvideo" | "animated" | "skeleton" | "localskeleton" | "moveset" | "facerig" | "lipsync3d")) && !is_run_if(link) {
        let (kind, message) = match link.to_port.as_str() {
            _ if network => (Kind::Text, "Connect text to this network setting."),
            "image" if design => (Kind::Image, "Connect a picture to Palette image."),
            _ if design => (Kind::Text, "Connect text to this design setting."),
            "mesh" if target.ty == "facerig" => (Kind::Model3d, "Connect a GLB model to Face Rig."),
            "mesh" if target.ty == "lipsync3d" => (Kind::Model3d, "Connect a face rig to Lip Sync 3D."),
            "audio" if target.ty == "lipsync3d" => (Kind::Audio, "Connect a voice to Lip Sync 3D."),
            "mesh" if target.ty == "animated" => (Kind::Model3d, "Connect a GLB model to Animated."),
            port if target.ty == "animated" && port.starts_with("image") => (Kind::Image, "Connect a picture to this animation input."),
            "mesh" => (Kind::Model3d, "Connect a GLB model to this character input."),
            "video" | "video2" => (Kind::Video, "Connect a video to this clip input."),
            _ if target.ty == "transitionvideo" => (Kind::Text, "Connect text to this transition setting."),
            "image" | "image2" | "background" => (Kind::Image, "Connect a picture to this animation input."),
            _ => (Kind::Text, "Connect a text output to this motion setting."),
        };
        if motion_output(source, output, &link.from_port) != Some(kind) {
            return issue(ErrorCode::InvalidTargetPort, format!("{link}: {message}"));
        }
    }
    // Anywhere else the file would go out as megabytes of base64 in a paid prompt.
    let brings = source.ty == "dupload" && link.from_port == "document";
    let takes = target.ty == "llm" && link.to_port == "document";
    if brings && link.to_port != "document" {
        return issue(ErrorCode::InvalidTargetPort, format!(
            "Node \"{src}\" gives a document, and \"{}\" of node \"{dst}\" takes none. Use its text output, or a \"document\" port.", link.to_port
        ));
    }
    if takes && !brings {
        return issue(ErrorCode::InvalidTargetPort, format!("{link}: the “document” port takes only the “document” output of a Document input"));
    }
    None
}

/// Where each wire goes, by position in `Graph::nodes` and `Graph::links`.
/// Built once, so that no step has to search the whole graph for its wires.
/// Wires with a missing end are left out.
pub(crate) struct Wiring<'g> {
    pub by_id: HashMap<&'g str, usize>,
    /// All wires into each node: it waits for them.
    pub arriving: Vec<Vec<usize>>,
    /// Those that bring something, so not the ones into "run only if".
    pub inbound: Vec<Vec<usize>>,
    pub outbound: Vec<Vec<usize>>,
}

impl<'g> Wiring<'g> {
    pub fn new(graph: &'g Graph) -> Self {
        let by_id: HashMap<_, _> = graph.nodes.iter().enumerate()
            .filter(|(_, node)| !node.id.is_empty())
            .map(|(index, node)| (node.id.as_str(), index)).collect();
        let mut arriving = vec![Vec::new(); graph.nodes.len()];
        let mut outbound = vec![Vec::new(); graph.nodes.len()];
        for (index, link) in graph.links.iter().enumerate() {
            if let (Some(&from), Some(&to)) = (by_id.get(link.from_node.as_str()), by_id.get(link.to_node.as_str())) {
                outbound[from].push(index);
                arriving[to].push(index);
            }
        }
        let brings = |&link: &usize| !is_run_if(&graph.links[link]);
        let inbound = arriving.iter().map(|links: &Vec<usize>| links.iter().copied().filter(brings).collect()).collect();
        Wiring { by_id, arriving, inbound, outbound }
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
        let mut waiting: Vec<usize> = self.arriving.iter().map(Vec::len).collect();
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
    let mut legacy_morphs = HashSet::new();
    let mut preview_voices = HashSet::new();
    for (index, raw) in raw_nodes.into_iter().enumerate() {
        let (mut node, saved_type) = read_node(raw).map_err(|issue| NanoodleError::with_code(
            ErrorCode::InvalidNodeRecord, format!("node at position {} {issue}", index + 1),
        ))?;
        if saved_type == "voicenetwork" { preview_voices.insert(node.id.clone()); }
        if saved_type == "particlemorph" {
            legacy_morphs.insert(node.id.clone());
        }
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
        let end = |side: &str, key: &str| link.get(side).and_then(|end| end.get(key)).map(value_text)
            .map(|text| json_text::readable(&text).into_owned()).unwrap_or_default();
        Link { from_node: end("from", "node"), from_port: end("from", "port"), to_node: end("to", "node"), to_port: end("to", "port") }
    }).collect();
    let mut graph = Graph { nodes, links, warnings };
    rename_old_ports(&mut graph, &legacy_morphs, &preview_voices);
    let found = check_wires(&graph);
    graph.warnings.extend(found);
    Ok(graph)
}

/// One node record, and its type as the file spells it. The error completes
/// "node at position N …".
fn read_node(raw: Value) -> std::result::Result<(Node, String), &'static str> {
    let Value::Object(mut raw) = raw else { return Err("must be an object") };
    let id = match raw.get("id") {
        Some(Value::String(id)) if !js_trim(id).is_empty() => json_text::readable(id).into_owned(),
        Some(Value::Number(id)) => id.as_f64().map(number_text).ok_or("has a missing or invalid id (expected a non-empty string or finite number)")?,
        _ => return Err("has a missing or invalid id (expected a non-empty string or finite number)"),
    };
    let saved_type = raw.get("type").and_then(Value::as_str).filter(|ty| !js_trim(ty).is_empty())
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
    if saved_type == "particlemorph" {
        if let Some(fit) = fields.remove("fit").filter(|v| !v.is_null()) {
            if fields.get("morphFit").is_none_or(Value::is_null) {
                fields.insert("morphFit".to_owned(), fit);
            }
        }
    }
    if crate::asset_design::is_step(ty) || matches!(ty, "motiondirector" | "transitionimage") {
        if let Some(plan) = fields.get_mut("plan").filter(|value| value.is_object()) {
            *plan = compact_json(plan).into();
        }
    }
    // A numeric name is a name someone typed. Nothing else but text is one.
    let name = raw.get("name").filter(|name| name.is_string() || name.is_number()).map(value_text)
        .map(|name| json_text::readable(&name).into_owned());
    // Keep the original implicit output key when an old transition is loaded.
    let name = if ty == "transitionimage" && ty != saved_type && name.as_deref().is_none_or(|s| js_trim(s).is_empty()) {
        Some(if saved_type == "inktransition" { "Ink transition" } else { "Particle morph" }.to_owned())
    } else { name };
    let mut node = Node { id, ty: ty.to_owned(), name, fields, unknown: node_spec(ty).is_none() };
    if let Some(successor) = successor(&node) {
        node.fields.insert("model".into(), successor.into());
    }
    Ok((node, saved_type))
}

fn rename_old_ports(graph: &mut Graph, legacy_morphs: &HashSet<String>, preview_voices: &HashSet<String>) {
    let specs: HashMap<_, _> = graph.nodes.iter().filter_map(|node| Some((node.id.as_str(), node.spec()?))).collect();
    let games: HashSet<_> = graph.nodes.iter().filter(|n| n.ty == "game").map(|n| n.id.as_str()).collect();
    for link in &mut graph.links {
        if link.from_port == "voice" && link.to_port == "voice" && preview_voices.contains(&link.from_node)
            && games.contains(link.to_node.as_str()) {
            link.from_port = "network".into();
        }
        if link.to_port == "fit" && legacy_morphs.contains(&link.to_node) {
            link.to_port = "morphFit".into();
        }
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
    let mut found = Vec::new();
    let mut sound = Vec::with_capacity(graph.links.len());
    for link in &graph.links {
        match wire_issue(graph, &wiring, link) {
            Some(issue) => found.push(Warning::from(issue)),
            None => sound.push(link.clone()),
        }
    }
    // A wire that leads nowhere closes no loop and competes with none.
    let without;
    let (graph, wiring) = if found.is_empty() {
        (graph, wiring)
    } else {
        without = Graph { nodes: graph.nodes.clone(), links: sound, warnings: Vec::new() };
        (&without, Wiring::new(&without))
    };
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
        let known = Known { field: &fields, opens: None };
        let conditional = conditional_nodes(graph, &wiring, &order, &known);
        let issues = static_competing_wires(graph, &wiring, &order, &branches, &known, &conditional);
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
    json_text::parse(text).map_err(|error| broken(error.to_string()))
}

const MEDIA_FIELD_KEYS: [&str; 4] = ["image", "mask", "audio", "video"];

/// Can the field hold this? A document is never a link.
fn is_stored_file(key: &str, s: &str) -> bool {
    if key == "document" { has_prefix(s, "data:") } else { ["data:", "http:", "https:"].iter().any(|scheme| has_prefix(js_trim(s), scheme)) }
}

fn scrub_media_placeholders(n: &mut Node, warnings: &mut Vec<Warning>) {
    let mut keys: Vec<&str> = MEDIA_FIELD_KEYS.to_vec();
    match n.ty.as_str() {
        "mupload" => keys.push("model"),
        "dupload" => keys.push("document"),
        _ => {}
    }
    for k in keys {
        let v = match n.fields.get(k) {
            None | Some(Value::Null) => continue,
            Some(Value::String(s)) if s.is_empty() => continue,
            Some(Value::String(s)) if is_stored_file(k, s) => continue,
            Some(Value::String(s)) if k != "document" && s.strip_prefix("examples/").is_some_and(|path| {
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
            "node {} ({}): fields.{k} held {shown} — not a data: {}URL, so it was treated as empty.",
            n.id, n.display_name(), if k == "document" { "" } else { "or http(s) " }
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

