//! The saved graph: node types, wires, loading and ordering.

use crate::branches::{preflight_competing_inputs, BranchPlan};
use crate::io::input_specs;
use crate::{local_media, NanoodleError, Result};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;

/// (title, static inputs, output ports) per node type — mirrors JS NODE_TYPES.
pub(crate) fn node_type(ty: &str) -> Option<(&'static str, &'static [&'static str], &'static [&'static str])> {
    Some(match ty {
        "text" => ("Text", &[][..], &["text"][..]),
        "upload" => ("Image input", &[][..], &["image"][..]),
        "aupload" => ("Audio input", &[][..], &["audio"][..]),
        "vupload" => ("Video input", &[][..], &["video"][..]),
        "mupload" => ("3D input", &[][..], &["model"][..]),
        "choice" => ("Choice", &[][..], &["text"][..]),
        "join" => ("Join", &["a", "b"][..], &["text"][..]),
        "llm" => ("LLM", &[][..], &["text"][..]),
        "image" => ("Image", &[][..], &["image"][..]),
        "edit" => ("Edit", &[][..], &["image"][..]),
        "inpaint" => ("Inpaint", &["image", "mask"][..], &["image"][..]),
        "slice-3d" => ("Slice 3D", &["model", "paletteImage"][..], &["sheet", "layout", "image"][..]),
        "sprite-stack-render" => ("Sprite stack render", &["sheet"][..], &["image", "video"][..]),
        "resize" => ("Resize / crop", &["image"][..], &["image"][..]),
        "vision" => ("Vision", &["image"][..], &["text"][..]),
        "decide" => ("Decide", &["text"][..], &["text", "image"][..]),
        "tvideo" => ("Text→Video", &[][..], &["video", "matte", "cutout", "assets"][..]),
        "ivideo" => ("Image→Video", &["image"][..], &["video", "matte", "cutout", "assets"][..]),
        "model3d" => ("3D model", &["image", "model"][..], &["model", "depth", "normals", "mask", "points", "assets"][..]),
        "vedit" => ("Video edit", &["video"][..], &["video", "matte", "cutout", "assets"][..]),
        // Frame extraction emits numbered ports. The registry supplies the primary sink port.
        "vframes" => ("Video → frames", &["video"][..], &["frame1"][..]),
        "render3d" => ("Render 3D", &["model"][..], &["image", "video"][..]),
        "combine" => ("Combine videos", &[][..], &["video"][..]),
        "soundtrack" => ("Soundtrack", &["video", "audio"][..], &["video"][..]),
        "lipsync" => ("Avatar / lipsync", &["image", "audio"][..], &["video"][..]),
        "music" => ("Music", &[][..], &["audio"][..]),
        "remix" => ("Remix audio", &["audio"][..], &["audio"][..]),
        "tts" => ("Speech", &[][..], &["audio"][..]),
        "trim" => ("Trim audio", &["audio"][..], &["audio"][..]),
        "extractaudio" => ("Extract audio", &["video"][..], &["audio"][..]),
        "transcribe" => ("Transcribe", &["audio"][..], &["text"][..]),
        "cleanvoice" => ("Clean voice", &["audio", "video"][..], &["audio"][..]),
        "endpoint" => ("Custom endpoint", &["text", "image", "audio", "video"][..], &["text", "image", "audio", "video"][..]),
        "comment" => ("Comment", &[][..], &[][..]),
        _ => return None,
    })
}

pub const NODE_TYPE_NAMES: &[&str] = &[
    "text", "upload", "aupload", "vupload", "mupload", "choice", "join", "llm",
    "image", "edit", "inpaint", "resize", "slice-3d", "sprite-stack-render", "vision", "decide", "tvideo", "ivideo",
    "model3d", "vedit", "vframes", "render3d", "combine", "soundtrack", "lipsync", "music",
    "remix", "tts", "trim", "extractaudio", "transcribe", "cleanvoice",
    "endpoint", "comment",
];

pub(crate) fn dynamic_input_name(port: &str) -> bool {
    port == "audio" || port == "endframe" || port == "keyframe"
}

/// ^img\d*$ | ^image\d*$ | ^vid\d*$ | ^clip\d*$ | ^ref\d*$  (JS DYNAMIC_INPUT_RES).
pub(crate) fn dynamic_input_re(port: &str) -> bool {
    ["img", "image", "vid", "clip", "ref"].iter().any(|prefix| numbered_input_port(port, prefix))
}

pub(crate) fn numbered_input_port(port: &str, prefix: &str) -> bool {
    port.strip_prefix(prefix).is_some_and(|suffix| suffix.bytes().all(|b| b.is_ascii_digit()))
}

pub fn is_input_port(node: &Node, port: &str) -> bool {
    if let Some((_, inputs, _)) = node_type(&node.ty) {
        if inputs.contains(&port) {
            return true;
        }
    }
    dynamic_input_name(port) || dynamic_input_re(port)
}

#[derive(Debug, Clone)]
pub struct Node {
    pub id: String,
    pub ty: String,
    pub name: Option<String>,
    pub fields: Map<String, Value>,
    pub unknown: bool,
}

impl Node {
    pub fn display_name(&self) -> String {
        if let Some(n) = &self.name {
            let t = n.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
        node_type(&self.ty).map(|(title, _, _)| title.to_string()).unwrap_or_else(|| self.ty.clone())
    }
    pub fn field_str(&self, key: &str) -> Option<String> {
        match self.fields.get(key) {
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Number(n)) => Some(n.to_string()),
            Some(Value::Bool(b)) => Some(b.to_string()),
            _ => None,
        }
    }
    pub fn optional(&self) -> bool {
        match self.fields.get("optional") {
            Some(Value::Bool(true)) => true,
            Some(Value::String(s)) => s == "true",
            _ => false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Link {
    pub from_node: String,
    pub from_port: String,
    pub to_node: String,
    pub to_port: String,
}

impl fmt::Display for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "wire {}.{} → {}.{}", self.from_node, self.from_port, self.to_node, self.to_port)
    }
}

pub(crate) fn undeclared_source_port(source: &Node, link: &Link) -> Option<String> {
    let (_, _, ports) = node_type(&source.ty)?;
    let port = link.from_port.as_str();
    let possible = ports.contains(&port)
        || match source.ty.as_str() {
            "vframes" => local_media::frame_output_index(port).is_some(),
            "model3d" => port.strip_prefix("model").is_some_and(|n| {
                !n.is_empty() && !n.starts_with('0') && n != "1" && n.bytes().all(|b| b.is_ascii_digit())
            }),
            // Branch mode is checked separately by BranchPlan.
            "decide" => matches!(port, "yes" | "no" | "decision"),
            "image" | "endpoint" => port == "images",
            "edit" | "inpaint" => matches!(port, "images" | "layers"),
            _ => false,
        };
    (!possible).then(|| format!(
        "{link} uses undeclared source port {port:?} on {}", source.display_name()
    ))
}

/// Additional handles and wired fields beyond a node's static ports and workflow inputs.
/// An authored setting or model can change at run time, so recognize all supported modes.
pub(crate) fn extra_wire_targets(ty: &str, port: &str) -> bool {
    let dynamic = match ty {
        "llm" | "decide" => numbered_input_port(port, "img"),
        "edit" => numbered_input_port(port, "image"),
        "tvideo" | "ivideo" | "vedit" => numbered_input_port(port, "ref"),
        "combine" => numbered_input_port(port, "clip") || numbered_input_port(port, "vid"),
        _ => false,
    };
    if dynamic {
        return true;
    }
    let fields: &[&str] = match ty {
        "choice" => &["selected", "options"],
        "join" => &["sep"],
        "llm" => &["audio", "video", "model", "temperature", "maxTokens", "format", "reasoningEffort", "showThinking"],
        "vision" => &["model", "q"],
        "decide" => &["model", "mode", "question", "options", "levels", "gate"],
        "image" | "edit" | "inpaint" => {
            if ty == "image" && matches!(port, "variations" | "sel" | "customCivitaiAir") {
                return true;
            }
            &["prompt", "model", "size", "seed", "modelOpts", "loras", "loraUrl", "loraStrength"]
        }
        "tvideo" | "ivideo" | "vedit" => {
            if (ty == "ivideo" && port == "endframe")
                || (ty == "vedit" && matches!(port, "image" | "keyframe" | "background"))
            {
                return true;
            }
            &["prompt", "model", "resolution", "aspect", "duration", "modelOpts", "loras", "loraUrl", "loraStrength"]
        }
        "model3d" => &["modelOpts"],
        "lipsync" => &["prompt", "model", "resolution", "aspect", "duration", "modelOpts"],
        "music" => &["model", "lyrics", "instrumental", "duration", "negative_prompt", "seed", "response_format", "extraJson"],
        "remix" => &["model", "lyrics", "duration", "response_format", "extraJson"],
        "tts" => &["model", "voice", "speed", "instructions", "response_format", "extraJson"],
        "transcribe" => &["model", "language"],
        "cleanvoice" => &["model", "url"],
        "endpoint" => &["url", "mode", "model", "auth", "system", "size"],
        "slice-3d" => &["preset", "clip", "frames", "slices", "resolution", "palette", "outline", "upAxis"],
        "sprite-stack-render" => &["yaw", "pitch", "spacing", "scale", "turntable", "duration", "fps", "yawStart", "yawEnd"],
        "resize" => &["mode", "width", "height"],
        "vframes" => &["dir", "frames", "gap", "stride", "startSec", "endSec"],
        "render3d" => &[
            "mode", "azimuth", "elevation", "distance", "width", "height", "background", "clipAxis", "clipPos",
            "clipSweep", "explode", "isolate", "animClip", "animTime", "turntable", "duration", "fps",
        ],
        "combine" => &["dedup"],
        "soundtrack" => &["loop"],
        "trim" | "extractaudio" => &["start", "length"],
        _ => &[],
    };
    fields.contains(&port)
}

pub(crate) fn undeclared_target_port(target: &Node, link: &Link) -> Option<String> {
    let (_, inputs, _) = node_type(&target.ty)?;
    let port = link.to_port.as_str();
    let possible = inputs.contains(&port)
        || input_specs(&target.ty).iter().any(|(field, ..)| *field == port)
        || extra_wire_targets(&target.ty, port);
    (!possible).then(|| format!(
        "{link} uses undeclared target port {port:?} on {}", target.display_name()
    ))
}

pub(crate) fn wire_issue(by_id: &HashMap<&str, &Node>, link: &Link) -> Option<String> {
    let source_id = link.from_node.as_str();
    let target_id = link.to_node.as_str();
    let Some(source) = by_id.get(source_id).filter(|_| !source_id.is_empty()) else {
        return Some(format!("{link} references missing source node {source_id:?}"));
    };
    let Some(target) = by_id.get(target_id).filter(|_| !target_id.is_empty()) else {
        return Some(format!("{link} references missing target node {target_id:?}"));
    };
    undeclared_source_port(source, link).or_else(|| undeclared_target_port(target, link))
}

pub(crate) fn has_repeated_input(links: &[Link]) -> bool {
    let mut seen = HashSet::new();
    links.iter().any(|link| !seen.insert((link.to_node.as_str(), link.to_port.as_str())))
}

pub(crate) fn competing_input_issues<'a>(links: impl IntoIterator<Item = &'a Link>) -> Vec<String> {
    let mut inputs: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
    for link in links {
        inputs.entry((link.to_node.as_str(), link.to_port.as_str()))
            .or_default().insert((link.from_node.as_str(), link.from_port.as_str()));
    }
    inputs.into_iter().filter(|(_, sources)| sources.len() > 1)
        .map(|((node, port), sources)| {
            let mut sources: Vec<_> = sources.into_iter().map(|(node, port)| format!("{node}.{port}")).collect();
            sources.sort_unstable();
            format!("input {node}.{port} has competing wires from {}. Leave one active wire for this input.", sources.join(", "))
        }).collect()
}

#[derive(Debug)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub links: Vec<Link>,
    pub warnings: Vec<String>,
}

pub(crate) const MEDIA_FIELD_KEYS: [&str; 4] = ["image", "mask", "audio", "video"];

pub(crate) fn is_media_url(s: &str) -> bool {
    let t = s.trim().to_ascii_lowercase();
    t.starts_with("data:") || t.starts_with("http:") || t.starts_with("https:")
}

pub(crate) fn scrub_media_placeholders(n: &mut Node, warnings: &mut Vec<String>) {
    let mut keys: Vec<&str> = MEDIA_FIELD_KEYS.to_vec();
    if n.ty == "mupload" {
        keys.push("model");
    }
    for k in keys {
        let v = match n.fields.get(k) {
            None | Some(Value::Null) => continue,
            Some(Value::String(s)) if s.is_empty() || is_media_url(s) => continue,
            Some(Value::String(s)) if s.strip_prefix("examples/").is_some_and(|path| {
                !path.is_empty() && !path.contains("..") &&
                    path.bytes().all(|b| b.is_ascii_alphanumeric() || b"_./-".contains(&b))
            }) => {
                let url = format!("https://nanoodle.com/{s}");
                n.fields.insert(k.to_owned(), Value::String(url));
                continue;
            }
            Some(v) => v.clone(),
        };
        let shown = match &v {
            Value::String(s) if s.chars().count() > 60 => {
                format!("\"{}…\"", s.chars().take(57).collect::<String>())
            }
            Value::String(s) => format!("\"{}\"", s),
            Value::Array(_) => "an array".to_string(),
            Value::Object(_) => "an object".to_string(),
            other => format!("a {}", other_type(other)),
        };
        n.fields.insert(k.to_string(), Value::String(String::new()));
        warnings.push(format!(
            "node {} ({}): fields.{} held {} — not a data: or http(s) URL, so it was treated as empty.",
            n.id, n.display_name(), k, shown
        ));
    }
}

pub(crate) fn other_type(v: &Value) -> &'static str {
    match v {
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        _ => "value",
    }
}

/// Load raw parsed graph JSON into an executable graph. Mirrors JS materialize.
pub fn materialize(data: &Value) -> Result<Graph> {
    let obj = data.as_object().ok_or_else(|| {
        NanoodleError("not a nanoodle graph: expected an object with a nodes array".into())
    })?;
    let raw_nodes = obj.get("nodes").and_then(|v| v.as_array()).ok_or_else(|| {
        NanoodleError("not a nanoodle graph: expected an object with a nodes array".into())
    })?;
    let mut warnings = Vec::new();
    let mut nodes: Vec<Node> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (index, raw) in raw_nodes.iter().enumerate() {
        let position = index + 1;
        let raw = raw.as_object().ok_or_else(|| {
            NanoodleError(format!("node at position {position} must be an object"))
        })?;
        let id = match raw.get("id") {
            Some(Value::String(id)) if !id.trim().is_empty() => id.clone(),
            Some(Value::Number(id)) if id.as_f64().is_some_and(f64::is_finite) => id.to_string(),
            _ => return Err(NanoodleError(format!(
                "node at position {position} has a missing or invalid id (expected a non-empty string or finite number)"
            ))),
        };
        let raw_type = raw.get("type").and_then(Value::as_str)
            .filter(|ty| !ty.trim().is_empty()).ok_or_else(|| NanoodleError(format!(
                "node at position {position} has a missing or invalid type (expected a non-empty string)"
            )))?;
        if !seen.insert(id.clone()) {
            return Err(NanoodleError(format!(
                "duplicate node id \"{}\" — every node must have a unique id",
                id
            )));
        }
        let branching = raw_type == "decide-branch";
        let ty = match raw_type {
            "audio" => "tts",
            "decide-branch" => "decide",
            _ => raw_type,
        }.to_owned();
        let mut n = Node {
            id,
            name: raw.get("name").and_then(|v| v.as_str()).map(|s| s.to_string()),
            fields: raw.get("fields").and_then(|v| v.as_object()).cloned().unwrap_or_default(),
            unknown: false,
            ty,
        };
        if branching {
            n.fields.insert("branch".into(), Value::Bool(true));
        }
        if node_type(&n.ty).is_none() {
            n.unknown = true;
            warnings.push(format!(
                "unknown node type \"{}\" (node {}) — kept, but running this workflow will fail; you may need a newer nanoodle library",
                raw_type,
                n.id
            ));
        } else {
            scrub_media_placeholders(&mut n, &mut warnings);
        }
        nodes.push(n);
    }
    let by_id: HashMap<&str, &Node> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut links = Vec::new();
    if let Some(raw_links) = obj.get("links").and_then(|v| v.as_array()) {
        for l in raw_links {
            let f = l.get("from").unwrap_or(&Value::Null);
            let t = l.get("to").unwrap_or(&Value::Null);
            let (fn_, fp) = (node_id_str(f.get("node")), port_str(f.get("port")));
            let (tn, mut tp) = (node_id_str(t.get("node")), port_str(t.get("port")));
            if tp == "text" && by_id.get(tn.as_str()).is_some_and(|target| matches!(target.ty.as_str(), "music" | "tts")) {
                tp = "prompt".to_string();
            }
            let link = Link { from_node: fn_, from_port: fp, to_node: tn, to_port: tp };
            if let Some(warning) = wire_issue(&by_id, &link) {
                warnings.push(warning);
            }
            links.push(link);
        }
    }
    let mut graph = Graph { nodes, links, warnings };
    if has_repeated_input(&graph.links) {
        // Keep all links. A user can inspect and repair the target before the next run.
        let by_id: HashMap<_, _> = graph.nodes.iter().map(|node| (node.id.as_str(), node)).collect();
        if let Ok(order) = topo_sort(&graph) {
            if let Ok(branches) = BranchPlan::new(&graph, &order, &by_id) {
                let issues = preflight_competing_inputs(&graph, &order, &by_id, &branches);
                graph.warnings.extend(issues);
            }
        }
    }
    Ok(graph)
}

pub(crate) fn node_id_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(other) if !other.is_null() => other.to_string(),
        _ => String::new(),
    }
}

pub(crate) fn port_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(other) if !other.is_null() => other.to_string(),
        _ => String::new(),
    }
}

/// Kahn topological sort (stable: graph order breaks ties). Errors name the cycle.
pub fn topo_sort(graph: &Graph) -> Result<Vec<String>> {
    let mut indeg: HashMap<&str, usize> = graph.nodes.iter().map(|n| (n.id.as_str(), 0)).collect();
    let mut out_adj: HashMap<&str, Vec<&str>> = graph.nodes.iter().map(|n| (n.id.as_str(), Vec::new())).collect();
    for l in &graph.links {
        // Inspection can sort the known nodes. Execution separately rejects dangling wires.
        let from = l.from_node.as_str();
        let to = l.to_node.as_str();
        if !from.is_empty() && !to.is_empty() {
            if let (Some(targets), Some(degree)) = (out_adj.get_mut(from), indeg.get_mut(to)) {
                targets.push(to);
                *degree += 1;
            }
        }
    }
    let mut order = Vec::new();
    let mut ready: Vec<&str> = graph
        .nodes
        .iter()
        .filter(|n| indeg[n.id.as_str()] == 0)
        .map(|n| n.id.as_str())
        .collect();
    let mut qi = 0;
    while qi < ready.len() {
        let id = ready[qi];
        qi += 1;
        order.push(id.to_string());
        if let Some(targets) = out_adj.get(id) {
            for t in targets.clone() {
                let d = indeg.get_mut(t).unwrap();
                *d -= 1;
                if *d == 0 {
                    ready.push(t);
                }
            }
        }
    }
    if order.len() != graph.nodes.len() {
        let in_order: HashSet<&str> = order.iter().map(|s| s.as_str()).collect();
        let cyc: Vec<&str> = graph
            .nodes
            .iter()
            .map(|n| n.id.as_str())
            .filter(|id| !in_order.contains(id))
            .collect();
        return Err(NanoodleError(format!("graph has a cycle involving: {}", cyc.join(", "))));
    }
    Ok(order)
}
