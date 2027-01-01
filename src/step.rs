//! What a running step may use: the provider, and a record of what it spent.

use crate::chat_stream::{ChatStream, Hear};
use crate::client::{
    cost_of, header_cost, http_error, is_chat_stream, media_agents, parse_json, remaining_balance, read_error, reported_usd, Delivery, Job, Request, SendError,
};
use crate::job_status::{failure_reason, stage, status_of, Stage};
use crate::json_text::readable;
use crate::local_links::LocalFiles;
use crate::media::{Sizes, MEDIA_INLINE_MAX};
use crate::model_lists::{listed_row, Lists};
use crate::page_drawing::Drawings;
use crate::paid_parts::Sending;
use crate::values::{json_bytes, value_text};
use crate::{Ctx, ErrorCode, Event, Link, NanoodleError, Node, PollStep, Result, Warning};
use serde_json::{json, Value};
use std::borrow::Cow;
use std::cell::RefCell;
use std::ops::Deref;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;
use ureq::http::HeaderMap;

/// What one step spent. Every request that can bill goes through [`Step`],
/// so runners never handle costs, and a step that fails keeps what it paid.
#[derive(Clone, Debug, Default)]
pub(crate) struct Ledger {
    /// None until an answer states a price.
    pub usd: Option<f64>,
    /// Requests that may have billed without telling their price.
    pub unpriced: u32,
    pub balance: Option<Balance>,
    pub run_id: Option<String>,
}

/// A balance, and when the provider told it.
pub(crate) type Balance = (Instant, f64);

/// The newer one. The step that ends last may have heard its own long before.
pub(crate) fn latest(a: Option<Balance>, b: Option<Balance>) -> Option<Balance> {
    a.into_iter().chain(b).max_by_key(|(told, _)| *told)
}

/// One step at work. It reads like the [`Ctx`] it runs in.
pub(crate) struct Step<'a> {
    ctx: &'a Ctx,
    pub id: &'a str,
    pub name: &'a str,
    /// Shared by the steps of a run.
    pub drawings: Arc<Drawings>,
    pub local_files: Arc<LocalFiles>,
    /// The wires that take this step's results, and the steps they lead to.
    pub leads_to: Vec<(&'a Link, &'a Node)>,
    pub sources: Vec<crate::requirements::Origin<'a>>,
    /// The kinds of 3D file that input steps bring to its ports, "" where
    /// nobody knows.
    pub meshes: Vec<(&'a str, &'static str)>,
    /// A custom endpoint may have written what this step hands on.
    pub foreign: bool,
    /// The ports whose sound a Trim or Extract audio step cut.
    pub cuts: Vec<&'a str>,
    /// The kinds of models whose list was asked for before the run.
    pub asked: &'a [&'static str],
    /// The lists that its steps asked for.
    pub lists: Arc<Lists>,
    /// The part of a result that it sends, on a thread of its own.
    part: Option<Arc<Sending>>,
    ledger: Arc<Mutex<Ledger>>,
    warnings: RefCell<Vec<Warning>>,
    refusal: RefCell<Refusal>,
    unfetched: RefCell<Unfetched>,
    report: &'a dyn Fn(Event),
}

impl Deref for Step<'_> {
    type Target = Ctx;
    fn deref(&self) -> &Ctx {
        self.ctx
    }
}

/// What the last billed request was refused with.
#[derive(Default)]
struct Refusal {
    /// The error status, when the answer proves that nothing was started or
    /// billed: no redirect before it, no job, no price above zero.
    free: Option<u16>,
    /// The job it names all the same.
    job: Option<String>,
}

/// Results that were paid for and could not be fetched.
#[derive(Default)]
pub(crate) struct Unfetched {
    /// Where they can still be found.
    pub links: Vec<String>,
    /// Pictures of the same answer that did arrive.
    pub salvaged: Vec<String>,
    /// The ports that go without their file, and its link. A port is empty
    /// when nothing tells which one the file was for.
    pub ports: Vec<(String, String)>,
}

/// The answer to a billed request.
pub(crate) struct Answer {
    /// Lowercase, without parameters.
    pub mime: String,
    pub content: Content,
    /// Did it say what the request cost?
    pub priced: bool,
}

pub(crate) enum Content {
    Json(Value),
    Bytes(Vec<u8>),
}

/// The answer of a host other than NanoGPT.
pub(crate) struct Reply {
    pub status: u16,
    /// Lowercase, without parameters.
    pub mime: String,
    pub bytes: Vec<u8>,
}

impl Reply {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// When to read an answer as JSON.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Expect {
    Json,
    /// JSON from the decisions API, whose real price is `usage.cost`.
    Decision,
    /// JSON only when the answer says that it is.
    Either,
}

impl<'a> Step<'a> {
    pub fn new(ctx: &'a Ctx, id: &'a str, name: &'a str, report: &'a dyn Fn(Event)) -> Self {
        Step {
            ctx, id, name, drawings: Arc::default(), local_files: Arc::default(), leads_to: Vec::new(), sources: Vec::new(), meshes: Vec::new(), foreign: false, cuts: Vec::new(),
            asked: &[], lists: Arc::default(), part: None, ledger: Arc::default(), warnings: RefCell::default(), refusal: RefCell::default(),
            unfetched: RefCell::default(), report,
        }
    }

    /// The same step on another thread, where it sends one part of its result.
    pub fn for_part(ctx: &'a Ctx, id: &'a str, name: &'a str, report: &'a dyn Fn(Event), ledger: Arc<Mutex<Ledger>>, part: Arc<Sending>) -> Self {
        Step { ledger, part: Some(part), ..Step::new(ctx, id, name, report) }
    }

    /// Outside a run: nobody listens for events.
    pub fn detached(ctx: &'a Ctx) -> Self {
        Step::new(ctx, "", "", &|_| {})
    }

    /// For work of this step on another thread.
    pub fn shared_ledger(&self) -> Arc<Mutex<Ledger>> {
        self.ledger.clone()
    }

    fn spent(&self) -> MutexGuard<'_, Ledger> {
        self.ledger.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn ledger(&self) -> Ledger {
        self.spent().clone()
    }

    pub fn cost(&self) -> Option<f64> {
        self.spent().usd
    }

    /// The catalog row of a model. When no list has it, the provider's is
    /// asked for, once in a run.
    pub fn find_row(&self, kind: &'static str, model: &str) -> Result<Option<Cow<'_, Value>>> {
        match self.cat_item(kind, model) {
            Some(row) => Ok(Some(Cow::Borrowed(row))),
            None if self.asked.contains(&kind) || self.endpoints.contains_key(self.id) => Ok(None),
            None => Ok(listed_row(self, &self.lists, kind, model)?.map(Cow::Owned)),
        }
    }

    /// The job that a part became, with all that is needed to ask for it later.
    pub fn keep_job(&self, job: &Value) {
        if let Some(part) = &self.part {
            part.keep_job(job);
        }
    }

    pub fn report(&self, event: Event) {
        (self.report)(event);
    }

    /// Count a request that is about to leave as one that may bill.
    fn sending(&self) {
        self.spent().unpriced += 1;
    }

    /// The request never left, or its price is known or nothing.
    fn settled(&self) {
        self.spent().unpriced -= 1;
    }

    /// Say that the chosen model takes no such input, so it was left out.
    pub fn dropped(&self, message: impl Into<String>) {
        self.warn(ErrorCode::InputDropped, message.into());
    }

    /// Say what the run went ahead without, or with something else than what
    /// was wired or set. It stays in the result.
    pub fn warn(&self, code: ErrorCode, message: String) {
        let message = readable(&message).into_owned();
        self.warnings.borrow_mut().push(Warning::new(code, message.as_str(), Some(self.id)));
        self.report(Event::NodeProgress { message });
    }

    /// Say that a file for this port, which was paid for, could not be
    /// fetched.
    pub fn lost(&self, port: &str, message: String, url: Option<String>) {
        self.warn(ErrorCode::Download, message);
        self.unfetched.borrow_mut().ports.push((port.to_owned(), url.clone().unwrap_or_default()));
        if let Some(warning) = self.warnings.borrow_mut().last_mut() {
            warning.url = url;
        }
    }

    /// The error status of the last billed request, when its answer shows
    /// that nothing was started or billed.
    pub fn free_refusal(&self) -> Option<u16> {
        self.refusal.borrow().free
    }

    pub fn note_unfetched(&self, link: String) {
        let links = &mut self.unfetched.borrow_mut().links;
        if !links.contains(&link) {
            links.push(link);
        }
    }

    pub fn salvage(&self, pictures: Vec<String>) {
        self.unfetched.borrow_mut().salvaged = pictures;
    }

    pub fn take_unfetched(&self) -> Unfetched {
        self.unfetched.take()
    }

    pub fn take_warnings(&self) -> Vec<Warning> {
        self.warnings.take()
    }

    /// The request that was sent cost this much.
    fn paid(&self, usd: f64) {
        self.settled();
        let mut ledger = self.spent();
        // Each figure was checked where it was read, so a step's cost is
        // money spent, even when the sum grows past the largest number.
        ledger.usd = Some(ledger.usd.unwrap_or_default() + usd);
    }

    /// Send a request that can bill, once. Its price is recorded before its
    /// body is used, so an answer that turns out unusable still counts. `hear`
    /// hears a chat stream grow. When that fails, the answer is given up.
    fn send_billed(&self, request: Request, expect: Expect, hear: Option<Hear>) -> Result<Answer> {
        let request = Request { timeout: Some(self.request_timeout), ..request };
        crate::stop::current().check()?;
        self.sending();
        self.refusal.take();
        let delivery = Arc::<Delivery>::default();
        if let Some(part) = &self.part {
            part.begin(&delivery);
        }
        let mut stream = hear.is_some().then(ChatStream::default);
        let answer = match hear.zip(stream.as_mut()) {
            Some((hear, stream)) => request.send_heard(&self.agents, &delivery, |piece| {
                if stream.push(piece) { hear(&stream.text, &stream.reasoning) } else { Ok(()) }
            }),
            None => request.send_tracked(&self.agents, &delivery),
        };
        if !matches!(answer, Ok(Ok(_))) {
            // A stream tells its price before its end.
            match delivery.price().or_else(|| stream.as_ref()?.price()) {
                Some(usd) => self.paid(usd),
                None if !delivery.was_sent() => self.settled(),
                None => {}
            }
        }
        let response = answer?.map_err(|error| error.billable(self.request_timeout))?;
        let (mime, headers) = (response.mime(), &response.headers);
        let stated = header_cost(headers);
        if !response.ok() {
            let answer = response.body.as_deref().ok().and_then(|bytes| parse_json(bytes).ok()).unwrap_or_default();
            let price = cost_of(&answer, stated).or_else(|| delivery.price());
            let redirected = delivery.was_redirected();
            let job = ["runId", "run_id", "id"].iter().filter_map(|key| answer.get(*key)?.as_str()).find(|id| !id.is_empty());
            let free = !redirected && job.is_none() && !price.is_some_and(|usd| usd > 0.0);
            self.refusal.replace(Refusal { free: Some(response.status).filter(|_| free), job: job.map(str::to_owned) });
            match price {
                Some(usd) => {
                    self.told_balance(headers, Some(&answer));
                    self.paid(usd);
                }
                // The provider checks these before it starts any work. After
                // a redirect the status is about another address.
                None if !redirected && matches!(response.status, 401..=404) => self.settled(),
                None => {}
            }
            if let Some(endpoint) = self.endpoints.get(self.id) {
                return Err(endpoint.refusal(response.status));
            }
            return Err(http_error(response.status, headers, &response.body.unwrap_or_default()));
        }
        let body = response.body.map_err(|error| match error {
            ureq::Error::Timeout(_) => SendError::while_reading(error).billable(self.request_timeout),
            _ => read_error(&error),
        });
        let mut broken = None;
        let content = match stream.filter(|_| is_chat_stream(headers)) {
            Some(stream) => {
                let (answer, error) = stream.end(body.err());
                // An in-stream error can echo the request, just like an HTTP refusal.
                broken = match error {
                    Some(e) if e.code == Some(ErrorCode::Http) && self.endpoints.contains_key(self.id) => {
                        Some(NanoodleError::with_code(ErrorCode::Http, "the model endpoint stopped the answer"))
                    }
                    other => other,
                };
                Ok(Content::Json(answer))
            }
            None => body.and_then(|bytes| {
                if expect != Expect::Either || mime == "application/json" || mime.ends_with("+json") {
                    parse_json(&bytes).map(Content::Json).map_err(|error| empty_result(error.message))
                } else {
                    Ok(Content::Bytes(bytes))
                }
            }),
        };
        let answer = match &content {
            Ok(Content::Json(answer)) => Some(answer),
            _ => None,
        };
        let usage = || {
            let answer = answer.filter(|_| expect == Expect::Decision)?;
            answer.pointer("/usage/cost").filter(|cost| cost.is_number()).and_then(reported_usd)
        };
        let usd = usage().or_else(|| answer.map_or(stated, |answer| cost_of(answer, stated))).or_else(|| delivery.price());
        self.told_balance(headers, answer);
        if let Some(usd) = usd {
            self.paid(usd);
        }
        broken.map_or(Ok(()), Err)?;
        Ok(Answer { mime, content: content?, priced: usd.is_some() })
    }

    /// POST to a host the user named, once and without the provider's key.
    /// Its prices are its own business, so nothing here counts as spent.
    pub fn send_elsewhere(&self, request: Request) -> Result<Reply> {
        let request = Request { timeout: Some(self.request_timeout), ..request };
        crate::stop::current().check()?;
        let url = request.url.clone();
        let failed = |error: SendError| error.elsewhere(&url, self.request_timeout);
        let response = request.send(media_agents())?.map_err(failed)?;
        let (status, mime) = (response.status, response.mime());
        let bytes = match response.body {
            Err(_) if !(200..300).contains(&status) => Vec::new(),
            body => body.map_err(|error| failed(SendError::while_reading(error)))?,
        };
        Ok(Reply { status, mime, bytes })
    }

    /// POST JSON to a NanoGPT path. A body the provider would refuse for its
    /// size is not sent.
    pub fn post(&self, path: &str, body: &Value, expect: Expect) -> Result<Answer> {
        self.post_heard(path, body, expect, None)
    }

    fn post_heard(&self, path: &str, body: &Value, expect: Expect, hear: Option<Hear>) -> Result<Answer> {
        let adapted = self.endpoints.get(self.id).map(|endpoint| endpoint.prepare(body)).transpose()?;
        let body = adapted.as_ref().unwrap_or(body);
        let bytes = json_bytes(body);
        if bytes.len() > MEDIA_INLINE_MAX {
            return Err(Sizes::of_request(body, bytes.len()).too_large());
        }
        self.submit(path, "application/json", bytes, expect, hear)
    }

    /// POST to a NanoGPT path, once.
    pub fn submit(&self, path: &str, content_type: &str, body: Vec<u8>, expect: Expect, hear: Option<Hear>) -> Result<Answer> {
        if let Some(endpoint) = self.endpoints.get(self.id) {
            let mut answer = self.send_billed(endpoint.post(content_type, body), expect, hear)?;
            if let Content::Json(value) = &mut answer.content {
                endpoint.convert(value)?;
                // An adapter can translate the server's price. The original
                // body or headers, including an explicit zero, take priority.
                if !answer.priced {
                    if let Some(usd) = cost_of(value, None) {
                        self.paid(usd);
                        answer.priced = true;
                    }
                }
            }
            return Ok(answer);
        }
        let request = Request::post(format!("{}{path}", self.base_url), content_type, body);
        let answer = self.send_billed(self.authorized(request), expect, hear);
        // A refusal that names a job may have started it.
        if answer.is_err() && matches!(path, "/api/generate-video" | "/api/v1/audio/speech" | "/api/v1/audio/transcriptions") {
            if let Some(id) = self.refusal.borrow_mut().job.take() {
                self.keep_job(&json!({ "runId": id }));
                self.accepted(&id);
            }
        }
        answer
    }

    /// The provider has a job by this id.
    fn accepted(&self, id: &str) {
        self.spent().run_id = Some(id.to_owned());
        self.report(Event::NodeRunId { run_id: id.to_owned() });
    }

    /// Do two pieces of billed work at once. Both are waited for, so what
    /// each cost counts even when the other failed.
    pub fn both<T: Send>(
        &self,
        first: impl FnOnce(&Step) -> Result<T> + Send,
        second: impl FnOnce(&Step) -> Result<T> + Send,
    ) -> Result<(T, T)> {
        let (ctx, id, name, ledger) = (self.ctx, self.id, self.name, &self.ledger);
        let stop = crate::stop::current();
        let (first, second) = std::thread::scope(|scope| {
            // A step belongs to one thread.
            let side = || Step { ledger: ledger.clone(), ..Step::new(ctx, id, name, &|_| {}) };
            let other = scope.spawn(move || {
                let _current = crate::stop::enter(stop);
                second(&side())
            });
            let first = first(&side());
            (first, other.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
        });
        Ok((first?, second?))
    }

    /// POST JSON to a NanoGPT path and parse the answer.
    pub fn post_json(&self, path: &str, body: &Value) -> Result<Value> {
        self.post(path, body, Expect::Json)?.json()
    }

    /// Ask a chat model. `hear` hears the answer grow, when the body asks for
    /// a stream and the provider sends one.
    pub fn post_chat(&self, body: &Value, hear: Option<Hear>) -> Result<Value> {
        // A routed chat can return a stream even when the step needs only
        // the finished text. Parse it without changing what the step asks for.
        let path = "/api/v1/chat/completions";
        match hear {
            None if self.endpoints.contains_key(self.id) => self.post_heard(path, body, Expect::Json, Some(&mut |_, _| Ok(()))),
            listener => self.post_heard(path, body, Expect::Json, listener),
        }?.json()
    }

    /// Wait for a job the provider accepted. `result` reads what it made.
    pub fn poll_job<T>(&self, job: &Job, result: impl Fn(&Value) -> Result<T>) -> Result<T> {
        let Job { label, id, .. } = *job;
        // Even an unexpected job at a synchronous endpoint can have billed.
        self.accepted(id);
        if self.endpoints.contains_key(self.id) {
            return Err(NanoodleError::with_code(ErrorCode::JobFailed, "the model endpoint must return the result directly"));
        }
        let start = Instant::now();
        let mut unknown = 0;
        self.poll_json(job, |answer, headers| {
            // A transcription can name a status in two places, and one that
            // is finished counts.
            let own = answer.get("status").map(value_text).map(|status| status.trim().to_uppercase());
            let status = own.filter(|own| job.self_paced && stage(own) == Stage::Done).unwrap_or_else(|| status_of(&answer));
            self.report(Event::Poll {
                run_id: id.to_owned(),
                // As each queue spells it.
                status: if matches!(label, "audio" | "transcription") { status.to_lowercase() } else { status.clone() },
                elapsed_ms: start.elapsed().as_millis() as u64,
                queue_position: answer.get("queuePosition").cloned(),
            });
            let stage = stage(&status);
            if !job.priced && matches!(stage, Stage::Done | Stage::Failed) {
                self.priced_later(&answer, headers);
            }
            unknown = if stage == Stage::Unknown { unknown + 1 } else { 0 };
            match stage {
                Stage::Done => result(&answer).map(PollStep::Done),
                Stage::Failed => Ok(PollStep::Failed(format!("{label} failed: {}", failure_reason(&answer).unwrap_or(&status)))),
                Stage::Unknown if !job.self_paced && unknown >= self.polling.max_failed_polls.max(1) => {
                    Err(job.abandoned(&format!("gave no known status {unknown} times in a row (last: {status:?})")))
                }
                Stage::Pending | Stage::Unknown => Ok(PollStep::Pending),
            }
        })
    }

    /// The last answer about a job says what its submit did not.
    fn priced_later(&self, answer: &Value, headers: &HeaderMap) {
        let own = cost_of(answer, header_cost(headers));
        if let Some(usd) = own.or_else(|| cost_of(answer.get("data")?, None)) {
            self.paid(usd);
        }
        self.told_balance(headers, Some(answer));
    }

    fn told_balance(&self, headers: &HeaderMap, answer: Option<&Value>) {
        if let Some(usd) = remaining_balance(headers, answer) {
            self.spent().balance = Some((Instant::now(), usd));
        }
    }
}

/// Text in an answer. A few models send a list of pieces.
pub(crate) fn answer_text(value: &Value) -> String {
    match value {
        Value::Array(pieces) => pieces.iter().map(value_text).collect::<Vec<_>>().join(","),
        other => value_text(other),
    }
}

/// The provider answered, and billed, but there is nothing usable in it.
pub(crate) fn empty_result(message: impl Into<String>) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::EmptyResult, message)
}

impl Answer {
    pub fn json(self) -> Result<Value> {
        match self.content {
            Content::Json(answer) => Ok(answer),
            Content::Bytes(bytes) => parse_json(&bytes),
        }
    }
}

/// The job id in the answer to a submit.
pub(crate) fn job_id(answer: &Value) -> Option<String> {
    ["runId", "id"].iter().filter_map(|key| answer.get(*key)).map(value_text).find(|id| !id.is_empty())
}
