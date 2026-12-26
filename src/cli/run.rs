//! `run`: load, check, run, save, and always one JSON report on stdout.

use super::args::Options;
use super::load::load_workflow;
use super::save::{check_folder, save_results, select_steps, Saved, DEFAULT_OUT};
use super::values::{read_inputs, read_settings, Values};
use super::{interrupt, note, plain, report};
use nanoodle::{CancelToken, ErrorCode, Event, Live, NanoodleError, Node, PaidParts, Progress, Result, RunFailure, RunOptions, RunResult, SkipReason, Warning, Workflow};
use std::collections::HashMap;
use std::path::Path;
use std::process::ExitCode;
use std::sync::mpsc::{sync_channel, RecvTimeoutError};
use std::time::{Duration, Instant};

pub fn run(options: Options) -> ExitCode {
    let cancel = interrupt::cancel_token();
    let quiet = options.json;
    let say = |line: &str| if !quiet { note(line) };
    let refuse = |error: NanoodleError, workflow: Option<&Workflow>| {
        note(&format!("error: {error}"));
        if options.json {
            report::print(&report::refused_report(&error, workflow));
        } else {
            plain::print_refused(&error, workflow);
        }
        exit_code(&cancel, true)
    };

    let parts_dir = Path::new(options.out.as_deref().unwrap_or(DEFAULT_OUT)).join("unfinished-parts");
    let parts = PaidParts::in_folder(&parts_dir, {
        let shown = parts_dir.display().to_string();
        move |error| if !quiet { note(&format!("warning: the paid parts of this step cannot be kept in {shown}: {error}")) }
    });
    let workflow = match load(&options, &parts, &cancel) {
        Ok(workflow) => workflow,
        Err(error) => return refuse(error, None),
    };
    for warning in workflow.warnings() {
        say(&format!("warning: {warning}"));
    }
    let prepared = match prepare(&options, &workflow) {
        Ok(prepared) => prepared,
        Err(error) => return refuse(error, Some(&workflow)),
    };

    let deadline = options.timeout.filter(|limit| !limit.is_zero()).and_then(|limit| Instant::now().checked_add(limit));
    let (result, failure) = match execute(&options, &workflow, prepared.inputs, prepared.settings, &cancel, &say) {
        Ok(result) => (result, None),
        Err(RunFailure { message, code, node_id, result }) => {
            let error = NanoodleError { message, code, node_id, url: None };
            let Some(result) = result else { return refuse(error, Some(&workflow)) };
            note(&if error.message.starts_with("run ") { error.message.clone() } else { format!("run failed: {error}") });
            (*result, Some(error))
        }
    };

    let saved = match &prepared.folder {
        Some(folder) => save_results(&workflow, &result, &prepared.steps, folder, deadline, &interrupt::saving_token(&cancel), &say),
        None => Saved::default(),
    };
    let failure = failure
        .or_else(|| cancel.reason().map(|reason| NanoodleError::with_code(ErrorCode::Cancelled, reason)))
        .or_else(|| saved.errors.first().map(|e| NanoodleError::with_code(ErrorCode::OutputSaveFailed, e.message.as_str())));
    let kept = (parts.left() && !parts.has_failed()).then(|| Warning {
        message: format!(
            "the parts that are paid for are kept in {} — run the same command again, with the same --out, and only the missing parts are sent",
            parts_dir.display()
        ),
        code: Some(ErrorCode::PartsKept), node_id: None, url: None,
    });
    if let Some(warning) = &kept {
        say(&format!("warning: {warning}"));
    }
    let printed = if options.json {
        report::print(&report::run_report(&workflow, &result, saved, kept.as_ref(), failure.as_ref()))
    } else {
        plain::print_run(&workflow, &result, saved, failure.as_ref())
    };
    if !printed {
        note("error: the report could not be written to stdout");
    }
    summary(&workflow, &result, cancel.is_cancelled(), &say);
    if parts.sending() > 0 {
        note("Waiting up to 2 minutes for the answer to a part that may be paid for. Press Ctrl-C to quit now.");
        let was_stopped = cancel.is_cancelled();
        while parts.sending() > 0 && cancel.is_cancelled() == was_stopped {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    exit_code(&cancel, failure.is_some() || !printed)
}

fn exit_code(cancel: &CancelToken, failed: bool) -> ExitCode {
    if cancel.is_cancelled() {
        ExitCode::from(interrupt::EXIT)
    } else if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// Load the workflow, unless Ctrl-C comes first: looking up a short link can
/// take a while. The lookup is then left behind.
fn load(options: &Options, parts: &PaidParts, cancel: &CancelToken) -> Result<Workflow> {
    let (done, loaded) = sync_channel(1);
    let (options, parts) = (options.clone(), parts.clone());
    std::thread::spawn(move || done.send(load_workflow(&options, parts)));
    loop {
        match loaded.recv_timeout(Duration::from_millis(20)) {
            Ok(workflow) => return workflow,
            Err(RecvTimeoutError::Disconnected) => return Err(NanoodleError::new("loading the graph stopped unexpectedly")),
            Err(RecvTimeoutError::Timeout) => {
                if let Some(reason) = cancel.reason() {
                    return Err(NanoodleError::with_code(ErrorCode::Cancelled, reason));
                }
            }
        }
    }
}

struct Prepared {
    inputs: Values,
    settings: Values,
    steps: Vec<Node>,
    /// Where files go. None leaves media in the report.
    folder: Option<String>,
}

fn prepare(options: &Options, workflow: &Workflow) -> Result<Prepared> {
    let inputs = read_inputs(workflow, &options.inputs)?;
    let settings = read_settings(workflow, &options.settings)?;
    let steps = select_steps(workflow, &options.save_steps)?;
    let wants_files = options.json || !steps.is_empty();
    let folder = options.out.clone().or_else(|| wants_files.then(|| DEFAULT_OUT.to_owned()));
    let has_media = || workflow.outputs().iter().any(|output| output.ports.iter().any(|port| port.kind.is_media()));
    if let Some(folder) = folder.as_ref().filter(|_| options.out.is_some() || !steps.is_empty() || has_media()) {
        check_folder(folder)?;
    }
    Ok(Prepared { inputs, settings, steps, folder })
}

fn execute(
    options: &Options, workflow: &Workflow, inputs: Values, settings: Values, cancel: &CancelToken, say: &(dyn Fn(&str) + Sync),
) -> std::result::Result<RunResult, RunFailure> {
    let mut told = HashMap::new();
    let mut run = RunOptions::new().cancel(cancel).on_progress(|progress| {
        // Also with --json: it is the only way to find a paid job when this
        // process dies.
        if let Event::NodeRunId { run_id } = &progress.event {
            note(&submitted_line(workflow, progress, run_id));
        }
        if let Some(line) = progress_line(progress, &mut told) {
            say(&line);
        }
    });
    if let Some(limit) = options.timeout {
        run = run.timeout(limit);
    }
    if let Some(steps) = options.max_concurrency {
        run = run.max_concurrency(steps);
    }
    for (name, value) in inputs {
        run = run.input(name, value);
    }
    for (name, value) in settings {
        run = run.setting(name, value);
    }
    workflow.run(run)
}

fn submitted_line(workflow: &Workflow, progress: &Progress, run_id: &str) -> String {
    let node = workflow.graph().nodes.iter().find(|node| node.id == progress.node_id);
    let kind = match node.map_or("", |node| &node.ty) {
        "model3d" => "3D",
        "music" | "tts" | "remix" | "cleanvoice" | "splitsong" | "videosound" => "audio",
        "transcribe" => "transcription",
        _ => "video",
    };
    let name: String = progress.name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    format!("nanoodle: {name} submitted {kind} job {run_id}")
}

/// What a person knows about a step already.
#[derive(Default)]
struct Told {
    /// The last status shown for its job.
    status: String,
    /// When it began, and when the last line about its model's writing came.
    begun: Option<Instant>,
    live: Option<Instant>,
}

/// A model that writes code is busy for minutes. One line every so often shows
/// how it is coming along.
const LIVE_EVERY: Duration = Duration::from_secs(15);

fn live_line(live: &Live, told: &mut Told) -> Option<String> {
    let begun = *told.begun.get_or_insert_with(Instant::now);
    let what = match (live.lines, live.thinking) {
        (Some(lines), _) => format!("{lines} lines written"),
        (None, Some(_)) => "the model is thinking".into(),
        (None, None) => return None,
    };
    if told.live.unwrap_or(begun).elapsed() < LIVE_EVERY {
        return None;
    }
    told.live = Some(Instant::now());
    let minutes = |seconds: f64| (seconds / 60.0).round();
    let usual = live.usual.map(|(from, to)| format!(", usually {} to {} min", minutes(from).max(1.0), minutes(to))).unwrap_or_default();
    Some(format!(": {what} ({}s{usual})", begun.elapsed().as_secs_f64().round()))
}

/// One line per event worth telling a person about: a mark, the step, and
/// what happened. `told` is by step.
fn progress_line(progress: &Progress, told: &mut HashMap<String, Told>) -> Option<String> {
    let told = told.entry(progress.node_id.clone()).or_default();
    let price = |usd: &Option<f64>| usd.map(|usd| format!(" ${usd}")).unwrap_or_default();
    let (mark, what) = match &progress.event {
        Event::NodeStart => {
            told.begun = Some(Instant::now());
            ("▶", String::new())
        }
        Event::NodeLive(live) => ("·", live_line(live, told)?),
        Event::NodeDone { ms, cost_usd } => ("✔", format!(" {ms}ms{}", price(cost_usd))),
        Event::NodeError { error, .. } => ("✖", format!(": {error}")),
        Event::NodeGated { message, cost_usd, .. } => ("⛔", format!(" gated: {message}{}", price(cost_usd))),
        Event::NodeSkipped { reason, gated_by, by_run_if, error, .. } => ("⤼", match reason {
            SkipReason::Error => format!(" skipped after failing: {}", error.as_deref().unwrap_or_default()),
            SkipReason::Gated => format!(" skipped — gate {} said no", gated_by.as_deref().unwrap_or_default()),
            _ if *by_run_if => " skipped — “run only if” said no".into(),
            _ => " skipped — its branch was not chosen".into(),
        }),
        Event::Poll { status, elapsed_ms, .. } if !status.is_empty() && told.status != *status => {
            told.status.clone_from(status);
            ("⧗", format!(" {} after {}s", status.to_lowercase(), elapsed_ms / 1000))
        }
        Event::NodeProgress { message } => ("·", format!(": {message}")),
        Event::PromptTrimmed { from, to, cap } => ("✂", format!(" prompt trimmed {from} → {to} characters: the model takes at most {cap}")),
        _ => return None,
    };
    Some(format!("{mark} {} ({}){what}", progress.name, progress.node_id))
}

fn summary(workflow: &Workflow, result: &RunResult, interrupted: bool, say: &dyn Fn(&str)) {
    let balance = result.remaining_balance.map(|usd| format!(" · balance: ${usd}")).unwrap_or_default();
    say(&format!("cost: {}${}{balance}", if result.cost_exact { "" } else { "≥ " }, result.cost_usd));
    // Name every accepted job that nobody waits for any more.
    for node in &workflow.graph().nodes {
        let Some(record) = result.nodes.get(&node.id) else { continue };
        let left = interrupted || matches!(record.code, Some(ErrorCode::Cancelled | ErrorCode::Timeout | ErrorCode::PollTimeout));
        if let Some(job) = record.run_id.as_ref().filter(|_| left && record.status != nanoodle::Status::Done) {
            say(&format!("job {job} ({}) was accepted by NanoGPT and may still finish there; it is billed", node.id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_that_writes_for_minutes_is_told_of_now_and_then() {
        let ago = |seconds| Instant::now().checked_sub(Duration::from_secs(seconds));
        let mut live = Live::default();
        live.usual = Some((100.0, 420.0));
        let mut told = Told { begun: ago(20), ..Told::default() };
        assert_eq!(live_line(&live, &mut told), None);
        live.thinking = Some(4);
        assert_eq!(live_line(&live, &mut told).as_deref(), Some(": the model is thinking (20s, usually 2 to 7 min)"));
        live.lines = Some(31);
        assert_eq!(live_line(&live, &mut told), None);
        told.live = ago(15);
        assert_eq!(live_line(&live, &mut told).as_deref(), Some(": 31 lines written (20s, usually 2 to 7 min)"));
        assert_eq!(live_line(&live, &mut Told::default()), None);
    }
}
