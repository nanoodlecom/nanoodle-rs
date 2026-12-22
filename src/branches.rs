//! Decide routing: which steps a branch or a closed gate can switch off.

use crate::engine::SchedState;
use crate::graph::{competing_input_issues, wire_issue, Link};
use crate::io::flag_is_true;
use crate::nodes::decide::branch_decider;
use crate::{Graph, NanoodleError, Node, Result};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Shared routing rules with the JS and Python executors. Explicit Yes/No
/// wires open branches. A join needs an active routed input. Ordinary inputs
/// do not open an unselected branch.
pub(crate) struct BranchPlan<'a> {
    pub(crate) direct: HashSet<usize>,
    pub(crate) selectors: HashMap<&'a str, Vec<usize>>,
}

impl<'a> BranchPlan<'a> {
    pub(crate) fn new(graph: &'a Graph, order: &[String], by_id: &HashMap<&str, &'a Node>) -> Result<Self> {
        let mut direct = HashSet::new();
        for (idx, link) in graph.links.iter().enumerate() {
            let source = by_id.get(link.from_node.as_str());
            if let Some(node) = source.filter(|node| {
                node.ty == "decide" && matches!(link.from_port.as_str(), "yes" | "no")
            }) {
                if !branch_decider(node) {
                    return Err(NanoodleError(format!(
                        "node {}: enable branching on Decide to wire {}",
                        node.id, link.from_port
                    )));
                }
                direct.insert(idx);
            }
        }
        let mut selectors = HashMap::new();
        if !direct.is_empty() {
            let mut inbound: HashMap<&str, Vec<usize>> = HashMap::new();
            for (idx, link) in graph.links.iter().enumerate() {
                inbound.entry(&link.to_node).or_default().push(idx);
            }
            for id in order {
                let links = inbound.get(id.as_str()).map(Vec::as_slice).unwrap_or(&[]);
                let mut controls: Vec<_> = links.iter().copied()
                    .filter(|idx| direct.contains(idx))
                    .collect();
                if controls.is_empty() {
                    controls.extend(links.iter().copied().filter(|idx| {
                        selectors.contains_key(graph.links[*idx].from_node.as_str())
                    }));
                }
                if !controls.is_empty() {
                    selectors.insert(by_id[id.as_str()].id.as_str(), controls);
                }
            }
        }
        Ok(Self { direct, selectors })
    }

    pub(crate) fn closed(&self, idx: usize, link: &Link, state: &SchedState) -> bool {
        if state.branch_skipped.contains(&link.from_node) {
            return true;
        }
        if !self.direct.contains(&idx) {
            return false;
        }
        let selected = state.outputs_by_node.get(&link.from_node)
            .and_then(|out| out.get("decision"))
            .and_then(|d| d.get("branch"))
            .and_then(Value::as_str);
        matches!(selected, Some("yes" | "no")) && selected != Some(link.from_port.as_str())
    }
}

/// Steps that a Decide can switch off: those behind a Yes/No route and
/// everything downstream of a legacy Decide gate.
pub(crate) fn conditional_nodes<'a>(graph: &'a Graph, order: &'a [String], branches: &BranchPlan<'a>) -> HashSet<&'a str> {
    // A legacy Decide gate can skip its downstream regardless of which ports they receive.
    let wired: HashSet<_> = graph.links.iter().filter(|link| matches!(link.to_port.as_str(), "mode" | "gate"))
        .map(|link| (link.to_node.as_str(), link.to_port.as_str())).collect();
    let gates: HashSet<_> = graph.nodes.iter().filter(|node| {
        let id = node.id.as_str();
        node.ty == "decide" && !branch_decider(node)
            && (flag_is_true(node.fields.get("gate")) || wired.contains(&(id, "gate")))
            && (node.field_str("mode").as_deref() == Some("yesno") || wired.contains(&(id, "mode")))
    }).map(|node| node.id.as_str()).collect();
    let mut conditional: HashSet<_> = branches.selectors.keys().copied().collect();
    if !gates.is_empty() {
        let mut outgoing: HashMap<_, Vec<_>> = HashMap::new();
        for link in &graph.links {
            outgoing.entry(link.from_node.as_str()).or_default().push(link.to_node.as_str());
        }
        for id in order.iter().map(String::as_str) {
            if gates.contains(id) || conditional.contains(id) {
                conditional.extend(outgoing.get(id).into_iter().flatten().copied());
            }
        }
    }
    conditional
}

pub(crate) fn preflight_competing_inputs(
    graph: &Graph,
    order: &[String],
    by_id: &HashMap<&str, &Node>,
    branches: &BranchPlan<'_>,
) -> Vec<String> {
    let conditional = conditional_nodes(graph, order, branches);
    competing_input_issues(graph.links.iter().filter(|link| {
        if conditional.contains(link.to_node.as_str()) || wire_issue(by_id, link).is_some() {
            return false;
        }
        let source = by_id[link.from_node.as_str()];
        if source.fields.get("onError").and_then(Value::as_str) == Some("skip") {
            return false;
        }
        // Some declared ports only emit in particular modes or when enough media exists.
        match source.ty.as_str() {
            "endpoint" | "render3d" => false,
            "vframes" => link.from_port == "frame1",
            "model3d" => link.from_port == "model",
            "tvideo" | "ivideo" | "vedit" => link.from_port == "video",
            "sprite-stack-render" => link.from_port == "image",
            "edit" | "inpaint" => link.from_port != "layers",
            "decide" => matches!(link.from_port.as_str(), "text" | "image"),
            _ => true,
        }
    }))
}
