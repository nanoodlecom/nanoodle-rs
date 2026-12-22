//! Reading the status answers of the job queue: video, 3D and audio.

use crate::values::value_text;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Stage {
    Pending,
    Done,
    Failed,
    /// A word nobody knows. It is waited for, but not forever.
    Unknown,
}

/// The status word of an answer in capitals, empty when it has none.
pub(crate) fn status_of(answer: &Value) -> String {
    ["/data/status", "/status"].iter().filter_map(|place| answer.pointer(place)).map(value_text)
        .map(|status| status.trim().to_uppercase()).find(|status| !status.is_empty()).unwrap_or_default()
}

pub(crate) fn stage(status: &str) -> Stage {
    match status {
        "COMPLETED" | "SUCCEEDED" => Stage::Done,
        "FAILED" | "ERROR" | "CANCELED" | "CANCELLED" | "CONTENT_POLICY_VIOLATION" => Stage::Failed,
        "PENDING" | "QUEUED" | "IN_QUEUE" | "WAITING" | "SCHEDULED" | "SUBMITTED" | "CREATED" | "ACCEPTED" | "NOT_STARTED"
        | "STARTING" | "STARTED" | "INITIALIZING" | "PREPARING" | "PROCESSING" | "IN_PROGRESS" | "RUNNING" | "ACTIVE"
        | "GENERATING" | "RENDERING" | "UPLOADING" | "FINALIZING" => Stage::Pending,
        _ => Stage::Unknown,
    }
}

/// Why a job failed, in the provider's words.
pub(crate) fn failure_reason(answer: &Value) -> Option<&str> {
    ["/data/error", "/data/error/message", "/error", "/error/message", "/message"].iter()
        .filter_map(|place| answer.pointer(place)?.as_str()).find(|why| !why.trim().is_empty())
}
