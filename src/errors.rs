//! Errors a graph or a run can end in.

use crate::RunResult;
use std::fmt;

#[derive(Debug)]
pub struct NanoodleError(pub String);

/// A failed run, mirroring JS RunError: the message plus the partial
/// result (records, outputs, cost, errors) produced before the throw.
/// Pre-run validation failures carry no result.
pub struct RunFailure {
    pub message: String,
    pub result: Option<RunResult>,
}

impl From<NanoodleError> for RunFailure {
    fn from(e: NanoodleError) -> Self {
        RunFailure { message: e.0, result: None }
    }
}

/// A node failure that may already have billed: JS fires onCost at submit
/// time, so a job that fails while polling still counts its submit cost
/// (and a decide "pick" whose second send fails keeps the first's cost).
/// Plain NanoodleErrors convert with no cost attached.
pub struct NodeError {
    pub message: String,
    pub cost: Option<f64>,
}

impl From<NanoodleError> for NodeError {
    fn from(e: NanoodleError) -> Self {
        NodeError { message: e.0, cost: None }
    }
}

impl fmt::Display for NanoodleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for NanoodleError {}

pub type Result<T> = std::result::Result<T, NanoodleError>;
pub(crate) type NodeResult<T> = std::result::Result<T, NodeError>;