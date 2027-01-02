//! What a running graph reports while it works.

use crate::values::json_number;
use crate::ErrorCode;
use serde_json::{json, Map, Value};
use std::fmt;

/// Why a step did not run, or left nothing behind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SkipReason {
    /// A Decide or a Compare sent the run down its other wire, or "run only
    /// if" said no.
    Branch,
    /// A closed Decide gate upstream.
    Gated,
    /// It failed, and its author chose to skip a failure.
    Error,
}

impl SkipReason {
    /// The shared spelling, such as `"gated"`.
    pub fn as_str(self) -> &'static str {
        match self {
            SkipReason::Branch => "branch",
            SkipReason::Gated => "gated",
            SkipReason::Error => "error",
        }
    }
}

impl fmt::Display for SkipReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One thing that happened to one step.
#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    /// Which step.
    pub node_id: String,
    /// The step's name.
    pub name: String,
    /// What happened.
    pub event: Event,
}

/// The names and fields match the other nanoodle executors.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Event {
    /// It started.
    NodeStart,
    /// It made its result.
    NodeDone {
        /// How long it worked.
        ms: u64,
        /// What it cost, when a price was reported.
        cost_usd: Option<f64>,
    },
    /// It failed.
    NodeError {
        /// What went wrong.
        error: String,
        /// The kind of failure, when it is known.
        code: Option<ErrorCode>,
    },
    /// It did not run, or failed with its author choosing to go on.
    NodeSkipped {
        /// Which of these it was.
        reason: SkipReason,
        /// The id of the closed gate.
        gated_by: Option<String>,
        /// "Run only if" said no, and not the route.
        by_run_if: bool,
        /// What went wrong, if it failed.
        error: Option<String>,
        /// The kind of failure, when it is known.
        code: Option<ErrorCode>,
    },
    /// A Decide gate answered no.
    NodeGated {
        /// Why it closed.
        message: String,
        /// The probability of a yes.
        yes: Option<f64>,
        /// What the answer cost, when a price was reported.
        cost_usd: Option<f64>,
    },
    /// The provider accepted a job. Keep the id: it finds the job again.
    NodeRunId {
        /// The provider's id of the job.
        run_id: String,
    },
    /// A status check of a provider job.
    Poll {
        /// The provider's id of the job.
        run_id: String,
        /// The provider's word for how it is going.
        status: String,
        /// Time since the job was accepted.
        elapsed_ms: u64,
        /// Its place in line, when the provider says so.
        queue_position: Option<Value>,
    },
    /// A note about how the step works around something.
    NodeProgress {
        /// The note.
        message: String,
    },
    /// A step in which a model writes code is coming along. It may come
    /// several times a second.
    NodeLive(Live),
    /// A prompt was shortened to the model's limit, in characters.
    PromptTrimmed {
        /// How long it was.
        from: usize,
        /// How long it is now.
        to: usize,
        /// The most the model takes.
        cap: usize,
    },
}

/// How far a Game, Draw 2D, Build 3D or Train Network step has come. What is not known is
/// None.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Live {
    /// `write`, `look`, `repair`, `again` or `change`. Train Network goes on
    /// with `lessons`, `train` and `pack`.
    pub stage: String,
    /// The seconds that the whole step usually takes, from and to.
    pub usual: Option<(f64, f64)>,
    /// The repair or improvement that it is at.
    pub round: Option<u64>,
    /// How many of those there are at most.
    pub rounds: Option<u64>,
    /// The checks that the last version passed.
    pub passed: Option<u64>,
    /// All checks.
    pub checks: Option<u64>,
    /// The words that the model has thought so far.
    pub thinking: Option<u64>,
    /// The lines that it has written so far.
    pub lines: Option<u64>,
    /// The last few of them.
    pub code: Option<String>,
    /// A picture from a playtest, as a `data:` URL.
    pub picture: Option<String>,
    /// What the picture shows.
    pub label: Option<String>,
    /// The step of the training that it is at.
    pub step: Option<u64>,
    /// All of them.
    pub steps: Option<u64>,
    /// The examples that the network learns from.
    pub examples: Option<u64>,
    /// How close its pictures are to examples that it never saw, 0 to 1.
    pub closeness: Option<f64>,
    /// Does a second network judge its pictures by now?
    pub fight: Option<bool>,
    /// Is this a step that trains after its program is done?
    pub training: Option<bool>,
}

impl Live {
    fn entries(&self) -> impl Iterator<Item = (&'static str, Value)> + '_ {
        let counts = [("round", self.round), ("rounds", self.rounds), ("passed", self.passed), ("checks", self.checks), ("thinking", self.thinking), ("lines", self.lines),
            ("step", self.step), ("steps", self.steps), ("examples", self.examples)];
        let flags = [("fight", self.fight), ("training", self.training)];
        let texts = [("code", &self.code), ("picture", &self.picture), ("label", &self.label)];
        [("stage", json!(self.stage))].into_iter()
            .chain(self.usual.map(|(from, to)| ("usual", json!([json_number(from), json_number(to)]))))
            .chain(counts.into_iter().filter_map(|(key, count)| Some((key, json!(count?)))))
            .chain(texts.into_iter().filter_map(|(key, text)| Some((key, json!(text.as_ref()?)))))
            .chain(self.closeness.map(|share| ("closeness", json_number(share))))
            .chain(flags.into_iter().filter_map(|(key, flag)| Some((key, json!(flag?)))))
    }
}

impl Event {
    /// The shared name, such as `"node-done"`.
    pub fn kind(&self) -> &'static str {
        match self {
            Event::NodeStart => "node-start",
            Event::NodeDone { .. } => "node-done",
            Event::NodeError { .. } => "node-error",
            Event::NodeSkipped { .. } => "node-skipped",
            Event::NodeGated { .. } => "node-gated",
            Event::NodeRunId { .. } => "node-run-id",
            Event::Poll { .. } => "poll",
            Event::NodeProgress { .. } => "node-progress",
            Event::NodeLive(_) => "node-live",
            Event::PromptTrimmed { .. } => "prompt-trimmed",
        }
    }
}

impl Progress {
    /// The event as the other executors report it, with the same field names.
    pub fn to_json(&self) -> Value {
        let mut out = Map::from_iter([
            ("type".to_owned(), json!(self.event.kind())),
            ("nodeId".to_owned(), json!(self.node_id)),
            ("name".to_owned(), json!(self.name)),
        ]);
        let mut put = |key: &str, value: Value| out.insert(key.to_owned(), value);
        let code = |code: &Option<ErrorCode>| code.map(|code| json!(code.as_str()));
        match &self.event {
            Event::NodeStart => {}
            Event::NodeDone { ms, cost_usd } => {
                put("ms", json!(ms));
                put("costUsd", json!(cost_usd));
            }
            Event::NodeError { error, code: why } => {
                put("error", json!(error));
                code(why).map(|value| put("code", value));
            }
            Event::NodeSkipped { reason, gated_by, by_run_if, error, code: why } => {
                put("reason", json!(reason.as_str()));
                gated_by.as_ref().map(|id| put("gatedBy", json!(id)));
                by_run_if.then(|| put("byRunIf", json!(true)));
                error.as_ref().map(|error| put("error", json!(error)));
                code(why).map(|value| put("code", value));
            }
            Event::NodeGated { message, yes, cost_usd } => {
                put("message", json!(message));
                put("yes", json!(yes));
                put("costUsd", json!(cost_usd));
            }
            Event::NodeRunId { run_id } => {
                put("runId", json!(run_id));
            }
            Event::Poll { run_id, status, elapsed_ms, queue_position } => {
                put("status", json!(status));
                put("elapsedMs", json!(elapsed_ms));
                put("runId", json!(run_id));
                queue_position.as_ref().map(|position| put("queuePosition", position.clone()));
            }
            Event::NodeProgress { message } => {
                put("message", json!(message));
            }
            Event::NodeLive(live) => live.entries().for_each(|(key, value)| {
                put(key, value);
            }),
            Event::PromptTrimmed { from, to, cap } => {
                put("from", json!(from));
                put("to", json!(to));
                put("cap", json!(cap));
            }
        }
        Value::Object(out)
    }
}
