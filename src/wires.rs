//! Which wires compete for one input, and which steps a run may never reach.

use crate::branches::BranchPlan;
use crate::graph::{wire_issue, Wiring};
use crate::spec::Runs;
use crate::values::{is_true, is_word, value_text};
use crate::{ErrorCode, Graph, Link, NanoodleError};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};

/// Reads a node's field as the run will see it: node position, field name.
pub(crate) type FieldOf<'a> = dyn Fn(usize, &str) -> Option<&'a Value> + 'a;

/// One input can receive one value. Repeated copies of a wire share a supplier.
pub(crate) fn competing_wires<'a>(links: impl IntoIterator<Item = &'a Link>) -> Vec<NanoodleError> {
    let mut first: HashMap<(&str, &str), &Link> = HashMap::new();
    let mut contested: HashMap<(&str, &str), BTreeSet<String>> = HashMap::new();
    let supplier = |link: &Link| format!("{}.{}", link.from_node, link.from_port);
    for link in links {
        let input = (link.to_node.as_str(), link.to_port.as_str());
        let earlier = *first.entry(input).or_insert(link);
        if (&earlier.from_node, &earlier.from_port) != (&link.from_node, &link.from_port) {
            contested.entry(input).or_insert_with(|| BTreeSet::from([supplier(earlier)])).insert(supplier(link));
        }
    }
    let mut issues: Vec<_> = contested.into_iter().map(|((node, port), suppliers)| {
        let suppliers: Vec<_> = suppliers.into_iter().collect();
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
        "decide" => matches!(port, "text" | "image" | "decision"),
        _ => true,
    }
}

/// Steps a run may never reach, because a closed gate or an unchosen branch
/// upstream can switch them off. The Decide that does the switching always
/// runs, so it is not one of them. Indexed like `Graph::nodes`.
pub(crate) fn conditional_nodes(
    graph: &Graph,
    wiring: &Wiring,
    order: &[usize],
    branches: &BranchPlan,
    field: &FieldOf,
) -> Vec<bool> {
    let mut gates = vec![false; graph.nodes.len()];
    let mut conditional = vec![false; graph.nodes.len()];
    for &index in order {
        let inbound = || wiring.inbound[index].iter().map(|&link| &graph.links[link]);
        let behind = inbound().any(|link| {
            let source = wiring.source(link);
            gates[source] || conditional[source]
        });
        if behind || branches.is_routed(index) {
            conditional[index] = true;
            continue;
        }
        let node = &graph.nodes[index];
        if node.ty == "decide" && !node.is_branch_decider() {
            let wired = |port: &str| inbound().any(|link| link.to_port == port);
            gates[index] = (is_true(field(index, "gate")) || wired("gate"))
                && (field(index, "mode").is_some_and(|mode| is_word(&value_text(mode), "yesno")) || wired("mode"));
        }
    }
    conditional
}

/// Steps whose output a custom endpoint wrote, also when local steps only
/// passed it on. Indexed like `Graph::nodes`.
pub(crate) fn foreign_nodes(graph: &Graph, wiring: &Wiring, order: &[usize]) -> Vec<bool> {
    let mut foreign = vec![false; graph.nodes.len()];
    for &index in order {
        foreign[index] = match graph.nodes[index].spec().map(|spec| spec.runs) {
            Some(Runs::Endpoint) => true,
            Some(Runs::Network) => false,
            _ => wiring.inbound[index].iter().any(|&link| foreign[wiring.source(&graph.links[link])]),
        };
    }
    foreign
}

/// Wires certain to compete, whatever the steps answer. The rest is checked
/// when the step's inputs arrive.
pub(crate) fn static_competing_wires(
    graph: &Graph,
    wiring: &Wiring,
    order: &[usize],
    branches: &BranchPlan,
    field: &FieldOf,
) -> Vec<NanoodleError> {
    if competing_wires(&graph.links).is_empty() {
        return Vec::new();
    }
    let conditional = conditional_nodes(graph, wiring, order, branches, field);
    competing_wires(graph.links.iter().filter(|link| {
        wire_issue(graph, wiring, link).is_none() && !conditional[wiring.target(link)] && {
            let source = wiring.source(link);
            field(source, "onError").and_then(Value::as_str) != Some("skip")
                && always_emits(&graph.nodes[source].ty, &link.from_port)
        }
    }))
}
