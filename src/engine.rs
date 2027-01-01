//! Runs a prepared graph. A step starts when every step wired into it has
//! settled, so each reads only finished results, and the outcome does not
//! depend on which of them was faster.

use crate::branches::{answers_yes_no, brings_nothing, is_run_if};
use crate::endpoint::{check_sound, is_at_home};
use crate::graph::is_field_wire;
use crate::inputs::{first_picture, is_media_port, Inputs, Ports, Supplier};
use crate::local_links::{is_local_link, linked_sound, LocalFiles, Writers};
use crate::missing_outputs::{check_missing_files, check_still_render};
use crate::model_lists::{Lists, ModelClients};
use crate::model3d_request::{is_mesh_link, view_mover};
use crate::nodes::{model_of, run_node, NodeOutcome};
use crate::page_drawing::Drawings;
use crate::picture_sets::{picture_number, place_of};
use crate::planned_settings::stored_settings;
use crate::preflight::{held_meshes, skips_failure, step_limit, with_changes, Plan};
use crate::provider_media::take_wired;
use crate::requirements::wired_field;
use crate::result::{Gate, NodeRecord, PromptTrim, Status};
use crate::setting_kit::SettingKit;
use crate::setting_ports::is_setting_port;
use crate::step::{latest, Balance, Ledger, Step};
use crate::stop::{self, Deadline, Stop};
use crate::values::{object, value_text};
use crate::wired_settings::fill_wired_settings;
use crate::wires::competing_wires;
use crate::{json_text, quiet_wires, wired_model, ErrorCode, Event, Link, NanoodleError, Node, Progress, Result, SkipReason};
use serde_json::Value;
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::Scope;
use std::time::Instant;

/// Steps in flight at once unless the caller says otherwise. The same in
/// every nanoodle executor.
pub const DEFAULT_MAX_CONCURRENCY: usize = 32;

/// Receives events. Calls never overlap.
pub(crate) type Listener<'a> = Box<dyn FnMut(&Progress) + Send + 'a>;

/// What happened to each step, by position in the graph.
pub(crate) struct Outcome {
    pub records: Vec<NodeRecord>,
    pub cost_exact: bool,
    pub balance: Option<f64>,
}

struct State {
    /// None until the step has settled.
    records: Vec<Option<NodeRecord>>,
    /// Wires into each step whose source has not settled yet.
    waiting: Vec<usize>,
    ready: VecDeque<usize>,
    workers: usize,
    cost_exact: bool,
    balance: Option<Balance>,
}

struct Run<'a, 'g> {
    plan: &'a Plan<'g>,
    clients: &'a ModelClients<'a>,
    /// The kinds of models whose list was asked for before the run.
    asked: &'a [&'static str],
    stop: &'a Stop,
    max_workers: usize,
    listener: Option<Mutex<Listener<'a>>>,
    drawings: Arc<Drawings>,
    local_files: Arc<LocalFiles>,
    lists: Arc<Lists>,
    state: Mutex<State>,
}

/// Run every step of the plan and return what happened. A failed step is part
/// of the outcome; the caller decides what it means.
pub(crate) fn execute(plan: &Plan, clients: &ModelClients, asked: &[&'static str], stop: &Stop, max_workers: usize, listener: Option<Listener>) -> Outcome {
    let waiting: Vec<usize> = plan.wiring.arriving.iter().map(Vec::len).collect();
    let ready = (0..waiting.len()).filter(|&node| waiting[node] == 0).collect();
    let records = waiting.iter().map(|_| None).collect();
    let state = State { records, waiting, ready, workers: 1, cost_exact: true, balance: None };
    let local_files = LocalFiles::new(plan.nodes.iter().map(|node| &**node)).into();
    let (listener, state) = (listener.map(Mutex::new), Mutex::new(state));
    let run = Run { plan, clients, asked, stop, max_workers, listener, drawings: Arc::default(), local_files, lists: Arc::default(), state };
    std::thread::scope(|scope| run.work(scope));
    let state = run.state.into_inner().unwrap_or_else(PoisonError::into_inner);
    let records = state.records.into_iter().map(|record| record.expect("every step of an acyclic graph settles")).collect();
    Outcome { records, cost_exact: state.cost_exact, balance: state.balance.map(|(_, usd)| usd) }
}

/// How a step's wires leave it.
enum Gathered<'n> {
    Ready(Ready<'n>),
    /// Its "run only if" said no.
    NotAsked,
    /// Its branch was not chosen.
    NotChosen,
    /// Behind this gate, which closed.
    Gated(usize),
    /// The custom endpoint before it returned another kind of result.
    OffRoute,
}

struct Ready<'n> {
    /// With the fields that its wires bring.
    node: Cow<'n, Node>,
    /// The wires that bring something.
    supplied: Vec<(&'n Link, Source<'n>)>,
    /// Says that a setting was left out for the model on a wire.
    note: Option<String>,
}

/// Does this wire bring an input, and not a value for a field? A Choice can
/// name just the path of a custom endpoint, which the step joins onto the
/// stored address.
fn is_input(node: &Node, link: &Link, source: &Source) -> bool {
    !is_field_wire(node, link, source.node) || is_mesh_link(node, link, || source.out.get(&link.from_port)?.as_str().map(str::to_owned))
        || node.ty == "endpoint" && matches!(link.to_port.as_str(), "url" | "mode")
}

/// What a wire brings to this step. An input that reads a text gets the first
/// picture of a list. A media port chooses for itself (`Inputs::connect`).
fn for_input<'s>(node: &Node, link: &Link, source: &'s Source) -> Option<&'s Value> {
    let value = source.value(&link.from_port)?;
    let is_text = link.from_port == "images" && (!is_media_port(&link.to_port) || !is_input(node, link, source));
    if is_text && value.is_array() { Some(&value[first_picture(value)?]) } else { Some(value) }
}

/// A finished step, and the event that announces it.
type Settled = (NodeRecord, Option<Event>, Ledger);

impl<'g> Run<'_, 'g> {
    fn lock(&self) -> MutexGuard<'_, State> {
        // Steps run outside the lock, so a panic never leaves it half done.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Take ready steps until there are none. Whoever settles the last step
    /// that another one waits for makes that one ready, so nobody has to
    /// wait, and starts more workers when there is more than it can do.
    fn work<'s>(&'s self, scope: &'s Scope<'s, '_>) {
        loop {
            let (node, start_another) = {
                let mut state = self.lock();
                let Some(node) = state.ready.pop_front() else {
                    state.workers -= 1;
                    return;
                };
                let start_another = !state.ready.is_empty() && state.workers < self.max_workers;
                state.workers += usize::from(start_another);
                (node, start_another)
            };
            if start_another {
                let started = std::thread::Builder::new().name("nanoodle-step".into()).spawn_scoped(scope, || self.work(scope));
                if started.is_err() {
                    // The system is out of threads. The running ones do the work.
                    self.lock().workers -= 1;
                }
            }
            let (record, event, ledger) = self.settle(node);
            if let Some(event) = event {
                self.emit(node, event);
            }
            let mut state = self.lock();
            state.cost_exact &= ledger.unpriced == 0;
            state.balance = latest(state.balance, ledger.balance);
            state.records[node] = Some(record);
            for &link in &self.plan.wiring.outbound[node] {
                let target = self.plan.wiring.target(&self.plan.graph.links[link]);
                state.waiting[target] -= 1;
                if state.waiting[target] == 0 {
                    state.ready.push_back(target);
                }
            }
        }
    }

    fn emit(&self, node: usize, event: Event) {
        let Some(listener) = &self.listener else { return };
        let node = &self.plan.graph.nodes[node];
        let progress = Progress { node_id: node.id.clone(), name: node.display_name(), event };
        let mut listener = listener.lock().unwrap_or_else(PoisonError::into_inner);
        // A listener that fails never disturbs a run that may have been paid for.
        let _ = catch_unwind(AssertUnwindSafe(|| listener(&progress)));
    }

    /// Bring one step to its end, whatever happens in it.
    fn settle(&self, index: usize) -> Settled {
        let node = &*self.plan.nodes[index];
        let id = |index: usize| self.plan.graph.nodes[index].id.clone();
        if node.ty == "comment" {
            return (NodeRecord::new(Status::Skipped), None, Ledger::default());
        }
        let skipped = |reason, gated_by: Option<String>, by_run_if, off_route| {
            let record = NodeRecord { skip_reason: Some(reason), gated_by: gated_by.clone(), off_route, ..NodeRecord::new(Status::Skipped) };
            (record, Some(Event::NodeSkipped { reason, gated_by, by_run_if, error: None, code: None }), Ledger::default())
        };
        let gathered = match self.stop.run_reason() {
            Some(reason) => Err(reason),
            None => self.gather(index),
        };
        match gathered {
            Ok(Gathered::Ready(ready)) => self.execute(index, &ready),
            Ok(Gathered::NotAsked) => skipped(SkipReason::Branch, None, true, false),
            Ok(Gathered::NotChosen) => skipped(SkipReason::Branch, None, false, false),
            Ok(Gathered::Gated(gate)) => skipped(SkipReason::Gated, Some(id(gate)), false, false),
            Ok(Gathered::OffRoute) => skipped(SkipReason::Branch, None, false, true),
            Err(e) => self.failed(node, e, NodeRecord::new(Status::Error), Ledger::default()),
        }
    }

    /// What the step's wires bring, or why it does not run.
    fn gather(&self, index: usize) -> Result<Gathered<'_>> {
        let Plan { graph, wiring, branches, .. } = self.plan;
        let node = &*self.plan.nodes[index];
        let arriving = &wiring.arriving[index];
        // Only the shared results are taken under the lock.
        let sources: Vec<Source> = {
            let state = self.lock();
            arriving.iter().map(|&link| {
                let source = wiring.source(&graph.links[link]);
                let record = |index: usize| state.records[index].as_ref().expect("sources settle first");
                let writers = &self.plan.foreign[source];
                let at_home: Vec<Ports> = writers.iter().map(|&writer| record(writer)).filter(|writer| writer.at_home).map(|writer| writer.out.clone()).collect();
                let writers = (!writers.is_empty()).then(|| Writers { strangers: at_home.len() < writers.len(), at_home });
                Source::new(&graph.nodes[source], record(source), writers)
            }).collect()
        };
        let failed_and_skipped = |source: &Source| source.skip_reason == Some(SkipReason::Error);
        let is_closed = |(&index, source): (&usize, &Source)| {
            let link = &graph.links[index];
            source.skip_reason == Some(SkipReason::Branch) && !source.off_route
                || branches.answer_closes(index, link, source.branch())
                // A step that failed and was skipped for it has given nothing.
                || branches.wants_something(index, link) && (source.status == Status::Done || failed_and_skipped(source))
                    && brings_nothing(source.value(&link.from_port))
        };
        let closed: Vec<bool> = arriving.iter().zip(&sources).map(is_closed).collect();
        let place = |link: usize| arriving.binary_search(&link).expect("a control is a wire into the step");
        match branches.passed_over(index, |link| closed[place(link)]) {
            Some(true) => return Ok(Gathered::NotAsked),
            Some(false) => return Ok(Gathered::NotChosen),
            None => {}
        }
        let mut active: Vec<_> = arriving.iter().zip(&sources).zip(&closed).filter(|(_, closed)| !**closed)
            .map(|((&link, source), _)| (&graph.links[link], source)).collect();

        let name = |source: usize| graph.nodes[source].display_name();
        let named = |link| name(wiring.source(link));
        // A real failure upstream wins over a gate: that is an error.
        if let Some((link, _)) = active.iter().find(|(_, source)| source.status == Status::Error) {
            return Err(NanoodleError::with_code(ErrorCode::UpstreamFailed, format!("upstream failed: {}", named(link))));
        }
        // A step that skips its failure leaves its ports empty. Without any
        // other wire there is nothing left to work with.
        let inputs = || active.iter().filter(|(link, _)| !is_run_if(link));
        if inputs().next().is_some() && inputs().all(|(_, source)| failed_and_skipped(source)) {
            let mut names: Vec<String> = Vec::new();
            for (link, _) in inputs() {
                let name = named(link);
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            return Err(NanoodleError::with_code(
                ErrorCode::InputsSkipped, format!("all inputs were skipped after failing: {}", names.join(", ")),
            ));
        }
        let gate = active.iter().find_map(|(link, source)| match source.status {
            Status::Gated => Some(wiring.source(link)),
            _ => source.gated_by.as_ref().map(|gate| wiring.by_id[gate.as_str()]),
        });
        if let Some(gate) = gate {
            return Ok(Gathered::Gated(gate));
        }

        let carries = |(link, source): &(&Link, &Source)| source.gives(&link.from_port);
        // The mode of a custom endpoint can be switched to another kind of
        // result than the step is wired to. The step would then run, and be
        // paid for, on what is saved in its fields. Not when another wire
        // fills the same input.
        let unanswered = active.iter().find(|(link, source)| source.node.ty == "endpoint" && source.status == Status::Done
            && !active.iter().any(|other| (other.0.from_node == link.from_node || other.0.to_port == link.to_port) && carries(other)));
        if let Some((link, source)) = unanswered {
            if !wiring.outbound[wiring.source(link)].iter().any(|&link| source.gives(&graph.links[link].from_port)) {
                return Err(NanoodleError::with_code(ErrorCode::MissingInput, format!(
                    "{} returned no {}, which this step is wired to — wire the output that it did return, or change its mode",
                    named(link), link.from_port
                )));
            }
        }
        if unanswered.is_some() || active.iter().any(|(_, source)| source.off_route) {
            return Ok(Gathered::OffRoute);
        }

        // From here on, only what brings something counts.
        active.retain(|(link, _)| !is_run_if(link));
        check_missing_files(&active)?;
        check_still_render(&active, |source| (source.gives("image") && !source.gives("video")).then_some(source.node.ty.as_str()), carries)?;
        let mut supplied: Vec<_> = active.into_iter().filter(|(link, source)| for_input(node, link, source).is_some()).collect();
        if let Some(conflict) = competing_wires(supplied.iter().map(|(link, _)| *link)).into_iter().next() {
            return Err(conflict);
        }
        quiet_wires::leave_out(node, &mut supplied);
        // A wire that brought nothing leaves the stored value, read as if
        // the wire were not there. The text for a setting of the model is
        // fitted to the model that runs, so it waits, and what is stored can
        // say how large a "portrait" is.
        let brought: Vec<&str> = supplied.iter().map(|(link, _)| link.to_port.as_str()).collect();
        let is_setting = |link: &Link| is_setting_port(&node.ty, &link.to_port);
        let stored = arriving.iter().zip(&sources).map(|(&link, source)| (&graph.links[link], source))
            .filter(|(link, source)| !is_run_if(link) && is_field_wire(node, link, source.node) && (!brought.contains(&link.to_port.as_str()) || is_setting(link)));
        let mut changes = stored_settings(node, stored.map(|(link, _)| link), self.plan.defaults);
        let mut texts: Vec<(String, String)> = Vec::new();
        for (link, source) in supplied.iter().filter(|(link, source)| !is_input(node, link, source)) {
            let value = for_input(node, link, source).unwrap_or(&Value::Null);
            if is_setting(link) {
                texts.push((link.to_port.clone(), value_text(value)));
            } else {
                changes.insert(link.to_port.clone(), wired_field(node, &link.to_port, value)?);
            }
        }
        // Whether a Decide routes is fixed by the graph: the plan was built on it.
        let routes = graph.nodes[index].fields.get("branch");
        if node.ty == "decide" && (changes.contains_key("branch") || node.fields.get("branch") != routes) {
            changes.insert("branch".into(), routes.cloned());
        }
        self.plan.with_wired_frames(index, &mut changes);
        let mut ready = Ready { node: with_changes(node, changes), supplied: Vec::new(), note: None };
        if brought.contains(&"model") {
            let (changes, note) = wired_model::fit(self.clients.catalog(node), node, &ready.node, &brought);
            ready.node = Cow::Owned(with_changes(&ready.node, changes).into_owned());
            ready.note = note;
        }
        if !texts.is_empty() {
            let kit = SettingKit::new(&node.ty, &model_of(&ready.node), self.clients.catalog(node));
            fill_wired_settings(ready.node.to_mut(), &texts, kit.as_ref())?;
        }
        ready.supplied = supplied.into_iter().map(|(link, source)| (link, source.clone())).collect();
        Ok(Gathered::Ready(ready))
    }

    /// What the wires bring to the ports of a step. Opening files takes time,
    /// which counts as the step's own.
    fn inputs(&self, index: usize, Ready { node, supplied, .. }: &Ready, step: &Step) -> Result<Inputs> {
        let mut inputs = Inputs::default();
        for (link, source) in supplied.iter().filter(|(link, source)| is_input(node, link, source)) {
            let (port, place) = source.place(&link.from_port);
            let from = Supplier { ports: &source.out, port, place, name: &|| source.node.display_name(), writers: source.writers.as_ref() };
            take_wired(step, node, &link.to_port, &from, &mut inputs)?;
        }
        let writers = |port: &str| supplied.iter().find(|(link, _)| link.to_port == port).and_then(|(_, source)| source.writers.as_ref());
        if node.ty == "model3d" {
            if let Some(name) = view_mover(&self.plan.nodes[index], node, step.catalog.as_ref()) {
                inputs.rename(name)?;
            }
        }
        // The link in the step stands in for a wired sound.
        let is_wired = inputs.ports().iter().any(|(port, filled)| *filled && matches!(*port, "audio" | "video"));
        if let Some(link) = linked_sound(node).filter(|link| !is_wired && is_local_link(link)) {
            let from = Supplier { ports: &object("url", link).into(), port: "url", place: None, name: &|| node.display_name(), writers: writers("url") };
            take_wired(step, node, "audio", &from, &mut inputs)?;
        }
        if let Some(writers) = writers("audio").filter(|_| node.ty == "endpoint") {
            check_sound(node, &inputs, writers)?;
        }
        Ok(inputs)
    }

    fn execute(&self, index: usize, ready: &Ready) -> Settled {
        let Ready { node, note, .. } = ready;
        let node: &Node = node;
        let at_home = Cell::new(false);
        let name = node.display_name();
        let trims = RefCell::new(Vec::new());
        let report = |event: Event| {
            if let Event::PromptTrimmed { from, to, cap } = event {
                trims.borrow_mut().push(PromptTrim { node_id: node.id.clone(), name: name.clone(), from, to, cap });
            }
            self.emit(index, event);
        };
        let mut step = Step::new(self.clients.for_node(node), &node.id, &name, &report);
        step.drawings = self.drawings.clone();
        step.local_files = self.local_files.clone();
        (step.asked, step.lists) = (self.asked, self.lists.clone());
        let Plan { graph, wiring, foreign, .. } = self.plan;
        step.foreign = !foreign[index].is_empty();
        let is_cut = |link: &&Link| matches!(graph.nodes[wiring.source(link)].ty.as_str(), "trim" | "extractaudio");
        step.cuts = wiring.inbound[index].iter().map(|&link| &graph.links[link]).filter(is_cut).map(|link| link.to_port.as_str()).collect();
        step.meshes = held_meshes(self.plan, index);
        if crate::spec::is_motion_film(&node.ty) {
            step.sources = ready.supplied.iter().map(|(link, source)| crate::requirements::origin(link, source.node)).collect();
        }
        step.leads_to = wiring.outbound[index].iter().map(|&link| &graph.links[link]).map(|link| (link, &graph.nodes[wiring.target(link)])).collect();
        let start = Instant::now();
        // A wire can change the limit that the preflight checked.
        let limit = step_limit(node);
        let deadline = limit.as_ref().ok().copied().flatten().and_then(|limit| Deadline::after(limit, "node"));
        let stop = self.stop.with_step_limit(deadline);
        let result = limit.and_then(|_| {
            let _current = stop::enter(stop.clone());
            step.report(Event::NodeStart);
            stop.check()?;
            let sources = ready.supplied.iter().map(|(link, _)| (*link, self.plan.nodes[wiring.source(link)].as_ref()));
            if crate::spec::is_motion_step(&node.ty) {
                crate::motion_director::check_sources(node, sources, true)?;
            } else if crate::asset_design::is_step(&node.ty) {
                crate::asset_design::check_sources(node, sources)?;
            }
            let inputs = self.inputs(index, ready, &step)?;
            at_home.set(node.ty == "endpoint" && is_at_home(node, &inputs));
            if let Some(note) = note {
                step.warn(ErrorCode::SettingDropped, note.clone());
            }
            stop.check()?;
            let outcome = guarded(|| run_node(node, &inputs, &step))?;
            // Local work can overrun its limit unnoticed. A result that was
            // paid for is kept even when it came late.
            let ledger = step.ledger();
            if ledger.usd.is_none() && ledger.unpriced == 0 {
                stop.check()?;
            }
            Ok(outcome)
        });
        let ledger = step.ledger();
        let ms = start.elapsed().as_millis() as u64;
        let unfetched = step.take_unfetched();
        let link = unfetched.links.first().cloned();
        let record = NodeRecord {
            unfetched: unfetched.links, salvaged: unfetched.salvaged, lost: unfetched.ports, cost: ledger.usd, ms: Some(ms), run_id: ledger.run_id.clone(), prompt_trims: trims.take(), warnings: step.take_warnings(), at_home: at_home.get(), ..NodeRecord::new(Status::Done)
        };
        match result {
            Ok(NodeOutcome::Done(out)) => {
                let event = Event::NodeDone { ms, cost_usd: record.cost };
                (NodeRecord { out: out.into(), ..record }, Some(event), ledger)
            }
            Ok(NodeOutcome::Gated(out)) => {
                let yes = out.get("decision").and_then(|decision| decision.get("yes")).and_then(Value::as_f64);
                let percent = (yes.unwrap_or_default() * 100.0).round();
                let message = format!("gate closed — the answer was no (yes {percent}%), so nothing downstream ran");
                let event = Event::NodeGated { message: message.clone(), yes, cost_usd: record.cost };
                (NodeRecord { status: Status::Gated, out: out.into(), gate: Some(Gate { yes, message }), ..record }, Some(event), ledger)
            }
            Err(e) => {
                // Whatever broke while the step had to stop, the stop is why.
                // An error that says so itself may also name a job.
                let e = stop.check().err().filter(|reason| reason.code != e.code).unwrap_or(e);
                self.failed(node, e, NodeRecord { url: link, ..record }, ledger)
            }
        }
    }

    fn failed(&self, node: &Node, e: NanoodleError, record: NodeRecord, ledger: Ledger) -> Settled {
        let NanoodleError { message, code, url, .. } = e;
        let error = json_text::readable(&message).into_owned();
        // A stopped run is never skipped, and neither is a step that others
        // wait for to choose their branch.
        let skip = skips_failure(node) && !answers_yes_no(node) && self.stop.run_reason().is_none();
        let record = NodeRecord { error: Some(error.clone()), code, url: url.or(record.url), ..record };
        if skip {
            let reason = SkipReason::Error;
            let event = Event::NodeSkipped { reason, gated_by: None, by_run_if: false, error: Some(error), code };
            (NodeRecord { status: Status::Skipped, skip_reason: Some(reason), ..record }, Some(event), ledger)
        } else {
            (NodeRecord { status: Status::Error, ..record }, Some(Event::NodeError { error, code }), ledger)
        }
    }
}

/// What a dependent needs from a settled step.
#[derive(Clone)]
pub(crate) struct Source<'g> {
    pub node: &'g Node,
    pub status: Status,
    skip_reason: Option<SkipReason>,
    gated_by: Option<String>,
    off_route: bool,
    pub out: Ports,
    /// The custom endpoints that had a part in `out`.
    writers: Option<Writers>,
    lost: Vec<(String, String)>,
}

impl<'g> Source<'g> {
    fn new(node: &'g Node, record: &NodeRecord, writers: Option<Writers>) -> Self {
        Source {
            node, status: record.status, skip_reason: record.skip_reason, gated_by: record.gated_by.clone(), off_route: record.off_route,
            out: record.out.clone(), writers, lost: record.lost.clone(),
        }
    }

    /// The branch that a Decide or a Compare chose.
    pub fn branch(&self) -> Option<&str> {
        self.out.get("decision")?.get("branch")?.as_str()
    }

    /// The link of a file for this port that could not be fetched.
    pub fn lost_file(&self, port: &str) -> Option<&str> {
        [port, ""].iter().find_map(|port| self.lost.iter().find(|(lost, _)| lost == port)).map(|(_, url)| url.as_str())
    }

    fn place<'p>(&self, port: &'p str) -> (&'p str, Option<usize>) {
        let is_lost = |number| self.lost.iter().any(|(lost, _)| picture_number(&self.node.ty, lost) == Some(number));
        place_of(&self.node.ty, &self.out, port, is_lost)
    }

    /// What this port carries.
    pub fn value(&self, port: &str) -> Option<&Value> {
        let (port, place) = self.place(port);
        let value = self.out.get(port)?;
        place.map_or(Some(value), |place| value.get(place)).filter(|value| !value.is_null())
    }

    /// Does this port carry something?
    pub fn gives(&self, port: &str) -> bool {
        self.value(port).is_some()
    }

    /// How many pictures the step made, with those that were lost.
    pub fn pictures_made(&self) -> usize {
        let arrived = self.out.get("images").and_then(Value::as_array).map_or(1, Vec::len);
        arrived + self.lost.iter().filter(|(lost, _)| picture_number(&self.node.ty, lost).is_some()).count()
    }
}

/// A panic in one step is that step's error. The run goes on.
fn guarded<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|panic| {
        let text = panic.downcast_ref::<&str>().map(|text| (*text).to_owned())
            .or_else(|| panic.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "panic".into());
        Err(NanoodleError::new(format!("the step stopped unexpectedly: {text}")))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RunOptions, Workflow};

    #[test]
    fn a_panic_becomes_an_error() {
        let index = 3;
        let error = guarded(|| Ok([1, 2][index])).unwrap_err();
        assert!(error.message.starts_with("the step stopped unexpectedly: index out of bounds"), "{error}");
    }

    #[test]
    fn a_listener_that_panics_does_not_disturb_the_run() {
        let workflow = Workflow::from_json(r#"{"nodes":[{"id":"t","type":"text","fields":{"text":"hi"}}]}"#).unwrap();
        let result = workflow.run(RunOptions::new().on_progress(|_| panic!("listener"))).unwrap();
        assert_eq!(result.outputs["t"], "hi");
    }
}
