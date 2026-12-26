//! Which wires compete for one input, and which steps a run may never reach.

use crate::branches::{answers_yes_no, is_answer, is_run_if, BranchPlan};
use crate::graph::{wire_issue, Wiring};
use crate::spec::Runs;
use crate::values::{is_true, is_word, value_text};
use crate::{ErrorCode, Graph, Link, NanoodleError};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};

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
    /// without an answer. None when only the run can tell.
    pub opens: &'a dyn Fn(&Link) -> Option<bool>,
}

/// Steps a run may never reach, because a closed gate, an unchosen branch or a
/// blank wire into "run only if" can switch them off. The step that does the
/// switching always runs, so it is not one of them. With `active`, every
/// answer is given: the wires into each step that deliver then, None for a
/// step that is passed over. Indexed like `Graph::nodes`.
pub(crate) fn conditional_nodes(
    graph: &Graph, wiring: &Wiring, order: &[usize], known: &Known, active: Option<&[Option<Vec<usize>>]>,
) -> Vec<bool> {
    let mut gates = vec![false; graph.nodes.len()];
    let mut conditional = vec![false; graph.nodes.len()];
    let answers = |link: &Link| is_answer(link, &graph.nodes[wiring.source(link)]);
    for &index in order {
        let links = || match active {
            Some(active) => active[index].as_deref().unwrap_or_default(),
            None => &wiring.arriving[index],
        }.iter().map(|&link| &graph.links[link]);
        let mut opens = links().filter(|link| is_run_if(link)).peekable();
        let is_asked = opens.peek().is_some()
            && !opens.any(|link| if answers(link) { active.is_some() } else { (known.opens)(link) == Some(true) });
        let is_routed = active.is_none() && links().any(|link| !is_run_if(link) && answers(link));
        let is_behind = |link: &Link| {
            let source = wiring.source(link);
            gates[source] || conditional[source]
        };
        if is_asked || is_routed || links().any(is_behind) {
            conditional[index] = true;
            continue;
        }
        let node = &graph.nodes[index];
        if node.ty == "decide" && !answers_yes_no(node) {
            let wired = |port: &str| links().any(|link| link.to_port == port);
            let field = known.field;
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
    graph: &Graph, wiring: &Wiring, order: &[usize], branches: &BranchPlan, known: &Known,
) -> Vec<NanoodleError> {
    if competing_wires(&graph.links).is_empty() {
        return Vec::new();
    }
    let conditional = conditional_nodes(graph, wiring, order, known, None);
    let sure: Vec<bool> = graph.links.iter().map(|link| {
        wire_issue(graph, wiring, link).is_none() && {
            let source = wiring.source(link);
            (known.field)(source, "onError").and_then(Value::as_str) != Some("skip")
                && always_emits(&graph.nodes[source].ty, &link.from_port)
        }
    }).collect();
    let sure_links = || graph.links.iter().zip(&sure).filter(|(_, sure)| **sure).map(|(link, _)| link);
    let mut issues = competing_wires(sure_links().filter(|link| !conditional[wiring.target(link)]));
    if !competing_wires(sure_links()).is_empty() {
        issues.extend(broken_joins(graph, wiring, order, branches, known, &sure));
        issues.sort_by(|a, b| a.message.cmp(&b.message));
    }
    issues
}

/// With more steps that answer yes or no than this, a broken join is only
/// found when the run gets there.
const MAX_ROUTERS: usize = 8;

/// Two wires may share an input when a yes or no runs only one of them. Steps
/// where both are active whatever is answered stop with "competing wires"
/// once the steps before them are paid for. Each set of answers is tried the
/// way a run reads it. Steps behind a gate are left alone, because they may
/// not run at all, and so are those that only a wire that can turn out blank
/// opens. `sure` says which wires always bring something.
fn broken_joins(
    graph: &Graph, wiring: &Wiring, order: &[usize], branches: &BranchPlan, known: &Known, sure: &[bool],
) -> Vec<NanoodleError> {
    let routers: Vec<usize> = order.iter().copied().filter(|&index| answers_yes_no(&graph.nodes[index])).collect();
    if routers.len() > MAX_ROUTERS {
        return Vec::new();
    }
    let blank: Vec<bool> = graph.links.iter().enumerate()
        .map(|(index, link)| branches.wants_something(index, link) && (known.opens)(link) == Some(false)).collect();
    let (mut stuck, mut fine) = (HashMap::new(), HashSet::new());
    for answers in 0..1_u32 << routers.len() {
        let answer = |index: usize| {
            let place = routers.iter().position(|&router| router == index)?;
            Some(if answers >> place & 1 == 1 { "yes" } else { "no" })
        };
        // The wires into each step that are open. None when it is passed over.
        let mut active: Vec<Option<Vec<usize>>> = vec![Some(Vec::new()); graph.nodes.len()];
        for &index in order {
            let is_closed = |link: usize| {
                let source = wiring.source(&graph.links[link]);
                active[source].is_none() || blank[link] || branches.answer_closes(link, &graph.links[link], answer(source))
            };
            active[index] = branches.passed_over(index, is_closed).is_none()
                .then(|| wiring.arriving[index].iter().copied().filter(|&link| !is_closed(link)).collect());
        }
        let unsure = conditional_nodes(graph, wiring, order, known, Some(&active));
        for (index, open) in active.iter().enumerate().filter(|(index, _)| branches.is_routed(*index)) {
            let Some(open) = open else { continue };
            match competing_wires(open.iter().filter(|&&link| sure[link]).map(|&link| &graph.links[link])).into_iter().next() {
                Some(issue) if !unsure[index] => drop(stuck.insert(index, issue)),
                Some(_) => {}
                None => drop(fine.insert(index)),
            }
        }
    }
    stuck.into_iter().filter(|(index, _)| !fine.contains(index)).map(|(_, issue)| issue).collect()
}
