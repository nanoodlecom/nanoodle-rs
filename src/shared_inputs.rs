//! Two wires into one input, before a run. They may share it when a yes or no,
//! or "run only if", lets only one of them through. A step where two are open
//! whatever is answered would stop once the steps before it are paid for.

use crate::branches::{is_answer, is_run_if, BranchPlan};
use crate::graph::{wire_issue, Wiring};
use crate::wires::{always_emits, competing_wires, is_gate, Known};
use crate::{Graph, Link, NanoodleError};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};

/// With more open answers than this before a step, they are not tried in all
/// their combinations.
const MAX_ASKED: usize = 8;

/// What a step or a wire does for one set of answers.
#[derive(Clone, Copy, PartialEq)]
enum State {
    Off,
    On,
    /// A gate, or a wire that nobody has read yet, can still switch it off.
    Maybe,
}

use State::{Maybe, Off, On};

/// Wires certain to compete, whatever the steps answer. A wire that may bring
/// nothing and a step that a gate may switch off are left to the run.
/// `conditional` are the steps that may not run.
pub(crate) fn static_competing_wires(
    graph: &Graph, wiring: &Wiring, order: &[usize], branches: &BranchPlan, known: &Known, conditional: &[bool],
) -> Vec<NanoodleError> {
    if competing_wires(&graph.links).is_empty() {
        return Vec::new();
    }
    let is_sure = |link: &Link| {
        let source = wiring.source(link);
        wire_issue(graph, wiring, link).is_none() && (known.field)(source, "onError").and_then(Value::as_str) != Some("skip")
            && always_emits(&graph.nodes[source].ty, &link.from_port)
    };
    let sure: Vec<bool> = graph.links.iter().map(is_sure).collect();
    let sure_links = || graph.links.iter().zip(&sure).filter(|(_, sure)| **sure).map(|(link, _)| link);
    let mut issues = competing_wires(sure_links().filter(|link| !conditional[wiring.target(link)]));
    if !competing_wires(sure_links()).is_empty() {
        let answers: Vec<bool> = graph.links.iter().map(|link| is_answer(link, &graph.nodes[wiring.source(link)])).collect();
        let numbers = open_answers(graph, wiring, order, known, &answers);
        issues.extend(Routes { graph, wiring, known, answers, numbers, plans: vec![StepPlan::default(); graph.nodes.len()] }.never_one_wire(order, branches, &sure, conditional));
        issues.sort_by(|a, b| a.message.cmp(&b.message));
    }
    issues
}

/// What only the run can tell: the side that a step answers, and whether a
/// wire that is no yes or no opens "run only if". By wire, the number of its
/// answer.
fn open_answers(graph: &Graph, wiring: &Wiring, order: &[usize], known: &Known, answers: &[bool]) -> Vec<Option<usize>> {
    let (mut numbers, mut by_key) = (vec![None; graph.links.len()], HashMap::new());
    for &node in order {
        for &index in &wiring.outbound[node] {
            let link = &graph.links[index];
            let is_open = || is_run_if(link) && known.opens.is_some_and(|opens| opens(link).is_none());
            if answers[index] || is_open() {
                let next = by_key.len();
                numbers[index] = Some(*by_key.entry((node, Some(&link.from_port).filter(|_| !answers[index]))).or_insert(next));
            }
        }
    }
    numbers
}

/// What a step does for every set of the open answers before it. Bit i of a
/// set is the answer number `asked[i]`: 1 for yes, or for a wire that opens
/// "run only if".
#[derive(Clone, Default)]
struct StepPlan {
    asked: Vec<usize>,
    /// None with too many answers. Then `is_unsure` tells whether something
    /// that is no answer can switch the step off.
    does: Option<Vec<State>>,
    /// The same for the wires into the step.
    wires: HashMap<usize, Vec<State>>,
    is_unsure: bool,
    /// It can close a gate behind it.
    is_gate: bool,
}

struct Routes<'a, 'k> {
    graph: &'a Graph,
    wiring: &'a Wiring<'a>,
    known: &'a Known<'k>,
    /// By wire: does it carry a yes or no?
    answers: Vec<bool>,
    numbers: Vec<Option<usize>>,
    /// By step, as far as they are made.
    plans: Vec<StepPlan>,
}

impl Routes<'_, '_> {
    /// The steps on a route where two wires come into one input for every set
    /// of answers with which the step runs. Only the open answers before a
    /// step count, so the work is 2 to the power of `MAX_ASKED` looks at each
    /// wire at most, however large the graph.
    fn never_one_wire(mut self, order: &[usize], branches: &BranchPlan, sure: &[bool], conditional: &[bool]) -> Vec<NanoodleError> {
        let mut issues = Vec::new();
        for &node in order {
            let links = &self.wiring.arriving[node];
            let plan = StepPlan { is_gate: is_gate(self.graph, node, links.iter().map(|&link| &self.graph.links[link]), self.known.field), ..self.plan(links, branches.selectors_of(node)) };
            if branches.is_routed(node) && conditional[node] {
                let sure_links = links.iter().copied().filter(|&link| sure[link]);
                let is_free = |&link: &usize| !self.answers[link] && !conditional[self.wiring.source(&self.graph.links[link])];
                issues.extend(match &plan.does {
                    Some(does) => self.clash(&sure_links.collect::<Vec<_>>(), does, &plan.wires),
                    None if plan.is_unsure => None,
                    None => self.competing(sure_links.filter(is_free)),
                });
            }
            self.plans[node] = plan;
        }
        issues
    }

    fn competing(&self, links: impl Iterator<Item = usize>) -> Option<NanoodleError> {
        competing_wires(links.map(|link| &self.graph.links[link])).into_iter().next()
    }

    fn is_unread(&self, link: usize) -> bool {
        self.known.opens.is_none() && is_run_if(&self.graph.links[link]) && !self.answers[link]
    }

    fn plan(&self, links: &[usize], selectors: &[Vec<usize>]) -> StepPlan {
        let before = |link: usize| &self.plans[self.wiring.source(&self.graph.links[link])];
        let mut all = BTreeSet::new();
        for &link in links {
            all.extend(self.numbers[link]);
            all.extend(&before(link).asked);
            if before(link).does.is_none() || all.len() > MAX_ASKED {
                let can_stop = |plan: &StepPlan| plan.is_gate || plan.does.as_ref().map_or(plan.is_unsure, |does| does.contains(&Maybe));
                let is_unsure = links.iter().any(|&link| self.is_unread(link) || can_stop(before(link)));
                return StepPlan { is_unsure, ..StepPlan::default() };
            }
        }
        let asked: Vec<usize> = all.into_iter().collect();
        let mut does = vec![On; 1 << asked.len()];
        let mut wires = HashMap::new();
        for &link in links {
            let (wire, earlier) = (&self.graph.links[link], before(link));
            let done = earlier.does.as_ref().expect("looked at above");
            let place = self.numbers[link].and_then(|number| asked.iter().position(|asked| *asked == number));
            let opens = usize::from(!(self.answers[link] && wire.from_port == "no"));
            let is_shut = is_run_if(wire) && !self.answers[link] && self.known.opens.is_some_and(|opens| opens(wire) == Some(false));
            let states: Vec<State> = (0..does.len()).map(|set| {
                // The same answers, as the step before counts them.
                let same = earlier.asked.iter().enumerate()
                    .filter(|(_, number)| asked.iter().position(|asked| asked == *number).is_some_and(|bit| set >> bit & 1 == 1)).map(|(bit, _)| 1 << bit).sum::<usize>();
                if is_shut || done[same] == Off || place.is_some_and(|bit| set >> bit & 1 != opens) {
                    Off
                } else if earlier.is_gate {
                    Maybe
                } else {
                    done[same]
                }
            }).collect();
            does.iter_mut().zip(&states).filter(|(_, state)| **state == Maybe).for_each(|(does, _)| *does = Maybe);
            wires.insert(link, states);
        }
        for some in selectors.iter().filter(|some| !some.is_empty()) {
            for (set, does) in does.iter_mut().enumerate() {
                let mut open = some.iter().filter(|link| wires[link][set] != Off).peekable();
                if open.peek().is_none() {
                    *does = Off;
                } else if *does != Off && open.all(|&link| self.is_unread(link)) {
                    *does = Maybe;
                }
            }
        }
        StepPlan { asked, does: Some(does), wires, ..StepPlan::default() }
    }

    /// The error for a step that never runs with one open wire into each
    /// input.
    fn clash(&self, links: &[usize], does: &[State], wires: &HashMap<usize, Vec<State>>) -> Option<NanoodleError> {
        let mut inputs: HashMap<&str, HashMap<(&str, &str), &Vec<State>>> = HashMap::new();
        for &link in links {
            let wire = &self.graph.links[link];
            if !is_run_if(wire) {
                inputs.entry(&wire.to_port).or_default().insert((&wire.from_node, &wire.from_port), &wires[&link]);
            }
        }
        let clashes = |set: usize| inputs.values().any(|suppliers| suppliers.values().filter(|wire| wire[set] != Off).count() > 1);
        if does.iter().enumerate().any(|(set, state)| *state != Off && !clashes(set)) {
            return None;
        }
        let last = does.iter().rposition(|state| *state == On)?;
        self.competing(links.iter().copied().filter(|link| wires[link][last] != Off))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Graph;
    use serde_json::json;
    use std::collections::BTreeSet;

    type Opens<'a> = Option<&'a dyn Fn(&Link) -> Option<bool>>;
    const BOTH: [&str; 2] = ["a.text>end.prompt", "b.text>end.prompt"];
    const CLASH: [&str; 1] = ["input end.prompt has competing wires from a.text, b.text. Leave one active wire for this input."];
    const NOBODY_KNOWS: Opens = Some(&|_| None);

    /// `a.text>b.prompt` is a wire. The type of a step is the start of its id,
    /// and `llm` for any other id.
    fn issues(wires: &[String], opens: Opens) -> Vec<String> {
        let end = |end: &str| { let (node, port) = end.split_once('.').unwrap(); json!({ "node": node, "port": port }) };
        let ends: Vec<(&str, &str)> = wires.iter().map(|wire| wire.split_once('>').unwrap()).collect();
        let ids: BTreeSet<&str> = ends.iter().flat_map(|(from, to)| [from, to]).map(|end| end.split_once('.').unwrap().0).collect();
        let ty = |id: &str| ["text", "compare"].into_iter().find(|ty| id.starts_with(ty)).unwrap_or("llm");
        let nodes: Vec<_> = ids.into_iter().map(|id| json!({ "id": id, "type": ty(id), "fields": {} })).collect();
        let links: Vec<_> = ends.iter().map(|(from, to)| json!({ "from": end(from), "to": end(to) })).collect();
        let graph: Graph = crate::materialize(&json!({ "nodes": nodes, "links": links })).unwrap();
        let wiring = Wiring::new(&graph);
        let order = wiring.order(&graph).unwrap();
        let branches = BranchPlan::new(&graph, &wiring, &order).unwrap();
        let known = Known { field: &|node, field| graph.nodes[node].fields.get(field), opens };
        let conditional = crate::wires::conditional_nodes(&graph, &wiring, &order, &known);
        static_competing_wires(&graph, &wiring, &order, &branches, &known, &conditional).into_iter().map(|issue| issue.message).collect()
    }

    fn with_both(wires: &[&str]) -> Vec<String> {
        wires.iter().chain(&BOTH).map(|wire| (*wire).to_owned()).collect()
    }

    #[test]
    fn a_wire_that_opens_run_only_if_counts_as_soon_as_the_inputs_are_read() {
        let wires = with_both(&["text.text>a.runIf", "text.text>b.runIf"]);
        assert_eq!(issues(&wires, NOBODY_KNOWS), CLASH);
        assert_eq!(issues(&wires, Some(&|_| Some(true))), CLASH);
        // The step that waits for both never runs.
        assert_eq!(issues(&wires, Some(&|_| Some(false))), [""; 0]);
        // Loading does not judge texts that a run can replace.
        assert_eq!(issues(&wires, None), [""; 0]);
    }

    #[test]
    fn each_output_of_a_step_is_an_answer_of_its_own() {
        assert_eq!(issues(&with_both(&["w.text>a.runIf", "w.reasoning>b.runIf"]), NOBODY_KNOWS), [""; 0]);
        assert_eq!(issues(&with_both(&["compare.yes>a.runIf", "compare.no>b.runIf"]), NOBODY_KNOWS), [""; 0]);
        assert_eq!(issues(&with_both(&["compare.yes>a.runIf", "compare.yes>b.runIf"]), NOBODY_KNOWS), CLASH);
    }

    #[test]
    fn the_answers_are_counted_for_each_step_and_the_work_does_not_grow_with_the_graph() {
        const MANY: usize = 1000;
        let mut wires = Vec::new();
        for i in 0..MANY {
            wires.extend([format!("text.text>compare{i}.text"), format!("compare{i}.yes>s{i}.prompt")]);
            if i > 0 {
                wires.push(format!("s{}.text>s{i}.system", i - 1)); // so the last step is behind all of them
            }
        }
        let behind = format!("s{}.text>end.runIf", MANY - 1);
        let more = |own: &[&str]| wires.iter().cloned().chain(with_both(own)).collect::<Vec<_>>();
        assert_eq!(issues(&more(&["compare7.yes>a.runIf", "compare7.yes>b.runIf"]), NOBODY_KNOWS), CLASH);
        assert_eq!(issues(&more(&[&behind, "compare7.yes>a.runIf", "compare7.no>b.runIf"]), NOBODY_KNOWS), [""; 0]);
        // Two results that always come are refused behind any number of answers.
        assert_eq!(issues(&more(&[&behind]), NOBODY_KNOWS), CLASH);
    }

    #[test]
    fn one_input_with_very_many_wires_is_read_once_for_each_set_of_answers() {
        let wire = |i: usize| format!("compare{}.{}>end.{}", i % 8, if i % 3 > 0 { "yes" } else { "no" }, if i % 2 > 0 { "prompt" } else { "runIf" });
        // Each step before it brings either its yes or its no, so four values
        // always come.
        assert_eq!(issues(&(0..5000).map(wire).collect::<Vec<_>>(), NOBODY_KNOWS).len(), 1);
    }
}
