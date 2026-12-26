//! What a run returns.

use crate::engine::Outcome;
use crate::inputs::Ports;
use crate::io::{outputs_in_order, Output};
use crate::preflight::Plan;
use crate::{json_text, ErrorCode, MediaRef, NanoodleError, Node, Result, RunFailure, SkipReason, Warning};
use serde::ser::{Serialize, SerializeMap, Serializer};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::ops::Index;
use std::sync::Arc;

/// How a step ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Status {
    /// It made its result.
    Done,
    /// It failed, and so did what depends on it.
    Error,
    /// A Decide gate that answered no. It ran, and what waits behind it did not.
    Gated,
    /// Did not run, or failed with its author choosing to go on.
    #[default]
    Skipped,
}

impl Status {
    /// The shared spelling, such as `"done"`.
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Done => "done",
            Status::Error => "error",
            Status::Gated => "gated",
            Status::Skipped => "skipped",
        }
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Lets a status be compared with its name.
impl PartialEq<&str> for Status {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

/// The answer of a gate that closed.
#[derive(Clone, Debug, PartialEq)]
pub struct Gate {
    /// The probability of a yes.
    pub yes: Option<f64>,
    /// Why it closed.
    pub message: String,
}

/// What happened to one step.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct NodeRecord {
    /// How it ended.
    pub status: Status,
    /// Why a skipped step was skipped. A note has no reason.
    pub skip_reason: Option<SkipReason>,
    /// The id of the closed gate that kept the step from running.
    pub gated_by: Option<String>,
    /// Set on a gate that closed.
    pub gate: Option<Gate>,
    /// Everything the step made, by port.
    pub out: Arc<Map<String, Value>>,
    /// What went wrong.
    pub error: Option<String>,
    /// The kind of failure, when it is known.
    pub code: Option<ErrorCode>,
    /// What the step cost in USD, also when it failed. None when no price
    /// was reported, as for local steps.
    pub cost: Option<f64>,
    /// How long it worked. None when it never started.
    pub ms: Option<u64>,
    /// The provider's id of the job it waited for.
    pub run_id: Option<String>,
    /// Links to results that were paid for but could not be fetched. The
    /// links to NanoGPT itself open only with the API key.
    pub unfetched: Vec<String>,
    /// Pictures that were there when the run was stopped while others of
    /// their batch were still being fetched. As `data:` URLs.
    pub salvaged: Vec<String>,
    /// The files that could not be fetched, by port, with their links. The
    /// port is empty when it is not known.
    pub(crate) lost: Vec<(String, String)>,
    /// The link that the error is about.
    pub(crate) url: Option<String>,
    pub(crate) main_port: Option<String>,
    /// It was skipped because the custom endpoint before it returned another
    /// kind of result than it is wired to.
    pub(crate) off_route: bool,
    /// A custom endpoint on this computer or its own network.
    pub(crate) at_home: bool,
    pub(crate) prompt_trims: Vec<PromptTrim>,
    pub(crate) warnings: Vec<Warning>,
}

impl NodeRecord {
    pub(crate) fn new(status: Status) -> Self {
        NodeRecord { status, ..NodeRecord::default() }
    }

    /// The port and value a workflow output would show for this step. A step
    /// whose result another step uses has one too.
    pub fn main_output(&self) -> Option<(&str, &Value)> {
        let port = self.main_port.as_deref()?;
        Some((port, self.out.get(port)?))
    }
}

/// A step that failed.
#[derive(Clone, Debug, PartialEq)]
pub struct StepError {
    /// Which step.
    pub node_id: String,
    /// The step's name.
    pub name: String,
    /// The kind of failure, when it is known.
    pub code: Option<ErrorCode>,
    /// What went wrong.
    pub message: String,
    /// The link of a result or file that could not be fetched. It can be
    /// signed, so it is not in the message.
    pub url: Option<String>,
}

impl fmt::Display for StepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "node {}: {}", self.node_id, self.message)
    }
}

/// A Decide gate that answered no. Its author meant it to stop the steps
/// behind it, so it does not make a run fail.
#[derive(Clone, Debug, PartialEq)]
pub struct GatedStep {
    /// Which step.
    pub node_id: String,
    /// The step's name.
    pub name: String,
    /// The probability of a yes.
    pub yes: Option<f64>,
    /// Why it closed.
    pub message: String,
    /// The ids of the steps that did not run.
    pub skipped: Vec<String>,
}

/// A prompt that was shortened to the model's limit, in characters.
#[derive(Clone, Debug, PartialEq)]
pub struct PromptTrim {
    /// Which step.
    pub node_id: String,
    /// The step's name.
    pub name: String,
    /// How long it was.
    pub from: usize,
    /// How long it is now.
    pub to: usize,
    /// The most the model takes.
    pub cap: usize,
}

/// The outputs of a run. Each goes by its key and by its node id, and
/// iterating gives both. They are shared with the step records, not copied.
#[derive(Clone, Debug, Default)]
pub struct Outputs(BTreeMap<String, (Ports, String)>);

impl Outputs {
    /// The value under exactly this key or node id.
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.0.get(name).map(|(ports, port)| &ports[port.as_str()])
    }

    /// Was an output with exactly this key or node id made?
    pub fn contains_key(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    /// The number of names, not of outputs: most outputs have two.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Was no output made?
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Every name with its value, in alphabetical order.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &Value)> {
        self.0.iter().map(|(name, (ports, port))| (name, &ports[port.as_str()]))
    }

    fn insert(&mut self, name: &str, ports: &Ports, port: &str) {
        self.0.insert(name.to_owned(), (ports.clone(), port.to_owned()));
    }
}

impl Index<&str> for Outputs {
    type Output = Value;
    fn index(&self, name: &str) -> &Value {
        self.get(name).unwrap_or_else(|| panic!("no output {name:?}"))
    }
}

impl Serialize for Outputs {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.len()))?;
        for (name, value) in self.iter() {
            map.serialize_entry(name, value)?;
        }
        map.end()
    }
}

/// Everything a run made and spent.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct RunResult {
    /// The value of each output that was made.
    pub outputs: Outputs,
    /// Every step, by node id.
    pub nodes: HashMap<String, NodeRecord>,
    /// Every step that failed, in the order the steps depend on each other.
    pub errors: Vec<StepError>,
    /// The sum of all prices the provider reported, in USD.
    pub cost_usd: f64,
    /// False when a request that can bill was sent and no price came back,
    /// so that `cost_usd` is the least the run cost.
    pub cost_exact: bool,
    /// What is left on the account, when the provider said so.
    pub remaining_balance: Option<f64>,
    /// Every Decide gate that closed.
    pub gated: Vec<GatedStep>,
    /// Every prompt that was cut.
    pub prompt_trims: Vec<PromptTrim>,
    /// What the run went ahead without, such as a picture its model does not
    /// take. Warnings about the graph are in
    /// [`Workflow::warnings`](crate::Workflow::warnings).
    pub warnings: Vec<Warning>,
    /// Outputs behind a closed gate: key, node id, the gate's name.
    behind_gate: Vec<(String, String, String)>,
}

impl RunResult {
    /// An output by its key or node id, ignoring case.
    pub fn get(&self, name: &str) -> Result<&Value> {
        if let Some(value) = self.outputs.get(name) {
            return Ok(value);
        }
        let matches = |other: &str| other.to_lowercase() == name.trim().to_lowercase();
        if let Some((_, value)) = self.outputs.iter().find(|(key, _)| matches(key)) {
            return Ok(value);
        }
        if let Some((key, _, gate)) = self.behind_gate.iter().find(|(key, id, _)| matches(key) || matches(id)) {
            return Err(NanoodleError::with_code(ErrorCode::Gated, format!(
                "output \"{key}\" was skipped — the gate \"{gate}\" answered no, so it never ran (see result.gated)"
            )));
        }
        let available: Vec<_> = self.outputs.iter().map(|(key, _)| format!("\"{key}\"")).collect();
        let available = if available.is_empty() { "(none)".into() } else { available.join(", ") };
        Err(NanoodleError::new(format!("no output \"{name}\" — available outputs: {available}")))
    }

    /// A text output.
    pub fn text(&self, name: &str) -> Result<&str> {
        self.get(name)?.as_str().ok_or_else(|| NanoodleError::new(format!("output \"{name}\" is not text")))
    }

    /// A picture, sound, video or 3D file.
    pub fn media(&self, name: &str) -> Result<MediaRef<'_>> {
        MediaRef::new(self.text(name)?).ok_or_else(|| NanoodleError::new(format!("output \"{name}\" is not media")))
    }
}

/// Turn what the engine did into a result, or a failure that carries it.
/// `stopped` says why the whole run had to stop, if it had to.
pub(crate) fn finish(plan: &Plan, outcome: Outcome, stopped: Option<NanoodleError>) -> std::result::Result<RunResult, RunFailure> {
    let Plan { graph, wiring, order, .. } = plan;
    let sinks = outputs_in_order(graph, wiring, order);
    let mut records = outcome.records;
    let mut result = RunResult { cost_exact: outcome.cost_exact, remaining_balance: outcome.balance, ..RunResult::default() };
    let mut gates: HashMap<String, Vec<String>> = HashMap::new();
    for &index in order {
        let (node, record) = (&graph.nodes[index], &mut records[index]);
        if record.out.values().any(json_text::value_has_halves) {
            Arc::make_mut(&mut record.out).values_mut().for_each(json_text::make_readable);
        }
        // Each figure is money spent, so the sum only grows.
        result.cost_usd += record.cost.unwrap_or_default();
        result.prompt_trims.append(&mut record.prompt_trims);
        result.warnings.append(&mut record.warnings);
        if let Some(message) = &record.error {
            result.errors.push(StepError {
                node_id: node.id.clone(), name: node.display_name(), code: record.code, message: message.clone(), url: record.url.clone(),
            });
        }
        if let Some(Gate { yes, message }) = record.gate.clone() {
            result.gated.push(GatedStep { node_id: node.id.clone(), name: node.display_name(), yes, message, skipped: Vec::new() });
        }
        record.main_port = main_port(node, &record.out);
        if let Some(gate) = &record.gated_by {
            gates.entry(gate.clone()).or_default().push(node.id.clone());
        }
    }
    for gate in &mut result.gated {
        gate.skipped = gates.remove(&gate.node_id).unwrap_or_default();
    }
    for (index, output) in &sinks {
        let record = &records[*index];
        if let Some(gate) = &record.gated_by {
            let gate = graph.nodes[wiring.by_id[gate.as_str()]].display_name();
            result.behind_gate.push((output.key.clone(), output.node_id.clone(), gate));
        }
        if let Some(port) = &record.main_port {
            result.outputs.insert(&output.key, &record.out, port);
            result.outputs.insert(&output.node_id, &record.out, port);
        }
    }
    let failure = match stopped {
        Some(reason) => Some((reason.message, reason.code)),
        None => failure(&sinks, order, &records, &result.errors),
    };
    result.nodes = graph.nodes.iter().map(|node| node.id.clone()).zip(records).collect();
    match failure {
        None => Ok(result),
        Some((message, code)) => Err(RunFailure { message, code, result: Some(Box::new(result)), node_id: None }),
    }
}

/// The port that shows a step's result. Settings and wires can change the
/// mode of a custom endpoint or a 3D render after its ports were predicted,
/// and a 3D model need not return a mesh, nor a sound step each of its sounds.
fn main_port(node: &Node, out: &Map<String, Value>) -> Option<String> {
    if out.is_empty() {
        return None;
    }
    let predicted = node.outputs().into_iter().next()?.name;
    if out.contains_key(&predicted) {
        return Some(predicted);
    }
    let by_mode: &[&str] = match node.ty.as_str() {
        "endpoint" => &["text", "image", "video", "audio"],
        "render3d" => &["image", "video"],
        "model3d" | "splitsong" | "videosound" | "compare" => return node.spec()?.outputs.iter().find(|port| out.contains_key(&port.name)).map(|port| port.name.clone()),
        _ => &[],
    };
    by_mode.iter().find(|port| out.contains_key(**port)).map(|port| port.to_string())
}

/// Why a run failed: an output failed, or every output was skipped after
/// failing. Other failed steps are listed in the errors of a run that
/// succeeded.
fn failure(sinks: &[(usize, Output)], order: &[usize], records: &[NodeRecord], errors: &[StepError]) -> Option<(String, Option<ErrorCode>)> {
    let of_status = |test: &dyn Fn(&NodeRecord) -> bool| -> Vec<&(usize, Output)> { sinks.iter().filter(|(index, _)| test(&records[*index])).collect() };
    let listed = |outputs: &[&(usize, Output)]| -> String {
        outputs.iter().map(|(index, output)| format!("\"{}\": {}", output.key, records[*index].error.as_deref().unwrap_or_default()))
            .collect::<Vec<_>>().join("; ")
    };

    // A step without inputs only passes on an earlier failure, and one that
    // was skipped for its failure did not fail the run by itself.
    let code = order.iter().map(|&index| &records[index])
        .filter(|record| record.error.is_some() && record.code != Some(ErrorCode::UpstreamFailed))
        .min_by_key(|record| (record.code == Some(ErrorCode::InputsSkipped), record.status != Status::Error))
        .and_then(|record| record.code);

    let failed = of_status(&|record| record.status == Status::Error);
    if !failed.is_empty() {
        // "upstream failed: X" names only the step before. Say what broke.
        let ids: HashSet<&str> = failed.iter().map(|(_, output)| output.node_id.as_str()).collect();
        let roots: Vec<_> = errors.iter()
            .filter(|e| !ids.contains(e.node_id.as_str()) && e.code != Some(ErrorCode::UpstreamFailed))
            .map(|e| format!("\"{}\": {}", e.name, e.message)).collect();
        let cause = if roots.is_empty() { String::new() } else { format!(" (root cause — {})", roots.join("; ")) };
        return Some((format!("run failed — {}{cause}", listed(&failed)), code));
    }
    let skipped = of_status(&|record| record.skip_reason == Some(SkipReason::Error));
    if !sinks.is_empty() && skipped.len() == sinks.len() {
        return Some((format!("run failed — every output was skipped after failing: {}", listed(&skipped)), code));
    }
    None
}
