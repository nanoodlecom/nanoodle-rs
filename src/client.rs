//! The NanoGPT client: requests, job polling and what each answer cost.

use crate::stop;
use crate::{unset, ErrorCode, NanoodleError, Result};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use ureq::http::HeaderMap;
use url::Url;

/// One classification of an async job's status response. Every NanoGPT
/// long-running job (video, 3D, audio, lipsync) is the same implicit state
/// machine: submit → poll → (Pending)* → Done | Failed. Status checks that
/// fail for a passing reason stay in Pending and terminal 4xx fail fast. The
/// shared loop owns the cadence and the deadline.
pub enum PollStep<T> {
    /// Ask again later.
    Pending,
    /// It finished.
    Done(T),
    /// It failed, and why.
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
    let id = unset::js_trim(id);
    catalog
        .get(kind)?
        .as_array()?
        .iter()
        .find(|m| m.get("id").and_then(|v| v.as_str()) == Some(id))
}

/// Can this chat model do that? Yes unless its catalog row lists what it can
/// do, and not that.
pub(crate) fn chat_model_can(catalog: Option<&Value>, model: &str, ability: &str) -> bool {
    let capabilities = catalog.and_then(|catalog| cat_item(catalog, "chat", model)?.get("capabilities"));
    capabilities.and_then(Value::as_object).is_none_or(|listed| listed.get(ability) == Some(&Value::Bool(true)))
}

/// Where and how to reach NanoGPT: URL, key and pooled HTTP agent. One can
/// serve any number of runs.
pub struct Ctx {
    /// The address, without a slash at the end.
    pub base_url: String,
    /// The NanoGPT key. Empty is no key.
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
    prompt_caps: Mutex<PromptCaps>,
}

/// Prompt limits by catalog kind and model.
type PromptCaps = HashMap<(&'static str, String), usize>;

/// Status checks for long-running provider jobs. Check a video, 3D or
/// lip-sync job every 5 seconds and stop waiting for a video after an hour
/// and for a 3D model after 25 minutes; check audio every 3 seconds for up
/// to 5 minutes. Stop after `max_failed_polls` status checks in a row that
/// failed or named no known status. A job keeps running at the provider
/// after the runner stops waiting, so the runner prints each job's request
/// ID on stderr when it is submitted and names it again in the error.
#[derive(Clone, Debug, PartialEq)]
pub struct Polling {
    /// The wait before each check of a video, 3D or lip-sync job.
    pub video_interval: Duration,
    /// None waits until the job ends, as the JavaScript runner does.
    pub video_timeout: Option<Duration>,
    /// How long to wait for a 3D model.
    pub model3d_timeout: Duration,
    /// The wait before each check of an audio job.
    pub audio_interval: Duration,
    /// How long to wait for audio.
    pub audio_timeout: Duration,
    /// Status checks in a row that may fail (no usable answer, or an HTTP
    /// status that could clear up, like 429 or 503), or name a status nobody
    /// knows, before the runner gives up.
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
            max_failed_polls: 60,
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

impl Job<'_> {
    /// An error about a job the runner stopped waiting for.
    pub fn abandoned(&self, why: &str) -> NanoodleError {
        NanoodleError::with_code(ErrorCode::PollTimeout, format!(
            "{} {why} — the job may still be running on NanoGPT's side (request ID {})", self.label, self.id
        ))
    }
}

/// The most a provider answer or a downloaded media file may hold. ureq
/// stops at 10 MB unless told otherwise, but a paid image batch in base64
/// or a generated clip is often larger. The JavaScript runner reads both
/// whole, so allow far more than any of them needs.
pub(crate) const MAX_RESPONSE_BYTES: u64 = 1 << 30;

/// Where NanoGPT is.
pub const DEFAULT_BASE_URL: &str = "https://nano-gpt.com";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

const USER_AGENT: &str = concat!("nanoodle-rs/", env!("CARGO_PKG_VERSION"));

/// Requests one call may take when its server keeps redirecting it.
pub(crate) const MAX_HOPS: usize = 5;

/// Which redirects a request follows.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Redirects {
    /// All. Only for downloads, which carry no key and cannot bill.
    Any,
    /// Those within its origin that keep the request whole. Any other is an
    /// error: the key and the body must not reach another host, and a POST
    /// that becomes a GET has lost its body.
    AtHome,
    /// None: the redirect itself is the answer.
    Manual,
}

/// One HTTP request, ready to be sent from any thread.
#[derive(Clone)]
pub(crate) struct Request {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
    pub timeout: Option<Duration>,
    pub redirects: Redirects,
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
            redirects: Redirects::Any,
            max_bytes: MAX_RESPONSE_BYTES,
        }
    }

    /// Sent once. Only a redirect at home sends it on.
    pub fn post(url: impl Into<String>, content_type: &str, body: Vec<u8>) -> Self {
        let headers = vec![("Content-Type", content_type.to_owned())];
        Request { method: "POST", headers, body, redirects: Redirects::AtHome, ..Request::get(url) }
    }

    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    /// Send it and read the whole answer. Stops waiting when the current
    /// step has to stop; the outer error says why.
    pub fn send(self, agent: &ureq::Agent) -> Result<std::result::Result<Response, SendError>> {
        let agent = agent.clone();
        stop::current().wait_for(move || self.send_now(&agent))
    }

    fn send_now(mut self, agent: &ureq::Agent) -> std::result::Result<Response, SendError> {
        let deadline = self.timeout.and_then(|limit| Instant::now().checked_add(limit));
        for _ in 0..MAX_HOPS {
            let left = deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()));
            let response = self.send_hop(agent, left)?;
            if self.redirects != Redirects::AtHome {
                return Ok(response);
            }
            match self.next_at_home(&response)? {
                Some(next) => self.url = next,
                None => return Ok(response),
            }
        }
        Err(SendError::Redirect(format!("{} redirected the request {MAX_HOPS} times", origin_of(&self.url))))
    }

    /// One exchange. ureq never repeats a request by itself, also not when a
    /// kept connection turns out to be closed.
    fn send_hop(&self, agent: &ureq::Agent, limit: Option<Duration>) -> std::result::Result<Response, ureq::Error> {
        let mut request = ureq::http::Request::builder().method(self.method).uri(&self.url);
        for (name, value) in &self.headers {
            request = request.header(*name, value);
        }
        macro_rules! run {
            ($body:expr) => {{
                let config = agent.configure_request(request.body($body)?).timeout_global(limit);
                agent.run(if self.redirects == Redirects::Any { config } else { config.max_redirects(0) }.build())
            }};
        }
        // Without a body, the request must not announce an empty one.
        let sent = if self.method == "GET" { run!(()) } else { run!(&self.body[..]) };
        let (parts, mut body) = sent?.into_parts();
        let body = body.with_config().limit(self.max_bytes).read_to_vec();
        Ok(Response { status: parts.status.as_u16(), headers: parts.headers, body })
    }

    /// Where a request that must stay at home goes next, None at the end.
    fn next_at_home(&self, response: &Response) -> std::result::Result<Option<String>, SendError> {
        let Some(location) = response.redirect() else { return Ok(None) };
        let refused = |why: String| Err(SendError::Redirect(why));
        let from = Url::parse(&self.url).ok();
        let Some((from, to)) = from.and_then(|from| from.join(location).ok().map(|to| (from, to))) else {
            return refused(format!("{} redirected to no usable location", origin_of(&self.url)));
        };
        if to.origin() != from.origin() {
            return refused(format!("redirected to another host ({}), so the request was not followed", origin_of(to.as_str())));
        }
        if self.method != "GET" && !matches!(response.status, 307 | 308) {
            return refused(format!(
                "HTTP {} redirect to {} was not followed, because it would drop the request body", response.status, shown_url(&to)
            ));
        }
        Ok(Some(to.into()))
    }
}

/// A URL without what may be secret in it: login, query and fragment.
pub(crate) fn shown_url(url: &Url) -> String {
    if url.has_host() { format!("{}{}", url.origin().ascii_serialization(), url.path()) } else { format!("a {}: address", url.scheme()) }
}

fn origin_of(url: &str) -> String {
    Url::parse(url).map_or_else(|_| "the server".into(), |url| {
        if url.has_host() { url.origin().ascii_serialization() } else { shown_url(&url) }
    })
}

/// Why there is no answer at all.
#[derive(Debug)]
pub(crate) enum SendError {
    Transport(ureq::Error),
    /// The server sent the request somewhere it must not go.
    Redirect(String),
}

impl From<ureq::Error> for SendError {
    fn from(error: ureq::Error) -> Self {
        SendError::Transport(error)
    }
}

impl SendError {
    /// Could the server have received the request? When it could not,
    /// nothing was billed.
    pub fn was_sent(&self) -> bool {
        use ureq::{Error, Timeout};
        match self {
            SendError::Redirect(_) => true,
            SendError::Transport(error) => match error {
                Error::Http(_) | Error::BadUri(_) | Error::HostNotFound | Error::ConnectionFailed | Error::Tls(_) | Error::Rustls(_) => false,
                Error::Timeout(Timeout::Resolve | Timeout::Connect) => false,
                Error::Io(e) => !matches!(e.kind(), std::io::ErrorKind::ConnectionRefused),
                _ => true,
            },
        }
    }

    /// The error of a request that can bill and had `limit` to be answered.
    pub fn billable(self, limit: Duration) -> NanoodleError {
        match self {
            SendError::Transport(ureq::Error::Timeout(_)) if self.was_sent() => NanoodleError::with_code(ErrorCode::Timeout, format!(
                "no answer after {}s — the request may have been billed", crate::values::number_text(limit.as_secs_f64())
            )),
            _ => self.into(),
        }
    }
}

impl SendError {
    /// The error of a request to a custom endpoint at `url`.
    pub fn elsewhere(self, url: &str, limit: Duration) -> NanoodleError {
        let origin = origin_of(url);
        let sent = self.was_sent();
        match self {
            SendError::Redirect(_) => self.into(),
            SendError::Transport(ureq::Error::Timeout(_)) if sent => NanoodleError::with_code(ErrorCode::Timeout, format!(
                "no answer from {origin} within {}s — the endpoint may have done the work", crate::values::number_text(limit.as_secs_f64())
            )),
            SendError::Transport(error) if sent => NanoodleError::with_code(ErrorCode::Network, format!(
                "the connection to {origin} was lost ({error}) — the endpoint may have done the work"
            )),
            SendError::Transport(error) => NanoodleError::with_code(ErrorCode::Network, format!("could not reach {origin}: {error}")),
        }
    }
}

impl From<SendError> for NanoodleError {
    fn from(error: SendError) -> Self {
        match error {
            SendError::Redirect(why) => NanoodleError::with_code(ErrorCode::Redirect, why),
            SendError::Transport(error) => {
                let code = if matches!(error, ureq::Error::Timeout(_)) { ErrorCode::Timeout } else { ErrorCode::Network };
                NanoodleError::with_code(code, format!("request failed: {error}"))
            }
        }
    }
}

/// Statuses after which the same question may be answered a moment later.
fn may_pass(status: u16) -> bool {
    matches!(status, 408 | 409 | 425 | 429) || status >= 500
}

/// GET a file. That is free, so a busy answer, a lost connection or a body
/// that broke off is tried again, three times in all. The last answer comes
/// back whatever its status, and its body is whole when the status is good.
pub(crate) fn fetch_file(request: &Request, agent: &ureq::Agent) -> Result<Response> {
    let mut attempt = 1;
    loop {
        let outcome = match request.clone().send(agent)? {
            Ok(Response { body: Err(error), status, .. }) if (200..300).contains(&status) => Err(read_error(&error)),
            answer => answer.map_err(NanoodleError::from),
        };
        if attempt == 3 || outcome.as_ref().is_ok_and(|response| !may_pass(response.status)) {
            return outcome;
        }
        stop::current().sleep(Duration::from_millis(200 * attempt * attempt))?;
        attempt += 1;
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

    /// The address a redirect gives.
    pub fn redirect(&self) -> Option<&str> {
        self.header("location").filter(|_| matches!(self.status, 301 | 302 | 303 | 307 | 308))
    }

    /// The media type, lowercase and without parameters. Empty when not given.
    pub fn mime(&self) -> String {
        let value = self.header("content-type").unwrap_or("");
        value.split(';').next().unwrap_or("").trim().to_ascii_lowercase()
    }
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
    /// A client for this address and key, with default limits and no catalog.
    pub fn new(base_url: &str, api_key: &str) -> Ctx {
        Ctx {
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key: api_key.to_string(),
            catalog: None,
            polling: Polling::default(),
            request_timeout: Duration::from_secs(1800),
            agent: new_agent(),
            prompt_caps: Mutex::default(),
        }
    }

    /// A request to NanoGPT itself, which must not leave there with the key.
    pub(crate) fn authorized(&self, request: Request) -> Request {
        let request = Request { redirects: Redirects::AtHome, ..request }.header("User-Agent", USER_AGENT);
        if self.api_key.is_empty() {
            return request;
        }
        request.header("Authorization", format!("Bearer {}", self.api_key)).header("x-api-key", &*self.api_key)
    }

    /// Prompt limits the provider told while refusing a prompt. They hold for
    /// every later run with this client.
    pub(crate) fn learned_prompt_caps(&self) -> MutexGuard<'_, PromptCaps> {
        self.prompt_caps.lock().unwrap_or_else(PoisonError::into_inner)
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
        let response = self.authorized(request).send(&self.agent)??;
        let ok = response.ok();
        let bytes = response.body.map_err(|e| read_error(&e))?;
        if !ok {
            return Err(http_error(response.status, &response.headers, &bytes));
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
        mut classify: impl FnMut(Value) -> Result<PollStep<T>>,
    ) -> Result<T> {
        let node: String = job.node.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        eprintln!("nanoodle: {node} submitted {} job {}", job.label, job.id);
        let waited = cap.map(|cap| format!(" ({}s)", cap.as_secs())).unwrap_or_default();
        let timeout = job.abandoned(&format!("timed out{waited}")).message;
        let mut failed = 0u32;
        poll_with_remaining(interval, cap, timeout, |remaining| {
            let request = Request { timeout: Some(remaining), ..Request::get(format!("{}{path}", self.base_url)) };
            let why = match self.authorized(request).send(&self.agent)? {
                Ok(response) if response.ok() => match response.body.map(|bytes| serde_json::from_slice(&bytes)) {
                    Ok(Ok(answer @ Value::Object(_))) => {
                        failed = 0;
                        return classify(answer);
                    }
                    _ => "an answer that is not a JSON object".to_owned(),
                },
                Ok(response) if may_pass(response.status) => format!("HTTP {}", response.status),
                // The status alone explains most of these, even if the
                // server leaves the error body incomplete.
                Ok(response) => return Err(http_error(response.status, &response.headers, &response.body.unwrap_or_default())),
                Err(error) => NanoodleError::from(error).message,
            };
            // The job is paid for, so ask again, but not forever: it may be gone.
            failed += 1;
            if failed >= self.polling.max_failed_polls.max(1) {
                return Err(job.abandoned(&format!("status checks failed {failed} times in a row (last: {why})")));
            }
            Ok(PollStep::Pending)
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
    // A figure that is not a cost counts as absent, so the next header is
    // read. A header sent on several lines is read as its lines joined by
    // ", ", as fetch reads it: that is no plain decimal, so a repeated
    // x-cost is not a cost either.
    let plain = |key: &&str| {
        let lines = headers.get_all(*key).iter().map(|value| value.to_str().ok());
        reported_usd_text(&lines.collect::<Option<Vec<_>>>()?.join(", "))
    };
    let pricing = || pricing_cost(&serde_json::from_slice(headers.get("x-nanogpt-pricing")?.as_bytes()).ok()?);
    ["x-cost", "x-nano-cost"].iter().find_map(plain).or_else(pricing)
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

pub(crate) fn http_error(status: u16, headers: &HeaderMap, body: &[u8]) -> NanoodleError {
    let body = String::from_utf8_lossy(body);
    let low = body.to_ascii_lowercase();
    let challenged = || headers.get("x-vercel-mitigated").is_some_and(|value| value == "challenge")
        || low.contains("<title>") && low.contains("vercel security checkpoint");
    if status == 403 && challenged() {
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
