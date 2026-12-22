//! The NanoGPT client: requests, job polling and what each answer cost.

use crate::errors::{NodeError, NodeResult};
use crate::{unset, NanoodleError, Result};
use serde_json::Value;
use std::time::{Duration, Instant};

/// One classification of an async job's status response. Every NanoGPT
/// long-running job (video, 3D, audio, lipsync) is the same implicit state
/// machine — submit → poll → (Pending)* → Done | Failed — with transient poll
/// errors (network, 5xx, 408, 429) staying in Pending and terminal 4xx
/// failing fast. The families used to hand-roll this loop three times; now
/// each classifier handles a single successful response and the shared loop
/// owns the cadence and deadline.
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
pub(crate) const POLL_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

/// A `cap` of None waits until the job ends, like the JavaScript runner's
/// default for video.
pub(crate) fn poll_with_remaining<T>(
    interval: Duration,
    cap: Option<Duration>,
    timeout: String,
    mut step: impl FnMut(Duration) -> Result<PollStep<T>>,
) -> Result<T> {
    let start = Instant::now();
    let left = || cap.map_or(Duration::MAX, |cap| cap.saturating_sub(start.elapsed()));
    loop {
        std::thread::sleep(interval.min(left()));
        let remaining = left();
        if remaining.is_zero() {
            return Err(NanoodleError(timeout));
        }
        let update = step(remaining.min(POLL_REQUEST_TIMEOUT));
        if left().is_zero() {
            return Err(NanoodleError(timeout));
        }
        match update? {
            PollStep::Pending => continue,
            PollStep::Done(v) => return Ok(v),
            PollStep::Failed(m) => return Err(NanoodleError(m)),
        }
    }
}

/// Look up a model in an opt-in catalog (JS catalog.mjs catItem): the raw
/// arrays the NanoGPT catalog endpoints return, keyed chat/image/video/audio.
/// Permissive: no catalog, or a model absent from it, changes nothing.
pub fn cat_item<'a>(catalog: &'a Value, kind: &str, id: &str) -> Option<&'a Value> {
    catalog
        .get(kind)?
        .as_array()?
        .iter()
        .find(|m| m.get("id").and_then(|v| v.as_str()) == Some(id))
}

/// Execution context holding the NanoGPT URL, key and pooled HTTP agent.
pub struct Ctx {
    pub base_url: String,
    pub api_key: String,
    /// Opt-in model catalog ({chat, image, video, audio} raw arrays), never
    /// fetched by the library — the caller supplies it, like the JS SDK.
    pub catalog: Option<Value>,
    /// How often to ask about provider jobs and how long to wait for them.
    pub polling: Polling,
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
pub(crate) fn job_timeout_message(label: &str, cap: Option<Duration>, run_id: &str) -> String {
    let waited = cap.map(|cap| format!(" ({}s)", cap.as_secs())).unwrap_or_default();
    format!("{label} timed out{waited} — the job may still be running on NanoGPT's side (request ID {run_id})")
}

impl Ctx {
    pub fn new(base_url: &str, api_key: &str) -> Ctx {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .build()
            .into();
        Ctx {
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key: api_key.to_string(),
            catalog: None,
            polling: Polling::default(),
            agent,
        }
    }

    pub(crate) fn post_response(&self, path: &str, body: &Value) -> Result<ureq::http::Response<ureq::Body>> {
        let url = format!("{}{}", self.base_url, path);
        self.agent
            .post(&url)
            .header("Authorization", &format!("Bearer {}", self.api_key))
            .header("Content-Type", "application/json")
            .send_json(body)
            .map_err(|e| NanoodleError(format!("request failed: {}", e)))
    }

    pub(crate) fn get_response(
        &self,
        path: &str,
        timeout: Option<Duration>,
    ) -> Result<ureq::http::Response<ureq::Body>> {
        let url = format!("{}{}", self.base_url, path);
        self.agent
            .get(&url)
            .header("Authorization", &format!("Bearer {}", self.api_key))
            .config()
            .timeout_global(timeout)
            .build()
            .call()
            .map_err(|e| NanoodleError(format!("request failed: {}", e)))
    }

    /// POST JSON, mirroring JS client.httpError + costWithHeaders behavior.
    /// Returns (parsed body, cost USD if known).
    pub fn post_json(&self, path: &str, body: &Value) -> Result<(Value, Option<f64>)> {
        self.post_billed_json(path, body).map_err(|e| NanoodleError(e.message))
    }

    pub(crate) fn post_billed_json(&self, path: &str, body: &Value) -> NodeResult<(Value, Option<f64>)> {
        read_billed_json(self.post_response(path, body)?)
    }

    /// GET JSON. Returns (parsed body, cost if known).
    pub fn get_json(&self, path: &str) -> Result<(Value, Option<f64>)> {
        let mut resp = self.get_response(path, None)?;
        let status = resp.status().as_u16();
        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| NanoodleError(format!("response read failed: {}", e)))?;
        if !(200..300).contains(&status) {
            return Err(http_error(status, &text));
        }
        let j: Value = serde_json::from_str(&text)
            .map_err(|e| NanoodleError(format!("invalid JSON response: {}", e)))?;
        let cost = cost_of(&j, None);
        Ok((j, cost))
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
                return Err(NanoodleError(format!(
                    "{} status checks failed {} times in a row (last: {what}) — the job may still be running on NanoGPT's side (request ID {})",
                    job.label, *failed, job.id
                )));
            }
            Ok(PollStep::Pending)
        };
        poll_with_remaining(interval, cap, timeout, |remaining| {
            let mut response = match self.get_response(path, Some(remaining)) {
                Ok(response) => response,
                Err(error) => return fail(&mut failed, error.0),
            };
            let status = response.status().as_u16();
            if (200..300).contains(&status) {
                failed = 0;
            }
            match status {
                200..=299 => Ok(response
                    .body_mut()
                    .read_json::<Value>()
                    .map(&mut classify)
                    .unwrap_or(PollStep::Pending)),
                // The HTTP status alone explains these failures, even if the
                // server leaves the error body incomplete.
                401 | 402 | 403 => Err(http_error(status, "")),
                400..=499 if !matches!(status, 408 | 429) => {
                    let text = response.body_mut().read_to_string().unwrap_or_default();
                    Err(http_error(status, &text))
                }
                _ => fail(&mut failed, format!("HTTP {status}")),
            }
        })
    }

    /// POST raw bytes with an explicit content type (TTS/music return audio
    /// bytes; callers that need them use this). Returns (status, content-type,
    /// bytes, cost). Binary responses report price in the headers.
    pub fn post_bytes(&self, path: &str, body: &Value) -> Result<(u16, String, Vec<u8>, Option<f64>)> {
        self.post_billed_bytes(path, body).map_err(|e| NanoodleError(e.message))
    }

    pub(crate) fn post_billed_bytes(
        &self,
        path: &str,
        body: &Value,
    ) -> NodeResult<(u16, String, Vec<u8>, Option<f64>)> {
        read_provider_body(self.post_response(path, body)?)
    }
}

/// The most a provider answer or a downloaded media file may hold. ureq
/// stops at 10 MB unless told otherwise, but a paid image batch in base64
/// or a generated clip is often larger. The JavaScript runner reads both
/// whole, so allow far more than any of them needs.
pub(crate) const MAX_RESPONSE_BYTES: u64 = 1 << 30;

/// Read a whole response body up to MAX_RESPONSE_BYTES.
pub(crate) fn read_body(body: &mut ureq::Body) -> std::result::Result<Vec<u8>, ureq::Error> {
    body.with_config().limit(MAX_RESPONSE_BYTES).read_to_vec()
}

/// Read price headers before consuming a body that might fail mid-stream.
pub(crate) fn read_provider_body(
    mut response: ureq::http::Response<ureq::Body>,
) -> NodeResult<(u16, String, Vec<u8>, Option<f64>)> {
    let status = response.status().as_u16();
    let headers = response.headers();
    let content_type = headers
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    let header_cost = headers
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
        });
    let bytes = read_body(response.body_mut()).map_err(|error| NodeError {
        message: format!("response read failed: {error}"),
        cost: if (200..300).contains(&status) { header_cost } else { None },
    })?;
    Ok((status, content_type, bytes, header_cost))
}

pub(crate) fn read_billed_json(response: ureq::http::Response<ureq::Body>) -> NodeResult<(Value, Option<f64>)> {
    let (status, _, bytes, header_cost) = read_provider_body(response)?;
    if !(200..300).contains(&status) {
        return Err(http_error(status, &String::from_utf8_lossy(&bytes)).into());
    }
    decode_billed_json(&bytes, header_cost)
}

pub(crate) fn decode_billed_json(bytes: &[u8], header_cost: Option<f64>) -> NodeResult<(Value, Option<f64>)> {
    let json = serde_json::from_slice(bytes).map_err(|error| NodeError {
        message: format!("invalid JSON response: {error}"),
        cost: header_cost,
    })?;
    let cost = cost_of(&json, header_cost);
    Ok((json, cost))
}

pub(crate) fn http_error(status: u16, body: &str) -> NanoodleError {
    if status == 401 || status == 403 {
        return NanoodleError(format!(
            "API key rejected (HTTP {}) — check your NanoGPT key / NANOGPT_API_KEY",
            status
        ));
    }
    let low = body.to_ascii_lowercase();
    if status == 402
        || ["insufficient", "balance", "funds", "not enough", "payment required"]
            .iter()
            .any(|k| low.contains(k))
    {
        return NanoodleError(
            "out of balance — this run needs more credit. Top up at nano-gpt.com, then run again."
                .into(),
        );
    }
    NanoodleError(format!("{}: {}", status, body.chars().take(160).collect::<String>()))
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
