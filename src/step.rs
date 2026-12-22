//! What a running step may use: the provider, and a record of what it spent.

use crate::client::{
    cost_of, header_cost, http_error, parse_json, read_error, remaining_balance, reported_usd, request_error, was_sent,
    Job, Request,
};
use crate::values::{json_bytes, value_text};
use crate::{Ctx, ErrorCode, Event, NanoodleError, PollStep, Result, Warning};
use serde_json::Value;
use std::cell::RefCell;
use std::ops::Deref;
use std::time::{Duration, Instant};

/// What one step spent. Every request that can bill goes through [`Step`],
/// so runners never handle costs, and a step that fails keeps what it paid.
#[derive(Clone, Debug, Default)]
pub(crate) struct Ledger {
    /// None until an answer states a price.
    pub usd: Option<f64>,
    /// Requests that may have billed without telling their price.
    pub unpriced: u32,
    pub balance: Option<f64>,
    pub run_id: Option<String>,
}

/// One step at work. It reads like the [`Ctx`] it runs in.
pub(crate) struct Step<'a> {
    ctx: &'a Ctx,
    pub id: &'a str,
    pub name: &'a str,
    ledger: RefCell<Ledger>,
    warnings: RefCell<Vec<Warning>>,
    report: &'a dyn Fn(Event),
}

impl Deref for Step<'_> {
    type Target = Ctx;
    fn deref(&self) -> &Ctx {
        self.ctx
    }
}

/// The answer to a billed request.
pub(crate) struct Answer {
    /// Lowercase, without parameters.
    pub mime: String,
    pub content: Content,
}

pub(crate) enum Content {
    Json(Value),
    Bytes(Vec<u8>),
}

/// When to read an answer as JSON.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Expect {
    Json,
    /// JSON from the decisions API, which can state its price as `usage.cost`.
    Decision,
    /// JSON only when the answer says that it is.
    Either,
}

impl<'a> Step<'a> {
    pub fn new(ctx: &'a Ctx, id: &'a str, name: &'a str, report: &'a dyn Fn(Event)) -> Self {
        Step { ctx, id, name, ledger: RefCell::default(), warnings: RefCell::default(), report }
    }

    /// Outside a run: nobody listens for events.
    pub fn detached(ctx: &'a Ctx) -> Self {
        Step::new(ctx, "", "", &|_| {})
    }

    pub fn ledger(&self) -> Ledger {
        self.ledger.borrow().clone()
    }

    pub fn cost(&self) -> Option<f64> {
        self.ledger.borrow().usd
    }

    pub fn report(&self, event: Event) {
        (self.report)(event);
    }

    /// Count a request that is about to leave as one that may bill.
    fn sending(&self) {
        self.ledger.borrow_mut().unpriced += 1;
    }

    /// The request never left, or its price is known or nothing.
    fn settled(&self) {
        self.ledger.borrow_mut().unpriced -= 1;
    }

    /// Say that the chosen model takes no such input, so it was left out.
    pub fn dropped(&self, message: impl Into<String>) {
        let message = message.into();
        self.warnings.borrow_mut().push(Warning::new(ErrorCode::InputDropped, message.as_str(), Some(self.id)));
        self.report(Event::NodeProgress { message });
    }

    pub fn take_warnings(&self) -> Vec<Warning> {
        self.warnings.take()
    }

    /// The request that was sent cost this much.
    fn paid(&self, usd: f64) {
        self.settled();
        let mut ledger = self.ledger.borrow_mut();
        // Each figure was checked where it was read, so a step's cost is
        // money spent, even when the sum grows past the largest number.
        ledger.usd = Some(ledger.usd.unwrap_or_default() + usd);
    }

    /// Send a request that can bill, once. Its price is recorded before its
    /// body is used, so an answer that turns out unusable still counts.
    pub fn send_billed(&self, request: Request, expect: Expect) -> Result<Answer> {
        let request = Request { timeout: Some(self.request_timeout), ..request };
        crate::stop::current().check()?;
        self.sending();
        let response = request.send(&self.agent)?.map_err(|error| {
            if !was_sent(&error) {
                self.settled();
            } else if matches!(error, ureq::Error::Timeout(_)) {
                return NanoodleError::with_code(ErrorCode::Timeout, format!(
                    "no answer after {}s — the request may have been billed", self.request_timeout.as_secs()
                ));
            }
            request_error(&error)
        })?;
        let (mime, headers) = (response.mime(), &response.headers);
        let stated = header_cost(headers);
        if !response.ok() {
            match stated {
                // The provider checks these before it starts any work.
                _ if matches!(response.status, 401..=404) => self.settled(),
                Some(usd) => self.paid(usd),
                None => {}
            }
            return Err(http_error(response.status, &String::from_utf8_lossy(&response.body.unwrap_or_default())));
        }
        let content = response.body.map_err(|error| read_error(&error)).and_then(|bytes| {
            if expect != Expect::Either || mime == "application/json" {
                parse_json(&bytes).map(Content::Json)
            } else {
                Ok(Content::Bytes(bytes))
            }
        });
        let answer = match &content {
            Ok(Content::Json(answer)) => Some(answer),
            _ => None,
        };
        let usage = || {
            let answer = answer.filter(|_| expect == Expect::Decision)?;
            answer.pointer("/usage/cost").filter(|cost| cost.is_number()).and_then(reported_usd)
        };
        let usd = answer.map_or(stated, |answer| cost_of(answer, stated)).or_else(usage);
        let balance = remaining_balance(headers, answer);
        if let Some(usd) = usd {
            self.paid(usd);
        }
        if balance.is_some() {
            self.ledger.borrow_mut().balance = balance;
        }
        Ok(Answer { mime, content: content? })
    }

    /// POST JSON to a NanoGPT path.
    pub fn post(&self, path: &str, body: &Value, expect: Expect) -> Result<Answer> {
        let request = Request::post(format!("{}{path}", self.base_url), "application/json", json_bytes(body));
        self.send_billed(self.authorized(request), expect)
    }

    /// POST JSON to a NanoGPT path and parse the answer.
    pub fn post_json(&self, path: &str, body: &Value) -> Result<Value> {
        self.post(path, body, Expect::Json)?.json()
    }

    /// Wait for a job the provider accepted. `status_of` finds its state in
    /// an answer, and `classify` decides what that state means.
    pub fn poll_job<T>(
        &self,
        label: &str,
        id: &str,
        path: &str,
        (interval, cap): (Duration, Option<Duration>),
        status_of: impl Fn(&Value) -> String,
        mut classify: impl FnMut(&str, Value) -> PollStep<T>,
    ) -> Result<T> {
        self.ledger.borrow_mut().run_id = Some(id.to_owned());
        self.report(Event::NodeRunId { run_id: id.to_owned() });
        let start = Instant::now();
        self.poll_json(path, interval, cap, &Job { node: self.name, label, id }, |answer| {
            let status = status_of(&answer);
            self.report(Event::Poll {
                run_id: id.to_owned(),
                status: status.clone(),
                elapsed_ms: start.elapsed().as_millis() as u64,
                queue_position: answer.get("queuePosition").cloned(),
            });
            classify(&status, answer)
        })
    }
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
