//! Which steps a Decide's Yes and No wires open and close.

use crate::graph::Wiring;
use crate::{ErrorCode, Graph, Link, NanoodleError, Result};

/// Explicit Yes/No wires control entry to a branch. Further downstream, any
/// active routed input opens a join. Ordinary inputs never open a branch.
pub(crate) struct BranchPlan {
    /// By wire: does it leave a Decide's Yes or No port?
    direct: Vec<bool>,
    /// By node: the wires that decide whether it runs. Empty when it always does.
    controls: Vec<Vec<usize>>,
}

fn is_branch_port(port: &str) -> bool {
    port == "yes" || port == "no"
}

impl BranchPlan {
    pub fn new(graph: &Graph, wiring: &Wiring, order: &[usize]) -> Result<Self> {
        let mut direct = vec![false; graph.links.len()];
        for (index, link) in graph.links.iter().enumerate().filter(|(_, link)| is_branch_port(&link.from_port)) {
            let Some(source) = wiring.by_id.get(link.from_node.as_str()).map(|&source| &graph.nodes[source]) else { continue };
            if source.ty != "decide" {
                continue;
            }
            if !source.is_branch_decider() {
                return Err(NanoodleError::with_code(ErrorCode::DecideBranch, format!(
                    "node {}: enable branching on Decide to wire {}", source.id, link.from_port
                )));
            }
            direct[index] = true;
        }
        let mut controls = vec![Vec::new(); graph.nodes.len()];
        if direct.contains(&true) {
            for &node in order {
                let inbound = &wiring.inbound[node];
                let mut routes: Vec<usize> = inbound.iter().copied().filter(|&link| direct[link]).collect();
                if routes.is_empty() {
                    routes.extend(inbound.iter().filter(|&&link| !controls[wiring.source(&graph.links[link])].is_empty()));
                }
                controls[node] = routes;
            }
        }
        Ok(BranchPlan { direct, controls })
    }

    pub fn is_routed(&self, node: usize) -> bool {
        !self.controls[node].is_empty()
    }

    /// Is the node on a branch that was not chosen? `closed` answers for one wire.
    pub fn is_closed(&self, node: usize, closed: impl Fn(usize) -> bool) -> bool {
        self.is_routed(node) && self.controls[node].iter().all(|&link| closed(link))
    }

    /// Does the Decide's answer switch this wire off?
    pub fn answer_closes(&self, index: usize, link: &Link, answer: Option<&str>) -> bool {
        self.direct[index] && answer.is_some_and(|answer| is_branch_port(answer) && answer != link.from_port)
    }
}
