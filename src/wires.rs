//! Which wires compete for one input, and which steps a run may never reach.

use crate::branches::BranchPlan;
use crate::graph::{wire_issue, Wiring};
use crate::spec::Runs;
use crate::values::{is_true, is_word, value_text};
use crate::{ErrorCode, Graph, Link, NanoodleError};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};

/// Reads a node's field as the run will see it: node position, field name.
pub(crate) type FieldOf<'a> = dyn Fn(usize, &str) -> Option<&'a Value> + 'a;

/// One input can receive one value. Repeated copies of a wire share a supplier.
pub(crate) fn competing_wires<'a>(links: impl IntoIterator<Item = &'a Link>) -> Vec<NanoodleError> {
    let mut first: HashMap<(&str, &str), &Link> = HashMap::new();
    // An id and a port can both have dots in them.
    let mut contested: HashMap<(&str, &str), BTreeSet<(String, &str)>> = HashMap::new();
    fn supplier(link: &Link) -> (String, &str) {
        (format!("{}.{}", link.from_node, link.from_port), &link.from_port)
    }
    for link in links {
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

/// Steps a run may never reach, because a closed gate or an unchosen branch
/// upstream can switch them off. The Decide that does the switching always
/// runs, so it is not one of them. Without `branches` only gates count.
/// Indexed like `Graph::nodes`.
pub(crate) fn conditional_nodes(
    graph: &Graph,
    wiring: &Wiring,
    order: &[usize],
    branches: Option<&BranchPlan>,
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
        if behind || branches.is_some_and(|branches| branches.is_routed(index)) {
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

/// The custom endpoints that wrote what each step puts out, also when a local
/// step or a Decide only passed it on. Indexed like `Graph::nodes`.
pub(crate) fn foreign_writers(graph: &Graph, wiring: &Wiring, order: &[usize]) -> Vec<BTreeSet<usize>> {
    let mut writers = vec![BTreeSet::new(); graph.nodes.len()];
    for &index in order {
        writers[index] = match graph.nodes[index].spec().map(|spec| spec.runs) {
            Some(Runs::Endpoint) => BTreeSet::from([index]),
            Some(Runs::Network) if graph.nodes[index].ty != "decide" => BTreeSet::new(),
            _ => wiring.inbound[index].iter().flat_map(|&link| &writers[wiring.source(&graph.links[link])]).copied().collect(),
        };
    }
    writers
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
    let conditional = conditional_nodes(graph, wiring, order, Some(branches), field);
    let sure: Vec<bool> = graph.links.iter().map(|link| {
        wire_issue(graph, wiring, link).is_none() && {
            let source = wiring.source(link);
            field(source, "onError").and_then(Value::as_str) != Some("skip")
                && always_emits(&graph.nodes[source].ty, &link.from_port)
        }
    }).collect();
    let sure_links = || graph.links.iter().zip(&sure).filter(|(_, sure)| **sure).map(|(link, _)| link);
    let mut issues = competing_wires(sure_links().filter(|link| !conditional[wiring.target(link)]));
    if !competing_wires(sure_links()).is_empty() {
        issues.extend(broken_joins(graph, wiring, order, branches, field, &sure));
        issues.sort_by(|a, b| a.message.cmp(&b.message));
    }
    issues
}

/// With more branching Decides than this, a broken join is only found when
/// the run gets there.
const MAX_ROUTERS: usize = 8;

/// Two wires may share an input when a Decide runs only one of them. Steps
/// where both are active whatever is answered stop with "competing wires"
/// once the steps before them are paid for. Each set of answers is tried the
/// way a run reads it. Steps behind a gate are left alone, because they may
/// not run at all. `sure` says which wires always bring something.
fn broken_joins(
    graph: &Graph,
    wiring: &Wiring,
    order: &[usize],
    branches: &BranchPlan,
    field: &FieldOf,
    sure: &[bool],
) -> Vec<NanoodleError> {
    let routers: Vec<usize> = order.iter().copied().filter(|&index| graph.nodes[index].is_branch_decider()).collect();
    if routers.len() > MAX_ROUTERS {
        return Vec::new();
    }
    let behind_gate = conditional_nodes(graph, wiring, order, None, field);
    let (mut stuck, mut fine) = (HashMap::new(), HashSet::new());
    for answers in 0..1_u32 << routers.len() {
        let answer = |index: usize| {
            let place = routers.iter().position(|&router| router == index)?;
            Some(if answers >> place & 1 == 1 { "yes" } else { "no" })
        };
        let mut skipped = vec![false; graph.nodes.len()];
        for &index in order {
            let is_closed = |link: usize| {
                let source = wiring.source(&graph.links[link]);
                skipped[source] || branches.answer_closes(link, &graph.links[link], answer(source))
            };
            if branches.is_closed(index, is_closed) {
                skipped[index] = true;
            } else if branches.is_routed(index) && !behind_gate[index] {
                let active = wiring.inbound[index].iter().filter(|&&link| sure[link] && !is_closed(link)).map(|&link| &graph.links[link]);
                match competing_wires(active).into_iter().next() {
                    Some(issue) => drop(stuck.insert(index, issue)),
                    None => drop(fine.insert(index)),
                }
            }
        }
    }
    stuck.into_iter().filter(|(index, _)| !fine.contains(index)).map(|(_, issue)| issue).collect()
}
