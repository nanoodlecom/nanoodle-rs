//! Which wires compete for one input, and which steps a run may never reach.

use crate::branches::{answers_yes_no, is_answer, is_run_if};
use crate::graph::Wiring;
use crate::spec::Runs;
use crate::values::{is_true, is_word, value_text};
use crate::{ErrorCode, Graph, Link, NanoodleError};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};

/// Reads a node's field as the run will see it: node position, field name.
pub(crate) type FieldOf<'a> = dyn Fn(usize, &str) -> Option<&'a Value> + 'a;

/// One input can receive one value. Repeated copies of a wire share a
/// supplier. "Run only if" receives none, so it takes several.
pub(crate) fn competing_wires<'a>(links: impl IntoIterator<Item = &'a Link>) -> Vec<NanoodleError> {
    let mut first: HashMap<(&str, &str), &Link> = HashMap::new();
    // An id and a port can both have dots in them.
    let mut contested: HashMap<(&str, &str), BTreeSet<(String, &str)>> = HashMap::new();
    fn supplier(link: &Link) -> (String, &str) {
        (format!("{}.{}", link.from_node, link.from_port), &link.from_port)
    }
    for link in links.into_iter().filter(|link| !is_run_if(link)) {
        let input = (link.to_node.as_str(), link.to_port.as_str());
        let earlier = *first.entry(input).or_insert(link);
        if (&earlier.from_node, &earlier.from_port) != (&link.from_node, &link.from_port) {
            contested.entry(input).or_insert_with(|| BTreeSet::from([supplier(earlier)])).insert(supplier(link));
        }
    }
    let mut issues: Vec<_> = contested.into_iter().map(|((node, port), suppliers)| {
        let suppliers: Vec<_> = suppliers.into_iter().map(|(name, _)| name).collect();
        format!("input {node}.{port} has competing wires from {}. Leave one active wire for this input.", suppliers.join(", "))
    }).collect();
    issues.sort_unstable();
    issues.into_iter().map(|issue| NanoodleError::with_code(ErrorCode::CompetingInputWires, issue)).collect()
}

/// Some declared ports only carry a value in particular modes, or when the
/// provider returns enough media.
pub(crate) fn always_emits(ty: &str, port: &str) -> bool {
    match ty {
        "endpoint" | "render3d" | "vframes" => false,
        "model3d" => port == "model",
        "tvideo" | "ivideo" | "vedit" => port == "video",
        "sprite-stack-render" => port == "image",
        "edit" | "inpaint" => port != "layers",
        _ => true,
    }
}

/// What is known of a graph before it runs.
pub(crate) struct Known<'a> {
    pub field: &'a FieldOf<'a>,
    /// Does this wire open the "run only if" it leads to? Asked of wires
    /// without an answer. None when only the run can tell. It is there as soon
    /// as the inputs of the run have been read.
    pub opens: Option<&'a dyn Fn(&Link) -> Option<bool>>,
}

/// Can this step close a gate behind it? `links` are the wires into it.
pub(crate) fn is_gate<'l>(graph: &Graph, index: usize, links: impl Iterator<Item = &'l Link> + Clone, field: &FieldOf) -> bool {
    let wired = |port: &str| links.clone().any(|link| link.to_port == port);
    let node = &graph.nodes[index];
    node.ty == "decide" && !answers_yes_no(node) && (is_true(field(index, "gate")) || wired("gate"))
        && (field(index, "mode").is_some_and(|mode| is_word(&value_text(mode), "yesno")) || wired("mode"))
}

/// Steps a run may never reach, because a closed gate, an unchosen branch or a
/// blank wire into "run only if" can switch them off. The step that does the
/// switching always runs, so it is not one of them. Indexed like
/// `Graph::nodes`.
pub(crate) fn conditional_nodes(graph: &Graph, wiring: &Wiring, order: &[usize], known: &Known) -> Vec<bool> {
    let mut gates = vec![false; graph.nodes.len()];
    let mut conditional = vec![false; graph.nodes.len()];
    let answers = |link: &Link| is_answer(link, &graph.nodes[wiring.source(link)]);
    let is_open = |link: &Link| !answers(link) && known.opens.is_some_and(|opens| opens(link) == Some(true));
    for &index in order {
        let links = wiring.arriving[index].iter().map(|&link| &graph.links[link]);
        let mut opens = links.clone().filter(|link| is_run_if(link)).peekable();
        let is_asked = opens.peek().is_some() && !opens.any(is_open);
        let can_stop = |link: &Link| {
            let source = wiring.source(link);
            gates[source] || conditional[source] || !is_run_if(link) && answers(link)
        };
        if is_asked || links.clone().any(can_stop) {
            conditional[index] = true;
        } else {
            gates[index] = is_gate(graph, index, links, known.field);
        }
    }
    conditional
}

/// The custom endpoints that wrote what each step puts out, also when a local
/// step or a Decide only passed it on. Indexed like `Graph::nodes`.
pub(crate) fn foreign_writers(graph: &Graph, wiring: &Wiring, order: &[usize], routed: impl Fn(&str) -> bool) -> Vec<BTreeSet<usize>> {
    let mut writers = vec![BTreeSet::new(); graph.nodes.len()];
    for &index in order {
        let node = &graph.nodes[index];
        let runs = node.spec().map(|spec| spec.runs);
        writers[index] = match runs {
            Some(Runs::Endpoint) => BTreeSet::from([index]),
            Some(Runs::Network) if node.ty != "decide" => BTreeSet::new(),
            _ => wiring.inbound[index].iter().flat_map(|&link| &writers[wiring.source(&graph.links[link])]).copied().collect(),
        };
        // A host-selected model cannot choose what the default provider's
        // key opens, even when its text becomes media several steps later.
        if runs == Some(Runs::Network) && routed(&node.id) {
            writers[index].insert(index);
        }
    }
    writers
}

