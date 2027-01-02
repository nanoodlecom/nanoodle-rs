//! The NanoGPT client: requests, job polling and what each answer cost.

use crate::local_links::is_local_link;
use crate::model_rules::NO_PROMPT_MODELS;
use crate::paid_parts::PaidParts;
use crate::unset::js_trim;
use crate::values::{json_bytes, one_line, truthy};
use crate::video_jobs::{video_id, MAGIXX, OLD_MAGIXX};
use crate::{json_text, stop, unset, ErrorCode, NanoodleError, Result};
use serde_json::Value;
use std::cell::Cell;
use std::collections::HashMap;
use std::io::{self, Read};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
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
    poll_with_remaining(&Cell::new(interval), Some(cap), timeout, |_| step())
}

/// How long one status request may take. Without a deadline for the job,
/// a stalled request would otherwise hold the run forever.
const POLL_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

/// A `cap` of None waits until the job ends, like the JavaScript runner's
/// default for video. Each step can change the wait before the next one.
fn poll_with_remaining<T>(
    interval: &Cell<Duration>,
    cap: Option<Duration>,
    timeout: String,
    mut step: impl FnMut(Duration) -> Result<PollStep<T>>,
) -> Result<T> {
    let start = Instant::now();
    let left = || cap.map_or(Duration::MAX, |cap| cap.saturating_sub(start.elapsed()));
    let timed_out = || Err(NanoodleError::with_code(ErrorCode::PollTimeout, timeout.as_str()));
    let stop = stop::current();
    loop {
        stop.sleep(interval.get().min(left()))?;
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
/// endpoints return, keyed chat/image/video/audio/model3d/decision.
/// Permissive: no catalog, or a model absent from it, changes nothing.
pub fn cat_item<'a>(catalog: &'a Value, kind: &str, id: &str) -> Option<&'a Value> {
    let id = unset::js_trim(id);
    let rows = catalog.get(kind)?.as_array()?;
    let find = |name: &str| rows.iter().find(|row| row.get("id").and_then(Value::as_str) == Some(name));
    if kind == "video" && video_id(id) == MAGIXX {
        // An old supplied row can precede a freshly fetched one.
        find(MAGIXX).or_else(|| find(OLD_MAGIXX))
    } else {
        find(id)
    }
}

/// Can this chat model do that? Yes unless its catalog row lists what it can
/// do, and not that.
pub(crate) fn chat_model_can(catalog: Option<&Value>, model: &str, ability: &str) -> bool {
    let capabilities = catalog.and_then(|catalog| cat_item(catalog, "chat", model)?.get("capabilities"));
    capabilities.and_then(Value::as_object).is_none_or(|listed| listed.get(ability) == Some(&Value::Bool(true)))
}

/// Does this image model work from the picture alone, such as one that removes
/// the background? The catalog says so, and without it our own list.
pub(crate) fn takes_no_prompt(catalog: Option<&Value>, model: &str) -> bool {
    let row = catalog.and_then(|catalog| cat_item(catalog, "image", model));
    let says = truthy(row.map(|row| &row["supported_parameters"]["prompt_length"]["status"]));
    says.map_or_else(|| NO_PROMPT_MODELS.contains(&js_trim(model)), |status| status == "not_applicable")
}

/// Where and how to reach NanoGPT: URL, key and kept connections. One can
/// serve any number of runs.
pub struct Ctx {
    /// The address, without a slash at the end.
    pub base_url: String,
    /// The NanoGPT key. Empty is no key.
    pub api_key: String,
    /// Opt-in model catalog ({chat, image, video, audio, model3d, decision}
    /// raw arrays). The library fetches a list itself only where nothing can
    /// run without it: for a text wire into a setting, or a voice sample, of
    /// a model that is not in here.
    pub catalog: Option<Value>,
    /// How often to ask about provider jobs and how long to wait for them.
    pub polling: Polling,
    /// How long to wait for the answer to a request that generates something.
    /// Generous, because an answer that arrives after it is lost but billed.
    pub request_timeout: Duration,
    /// Where the paid parts of a long text or recording are kept until their
    /// step has its result. In memory unless you say otherwise.
    pub parts: PaidParts,
    pub(crate) agents: Arc<Agents>,
    pub(crate) endpoints: HashMap<String, crate::ModelEndpoint>,
    prompt_caps: Arc<Mutex<PromptCaps>>,
}

/// Prompt limits by catalog kind and model.
type PromptCaps = HashMap<(&'static str, String), usize>;

/// Status checks for long-running provider jobs. Check a video, 3D or
/// lip-sync job every 5 seconds and stop waiting for a video after an hour
/// and for a 3D model after 25 minutes; check audio every 3 seconds for up
/// to 5 minutes. Check a transcription every 3 seconds, or as seldom as the
/// provider asks for, for up to 30 minutes. Stop after `max_failed_polls`
/// status checks in a row that failed or named no known status. A
/// transcription has only the time limit. A job keeps running at the provider
/// after the runner stops waiting, so each job's request ID is announced with
/// [`Event::NodeRunId`](crate::Event::NodeRunId) when it is submitted, kept in
/// the step's record, and named again in the error.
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
    /// The shortest wait before each check of a transcription.
    pub transcribe_interval: Duration,
    /// How long to wait for a transcription.
    pub transcribe_timeout: Duration,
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
            transcribe_interval: Duration::from_secs(3),
            transcribe_timeout: Duration::from_secs(30 * 60),
            max_failed_polls: 60,
        }
    }
}

/// A provider job the runner waits for, and how to ask about it.
pub(crate) struct Job<'a> {
    /// Its kind: "video", "3D", "audio" or "transcription".
    pub label: &'a str,
    /// The provider's request ID.
    pub id: &'a str,
    pub path: &'a str,
    /// For a queue that is asked with a POST.
    pub body: Option<&'a Value>,
    /// The wait before each check.
    pub interval: Duration,
    /// None waits until the job ends.
    pub cap: Option<Duration>,
    /// Its answers say how long to wait. Then only `cap` ends the wait.
    pub self_paced: bool,
    /// Is its price known, or not told by its answers?
    pub priced: bool,
}

/// The longest pause that an answer can ask for.
const MAX_PAUSE: Duration = Duration::from_secs(60);

impl<'a> Job<'a> {
    pub fn new(label: &'a str, id: &'a str, path: &'a str, interval: Duration, cap: Option<Duration>) -> Self {
        Job { label, id, path, body: None, interval, cap, self_paced: false, priced: true }
    }

    /// The wait after this answer.
    fn pause(&self, answer: &Response) -> Duration {
        let asked = ["retry-after", "x-poll-after"].iter().filter_map(|name| answer.header(name)).find(|asked| !asked.is_empty());
        let seconds = asked.filter(|_| self.self_paced).and_then(unset::js_parse_float).unwrap_or_default();
        self.interval.max(Duration::try_from_secs_f64(seconds.min(MAX_PAUSE.as_secs_f64())).unwrap_or_default())
    }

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

/// A file that sends nothing for this long counts as stuck. A large one on a
/// slow line may take as long as it needs, as in the JavaScript executor.
pub(crate) const STALL_LIMIT: Duration = if cfg!(test) { Duration::from_millis(1500) } else { Duration::from_secs(300) };

pub(crate) const USER_AGENT: &str = concat!("nanoodle-rs/", env!("CARGO_PKG_VERSION"));

/// Requests one call may take when its server keeps redirecting it.
pub(crate) const MAX_HOPS: usize = 5;
/// Redirects that a download follows, as many as in a browser.
const DOWNLOAD_REDIRECTS: usize = 20;

/// Which redirects a request follows.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Redirects {
    /// As many as a browser follows, to other hosts too. Only for downloads,
    /// which carry no key and cannot bill. A link to somebody else's server
    /// may not lead to this computer or its network, where whoever wrote the
    /// link could choose what is read.
    Any,
    /// Those within its origin: the key and the body must not reach another
    /// host. As in a browser, a POST that is answered with 301, 302 or 303
    /// was taken, and a GET fetches its answer.
    AtHome,
    /// Those within its origin that keep the request whole. Any other is an
    /// error.
    Whole,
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
    /// For the whole exchange.
    pub timeout: Option<Duration>,
    /// For each wait on a silent server.
    pub stall: Option<Duration>,
    pub redirects: Redirects,
    pub max_bytes: u64,
    /// After so many bytes the rest is left.
    pub enough: Option<usize>,
    /// Gets the body of a chat stream while it arrives. The answer then has
    /// none.
    pub pieces: Option<Sender<Vec<u8>>>,
}

/// Whether a request can have reached its server. Shared by the thread that
/// sends it and the step that waits for it.
#[derive(Default)]
pub(crate) struct Delivery(Mutex<DeliveryState>);

#[derive(Default)]
struct DeliveryState {
    sent: bool,
    abandoned: bool,
    /// The first address answered with a redirect. What a later one says is
    /// not about the request that was sent.
    redirected: bool,
    /// The last price in the headers of any answer so far. They are there
    /// before the body, and a redirect can have some too.
    price: Option<f64>,
}

impl Delivery {
    /// The body is about to leave. Refused when nobody waits any more: the
    /// answer would be paid for and thrown away.
    fn begin(&self) -> io::Result<()> {
        let mut state = self.state();
        if state.abandoned {
            return Err(io::Error::other("the step stopped before the request was sent"));
        }
        state.sent = true;
        Ok(())
    }

    fn state(&self) -> MutexGuard<'_, DeliveryState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Nobody waits any more. What was not sent by now never is.
    fn abandon(&self) {
        self.state().abandoned = true;
    }

    /// The same, unless it was sent already. True when it never is.
    pub fn give_up_unsent(&self) -> bool {
        let mut state = self.state();
        state.abandoned |= !state.sent;
        !state.sent
    }

    pub fn was_sent(&self) -> bool {
        self.state().sent
    }

    pub fn was_redirected(&self) -> bool {
        self.state().redirected
    }

    /// The price of an answer whose body did not arrive in time, or of a
    /// redirect to an answer without one.
    pub fn price(&self) -> Option<f64> {
        self.state().price
    }
}

/// A request body. ureq asks for it once it is connected and the headers are
/// out. A server that got no more than those has not got the request.
struct Upload<'a> {
    rest: &'a [u8],
    delivery: &'a Delivery,
}

impl Read for Upload<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.delivery.begin()?;
        self.rest.read(buffer)
    }
}

impl Request {
    /// For what can be asked again and does not bill.
    pub fn get(url: impl Into<String>) -> Self {
        Request {
            method: "GET",
            url: url.into(),
            headers: Vec::new(),
            body: Vec::new(),
            timeout: None,
            stall: Some(STALL_LIMIT),
            redirects: Redirects::Any,
            max_bytes: MAX_RESPONSE_BYTES,
            enough: None,
            pieces: None,
        }
    }

    /// Sent once. Only a redirect at home sends it on.
    pub fn post(url: impl Into<String>, content_type: &str, body: Vec<u8>) -> Self {
        let headers = vec![("Content-Type", content_type.to_owned())];
        Request { method: "POST", headers, body, stall: None, redirects: Redirects::AtHome, ..Request::get(url) }
    }

    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    /// Send it and read the whole answer. Stops waiting when the current
    /// step has to stop; the outer error says why.
    pub fn send(self, agents: &Agents) -> Result<std::result::Result<Response, SendError>> {
        self.send_tracked(agents, &Arc::default())
    }

    /// The same, for a caller that has to know whether it was sent.
    pub fn send_tracked(self, agents: &Agents, delivery: &Arc<Delivery>) -> Result<std::result::Result<Response, SendError>> {
        self.send_waiting(agents, delivery, || Ok(()))
    }

    /// The same, for a caller that wants a chat stream while it arrives.
    /// When `heard` fails, nobody waits for the rest.
    pub fn send_heard(
        mut self, agents: &Agents, delivery: &Arc<Delivery>, mut heard: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<std::result::Result<Response, SendError>> {
        let (pieces, arrived) = channel();
        self.pieces = Some(pieces);
        self.send_waiting(agents, delivery, || arrived.try_iter().try_for_each(|piece: Vec<u8>| heard(&piece)))
    }

    fn send_waiting(
        self, agents: &Agents, delivery: &Arc<Delivery>, meanwhile: impl FnMut() -> Result<()>,
    ) -> Result<std::result::Result<Response, SendError>> {
        let agent = agents.take();
        let (used, tracked) = (agent.clone(), delivery.clone());
        let answer = stop::current().wait_for(move || self.send_now(&used, &tracked), meanwhile);
        match &answer {
            Ok(_) => agents.put_back(agent),
            Err(_) => {
                delivery.abandon();
                // Hang up, so that the thread and the connection end now.
                agent.shutdown();
            }
        }
        answer
    }

    fn send_now(mut self, agent: &ureq::Agent, delivery: &Delivery) -> std::result::Result<Response, SendError> {
        let failed = |error| SendError::Transport { error, sent: delivery.was_sent() };
        let deadline = self.timeout.and_then(|limit| Instant::now().checked_add(limit));
        let start = Url::parse(&self.url).ok();
        if let Some(start) = &start {
            self.url = start.to_string(); // a space or an umlaut in a link has to be escaped
        }
        let is_download = self.redirects == Redirects::Any;
        for _ in 0..if is_download { DOWNLOAD_REDIRECTS + 1 } else { MAX_HOPS } {
            let left = deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()));
            let response = self.send_hop(agent, left, delivery).map_err(failed)?;
            if self.redirects == Redirects::Manual {
                return Ok(response);
            }
            if response.redirect().is_some() {
                delivery.state().redirected = true;
            }
            let Some((from, to)) = self.redirect_target(&response)? else { return Ok(response) };
            let next = if is_download { next_download(start.as_ref(), to)? } else { self.next_at_home(&from, to, response.status)? };
            // Nobody waits any more, so nothing else goes out.
            if delivery.state().abandoned {
                return Err(failed(io::Error::other("the step stopped before it could follow a redirect").into()));
            }
            self.url = next;
            if self.method != "GET" && !matches!(response.status, 307 | 308) {
                self.method = "GET";
                self.body = Vec::new();
                self.headers.retain(|(name, _)| *name != "Content-Type");
            }
        }
        Err(SendError::Redirect(match start {
            Some(start) if is_download => format!("the link to {} redirected more than {DOWNLOAD_REDIRECTS} times", origin_of(start.as_str())),
            _ => format!("{} redirected the request {MAX_HOPS} times", origin_of(&self.url)),
        }))
    }

    /// One exchange. ureq never repeats a request by itself, also not when a
    /// kept connection turns out to be closed.
    fn send_hop(&self, agent: &ureq::Agent, limit: Option<Duration>, delivery: &Delivery) -> std::result::Result<Response, ureq::Error> {
        let url = &self.url;
        #[cfg(test)]
        let url = &stand_in(url);
        let mut request = ureq::http::Request::builder().method(self.method).uri(url);
        for (name, value) in &self.headers {
            request = request.header(*name, value);
        }
        macro_rules! run {
            ($request:expr) => {{
                agent.run(agent.configure_request($request).timeout_global(limit).timeout_per_read(self.stall).max_redirects(0).build())
            }};
        }
        let sent = if self.method == "GET" {
            // Without a body, the request must not announce an empty one.
            run!(request.body(())?)
        } else {
            if self.body.is_empty() {
                delivery.begin()?; // nobody asks for what is not there
            }
            let mut upload = Upload { rest: &self.body, delivery };
            run!(request.header("Content-Length", self.body.len()).body(ureq::SendBody::from_reader(&mut upload))?)
        };
        let (parts, mut body) = sent?.into_parts();
        if let Some(price) = header_cost(&parts.headers) {
            delivery.state().price = Some(price);
        }
        let mut response = Response { status: parts.status.as_u16(), headers: parts.headers, body: Ok(Vec::new()) };
        // Nobody reads what comes with the redirect of a download.
        if self.redirects == Redirects::Any && response.redirect().is_some() {
            return Ok(response);
        }
        response.body = match (self.enough, body.content_length()) {
            (Some(enough), _) => read_start(&mut body.as_reader(), enough).map_err(ureq::Error::from),
            // A host can also stop in the middle of what it announced.
            (None, Some(length)) if length > self.max_bytes => Err(ureq::Error::BodyExceedsLimit(self.max_bytes)),
            _ => {
                let body = body.with_config().limit(self.max_bytes);
                match &self.pieces {
                    Some(pieces) if response.ok() && is_chat_stream(&response.headers) => hand_on(body.reader(), pieces),
                    _ => body.read_to_vec(),
                }
            }
        };
        Ok(response)
    }

    /// Where an answer comes from and where it sends the request, None when
    /// it is no redirect.
    fn redirect_target(&self, response: &Response) -> std::result::Result<Option<(Url, Url)>, SendError> {
        let Some(location) = response.redirect() else { return Ok(None) };
        let from = Url::parse(&self.url).ok();
        from.and_then(|from| from.join(location).ok().map(|to| Some((from, to))))
            .ok_or_else(|| SendError::Redirect(format!("{} redirected to no usable location", origin_of(&self.url))))
    }

    /// Where a request that must stay at home goes next.
    fn next_at_home(&self, from: &Url, to: Url, status: u16) -> std::result::Result<String, SendError> {
        if to.origin() != from.origin() {
            return Err(SendError::Redirect(format!("redirected to another host ({}), so the request was not followed", origin_of(to.as_str()))));
        }
        if self.redirects == Redirects::Whole && self.method != "GET" && !matches!(status, 307 | 308) {
            return Err(SendError::Redirect(format!(
                "HTTP {status} redirect to {} was not followed, because it would drop the request body", shown_url(&to)
            )));
        }
        Ok(to.into())
    }
}

/// Where a download that began at `start` goes next.
fn next_download(start: Option<&Url>, to: Url) -> std::result::Result<String, SendError> {
    match start.filter(|start| is_local_link(to.as_str()) && !is_local_link(start.as_str())) {
        Some(start) => Err(SendError::Redirect(format!(
            "the link to {} leads to your own computer or network, so it was not followed. Use a public one", origin_of(start.as_str())
        ))),
        None => Ok(to.into()),
    }
}

/// The mock that plays every host but 127.0.0.1 in unit tests. It gets the
/// name of the host as the first part of the path.
#[cfg(test)]
pub(crate) static STAND_IN: Mutex<String> = Mutex::new(String::new());

#[cfg(test)]
fn stand_in(url: &str) -> String {
    match url.split_once("://") {
        Some((_, rest)) if !rest.starts_with("127.0.0.1:") => format!("{}/{rest}", STAND_IN.lock().unwrap()),
        _ => url.to_owned(),
    }
}

/// Give each piece away as it comes.
fn hand_on(mut body: impl Read, pieces: &Sender<Vec<u8>>) -> std::result::Result<Vec<u8>, ureq::Error> {
    let mut piece = vec![0; 64 * 1024];
    loop {
        match body.read(&mut piece) {
            Ok(0) => return Ok(Vec::new()),
            // Nobody listens any more once the step has stopped.
            Ok(length) => drop(pieces.send(piece[..length].to_vec())),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// A provider may answer in one piece although a stream was asked for.
pub(crate) fn is_chat_stream(headers: &HeaderMap) -> bool {
    mime_of(headers) == "text/event-stream"
}

/// The media type, lowercase and without parameters. Empty when not given.
fn mime_of(headers: &HeaderMap) -> String {
    let value = headers.get("content-type").and_then(|value| value.to_str().ok()).unwrap_or("");
    value.split(';').next().unwrap_or("").trim().to_ascii_lowercase()
}

/// A URL without what may be secret in it: login, query and fragment.
pub(crate) fn shown_url(url: &Url) -> String {
    if url.has_host() { format!("{}{}", url.origin().ascii_serialization(), url.path()) } else { format!("a {}: address", url.scheme()) }
}

/// The same for a text that may be no URL.
pub(crate) fn redacted(link: &str) -> String {
    Url::parse(link).map_or_else(|_| link.split(['?', '#']).next().unwrap_or_default().chars().take(120).collect(), |url| shown_url(&url))
}

fn origin_of(url: &str) -> String {
    Url::parse(url).map_or_else(|_| "the server".into(), |url| {
        if url.has_host() { url.origin().ascii_serialization() } else { shown_url(&url) }
    })
}

/// At least `enough` bytes, or all when there are fewer.
fn read_start(body: &mut impl Read, enough: usize) -> io::Result<Vec<u8>> {
    let mut start = vec![0; 64 << 10];
    let mut length = 0;
    while length < enough {
        match body.read(&mut start[length..])? {
            0 => break,
            read => length += read,
        }
    }
    start.truncate(length);
    Ok(start)
}

/// Why there is no answer at all.
#[derive(Debug)]
pub(crate) enum SendError {
    /// `sent` when the server can have received the request. When it cannot,
    /// nothing was billed.
    Transport { error: ureq::Error, sent: bool },
    /// The server sent the request somewhere it must not go.
    Redirect(String),
}

impl SendError {
    /// The answer broke off while it was being read.
    pub fn while_reading(error: ureq::Error) -> Self {
        SendError::Transport { error, sent: true }
    }

    /// The error of a request that can bill and had `limit` to be answered.
    pub fn billable(self, limit: Duration) -> NanoodleError {
        let seconds = crate::values::number_text(limit.as_secs_f64());
        match self {
            SendError::Transport { error: ureq::Error::Timeout(_), sent: true } => {
                NanoodleError::with_code(ErrorCode::Timeout, format!("no answer after {seconds}s — the request may have been billed"))
            }
            SendError::Transport { error: ureq::Error::Timeout(kind), .. } if !is_connecting(kind) => {
                NanoodleError::with_code(ErrorCode::Timeout, format!("could not connect within {seconds}s — nothing was sent"))
            }
            _ => self.into(),
        }
    }

    /// The error of a request to a custom endpoint at `url`.
    pub fn elsewhere(self, url: &str, limit: Duration) -> NanoodleError {
        let origin = origin_of(url);
        match self {
            SendError::Redirect(_) => self.into(),
            SendError::Transport { error: ureq::Error::Timeout(_), sent: true } => NanoodleError::with_code(ErrorCode::Timeout, format!(
                "no answer from {origin} within {}s — the endpoint may have done the work", crate::values::number_text(limit.as_secs_f64())
            )),
            SendError::Transport { error, sent: true } => NanoodleError::with_code(ErrorCode::Network, format!(
                "the connection to {origin} was lost ({error}) — the endpoint may have done the work"
            )),
            SendError::Transport { error: ureq::Error::Http(_), .. } => NanoodleError::with_code(ErrorCode::Network, format!(
                "could not reach {origin} — a header (the key, for one) holds a line break or another character that cannot be sent"
            )),
            SendError::Transport { error, .. } => NanoodleError::with_code(ErrorCode::Network, format!("could not reach {origin}: {error}")),
        }
    }
}

impl From<SendError> for NanoodleError {
    fn from(error: SendError) -> Self {
        match error {
            SendError::Redirect(why) => NanoodleError::with_code(ErrorCode::Redirect, why),
            SendError::Transport { error, .. } => {
                let code = match error {
                    ureq::Error::Timeout(kind) if !is_connecting(kind) => ErrorCode::Timeout,
                    _ => ErrorCode::Network,
                };
                NanoodleError::with_code(code, format!("request failed: {error}"))
            }
        }
    }
}

/// Did only the attempt to connect take too long? Another one may work.
fn is_connecting(kind: ureq::Timeout) -> bool {
    matches!(kind, ureq::Timeout::Resolve | ureq::Timeout::Connect)
}

/// Statuses after which the same question may be answered a moment later.
fn may_pass(status: u16) -> bool {
    matches!(status, 408 | 409 | 425 | 429) || status >= 500
}

/// Does the link itself say who asks? No browser opens such a file for a page.
fn has_password(link: &str) -> bool {
    Url::parse(link).is_ok_and(|url| !url.username().is_empty() || url.password().is_some())
}

/// GET a file. That is free, so a busy answer, a lost connection or a body
/// that broke off is tried again, three times in all. A host that falls
/// silent is not: that took five minutes already. The last answer comes back
/// whatever its status. When that is good, its body is whole or larger than
/// the request allows.
pub(crate) fn fetch_file(request: &Request, agents: &Agents) -> Result<Response> {
    if has_password(&request.url) {
        return Err(NanoodleError::with_code(ErrorCode::Download, "a link with a user name or a password in it is not opened"));
    }
    let mut attempt = 1;
    loop {
        let silent = |error: &ureq::Error| matches!(error, ureq::Error::Timeout(kind) if !is_connecting(*kind));
        let gave_up = || NanoodleError::with_code(ErrorCode::Download, format!("no data arrived for {} seconds", STALL_LIMIT.as_secs_f64()));
        let outcome = match request.clone().send(agents)? {
            Ok(Response { body: Err(error), status, .. }) if (200..300).contains(&status) && !matches!(error, ureq::Error::BodyExceedsLimit(_)) => {
                if silent(&error) {
                    return Err(gave_up());
                }
                Err(read_error(&error))
            }
            Err(SendError::Transport { error, .. }) if silent(&error) => return Err(gave_up()),
            Err(SendError::Redirect(why)) if request.redirects == Redirects::Any => return Err(NanoodleError::with_code(ErrorCode::Download, why)),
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
        mime_of(&self.headers)
    }
}

/// Agents that no request uses at the moment, with the connections they keep.
/// One agent serves one request at a time, so that shutting it down ends that
/// request alone.
#[derive(Default)]
pub(crate) struct Agents(Mutex<Vec<ureq::Agent>>);

impl Agents {
    /// The one used last, which is the likeliest to be still connected.
    fn take(&self) -> ureq::Agent {
        let kept = self.0.lock().unwrap_or_else(PoisonError::into_inner).pop();
        kept.unwrap_or_else(new_agent)
    }

    fn put_back(&self, agent: ureq::Agent) {
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // As many as run at once by default, so that each keeps its connection.
        if kept.len() < crate::DEFAULT_MAX_CONCURRENCY {
            kept.push(agent);
        }
    }
}

/// For hosts other than NanoGPT, which never see its key.
pub(crate) fn media_agents() -> &'static Agents {
    static AGENTS: std::sync::OnceLock<Agents> = std::sync::OnceLock::new();
    AGENTS.get_or_init(Agents::default)
}

/// How long a connection without a request is kept. Many servers close one
/// after 5 seconds. A paid request that left at that moment would be lost.
const IDLE: Duration = Duration::from_secs(4);

fn new_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_idle_age(IDLE)
        .timeout_resolve(Some(CONNECT_TIMEOUT))
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .build()
        .into()
}

impl Ctx {
    /// A client for this address and key, with default limits and no catalog.
    pub fn new(base_url: &str, api_key: &str) -> Ctx {
        Ctx {
            base_url: base_url.trim().trim_end_matches('/').to_string(),
            api_key: api_key.trim().to_string(),
            catalog: None,
            polling: Polling::default(),
            request_timeout: Duration::from_secs(1800),
            parts: PaidParts::default(),
            agents: Arc::default(),
            endpoints: HashMap::new(),
            prompt_caps: Arc::default(),
        }
    }

    /// The same client with another catalog. What it learns, both know.
    pub(crate) fn with_catalog(&self, catalog: Value) -> Ctx {
        Ctx { catalog: Some(catalog), ..self.without_catalog() }
    }

    pub(crate) fn without_catalog(&self) -> Ctx {
        Ctx {
            base_url: self.base_url.clone(),
            api_key: self.api_key.clone(),
            catalog: None,
            polling: self.polling.clone(),
            request_timeout: self.request_timeout,
            parts: self.parts.clone(),
            agents: self.agents.clone(),
            endpoints: self.endpoints.clone(),
            prompt_caps: self.prompt_caps.clone(),
        }
    }

    /// A request to NanoGPT itself, which must not leave there with the key.
    pub(crate) fn authorized(&self, request: Request) -> Request {
        let request = self.authorized_file(request);
        match self.api_key.trim() {
            "" => request,
            key => request.header("x-api-key", key),
        }
    }

    /// The same for a file, which takes the key in one header only.
    pub(crate) fn authorized_file(&self, request: Request) -> Request {
        let request = Request { redirects: Redirects::AtHome, ..request }.header("User-Agent", USER_AGENT);
        match self.api_key.trim() {
            "" => request,
            key => request.header("Authorization", format!("Bearer {key}")),
        }
    }

    /// Can requests be made with this address and key? Said before a run,
    /// because each request would fail in the same way.
    pub(crate) fn check(&self) -> Result<()> {
        let key = self.api_key.trim();
        if key.is_empty() {
            return Err(NanoodleError::with_code(
                ErrorCode::NoKey, "no API key — pass one or set NANOGPT_API_KEY (this workflow calls the NanoGPT API)",
            ));
        }
        if !key.bytes().all(|byte| byte.is_ascii_graphic() || byte == b' ') {
            return Err(NanoodleError::with_code(
                ErrorCode::Auth, "the API key holds a line break or another character that cannot be sent — copy it again",
            ));
        }
        let usable = Url::parse(&self.base_url).is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
            && self.base_url.parse::<ureq::http::Uri>().is_ok();
        // The parser would also take "https:host".
        if !usable || !self.base_url.contains("://") {
            return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, "the base URL is not an http(s) address"));
        }
        if has_password(&self.base_url) {
            return Err(NanoodleError::with_code(
                ErrorCode::InvalidSetting, "the base URL holds a user name or password, which cannot be sent",
            ));
        }
        Ok(())
    }

    /// Prompt limits the provider told while refusing a prompt. They hold for
    /// every later run with this client.
    pub(crate) fn learned_prompt_caps(&self) -> MutexGuard<'_, PromptCaps> {
        self.prompt_caps.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn learned_prompt_cap(&self, kind: &'static str, model: &str) -> Option<usize> {
        self.learned_prompt_caps().get(&(kind, model.to_owned())).copied()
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

    /// GET JSON from a NanoGPT path. Returns the parsed answer and its cost
    /// in USD when it says so.
    pub fn get_json(&self, path: &str) -> Result<(Value, Option<f64>)> {
        let request = Request { timeout: Some(POLL_REQUEST_TIMEOUT), ..Request::get(format!("{}{path}", self.base_url)) };
        let response = self.authorized(request).send(&self.agents)??;
        let ok = response.ok();
        let bytes = response.body.map_err(|e| read_error(&e))?;
        if !ok {
            return Err(http_error(response.status, &response.headers, &bytes));
        }
        let answer = parse_json(&bytes)?;
        let cost = cost_of(&answer, header_cost(&response.headers));
        Ok((answer, cost))
    }

    /// Poll a submitted provider job. `classify` gets each answer with its
    /// headers.
    pub(crate) fn poll_json<T>(&self, job: &Job, mut classify: impl FnMut(Value, &HeaderMap) -> Result<PollStep<T>>) -> Result<T> {
        let waited = job.cap.map(|cap| format!(" ({}s)", cap.as_secs())).unwrap_or_default();
        let timeout = job.abandoned(&format!("timed out{waited}")).message;
        let url = format!("{}{}", self.base_url, job.path);
        let ask = match job.body {
            Some(body) => Request { stall: Some(STALL_LIMIT), ..Request::post(url, "application/json", json_bytes(body)) },
            None => Request::get(url),
        };
        let ask = self.authorized(ask);
        let pause = Cell::new(job.interval);
        let mut failed = 0u32;
        poll_with_remaining(&pause, job.cap, timeout, |remaining| {
            let answer = Request { timeout: Some(remaining), ..ask.clone() }.send(&self.agents)?;
            pause.set(answer.as_ref().map_or(job.interval, |response| job.pause(response)));
            let why = match answer {
                Ok(response) if response.ok() => match response.body.map(|bytes| parse_json(&bytes)) {
                    Ok(Ok(answer @ Value::Object(_))) => {
                        failed = 0;
                        return classify(answer, &response.headers);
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
            if !job.self_paced && failed >= self.polling.max_failed_polls.max(1) {
                return Err(job.abandoned(&format!("status checks failed {failed} times in a row (last: {why})")));
            }
            Ok(PollStep::Pending)
        })
    }
}

pub(crate) fn read_error(error: &ureq::Error) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::Network, format!("response read failed: {error}"))
}

/// An answer without the byte-order mark that may come before it.
pub(crate) fn without_mark(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix("\u{feff}".as_bytes()).unwrap_or(bytes)
}

pub(crate) fn parse_json(bytes: &[u8]) -> Result<Value> {
    json_text::parse(&String::from_utf8_lossy(without_mark(bytes))).map_err(|error| NanoodleError::new(format!("invalid JSON response: {error}")))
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
    // The name of the field that states the balance is no complaint about it.
    let low = body.replace("\"remainingBalance\"", "").to_ascii_lowercase();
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
    // The reason in full: how to go on can stand at its end. Anything else may
    // be a whole page.
    let (said, most) = api_message(&body).map_or((body, 160), |said| (said.into(), 1000));
    NanoodleError::with_code(ErrorCode::Http, format!("{status}: {}", said.chars().take(most).collect::<String>()))
}

/// Did the provider answer that it does not know this job (any more)?
pub(crate) fn is_gone(error: &NanoodleError) -> bool {
    error.code == Some(ErrorCode::Http) && ["404: ", "410: "].iter().any(|status| error.message.starts_with(status))
}

/// The reason in the JSON of an error answer, on one line. Some servers write
/// their own status in front of it.
pub(crate) fn api_message(body: &str) -> Option<String> {
    let status = body.split_once(':').filter(|(start, _)| start.len() == 3 && start.bytes().all(|b| b.is_ascii_digit()));
    let answer: Value = serde_json::from_str(unset::js_trim(status.map_or(body, |(_, rest)| rest))).ok()?;
    let reason = ["/error", "/error/message", "/message", "/detail", "/title"].iter()
        .find_map(|place| answer.pointer(place)?.as_str().filter(|text| !text.is_empty()))?;
    Some(one_line(reason)).filter(|reason| !reason.is_empty())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pause_between_checks_is_what_the_answer_asks_for_up_to_a_minute() {
        let job = |self_paced| Job { self_paced, ..Job::new("transcription", "r1", "/status", Duration::from_secs(3), None) };
        let pause = |self_paced, headers: &[(&'static str, &str)]| {
            let headers = headers.iter().map(|(name, value)| (ureq::http::HeaderName::from_static(name), value.parse().unwrap())).collect();
            job(self_paced).pause(&Response { status: 200, headers, body: Ok(Vec::new()) }).as_secs_f64()
        };
        for (headers, seconds) in [
            (&[][..], 3.0), (&[("retry-after", "1")], 3.0), (&[("retry-after", "12")], 12.0), (&[("x-poll-after", "12.5")], 12.5),
            (&[("retry-after", "20"), ("x-poll-after", "12")], 20.0), (&[("retry-after", "3600")], 60.0), (&[("retry-after", "-5")], 3.0),
            (&[("retry-after", "Fri, 25 Dec 2026 10:00:00 GMT")], 3.0),
        ] {
            assert_eq!(pause(true, headers), seconds, "{headers:?}");
            assert_eq!(pause(false, headers), 3.0);
        }
    }

    #[test]
    fn a_download_never_leads_from_somebody_elses_server_to_the_readers_own_network() {
        let public = Url::parse("https://files.example/a?sig=1").unwrap();
        for to in ["http://127.0.0.1:8787/secret", "http://169.254.169.254/latest", "https://nas.local/a", "//localhost./x", "http://0x7f.1/"] {
            let to = public.join(to).unwrap();
            let Err(SendError::Redirect(why)) = next_download(Some(&public), to.clone()) else { panic!("{to} was followed") };
            assert_eq!(why, "the link to https://files.example leads to your own computer or network, so it was not followed. Use a public one");
            assert_eq!(next_download(Url::parse("http://localhost:1/").ok().as_ref(), to.clone()).unwrap(), to.as_str());
        }
        assert_eq!(next_download(Some(&public), public.join("//cdn.example/c").unwrap()).unwrap(), "https://cdn.example/c");
    }
}
