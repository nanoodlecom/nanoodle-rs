//! Which steps an answer or a "run only if" wire keeps from running.

use crate::graph::Wiring;
use crate::spec::node_spec;
use crate::values::is_blank;
use crate::{ErrorCode, Graph, Link, NanoodleError, Node, Result};
use serde_json::Value;

/// The input port that only says whether a step runs. Its wires bring no
/// value and set no field.
pub(crate) const RUN_IF: &str = "runIf";

pub(crate) fn is_run_if(link: &Link) -> bool {
    link.to_port == RUN_IF
}

/// Does this type of step take such wires? Those that hold what the user puts
/// in always run.
pub(crate) fn takes_run_if(ty: &str) -> bool {
    node_spec(ty).is_some_and(|spec| spec.run_if)
}

/// Does this step answer on one of its two ports, yes and no?
pub(crate) fn answers_yes_no(node: &Node) -> bool {
    node.ty == "compare" || node.ty == "decide" && node.fields.get("branch") == Some(&Value::Bool(true))
}

fn is_branch_port(port: &str) -> bool {
    port == "yes" || port == "no"
}

/// Is this a wire from such an answer?
pub(crate) fn is_answer(link: &Link, source: &Node) -> bool {
    is_branch_port(&link.from_port) && answers_yes_no(source)
}

/// Does this bring nothing to a "run only if"? A list without anything in it
/// does not.
pub(crate) fn brings_nothing(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Array(items)) => items.iter().all(|item| brings_nothing(Some(item))),
        value => is_blank(value),
    }
}

/// A step has up to two sets of wires that can keep it from running, and
/// needs an open one in each: its "run only if" wires, and, of the others,
/// the Yes/No wires. Further downstream, where no Yes/No wire arrives, any
/// active routed input opens a join. Ordinary inputs never open a branch.
pub(crate) struct BranchPlan {
    /// By wire: does it carry an answer?
    answers: Vec<bool>,
    /// By node, the "run only if" wires first. Both are empty for a step that
    /// always runs.
    sets: Vec<[Vec<usize>; 2]>,
}

impl BranchPlan {
    pub fn new(graph: &Graph, wiring: &Wiring, order: &[usize]) -> Result<Self> {
        let mut answers = vec![false; graph.links.len()];
        for (index, link) in graph.links.iter().enumerate().filter(|(_, link)| is_branch_port(&link.from_port)) {
            let Some(source) = wiring.by_id.get(link.from_node.as_str()).map(|&source| &graph.nodes[source]) else { continue };
            if source.ty == "decide" && !answers_yes_no(source) {
                return Err(NanoodleError::with_code(ErrorCode::DecideBranch, format!(
                    "node {}: enable branching on Decide to wire {}", source.id, link.from_port
                )));
            }
            answers[index] = is_answer(link, source);
        }
        let mut sets: Vec<[Vec<usize>; 2]> = vec![Default::default(); graph.nodes.len()];
        for &node in order {
            let (opens, others): (Vec<_>, Vec<_>) = wiring.arriving[node].iter().copied().partition(|&link| is_run_if(&graph.links[link]));
            let sides: Vec<_> = others.iter().copied().filter(|&link| answers[link]).collect();
            let is_routed = |link: usize| sets[wiring.source(&graph.links[link])].iter().any(|set| !set.is_empty());
            let routes = if sides.is_empty() { others.into_iter().filter(|&link| is_routed(link)).collect() } else { sides };
            sets[node] = [opens, routes];
        }
        Ok(BranchPlan { answers, sets })
    }

    pub fn is_routed(&self, node: usize) -> bool {
        self.sets[node].iter().any(|set| !set.is_empty())
    }

    /// The sets of wires of a step that each need an open one. A set without
    /// wires asks for nothing.
    pub fn selectors_of(&self, node: usize) -> &[Vec<usize>] {
        &self.sets[node]
    }

    /// Is the node passed over? Then with true when "run only if" said no,
    /// and false when its branch was not chosen. `closed` answers for one
    /// wire.
    pub fn passed_over(&self, node: usize, closed: impl Fn(usize) -> bool) -> Option<bool> {
        let shut = |set: &Vec<usize>| !set.is_empty() && set.iter().all(|&link| closed(link));
        self.sets[node].iter().position(shut).map(|set| set == 0)
    }

    /// Does the answer of the step before switch this wire off?
    pub fn answer_closes(&self, index: usize, link: &Link, answer: Option<&str>) -> bool {
        self.answers[index] && answer.is_some_and(|answer| is_branch_port(answer) && answer != link.from_port)
    }

    /// Is the wire one into "run only if" that has to bring something?
    pub fn wants_something(&self, index: usize, link: &Link) -> bool {
        is_run_if(link) && !self.answers[index]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_list_brings_something_when_one_of_its_items_is_there() {
        for (value, nothing) in [(json!(["", "data:,x"]), false), (json!(["", " "]), true), (json!([]), true), (json!(" "), true), (json!("no"), false)] {
            assert_eq!(brings_nothing(Some(&value)), nothing, "{value}");
        }
    }
}
