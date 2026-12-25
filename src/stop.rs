//! Why a step has to stop: the caller cancelled, or a deadline passed.
//!
//! A step works on one thread from start to end, and the work that can take
//! long (requests, subprocesses, waits between status checks) happens many
//! calls below its runner. So the engine puts the step's [`Stop`] in a
//! thread-local, and that work asks for it with [`current`].

use crate::{ErrorCode, NanoodleError, Result};
use std::cell::RefCell;
use std::sync::mpsc::{sync_channel, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, TryLockError};
use std::time::{Duration, Instant};

/// How soon waiting work notices a cancelled run.
const TICK: Duration = Duration::from_millis(20);

/// Stops a run from another thread. Clones share one state.
///
/// Finished steps keep their outputs and cost. A provider job that was
/// already submitted keeps running, and may bill, at the provider; its id is
/// in the step's record.
///
/// ```
/// use nanoodle::{CancelToken, ErrorCode, RunOptions, Workflow};
///
/// let workflow = Workflow::from_json(r#"{"nodes":[{"id":"t","type":"text","fields":{"text":"hi"}}]}"#)?;
/// let cancel = CancelToken::new();
/// cancel.cancel(); // from a signal handler, another thread, …
/// let failure = workflow.run(RunOptions::new().cancel(&cancel)).unwrap_err();
/// assert_eq!(failure.code, Some(ErrorCode::Cancelled));
/// # Ok::<(), nanoodle::NanoodleError>(())
/// ```
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<OnceLock<String>>);

impl CancelToken {
    /// A token that has not been cancelled.
    pub fn new() -> Self {
        Self::default()
    }

    /// Stop the run. Only the first call counts.
    pub fn cancel(&self) {
        self.cancel_with("run cancelled");
    }

    /// Stop the run, giving the message its error shows.
    pub fn cancel_with(&self, reason: impl Into<String>) {
        let _ = self.0.set(reason.into());
    }

    /// Has it been cancelled?
    pub fn is_cancelled(&self) -> bool {
        self.reason().is_some()
    }

    /// The message it was cancelled with.
    pub fn reason(&self) -> Option<&str> {
        self.0.get().map(String::as_str)
    }
}

/// A time limit and what to say when it is passed.
#[derive(Clone, Debug)]
pub(crate) struct Deadline {
    at: Instant,
    message: Arc<str>,
}

impl Deadline {
    /// `what` is "run" or "node". None when the limit lies beyond what the
    /// clock can hold.
    pub fn after(limit: Duration, what: &str) -> Option<Self> {
        let ms = crate::values::number_text(limit.as_secs_f64() * 1000.0);
        Some(Deadline { at: Instant::now().checked_add(limit)?, message: format!("{what} timed out after {ms}ms").into() })
    }
}

/// A time limit that starts again when the work shows that it goes on.
#[derive(Clone, Debug)]
pub(crate) struct Patience(Arc<Mutex<(Instant, NanoodleError)>>);

impl Patience {
    /// `reason` is the error when the time is up.
    pub fn new(limit: Duration, reason: NanoodleError) -> Self {
        Patience(Arc::new(Mutex::new((Instant::now() + limit, reason))))
    }

    /// Start again. Once the time is up, it stays so. With a limit of zero
    /// that is now.
    pub fn restart(&self, limit: Duration, reason: NanoodleError) {
        let mut own = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if own.0 > Instant::now() {
            *own = (Instant::now() + limit, reason);
        }
    }

    pub fn time_left(&self) -> Duration {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).0.saturating_duration_since(Instant::now())
    }

    fn reason(&self) -> Option<NanoodleError> {
        let own = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        (own.0 <= Instant::now()).then(|| own.1.clone())
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Stop {
    token: CancelToken,
    run: Option<Deadline>,
    step: Option<Deadline>,
    patience: Option<Patience>,
}

impl Stop {
    pub fn new(token: CancelToken, run: Option<Deadline>) -> Self {
        Stop { token, run, ..Stop::default() }
    }

    pub fn with_step_limit(&self, step: Option<Deadline>) -> Self {
        Stop { step, ..self.clone() }
    }

    /// The same with at most this much time.
    pub fn at_most(&self, limit: Duration) -> Self {
        if self.time_left() <= limit { self.clone() } else { self.with_step_limit(Deadline::after(limit, "work")) }
    }

    pub fn with_patience(&self, patience: Patience) -> Self {
        Stop { patience: Some(patience), ..self.clone() }
    }

    /// Why the whole run has to stop.
    pub fn run_reason(&self) -> Option<NanoodleError> {
        if let Some(reason) = self.token.reason() {
            return Some(NanoodleError::with_code(ErrorCode::Cancelled, reason));
        }
        expired(&self.run)
    }

    /// Stop here when the run or this step has to.
    pub fn check(&self) -> Result<()> {
        self.run_reason().or_else(|| expired(&self.step)).or_else(|| self.patience.as_ref()?.reason()).map_or(Ok(()), Err)
    }

    /// Time until the nearest deadline.
    pub fn time_left(&self) -> Duration {
        [&self.run, &self.step].into_iter().flatten()
            .map(|deadline| deadline.at.saturating_duration_since(Instant::now()))
            .chain(self.patience.as_ref().map(Patience::time_left))
            .min().unwrap_or(Duration::MAX)
    }

    pub fn sleep(&self, time: Duration) -> Result<()> {
        let start = Instant::now();
        loop {
            self.check()?;
            let left = time.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Ok(());
            }
            std::thread::sleep(left.min(TICK).min(self.time_left()));
        }
    }

    /// Wait for what another step is working on.
    pub fn lock<'m, T>(&self, shared: &'m Mutex<T>) -> Result<MutexGuard<'m, T>> {
        loop {
            match shared.try_lock() {
                Ok(guard) => return Ok(guard),
                Err(TryLockError::Poisoned(guard)) => return Ok(guard.into_inner()),
                Err(TryLockError::WouldBlock) => self.sleep(Duration::from_millis(5))?,
            }
        }
    }

    /// Do blocking work that cannot be interrupted, on a thread of its own.
    /// When the step has to stop first, the thread is left to finish alone
    /// and its result is dropped. `meanwhile` is called again and again until
    /// the work is done, and once after it. When it fails, nobody waits any
    /// longer.
    pub fn wait_for<T: Send + 'static>(
        &self, work: impl FnOnce() -> T + Send + 'static, mut meanwhile: impl FnMut() -> Result<()>,
    ) -> Result<T> {
        self.check()?;
        let (done, result) = sync_channel(1);
        std::thread::Builder::new().name("nanoodle-io".into())
            .spawn(move || { let _ = done.send(work()); })
            .map_err(|e| NanoodleError::new(format!("couldn't start a thread: {e}")))?;
        loop {
            let result = result.recv_timeout(TICK.min(self.time_left()));
            meanwhile()?;
            match result {
                Ok(value) => return Ok(value),
                Err(RecvTimeoutError::Timeout) => self.check()?,
                Err(RecvTimeoutError::Disconnected) => return Err(NanoodleError::new("the request stopped without a result")),
            }
        }
    }
}

fn expired(deadline: &Option<Deadline>) -> Option<NanoodleError> {
    let deadline = deadline.as_ref().filter(|deadline| Instant::now() >= deadline.at)?;
    Some(NanoodleError::with_code(ErrorCode::Timeout, &*deadline.message))
}

thread_local! {
    static CURRENT: RefCell<Stop> = RefCell::default();
}

/// The stop of the step this thread works on. Never stops outside a run.
pub(crate) fn current() -> Stop {
    CURRENT.with_borrow(Clone::clone)
}

/// Make `stop` the current one until the guard is dropped.
pub(crate) fn enter(stop: Stop) -> impl Drop {
    struct Restore(Option<Stop>);
    impl Drop for Restore {
        fn drop(&mut self) {
            if let Some(previous) = self.0.take() {
                CURRENT.set(previous);
            }
        }
    }
    Restore(Some(CURRENT.replace(stop)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocking_work_is_left_behind_when_the_step_has_to_stop() {
        let limit = Deadline::after(Duration::from_millis(30), "node");
        let stop = Stop::default().with_step_limit(limit);
        let start = Instant::now();
        let error = stop.wait_for(|| std::thread::sleep(Duration::from_secs(5)), || Ok(())).unwrap_err();
        assert_eq!(error.message, "node timed out after 30ms");
        assert!(start.elapsed() < Duration::from_secs(3));
    }
}
