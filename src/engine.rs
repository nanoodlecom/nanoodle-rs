//! Runs a graph: preflight, scheduling, and the result.

use crate::branches::*;
use crate::graph::*;
use crate::io::*;
use crate::nodes::decide::branch_decider;
use crate::nodes::*;
use crate::*;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Default)]
pub struct NodeRecord {
    pub status: String, // done | error | gated | skipped
    pub out: Map<String, Value>,
    pub error: Option<String>,
    pub cost: Option<f64>,
}

#[derive(Debug, Default)]
pub struct RunResult {
    pub outputs: Map<String, Value>,
    pub nodes: HashMap<String, NodeRecord>,
    pub errors: Vec<String>,
    pub cost_usd: f64,
}

/// What a node's step needs, gathered from the run state under a brief lock:
/// the scheduler hands this to a worker, which executes it lock-free.
pub(crate) enum Gathered {
    /// comment nodes never run.
    Comment,
    /// An upstream failure or competing active wires prevent execution.
    InputError(String),
    /// An upstream gated shut (or was gate-skipped): skipped, unbilled.
    Blocked,
    /// Inputs + the effective node (field overrides applied).
    Ready { node: Node, inputs: HashMap<String, Value> },
}

/// Gather a node's inputs + field overrides from links (JS: every wired
/// value is visible in `inp`; non-input ports additionally override the
/// field). Only the single wired Value is cloned per link.
pub(crate) fn gather_step<'a>(
    node: &Node,
    graph: &Graph,
    outputs_by_node: &HashMap<String, Map<String, Value>>,
    records: &HashMap<String, NodeRecord>,
    links: impl Iterator<Item = &'a Link> + Clone,
    frame_floor: Option<i64>,
) -> Gathered {
    if node.ty == "comment" {
        return Gathered::Comment;
    }
    let mut inputs: HashMap<String, Value> = HashMap::new();
    let mut effective: Option<Node> = None;
    let mut failed: Option<String> = None;
    let mut skipped_err: Vec<String> = Vec::new();
    let mut skipped_in = 0usize;
    let mut gate_blocked = false;
    let mut inbound = 0usize;
    let mut repeated_input = false;
    let emitted_value = |link: &Link| outputs_by_node
        .get(&link.from_node)
        .and_then(|out| out.get(&link.from_port))
        .filter(|value| !value.is_null());
    for l in links.clone() {
        inbound += 1;
        if let Some(rec) = records.get(&l.from_node) {
            // display name only matters for failure bookkeeping — stay lazy
            // on the hot path (every link of every node passes through here)
            let src_name = || {
                graph
                    .nodes
                    .iter()
                    .find(|n| n.id == l.from_node)
                    .map(|n| n.display_name())
                    .unwrap_or_else(|| l.from_node.clone())
            };
            match rec.status.as_str() {
                // a real failure upstream wins over a gate (JS workflow.mjs)
                "error" => {
                    if failed.is_none() {
                        failed = Some(src_name());
                    }
                }
                // onError:"skip" records carry their error under "skipped"
                "skipped" if rec.error.is_some() => {
                    skipped_in += 1;
                    let name = src_name();
                    if !skipped_err.contains(&name) {
                        skipped_err.push(name);
                    }
                }
                "skipped" | "gated" => gate_blocked = true,
                _ => {}
            }
        }
        let Some(v) = emitted_value(l).cloned() else { continue; };
        repeated_input |= inputs.insert(l.to_port.clone(), v.clone()).is_some();
        // The endpoint resolver needs the authored base URL and mode even
        // when a wire supplies a relative path or leaves its mode blank.
        let endpoint_route = node.ty == "endpoint" && matches!(l.to_port.as_str(), "url" | "mode");
        if !is_input_port(node, &l.to_port)
            && !endpoint_route
            && !(node.ty == "decide" && l.to_port == "branch")
        {
            effective
                .get_or_insert_with(|| node.clone())
                .fields
                .insert(l.to_port.clone(), v);
        }
    }
    if let Some(name) = failed {
        return Gathered::InputError(format!("upstream failed: {name}"));
    }
    if inbound > 0 && skipped_in == inbound {
        return Gathered::InputError(format!("all inputs were skipped after failing: {}", skipped_err.join(", ")));
    }
    if gate_blocked {
        return Gathered::Blocked;
    }
    if repeated_input {
        let emitted = links.filter(|link| emitted_value(link).is_some());
        if let Some(issue) = competing_input_issues(emitted).into_iter().next() {
            return Gathered::InputError(issue);
        }
    }
    let mut effective = effective.unwrap_or_else(|| node.clone());
    // Outgoing frame wires set a minimum on the resolved count, including a wired count.
    if let Some(floor) = frame_floor.filter(|&floor| floor > local_media::vframes_count(&effective)) {
        effective.fields.insert("frames".into(), json!(floor));
    }
    Gathered::Ready { node: effective, inputs }
}

/// Execute a gathered step: returns (record, out, blocks_downstream, error).
pub(crate) fn execute_step(g: Gathered, ctx: &Ctx) -> (NodeRecord, Map<String, Value>, bool, Option<String>) {
    match g {
        Gathered::Comment => (
            NodeRecord { status: "skipped".into(), out: Map::new(), error: None, cost: None },
            Map::new(),
            false,
            None,
        ),
        Gathered::Blocked => (
            NodeRecord { status: "skipped".into(), out: Map::new(), error: None, cost: None },
            Map::new(),
            true,
            None,
        ),
        Gathered::InputError(msg) => {
            (
                NodeRecord { status: "error".into(), out: Map::new(), error: Some(msg.clone()), cost: None },
                Map::new(),
                true,
                Some(msg),
            )
        }
        Gathered::Ready { node, inputs } => match run_node(&node, &inputs, ctx) {
            Ok(NodeOutcome::Done(out, cost)) => (
                NodeRecord { status: "done".into(), out: out.clone(), error: None, cost },
                out,
                false,
                None,
            ),
            Ok(NodeOutcome::Gated(out, cost)) => (
                NodeRecord { status: "gated".into(), out: out.clone(), error: None, cost },
                out,
                true,
                None,
            ),
            Err(e) => {
                // fields.onError:"skip" — the failure is recorded (and counted
                // in errors) but the node lands as skipped; dependents see
                // empty ports and run on whatever else they have (JS).
                if node.field_str("onError").as_deref() == Some("skip") && !branch_decider(&node) {
                    (
                        NodeRecord { status: "skipped".into(), out: Map::new(), error: Some(e.message.clone()), cost: e.cost },
                        Map::new(),
                        false,
                        Some(e.message),
                    )
                } else {
                    (
                        NodeRecord { status: "error".into(), out: Map::new(), error: Some(e.message.clone()), cost: e.cost },
                        Map::new(),
                        true,
                        Some(e.message),
                    )
                }
            }
        },
    }
}

/// Shared scheduler state: workers gather a ready node's inputs under the
/// lock, execute lock-free, then record and release dependents.
pub(crate) struct SchedState {
    pub(crate) outputs_by_node: HashMap<String, Map<String, Value>>,
    pub(crate) records: HashMap<String, NodeRecord>,
    pub(crate) errors: Vec<String>,
    pub(crate) cost: f64,
    pub(crate) pending: HashMap<String, usize>,
    pub(crate) ready: std::collections::VecDeque<String>,
    pub(crate) recorded: usize,
    pub(crate) branch_skipped: HashSet<String>,
}

/// Run a materialized graph; unknown types fail fast exactly like JS run().
/// Scheduler: a persistent worker pool (≤32, main thread included). A node
/// becomes ready when every node wired into it has a record, and it starts
/// the moment a worker frees — finer-grained than wave barriers, same
/// observable semantics (the JS engine's allSettled shape): a node only ever
/// reads its own upstreams' final outputs, so statuses, gating and cost are
/// identical to a sequential topo walk; only the wall clock changes.
/// JS io.mjs keyAllocator: the first of base, "base 2", "base 3", … that is
pub fn run(graph: &Graph, ctx: &Ctx) -> std::result::Result<RunResult, RunFailure> {
    if let Some(n) = graph.nodes.iter().find(|n| n.unknown) {
        return Err(NanoodleError(format!(
            "node {}: unknown node type '{}' — this graph needs a newer nanoodle library",
            n.id, n.ty
        ))
        .into());
    }
    let by_id: HashMap<&str, &Node> = graph.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    // Validate the current links, including graphs built or edited through the Rust API.
    for link in &graph.links {
        if let Some(message) = wire_issue(&by_id, link) {
            return Err(NanoodleError(message).into());
        }
    }
    // Validate static model choices before an upstream song can incur a
    // charge. A wired model is checked against its actual value in run_llm.
    for link in graph.links.iter().filter(|link| {
        matches!(link.to_port.as_str(), "audio" | "video")
            && by_id.get(link.to_node.as_str()).is_some_and(|node| node.ty == "llm")
    }) {
        if link.to_port == "video" {
            return Err(NanoodleError(format!(
                "{link} uses unsupported LLM input {:?} in the Rust executor", link.to_port
            )).into());
        }
        if !graph.links.iter().any(|wire| wire.to_node == link.to_node && wire.to_port == "model") {
            audio::check_chat_model(ctx, &mdl(by_id[link.to_node.as_str()])?)?;
        }
    }
    let order = topo_sort(graph)?; // cycle check (names the cyclic nodes)
    let branches = BranchPlan::new(graph, &order, &by_id)?;
    if has_repeated_input(&graph.links) {
        if let Some(issue) = preflight_competing_inputs(graph, &order, &by_id, &branches).into_iter().next() {
            return Err(NanoodleError(issue).into());
        }
    }
    let total = graph.nodes.len();

    // A step with no model fails as soon as it starts, often after earlier
    // steps have billed. Find it first. A model on a wire, a step that skips
    // its own failure and a step a Decide can switch off are still checked
    // when they run.
    let wired_model: HashSet<&str> = graph.links.iter()
        .filter(|link| link.to_port == "model")
        .map(|link| link.to_node.as_str())
        .collect();
    let conditional = conditional_nodes(graph, &order, &branches);
    if let Some(node) = graph.nodes.iter().find(|node| {
        MODEL_STEPS.contains(&node.ty.as_str())
            && model_of(node).trim().is_empty()
            && !wired_model.contains(node.id.as_str())
            && node.field_str("onError").as_deref() != Some("skip")
            && !conditional.contains(node.id.as_str())
    }) {
        return Err(NanoodleError(format!("pick a model first (node {})", node.id)).into());
    }

    // Required-input validation (JS workflow.run): a derived input whose
    // field is empty and has no default fails the run before anything runs.
    // (No caller inputs in this entry point — explicit set is empty, and
    // field/default backfill is already mirrored inside the node runners.)
    for e in derive_inputs(graph) {
        if e.optional {
            continue;
        }
        let v = by_id[e.node_id.as_str()].fields.get(&e.field);
        let empty = match v {
            None | Some(Value::Null) => true,
            Some(Value::String(s)) => s.trim().is_empty(),
            Some(_) => false,
        };
        if !empty {
            continue;
        }
        let def_fills = matches!(&e.def, Some(Value::String(s)) if !s.is_empty())
            || matches!(&e.def, Some(x) if !matches!(x, Value::Null));
        if !def_fills {
            return Err(NanoodleError(format!(
                "missing required input \"{}\" ({}.{})",
                e.key, e.node_id, e.field
            ))
            .into());
        }
    }

    // Readiness bookkeeping: count each node's distinct upstream nodes once;
    // a node becomes ready when that count drains to zero. (The first cut
    // rescanned nodes × links on every wave — O(waves · nodes · links), which
    // made a 500-node local chain cost ~200 ms of pure scheduling.)
    let mut pending: HashMap<String, usize> =
        graph.nodes.iter().map(|n| (n.id.clone(), 0)).collect();
    let mut dependents: HashMap<String, Vec<String>> = HashMap::new();
    let mut frame_floors: HashMap<&str, i64> = HashMap::new();
    {
        let mut seen: HashSet<(&str, &str)> = HashSet::new();
        for l in &graph.links {
            let source = l.from_node.as_str();
            if by_id.get(source).is_some_and(|n| n.ty == "vframes") {
                if let Some(floor) = local_media::frame_output_index(&l.from_port) {
                    let count = frame_floors.entry(source).or_insert(1);
                    *count = (*count).max(floor);
                }
            }
            if seen.insert((source, l.to_node.as_str())) {
                if let Some(p) = pending.get_mut(&l.to_node) {
                    *p += 1;
                }
                dependents
                    .entry(l.from_node.clone())
                    .or_default()
                    .push(l.to_node.clone());
            }
        }
    }
    let ready: std::collections::VecDeque<String> = graph
        .nodes
        .iter()
        .filter(|n| pending[&n.id] == 0)
        .map(|n| n.id.clone())
        .collect();

    let state = std::sync::Mutex::new(SchedState {
        outputs_by_node: HashMap::new(),
        records: HashMap::new(),
        errors: Vec::new(),
        cost: 0.0,
        pending,
        ready,
        recorded: 0,
        branch_skipped: HashSet::new(),
    });
    let cvar = std::sync::Condvar::new();
    let dependents_ref = &dependents;
    let by_id_ref = &by_id;
    let frame_floors_ref = &frame_floors;
    let branches_ref = &branches;
    let state_ref = &state;
    let cvar_ref = &cvar;
    let worker = move || loop {
        let (id, gathered) = {
            let mut st = state_ref.lock().unwrap();
            loop {
                if st.recorded == total {
                    return;
                }
                if let Some(id) = st.ready.pop_front() {
                    let inactive = branches_ref.selectors.get(id.as_str()).is_some_and(|controls| {
                        controls.iter().all(|idx| branches_ref.closed(*idx, &graph.links[*idx], &st))
                    });
                    let g = if inactive {
                        st.branch_skipped.insert(id.clone());
                        Gathered::Blocked
                    } else {
                        let links = graph.links.iter().enumerate()
                            .filter(|(idx, link)| link.to_node == id && !branches_ref.closed(*idx, link, &st))
                            .map(|(_, link)| link);
                        gather_step(
                            by_id_ref[id.as_str()], graph, &st.outputs_by_node, &st.records, links,
                            frame_floors_ref.get(id.as_str()).copied(),
                        )
                    };
                    break (id, g);
                }
                st = cvar_ref.wait(st).unwrap();
            }
        };
        let (rec, out, is_blocked, err) = execute_step(gathered, ctx);
        let (released, finished) = {
            let mut st = state_ref.lock().unwrap();
            // Each figure was checked where it was read (reported_usd), so a
            // node's cost is money spent, even when its calls add up past the
            // largest number and the sum is infinite.
            if let Some(c) = rec.cost {
                st.cost += c;
            }
            if let Some(e) = err {
                st.errors.push(format!("node {}: {}", id, e));
            }
            let _ = is_blocked; // downstream semantics now derive from records in gather_step
            st.outputs_by_node.insert(id.clone(), out);
            st.records.insert(id.clone(), rec);
            st.recorded += 1;
            let mut released = 0usize;
            if let Some(deps) = dependents_ref.get(&id) {
                for d in deps {
                    if let Some(p) = st.pending.get_mut(d) {
                        *p -= 1;
                        if *p == 0 {
                            st.ready.push_back(d.clone());
                            released += 1;
                        }
                    }
                }
            }
            (released, st.recorded == total)
        };
        // Wake one waiter per newly-ready node (notify_all on every record
        // made chains pay a 32-thread thundering herd per step); the final
        // record wakes everyone so they can exit.
        if finished {
            cvar_ref.notify_all();
        } else {
            for _ in 0..released {
                cvar_ref.notify_one();
            }
        }
    };

    const MAX_PARALLEL: usize = 32;
    let workers = MAX_PARALLEL.min(total).max(1);
    if workers <= 1 {
        worker();
    } else {
        std::thread::scope(|s| {
            for _ in 1..workers {
                s.spawn(worker);
            }
            worker();
        });
    }

    let st = state.into_inner().unwrap();
    let mut result = RunResult::default();
    result.nodes = st.records;
    result.errors = st.errors;
    result.cost_usd = st.cost;

    let has_outgoing: HashSet<&str> = graph.links.iter().map(|l| l.from_node.as_str()).collect();

    // outputs: sink nodes (no outgoing links, type has outputs) keyed by
    // display name AND node id, primary output port only. Keys are assigned
    // for ALL sinks in topo order (JS deriveOutputs) — a sink that errored
    // still consumes its key, so a surviving same-named sink keeps its
    // suffixed key — and only sinks that produced the port emit a value.
    let sinks: Vec<&Node> = order
        .iter()
        .map(|id| by_id[id.as_str()])
        .filter(|n| {
            !has_outgoing.contains(n.id.as_str())
                && !node_type(&n.ty).map(|t| t.2.is_empty()).unwrap_or(true)
        })
        .collect();
    // Every sink's id addresses it, so no other sink may take that id as its
    // key. Two ids that differ only in case reserve it for neither.
    let mut id_owners: HashMap<String, usize> = HashMap::new();
    for n in &sinks {
        *id_owners.entry(n.id.to_lowercase()).or_default() += 1;
    }
    let sink_ids: HashSet<String> = id_owners.keys().cloned().collect();
    let mut used: HashSet<String> = HashSet::new();
    let mut key_hints: HashMap<String, usize> = HashMap::new();
    let mut error_skips = Vec::new();
    for n in &sinks {
        let own_id = n.id.to_lowercase();
        let owned = (id_owners[&own_id] == 1).then_some(own_id.as_str());
        let key = unique_key(&n.display_name(), &mut used, &sink_ids, owned, &mut key_hints);
        let rec = match result.nodes.get(&n.id) {
            Some(r) if r.status == "done" || (r.status == "gated" && !r.out.is_empty()) => r,
            Some(r) if r.status == "skipped" => {
                if let Some(error) = &r.error {
                    error_skips.push((key, error));
                }
                continue;
            }
            _ => continue,
        };
        let (_, _, ports) = node_type(&n.ty).unwrap_or(("", &[], &[]));
        let value = if matches!(n.ty.as_str(), "endpoint" | "render3d") {
            // These runners emit the port for the resolved mode. The endpoint's
            // mode can also come from a wire or route prefix.
            ports.iter().find_map(|port| rec.out.get(*port))
        } else {
            rec.out.get(ports[0])
        };
        if let Some(v) = value {
            result.outputs.insert(key, v.clone());
            result.outputs.insert(n.id.clone(), v.clone());
        }
    }

    // JS run() throws RunError when any sink (output) node errored — the
    // error CARRIES the result (records, outputs, cost), like JS/Py.
    // Non-sink errors are collected in result.errors and never throw.
    for n in &graph.nodes {
        if has_outgoing.contains(n.id.as_str()) || n.ty == "comment" {
            continue;
        }
        if let Some(rec) = result.nodes.get(&n.id) {
            if rec.status == "error" {
                return Err(RunFailure {
                    message: format!(
                        "run failed — \"{}\": {}",
                        n.display_name(),
                        rec.error.clone().unwrap_or_default()
                    ),
                    result: Some(result),
                });
            }
        }
    }
    if !sinks.is_empty() && error_skips.len() == sinks.len() {
        let detail = error_skips
            .into_iter()
            .map(|(key, error)| format!("\"{key}\": {error}"))
            .collect::<Vec<_>>()
            .join("; ");
        return Err(RunFailure {
            message: format!("run failed — every output was skipped after failing: {detail}"),
            result: Some(result),
        });
    }
    Ok(result)
}
