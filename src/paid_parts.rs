//! Paid requests that make one result together, sent one after another: the
//! parts of a long text or a long recording. What is paid for is kept until
//! the step has its result, so after a stop, a lost connection or a failed
//! part the next run sends only the rest.

use crate::client::{is_gone, Delivery};
use crate::parts_folder::{PartsFolder, TakeFolder};
use crate::step::Step;
use crate::stop::{self, Patience, Stop};
use crate::{ErrorCode, NanoodleError, Result};
use serde_json::Value;
use std::fmt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The most parts of one text or one recording.
pub(crate) const MOST_PARTS: usize = 40;
/// How long the answer to a part that is on its way is waited for once its
/// step has ended.
const LAST_ANSWER: Duration = Duration::from_secs(2 * 60);
const NO_END: Duration = Duration::from_secs(u32::MAX as u64);
/// How long a part takes at most to end when it has to end now.
const MOMENT: Duration = Duration::from_millis(500);
/// How soon a step notices that it has to stop, or that another one is done.
const TICK: Duration = Duration::from_millis(20);

/// Where the paid parts of a long text or recording are kept until their step
/// has its result. Clones share one place. Give it to the client whose runs
/// may use it, in [`Ctx::parts`](crate::Ctx::parts).
///
/// ```
/// use nanoodle::{Ctx, PaidParts};
///
/// let mut ctx = Ctx::new("https://nano-gpt.com", "my key");
/// // Parts in memory end with the process. These do not.
/// ctx.parts = PaidParts::in_folder("out/unfinished-parts", |error| eprintln!("{error}"));
/// ```
#[derive(Clone, Default)]
pub struct PaidParts(Arc<Store>);

#[derive(Default)]
struct Store {
    state: Mutex<State>,
    folder: Option<PartsFolder>,
}

#[derive(Default)]
struct State {
    takes: Vec<Arc<Take>>,
    /// Parts that are on their way.
    sending: usize,
    /// Has a run ended with parts that a later one can use?
    left: bool,
}

/// What one run makes.
struct Take {
    /// Says exactly what was asked for.
    name: String,
    kept: Mutex<Kept>,
}

#[derive(Default)]
struct Kept {
    /// Runs that use it now.
    users: usize,
    parts: Vec<Part>,
    folder: Option<TakeFolder>,
    /// Has a folder been looked for? Without one the parts are in memory only.
    is_placed: bool,
}

#[derive(Default)]
pub(crate) struct Part {
    /// The job that it became, as the provider named it.
    pub job: Option<Value>,
    pub answer: Option<Value>,
    sending: Option<Arc<Sending>>,
}

impl Part {
    pub fn new(job: Option<Value>, answer: Option<Value>) -> Self {
        Part { job, answer, sending: None }
    }

    pub fn is_paid(&self) -> bool {
        self.job.is_some() || self.answer.is_some()
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl fmt::Debug for PaidParts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = locked(&self.0.state);
        write!(f, "PaidParts({} unfinished, {} on their way)", state.takes.len(), state.sending)
    }
}

impl PaidParts {
    /// Keep them in memory.
    pub fn new() -> Self {
        Self::default()
    }

    /// Keep them in this folder, so that they outlive the process. It is made
    /// when the first part goes out, and removed again when it is empty.
    /// `on_failure` is told once when parts cannot be kept there. They are
    /// then in memory only.
    pub fn in_folder(dir: impl Into<PathBuf>, on_failure: impl Fn(&std::io::Error) + Send + Sync + 'static) -> Self {
        PaidParts(Arc::new(Store { folder: Some(PartsFolder::new(dir.into(), on_failure)), ..Store::default() }))
    }

    /// How many requests are on their way. One that has left when its run is
    /// stopped goes on for up to two minutes, and its answer is kept. A
    /// program that ends before that loses the answer.
    pub fn sending(&self) -> usize {
        locked(&self.0.state).sending
    }

    /// Has a run ended with parts that a later one can use?
    pub fn left(&self) -> bool {
        locked(&self.0.state).left
    }

    /// Could something not be kept in the folder?
    pub fn has_failed(&self) -> bool {
        self.0.folder.as_ref().is_some_and(PartsFolder::has_failed)
    }

    /// The take of a run. One that an earlier run left unfinished comes first.
    /// Runs at the same time have one each, because each pays for a sound of
    /// its own; `shared` gives them the same.
    fn open(&self, name: String, shared: bool) -> InUse<'_> {
        let take = {
            let mut state = locked(&self.0.state);
            let found = state.takes.iter().find(|take| take.name == name && (shared || locked(&take.kept).users == 0)).cloned();
            let take = found.unwrap_or_else(|| {
                let take = Arc::new(Take { name, kept: Mutex::default() });
                state.takes.push(take.clone());
                take
            });
            locked(&take.kept).users += 1;
            take
        };
        if let Some(folder) = &self.0.folder {
            folder.quietly(|| {
                let mut kept = locked(&take.kept);
                if !std::mem::replace(&mut kept.is_placed, true) {
                    if let Some((found, parts)) = folder.find(&take.name) {
                        kept.folder = Some(found);
                        kept.parts = parts;
                    }
                }
            });
        }
        InUse { store: self, take, is_finished: false }
    }

    /// Free or remove the folder of a take once nobody uses it and nothing of
    /// it is on its way. The next run looks into the folder again, which
    /// another process may have used by then.
    fn release(&self, take: &Arc<Take>, is_finished: bool) {
        let Some(folder) = &self.0.folder else { return };
        folder.quietly(|| {
            let own = {
                let mut state = locked(&self.0.state);
                let mut kept = locked(&take.kept);
                if kept.users > 0 || kept.parts.iter().any(|part| part.sending.is_some()) {
                    return;
                }
                let Some(own) = kept.folder.take() else { return };
                state.takes.retain(|one| !Arc::ptr_eq(one, take));
                (own, is_finished || !kept.parts.iter().any(Part::is_paid))
            };
            folder.clear(own.0, own.1, is_finished);
        });
    }
}

impl Take {
    /// Write down what is known about a part.
    fn keep(&self, kept: &Kept, index: usize, store: &PaidParts) {
        if let Some((folder, own)) = store.0.folder.as_ref().zip(kept.folder.as_ref()) {
            folder.keep(own, index, &kept.parts[index]);
        }
    }
}

/// A take while a run uses it.
struct InUse<'s> {
    store: &'s PaidParts,
    take: Arc<Take>,
    /// Its result is made, so the parts can go.
    is_finished: bool,
}

impl Drop for InUse<'_> {
    fn drop(&mut self) {
        {
            let mut state = locked(&self.store.0.state);
            let mut kept = locked(&self.take.kept);
            kept.users -= 1;
            if self.is_finished {
                state.takes.retain(|take| !Arc::ptr_eq(take, &self.take));
            } else {
                state.left |= kept.parts.iter().any(|part| part.is_paid() || part.sending.is_some());
            }
        }
        self.store.release(&self.take, self.is_finished);
    }
}

/// Why a part has no answer.
#[derive(Clone)]
enum Failure {
    /// The run that sent it has stopped. Whoever waits for it sends it.
    Left,
    Error(NanoodleError),
}

/// A part on its way.
pub(crate) struct Sending {
    store: PaidParts,
    take: Arc<Take>,
    index: usize,
    /// Did an earlier run get this job?
    is_resumed: bool,
    /// How long its request may still take.
    patience: Patience,
    way: Mutex<Way>,
}

#[derive(Default)]
struct Way {
    delivery: Option<Arc<Delivery>>,
    has_job: bool,
    /// Has its step ended?
    is_left: bool,
    outcome: Option<std::result::Result<(), Failure>>,
}

fn left() -> NanoodleError {
    NanoodleError::with_code(ErrorCode::Cancelled, "the run that sent this part has stopped")
}

impl Sending {
    fn new(store: &PaidParts, take: &Arc<Take>, index: usize, is_resumed: bool) -> Self {
        let way = Way { has_job: is_resumed, ..Way::default() };
        Sending { store: store.clone(), take: take.clone(), index, is_resumed, patience: Patience::new(NO_END, left()), way: Mutex::new(way) }
    }

    /// A request for it is about to go out.
    pub fn begin(&self, delivery: &Arc<Delivery>) {
        locked(&self.way).delivery = Some(delivery.clone());
    }

    /// The provider made it a job, which can be asked for later.
    pub fn keep_job(&self, job: &Value) {
        {
            let mut kept = locked(&self.take.kept);
            kept.parts[self.index].job = Some(job.clone());
            self.take.keep(&kept, self.index, &self.store);
        }
        let mut way = locked(&self.way);
        way.has_job = true;
        if way.is_left {
            self.patience.restart(Duration::ZERO, left());
        }
    }

    /// The step has ended. A job can be asked for later. A request that has
    /// left may be paid for, and only this answer brings its result. False
    /// when the part goes on because of that.
    fn leave(&self) -> bool {
        let mut way = locked(&self.way);
        way.is_left = true;
        let ends = way.has_job || way.delivery.as_ref().is_none_or(|delivery| delivery.give_up_unsent());
        self.patience.restart(if ends { Duration::ZERO } else { LAST_ANSWER }, left());
        ends
    }

    /// Its answer is kept, also when it comes after the step has ended.
    fn end(&self, answer: Result<Value>) {
        let outcome = {
            let mut kept = locked(&self.take.kept);
            let part = &mut kept.parts[self.index];
            part.sending = None;
            let outcome = match answer {
                Ok(answer) => {
                    *part = Part::new(None, Some(answer));
                    Ok(())
                }
                Err(error) => {
                    // Any other failure leaves the job to be asked for again.
                    if matches!(error.code, Some(ErrorCode::JobFailed | ErrorCode::EmptyResult)) || self.is_resumed && is_gone(&error) {
                        part.job = None;
                    }
                    Err(if self.patience.time_left().is_zero() { Failure::Left } else { Failure::Error(error) })
                }
            };
            self.take.keep(&kept, self.index, &self.store);
            outcome
        };
        self.store.release(&self.take, false);
        locked(&self.store.0.state).sending -= 1;
        locked(&self.way).outcome = Some(outcome);
    }

    fn outcome(&self) -> Option<std::result::Result<(), Failure>> {
        locked(&self.way).outcome.clone()
    }
}

/// What asks the provider for a part, or waits for the job that it became. It
/// goes on alone when the step has to stop.
pub(crate) type Work = Box<dyn FnOnce(&Step) -> Result<Value> + Send>;

/// Several paid requests for one result.
pub(crate) struct Parts<'j> {
    /// What they are for: the model and its settings, and the text or the
    /// sound.
    pub name: String,
    /// May runs at the same time use the same parts?
    pub shared: bool,
    pub count: usize,
    /// Told before a part goes out.
    pub tell: &'j dyn Fn(usize),
    /// Makes a part ready, or finds out how to wait for its job.
    pub prepare: &'j dyn Fn(usize, Option<Value>) -> Result<Work>,
}

/// What follows from an answer.
pub(crate) enum After {
    GoOn,
    /// This is a better form of it.
    Keep(Value),
    /// The rest is of no use.
    End,
}

/// Send the parts and make their result.
pub(crate) fn in_parts<T>(
    step: &Step, parts: &Parts, after: impl Fn(&Value) -> Result<After>, finish: impl FnOnce(Vec<Value>) -> Result<T>,
) -> Result<T> {
    let stop = stop::current();
    stop.check()?;
    let address = step.endpoints.get(step.id).map_or(&step.base_url, |endpoint| &endpoint.url);
    let mut used = step.parts.open(format!("{} {} {}", address, step.id, parts.name), parts.shared);
    let mut answers = Vec::new();
    while answers.len() < parts.count {
        stop.check()?;
        let index = answers.len();
        let answer = match answer_of(step, parts, &used, index) {
            Ok(answer) => answer,
            Err(failure) => {
                stop.check()?;
                match failure {
                    Failure::Left => continue,
                    Failure::Error(e) if parts.count > 1 => return Err(NanoodleError { message: format!(
                        "{} Part {} of {} failed. Run this step again: it sends only the parts that are missing.", e.message, index + 1, parts.count
                    ), ..e }),
                    Failure::Error(e) => return Err(e),
                }
            }
        };
        match after(&answer)? {
            After::GoOn => answers.push(answer),
            After::Keep(better) => {
                let mut kept = locked(&used.take.kept);
                kept.parts[index].answer = Some(better.clone());
                used.take.keep(&kept, index, &step.parts);
                answers.push(better);
            }
            After::End => {
                answers.push(answer);
                break;
            }
        }
    }
    let result = finish(answers)?;
    used.is_finished = true;
    Ok(result)
}

/// The kept answer, that of another run which has sent the part, or a new one.
fn answer_of(step: &Step, parts: &Parts, used: &InUse, index: usize) -> std::result::Result<Value, Failure> {
    let read = || locked(&used.take.kept).parts[index].answer.clone().ok_or(Failure::Left);
    let (sending, job) = {
        let mut kept = locked(&used.take.kept);
        if kept.parts.len() <= index {
            kept.parts.resize_with(index + 1, Part::default);
        }
        let part = &mut kept.parts[index];
        if let Some(answer) = &part.answer {
            return Ok(answer.clone());
        }
        if let Some(other) = part.sending.clone() {
            drop(kept);
            wait_for(&other)?;
            return read();
        }
        let own = Arc::new(Sending::new(used.store, &used.take, index, part.job.is_some()));
        part.sending = Some(own.clone());
        (own, part.job.clone())
    };
    locked(&used.store.0.state).sending += 1;
    (parts.tell)(index);
    let (events, heard) = channel();
    match (parts.prepare)(index, job) {
        Ok(work) => {
            let (ctx, id, name, ledger, own) = (step.without_catalog(), step.id.to_owned(), step.name.to_owned(), step.shared_ledger(), sending.clone());
            let started = std::thread::Builder::new().name("nanoodle-part".into()).spawn(move || {
                let _current = stop::enter(Stop::default().with_patience(own.patience.clone()));
                let report = |event| drop(events.send(event));
                let step = Step::for_part(&ctx, &id, &name, &report, ledger, own.clone());
                let answer = catch_unwind(AssertUnwindSafe(|| work(&step)));
                own.end(answer.unwrap_or_else(|_| Err(NanoodleError::new("the step stopped unexpectedly"))));
            });
            if let Err(e) = started {
                sending.end(Err(NanoodleError::new(format!("couldn't start a thread: {e}"))));
            }
        }
        Err(e) => {
            if stop::current().check().is_err() {
                sending.leave();
            }
            sending.end(Err(e));
        }
    }
    follow(step, &sending, &heard)?;
    read()
}

/// Wait for a part that this step sent, and pass on what is told about it.
fn follow(step: &Step, sending: &Sending, heard: &Receiver<crate::Event>) -> std::result::Result<(), Failure> {
    let stop = stop::current();
    loop {
        let event = heard.recv_timeout(TICK);
        if let Some(outcome) = sending.outcome() {
            event.into_iter().chain(heard.try_iter()).for_each(|event| step.report(event));
            return outcome;
        }
        match event {
            Ok(event) => step.report(event),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err(Failure::Error(NanoodleError::new("the step stopped unexpectedly"))),
        }
        if stop.check().is_err() {
            // A moment later the part is no longer on its way.
            let last = sending.leave().then(|| Instant::now() + MOMENT);
            while last.is_some_and(|last| Instant::now() < last) && sending.outcome().is_none() {
                std::thread::sleep(Duration::from_millis(1));
            }
            return Err(Failure::Left);
        }
    }
}

/// Wait for a part that another run sent.
fn wait_for(other: &Sending) -> std::result::Result<(), Failure> {
    let stop = stop::current();
    loop {
        if let Some(outcome) = other.outcome() {
            return outcome;
        }
        stop.sleep(TICK).map_err(|_| Failure::Left)?;
    }
}

/// A name for bytes that costs little: the same ones get the same. FNV-1a
/// with 128 bits.
pub(crate) fn mark(bytes: &[u8]) -> String {
    let hash = bytes.iter().fold(0x6c62_272e_07bb_0142_62b8_2175_6295_c58d_u128, |hash, byte| {
        (hash ^ u128::from(*byte)).wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b)
    });
    format!("{hash:032x}")
}

#[test]
fn two_runs_of_a_recording_at_the_same_time_buy_its_parts_once() {
    use crate::mock::{graph, node, Provider, Reply};
    use crate::{RunOptions, Workflow};
    use base64::{engine::general_purpose::STANDARD, Engine};
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let parts = PaidParts::new();
    let shared = parts.clone();
    let count = AtomicUsize::new(0);
    let provider = Provider::start(move |_| {
        let number = count.fetch_add(1, Ordering::SeqCst) + 1;
        if number == 1 {
            // NodeStart comes before decoding and cutting the recording. Hold the
            // first reply until both runs have actually opened the same take.
            let start = Instant::now();
            loop {
                let state = locked(&shared.0.state);
                if state.takes.iter().any(|take| locked(&take.kept).users == 2) {
                    break;
                }
                drop(state);
                assert!(
                    start.elapsed() < Duration::from_secs(60),
                    "the other run did not share the take"
                );
                std::thread::sleep(TICK);
            }
        }
        Reply::from(json!({ "text": format!("part {number}") })).header("x-cost", "0.01")
    });
    let recording = format!(
        "data:audio/wav;base64,{}",
        STANDARD.encode(crate::local_media::test_wav(290.0))
    );
    let nodes = [
        node("a", "aupload", json!({ "audio": recording })),
        node("t", "transcribe", json!({ "model": "m1" })),
    ];
    let mut ctx = provider.ctx();
    ctx.parts = parts;
    ctx.catalog = Some(json!({ "audio": [{ "id": "m1" }] }));
    let workflow = Workflow::from_json(&graph(&nodes, &["a.audio > t.audio"]).to_string())
        .unwrap()
        .with_ctx(ctx);
    let run = || workflow.run(RunOptions::new()).unwrap();
    let results = std::thread::scope(|scope| {
        [scope.spawn(&run), scope.spawn(&run)].map(|thread| thread.join().unwrap())
    });
    for result in &results {
        assert_eq!(result.outputs["Transcribe"], "part 1 part 2 part 3");
    }
    assert_eq!(provider.requests().len(), 3);
    assert!(
        (results.iter().map(|result| result.cost_usd).sum::<f64>() - 0.03).abs() < 1e-9,
        "each part is counted once"
    );
}
