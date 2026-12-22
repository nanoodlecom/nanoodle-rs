//! What a running graph reports while it works.

use crate::ErrorCode;
use serde_json::{json, Map, Value};
use std::fmt;

/// Why a step did not run, or left nothing behind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SkipReason {
    /// A Decide sent the run down its other wire.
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
            Event::NodeSkipped { reason, gated_by, error, code: why } => {
                put("reason", json!(reason.as_str()));
                gated_by.as_ref().map(|id| put("gatedBy", json!(id)));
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
            Event::PromptTrimmed { from, to, cap } => {
                put("from", json!(from));
                put("to", json!(to));
                put("cap", json!(cap));
            }
        }
        Value::Object(out)
    }
}
