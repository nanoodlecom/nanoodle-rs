//! Errors, with the codes the JavaScript, Python and Rust executors share.

use crate::json_text::readable;
use crate::RunResult;
use std::fmt;

/// One list: the variant, its shared spelling, and what it means.
macro_rules! error_codes {
    ($($(#[$doc:meta])* $variant:ident = $text:literal,)*) => {
        /// What went wrong, in a form a program can match on. The spellings
        /// ([`ErrorCode::as_str`]) are the same in every nanoodle executor.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum ErrorCode { $($(#[$doc])* $variant,)* }

        impl ErrorCode {
            /// Every code, in the order they are documented.
            pub const ALL: &'static [ErrorCode] = &[$(ErrorCode::$variant,)*];

            /// The shared spelling, such as `"missing-input"`.
            pub fn as_str(self) -> &'static str {
                match self { $(ErrorCode::$variant => $text,)* }
            }
        }
    };
}

error_codes! {
    /// The graph calls NanoGPT and there is no API key.
    NoKey = "no-key",
    /// The provider rejected the API key.
    Auth = "auth",
    /// The account is out of balance.
    Funds = "funds",
    /// A firewall in front of the provider refused the request.
    Blocked = "blocked",
    /// The provider answered with another error status.
    Http = "http",
    /// The request got no answer.
    Network = "network",
    /// A media file could not be fetched.
    Download = "download",
    /// The request was redirected somewhere it must not go.
    Redirect = "redirect",
    /// A run, step or request ran out of time.
    Timeout = "timeout",
    /// The caller stopped the run.
    Cancelled = "cancelled",
    /// A billed answer held nothing usable. Its cost still counts.
    EmptyResult = "empty-result",
    /// The provider's job ended in failure.
    JobFailed = "job-failed",
    /// The provider's job was still going, or could not be asked, when waiting ended.
    PollTimeout = "poll-timeout",
    /// The step needs a model and none is chosen.
    NoModel = "no-model",
    /// Something the step or the run needs was not given.
    MissingInput = "missing-input",
    /// No input goes by that name.
    UnknownInput = "unknown-input",
    /// No setting goes by that name.
    UnknownSetting = "unknown-setting",
    /// The name fits several inputs or settings.
    AmbiguousName = "ambiguous-name",
    /// An input's value cannot be used.
    InvalidInput = "invalid-input",
    /// A setting's value cannot be used.
    InvalidSetting = "invalid-setting",
    /// A step's `timeoutMs` or the run's timeout is out of range.
    InvalidTimeout = "invalid-timeout",
    /// The setting belongs to a step its author locked.
    Locked = "locked",
    /// The input or setting is decided by a wire.
    Wired = "wired",
    /// The graph uses a step this version does not know.
    UnknownNodeType = "unknown-node-type",
    /// The wires form a loop.
    Cycle = "cycle",
    /// No such file.
    FileNotFound = "file-not-found",
    /// The file is a folder, or may not be read.
    FileUnreadable = "file-unreadable",
    /// The file is not JSON.
    InvalidJson = "invalid-json",
    /// The JSON is not a nanoodle graph.
    InvalidGraph = "invalid-graph",
    /// One of the graph's nodes is malformed.
    InvalidNodeRecord = "invalid-node-record",
    /// A wire's end names a node that is not there.
    MissingWireNode = "missing-wire-node",
    /// A wire leaves a port its node does not have.
    InvalidSourcePort = "invalid-source-port",
    /// A wire arrives at a port its node does not have.
    InvalidTargetPort = "invalid-target-port",
    /// A wire arrives at a port this executor cannot use.
    UnsupportedTargetPort = "unsupported-target-port",
    /// Several wires supply one input.
    CompetingInputWires = "competing-input-wires",
    /// A step this one depends on failed.
    UpstreamFailed = "upstream-failed",
    /// Every step this one depends on was skipped after failing.
    InputsSkipped = "inputs-skipped",
    /// A closed Decide gate kept the output from being made.
    Gated = "gated",
    /// Yes/No wires need a Decide set to branch, and a usable answer.
    DecideBranch = "decide-branch",
    /// The chosen model cannot take what is wired to it.
    UnsupportedModelInput = "unsupported-model-input",
    /// Media is too large to send inline.
    BodyTooLarge = "body-too-large",
    /// ffmpeg or Chromium is needed and not installed.
    MissingTool = "missing-tool",
    /// A local media step could not process its input.
    MediaFailed = "media-failed",
    /// An output could not be written.
    OutputSaveFailed = "output-save-failed",
    /// A warning: a damaged share link was repaired.
    ShareLinkRecovered = "share-link-recovered",
    /// A warning: a stored media field held no media.
    MediaPlaceholder = "media-placeholder",
    /// A warning: the chosen model takes no such input, so it was left out.
    InputDropped = "input-dropped",
    /// A warning: a chosen setting did not go out as it is. The message says
    /// why.
    SettingDropped = "setting-dropped",
    /// A warning: a picture went out with fewer pixels, because it was too
    /// large to send.
    ImageResized = "image-resized",
    /// A warning: only the first part of a sound went out, because the model
    /// takes no longer one.
    AudioTrimmed = "audio-trimmed",
    /// A warning: the next step cannot open the kind of file that this one
    /// makes.
    FileNotOpened = "file-not-opened",
    /// A warning: the answer has no part that was asked for. The message says
    /// what there is instead.
    OutputMissing = "output-missing",
    /// A warning: the colors of a QR code were changed so that phones can
    /// still read it.
    QrColors = "qr-colors",
    /// A warning: a sound was saved or sent with less than it has, because it
    /// was too large.
    SoundReduced = "sound-reduced",
    /// A warning: only the first part of a text was spoken.
    TextCut = "text-cut",
    /// A warning: paid parts of an unfinished step are kept for the next run.
    PartsKept = "parts-kept",
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Lets a code be compared with its spelling.
impl PartialEq<&str> for ErrorCode {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

/// An error with a message for people and, when the kind of failure is known,
/// a code for programs.
///
/// ```
/// use nanoodle::{ErrorCode, Workflow};
///
/// let error = Workflow::from_json(r#"{"nodes":{}}"#).unwrap_err();
/// assert_eq!(error.code, Some(ErrorCode::InvalidGraph));
/// println!("{error}");
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct NanoodleError {
    /// What went wrong.
    pub message: String,
    /// The kind of failure, when it is known.
    pub code: Option<ErrorCode>,
    /// The step to blame, when a check found one before the run.
    pub node_id: Option<String>,
    /// The link of a file that could not be fetched. It can be signed, so it
    /// is not in the message.
    pub url: Option<String>,
}

/// A result that fails with a [`NanoodleError`].
pub type Result<T> = std::result::Result<T, NanoodleError>;

impl NanoodleError {
    /// An error without a code.
    pub fn new(message: impl Into<String>) -> Self {
        NanoodleError { message: message.into(), code: None, node_id: None, url: None }
    }

    /// An error of a known kind.
    pub fn with_code(code: ErrorCode, message: impl Into<String>) -> Self {
        NanoodleError { message: message.into(), code: Some(code), node_id: None, url: None }
    }

    /// A file the caller named cannot be read. `what` says which, such as
    /// `cannot read graph.json`.
    pub(crate) fn unreadable(what: impl fmt::Display, cause: &std::io::Error) -> Self {
        let code = if cause.kind() == std::io::ErrorKind::NotFound { ErrorCode::FileNotFound } else { ErrorCode::FileUnreadable };
        NanoodleError::with_code(code, format!("{what}: {cause}"))
    }

    /// The same failure, about the file at this link.
    pub(crate) fn with_url(mut self, url: impl Into<String>) -> Self {
        self.url = Some(url.into());
        self
    }

    /// The same failure, saying which step it belongs to.
    pub(crate) fn at_node(mut self, id: &str) -> Self {
        let place = format!("(node {id})");
        self.message = readable(&self.message).into_owned();
        if !self.message.contains(&place) {
            self.message = format!("{} {place}", self.message);
        }
        self.blaming(id)
    }

    /// The same failure of this step, when the message names it already.
    pub(crate) fn blaming(mut self, id: &str) -> Self {
        self.node_id = Some(id.to_owned());
        self
    }
}

impl fmt::Display for NanoodleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for NanoodleError {}

/// A run that could not start, or that ended without an output it should have
/// made. `result` holds everything that did happen: finished outputs, each
/// step's record, and the money spent. It is `None` when the run was refused
/// before any step started, so nothing was sent and nothing was billed.
#[derive(Debug)]
pub struct RunFailure {
    /// What went wrong.
    pub message: String,
    /// Why the run stopped, or the code of the first step that failed by itself.
    pub code: Option<ErrorCode>,
    /// What the run made and spent, if it started.
    pub result: Option<Box<RunResult>>,
    /// The step to blame when the run was refused.
    pub node_id: Option<String>,
}

impl From<NanoodleError> for RunFailure {
    fn from(e: NanoodleError) -> Self {
        RunFailure { message: e.message, code: e.code, result: None, node_id: e.node_id }
    }
}

/// Lets `?` work in a function that returns [`Result`]. The new error cannot
/// hold what the run made and spent, so [`RunFailure::result`] is dropped.
impl From<RunFailure> for NanoodleError {
    fn from(failure: RunFailure) -> Self {
        NanoodleError { message: failure.message, code: failure.code, node_id: failure.node_id, url: None }
    }
}

impl fmt::Display for RunFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RunFailure {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_unique_kebab_case_words() {
        let mut seen = std::collections::HashSet::new();
        for code in ErrorCode::ALL {
            let text = code.as_str();
            assert!(seen.insert(text), "{text} is listed twice");
            assert!(text.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'), "{text}");
        }
    }
}
