//! The NanoGPT client: requests, job polling and what each answer cost.

use crate::stop;
use crate::{unset, ErrorCode, NanoodleError, Result};
use serde_json::Value;
use std::time::{Duration, Instant};
use ureq::http::HeaderMap;

/// One classification of an async job's status response. Every NanoGPT
/// long-running job (video, 3D, audio, lipsync) is the same implicit state
/// machine: submit → poll → (Pending)* → Done | Failed. Transient poll errors
/// (network, 5xx, 408, 429) stay in Pending and terminal 4xx fail fast. Each
/// kind of job classifies a single successful response; the shared loop owns
/// the cadence and the deadline.
pub enum PollStep<T> {
    Pending,
    Done(T),
    Failed(String),
}

/// Drive a PollStep state machine to its terminal state.
pub fn poll_loop<T>(
    interval: Duration,
    cap: Duration,
    timeout: String,
    mut step: impl FnMut() -> Result<PollStep<T>>,
) -> Result<T> {
    poll_with_remaining(interval, Some(cap), timeout, |_| step())
}

/// How long one status request may take. Without a deadline for the job,
/// a stalled request would otherwise hold the run forever.
const POLL_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

/// A `cap` of None waits until the job ends, like the JavaScript runner's
/// default for video.
fn poll_with_remaining<T>(
    interval: Duration,
    cap: Option<Duration>,
    timeout: String,
    mut step: impl FnMut(Duration) -> Result<PollStep<T>>,
) -> Result<T> {
    let start = Instant::now();
    let left = || cap.map_or(Duration::MAX, |cap| cap.saturating_sub(start.elapsed()));
    let timed_out = || Err(NanoodleError::with_code(ErrorCode::PollTimeout, timeout.as_str()));
    let stop = stop::current();
    loop {
        stop.sleep(interval.min(left()))?;
        let remaining = left();
        if remaining.is_zero() {
            return timed_out();
        }
        let update = step(remaining.min(POLL_REQUEST_TIMEOUT));
        stop.check()?;
        if left().is_zero() {
            return timed_out();
        }
        match update? {
            PollStep::Pending => continue,
            PollStep::Done(v) => return Ok(v),
            PollStep::Failed(m) => return Err(NanoodleError::with_code(ErrorCode::JobFailed, m)),
        }
    }
}

/// Look up a model in an opt-in catalog: the raw arrays the NanoGPT catalog
/// endpoints return, keyed chat/image/video/audio.
/// Permissive: no catalog, or a model absent from it, changes nothing.
pub fn cat_item<'a>(catalog: &'a Value, kind: &str, id: &str) -> Option<&'a Value> {
    catalog
        .get(kind)?
        .as_array()?
        .iter()
        .find(|m| m.get("id").and_then(|v| v.as_str()) == Some(id))
}

/// Where and how to reach NanoGPT: URL, key and pooled HTTP agent. One can
/// serve any number of runs.
pub struct Ctx {
    pub base_url: String,
    pub api_key: String,
    /// Opt-in model catalog ({chat, image, video, audio} raw arrays), never
    /// fetched by the library: the caller supplies it, like the JS SDK.
    pub catalog: Option<Value>,
    /// How often to ask about provider jobs and how long to wait for them.
    pub polling: Polling,
    /// How long to wait for the answer to a request that generates something.
    /// Generous, because an answer that arrives after it is lost but billed.
    pub request_timeout: Duration,
    pub(crate) agent: ureq::Agent,
}

/// Status checks for long-running provider jobs. Check a video, 3D or
/// lip-sync job every 5 seconds and stop waiting for a video after an hour
/// and for a 3D model after 25 minutes; check audio every 3 seconds for up
/// to 5 minutes. Stop after `max_failed_polls` status checks in a row that
/// got no answer or an error status. A job keeps running at the provider
/// after the runner stops waiting, so the runner prints each job's request
/// ID on stderr when it is submitted and names it again in the error.
#[derive(Clone, Debug, PartialEq)]
pub struct Polling {
    pub video_interval: Duration,
    /// None waits until the job ends, as the JavaScript runner does.
    pub video_timeout: Option<Duration>,
    pub model3d_timeout: Duration,
    pub audio_interval: Duration,
    pub audio_timeout: Duration,
    /// Status checks in a row that may fail (no answer, or an HTTP status
    /// that could clear up, like 429 or 503) before the runner gives up.
    pub max_failed_polls: u32,
}

impl Default for Polling {
    fn default() -> Self {
        Polling {
            video_interval: Duration::from_secs(5),
            video_timeout: Some(Duration::from_secs(3600)),
            model3d_timeout: Duration::from_secs(25 * 60),
            audio_interval: Duration::from_secs(3),
            audio_timeout: Duration::from_secs(300),
            max_failed_polls: 10,
        }
    }
}

/// A provider job the runner waits for: the node that sent it, its kind
/// ("video", "3D", "audio") and the provider's request ID.
pub(crate) struct Job<'a> {
    pub node: &'a str,
    pub label: &'a str,
    pub id: &'a str,
}

/// The message for a job the runner stopped waiting for.
fn job_timeout_message(label: &str, cap: Option<Duration>, run_id: &str) -> String {
    let waited = cap.map(|cap| format!(" ({}s)", cap.as_secs())).unwrap_or_default();
    format!("{label} timed out{waited} — the job may still be running on NanoGPT's side (request ID {run_id})")
}

/// The most a provider answer or a downloaded media file may hold. ureq
/// stops at 10 MB unless told otherwise, but a paid image batch in base64
/// or a generated clip is often larger. The JavaScript runner reads both
/// whole, so allow far more than any of them needs.
pub(crate) const MAX_RESPONSE_BYTES: u64 = 1 << 30;

/// Where NanoGPT is.
pub const DEFAULT_BASE_URL: &str = "https://nano-gpt.com";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// One HTTP request, ready to be sent from any thread.
pub(crate) struct Request {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
    pub timeout: Option<Duration>,
    /// None uses the agent's setting.
    pub max_redirects: Option<u32>,
    pub max_bytes: u64,
}

impl Request {
    pub fn get(url: impl Into<String>) -> Self {
        Request {
            method: "GET",
            url: url.into(),
            headers: Vec::new(),
            body: Vec::new(),
            timeout: None,
            max_redirects: None,
            max_bytes: MAX_RESPONSE_BYTES,
        }
    }

    pub fn post(url: impl Into<String>, content_type: &str, body: Vec<u8>) -> Self {
        Request { method: "POST", headers: vec![("Content-Type", content_type.to_owned())], body, ..Request::get(url) }
    }

    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    /// Send it and read the whole answer. Stops waiting when the current
    /// step has to stop; the outer error says why.
    pub fn send(self, agent: &ureq::Agent) -> Result<std::result::Result<Response, ureq::Error>> {
        let agent = agent.clone();
        stop::current().wait_for(move || self.send_now(&agent))
    }

    fn send_now(self, agent: &ureq::Agent) -> std::result::Result<Response, ureq::Error> {
        let mut request = ureq::http::Request::builder().method(self.method).uri(&self.url);
        for (name, value) in self.headers {
            request = request.header(name, value);
        }
        // Without a body, the request must not announce an empty one.
        let sent = if self.method == "GET" {
            let mut config = agent.configure_request(request.body(())?).timeout_global(self.timeout);
            if let Some(max) = self.max_redirects {
                config = config.max_redirects(max);
            }
            agent.run(config.build())
        } else {
            let mut config = agent.configure_request(request.body(self.body)?).timeout_global(self.timeout);
            if let Some(max) = self.max_redirects {
                config = config.max_redirects(max);
            }
            agent.run(config.build())
        };
        let (parts, mut body) = sent?.into_parts();
        let body = body.with_config().limit(self.max_bytes).read_to_vec();
        Ok(Response { status: parts.status.as_u16(), headers: parts.headers, body })
    }
}

/// An answer whose body may have failed on the way. Its headers can still
/// say what it cost.
pub(crate) struct Response {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: std::result::Result<Vec<u8>, ureq::Error>,
}

impl Response {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }

    /// The media type, lowercase and without parameters. Empty when not given.
    pub fn mime(&self) -> String {
        let value = self.header("content-type").unwrap_or("");
        value.split(';').next().unwrap_or("").trim().to_ascii_lowercase()
    }
}

/// Could the server have received the request? When it could not, nothing
/// was billed.
pub(crate) fn was_sent(error: &ureq::Error) -> bool {
    use ureq::{Error, Timeout};
    match error {
        Error::Http(_) | Error::BadUri(_) | Error::HostNotFound | Error::ConnectionFailed | Error::Tls(_) | Error::Rustls(_) => false,
        Error::Timeout(Timeout::Resolve | Timeout::Connect) => false,
        Error::Io(e) => !matches!(e.kind(), std::io::ErrorKind::ConnectionRefused),
        _ => true,
    }
}

pub(crate) fn request_error(error: &ureq::Error) -> NanoodleError {
    let code = if matches!(error, ureq::Error::Timeout(_)) { ErrorCode::Timeout } else { ErrorCode::Network };
    NanoodleError::with_code(code, format!("request failed: {error}"))
}

/// An agent for hosts other than NanoGPT, which never see its key.
pub(crate) fn media_agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(new_agent)
}

fn new_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(CONNECT_TIMEOUT))
        // As many as run at once by default, so that each keeps its connection.
        .max_idle_connections_per_host(crate::DEFAULT_MAX_CONCURRENCY)
        .max_idle_connections(2 * crate::DEFAULT_MAX_CONCURRENCY)
        .build()
        .into()
}

impl Ctx {
    pub fn new(base_url: &str, api_key: &str) -> Ctx {
        Ctx {
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key: api_key.to_string(),
            catalog: None,
            polling: Polling::default(),
            request_timeout: Duration::from_secs(1800),
            agent: new_agent(),
        }
    }

    pub(crate) fn authorized(&self, request: Request) -> Request {
        request.header("Authorization", format!("Bearer {}", self.api_key))
    }

    /// Look the model up in the catalog, when there is one.
    pub(crate) fn cat_item(&self, kind: &str, id: &str) -> Option<&Value> {
        cat_item(self.catalog.as_ref()?, kind, id)
    }

    /// POST JSON to a NanoGPT path. Returns the parsed answer and its cost in
    /// USD when it says so. Never sends the request twice.
    pub fn post_json(&self, path: &str, body: &Value) -> Result<(Value, Option<f64>)> {
        let step = crate::step::Step::detached(self);
        let answer = step.post_json(path, body)?;
        Ok((answer, step.cost()))
    }

    /// GET JSON from a NanoGPT path.
    pub fn get_json(&self, path: &str) -> Result<Value> {
        let request = Request { timeout: Some(POLL_REQUEST_TIMEOUT), ..Request::get(format!("{}{path}", self.base_url)) };
        let response = self.authorized(request).send(&self.agent)?.map_err(|e| request_error(&e))?;
        let ok = response.ok();
        let bytes = response.body.map_err(|e| read_error(&e))?;
        if !ok {
            return Err(http_error(response.status, &String::from_utf8_lossy(&bytes)));
        }
        parse_json(&bytes)
    }

    /// Poll a submitted provider job. The job's request ID goes to stderr
    /// first, so a run that is interrupted while it waits can still be traced.
    pub(crate) fn poll_json<T>(
        &self,
        path: &str,
        interval: Duration,
        cap: Option<Duration>,
        job: &Job,
        mut classify: impl FnMut(Value) -> PollStep<T>,
    ) -> Result<T> {
        let node: String = job.node.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        eprintln!("nanoodle: {node} submitted {} job {}", job.label, job.id);
        let timeout = job_timeout_message(job.label, cap, job.id);
        let mut failed = 0u32;
        let max = self.polling.max_failed_polls.max(1);
        // A status check with no answer, or one that may clear up (408, 429,
        // 5xx), is tried again, but not forever: the job may be gone.
        let fail = |failed: &mut u32, what: String| -> Result<PollStep<T>> {
            *failed += 1;
            if *failed >= max {
                return Err(NanoodleError::with_code(ErrorCode::PollTimeout, format!(
                    "{} status checks failed {} times in a row (last: {what}) — the job may still be running on NanoGPT's side (request ID {})",
                    job.label, *failed, job.id
                )));
            }
            Ok(PollStep::Pending)
        };
        poll_with_remaining(interval, cap, timeout, |remaining| {
            let request = Request { timeout: Some(remaining), ..Request::get(format!("{}{path}", self.base_url)) };
            let response = match self.authorized(request).send(&self.agent)? {
                Ok(response) => response,
                Err(error) => return fail(&mut failed, request_error(&error).message),
            };
            match response.status {
                200..=299 => {
                    failed = 0;
                    let answer = response.body.ok().and_then(|bytes| serde_json::from_slice(&bytes).ok());
                    Ok(answer.map_or(PollStep::Pending, &mut classify))
                }
                status @ 400..=499 if !matches!(status, 408 | 429) => {
                    // The status alone explains most of these, even if the
                    // server leaves the error body incomplete.
                    Err(http_error(status, &String::from_utf8_lossy(&response.body.unwrap_or_default())))
                }
                status => fail(&mut failed, format!("HTTP {status}")),
            }
        })
    }
}

pub(crate) fn read_error(error: &ureq::Error) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::Network, format!("response read failed: {error}"))
}

pub(crate) fn parse_json(bytes: &[u8]) -> Result<Value> {
    serde_json::from_slice(bytes).map_err(|error| NanoodleError::new(format!("invalid JSON response: {error}")))
}

/// What the headers of an answer say it cost.
pub(crate) fn header_cost(headers: &HeaderMap) -> Option<f64> {
    headers
        .get("x-nanogpt-pricing")
        .and_then(|value| serde_json::from_slice(value.as_bytes()).ok())
        .and_then(|pricing| pricing_cost(&pricing))
        .or_else(|| {
            // An x-cost that is not a cost counts as absent, so x-nano-cost is read.
            // A header sent on several lines is read as its lines joined by
            // ", ", as fetch reads it: that is no plain decimal, so a repeated
            // x-cost is not a cost either.
            ["x-cost", "x-nano-cost"].iter().find_map(|key| {
                let lines = headers.get_all(*key).iter().map(|value| value.to_str().ok());
                reported_usd_text(&lines.collect::<Option<Vec<_>>>()?.join(", "))
            })
        })
}

/// What is left on the account, from the headers or the body.
pub(crate) fn remaining_balance(headers: &HeaderMap, answer: Option<&Value>) -> Option<f64> {
    let header = headers.get("x-remaining-balance").and_then(|value| value.to_str().ok()?.trim().parse().ok());
    let body = || {
        let answer = answer?;
        [Some(answer), answer.get("x_nanogpt_pricing")].into_iter().flatten()
            .find_map(|at| at.get("remainingBalance")?.as_f64())
    };
    header.or_else(body).filter(|balance: &f64| balance.is_finite())
}

pub(crate) fn http_error(status: u16, body: &str) -> NanoodleError {
    let low = body.to_ascii_lowercase();
    if status == 403 && low.contains("<title>") && low.contains("vercel security checkpoint") {
        return NanoodleError::with_code(ErrorCode::Blocked, "NanoGPT's automated traffic protection challenged this request (HTTP 403).");
    }
    if status == 401 || status == 403 {
        return NanoodleError::with_code(ErrorCode::Auth, format!(
            "API key rejected (HTTP {status}) — check your NanoGPT key / NANOGPT_API_KEY"
        ));
    }
    // A server error that mentions a "load balancer" says nothing about money.
    if status == 402
        || status < 500 && ["insufficient", "balance", "funds", "not enough", "payment required"].iter().any(|k| low.contains(k))
    {
        return NanoodleError::with_code(
            ErrorCode::Funds,
            "out of balance — this run needs more credit. Top up at nano-gpt.com, then run again.",
        );
    }
    NanoodleError::with_code(ErrorCode::Http, format!("{status}: {}", body.chars().take(160).collect::<String>()))
}

/// A reported cost as money, or None when it is not one. A run can only
/// spend, so a negative or infinite figure is unknown rather than a refund:
/// added to the run total it would lower what was spent. Text counts only
/// when it is a plain decimal number (" 0.01 ", ".5", "1.5e-3"); blank text,
/// true, a list, "0x10" or "12abc" are not figures, although JavaScript's
/// Number() reads some of them as one.
pub(crate) fn reported_usd(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64().filter(|c| c.is_finite() && *c >= 0.0),
        Value::String(s) => reported_usd_text(s),
        _ => None,
    }
}

pub(crate) fn reported_usd_text(s: &str) -> Option<f64> {
    let t = unset::js_trim(s);
    let digits = t.strip_prefix('+').unwrap_or(t);
    if !unset::js_decimal(digits) {
        return None;
    }
    digits.parse::<f64>().ok().filter(|c| c.is_finite() && *c >= 0.0)
}

/// A figure that is not a cost (see reported_usd) counts as absent, so the
/// next key is read.
pub(crate) fn pricing_cost(pricing: &Value) -> Option<f64> {
    ["costUsd", "cost", "amount"].iter()
        .find_map(|key| pricing.get(key).and_then(reported_usd))
}

/// USD cost priority (JS costFromJson): j.cost (>0) → x_nanogpt_pricing.
/// (costUsd|cost|amount) → metadata.cost → j.cost even when 0 → header pricing.
/// A figure that is not a cost counts as absent, so the next source is read.
pub(crate) fn cost_of(j: &Value, header_cost: Option<f64>) -> Option<f64> {
    let top = j.get("cost").filter(|c| c.is_number()).and_then(reported_usd);
    if let Some(c) = top.filter(|c| *c > 0.0) {
        return Some(c);
    }
    if let Some(p) = j.get("x_nanogpt_pricing") {
        if let Some(c) = pricing_cost(p) {
            return Some(c);
        }
    }
    if let Some(c) = j.get("metadata").and_then(|m| m.get("cost")).and_then(reported_usd) {
        return Some(c);
    }
    top.or(header_cost)
}
