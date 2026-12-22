//! Ctrl-C, SIGTERM and a closed terminal stop the run instead of killing the
//! process: a job NanoGPT already accepted keeps running and billing there, so
//! its id has to reach the report, and finished outputs were paid for.
//! Programs the run started would stay behind, too.

use nanoodle::CancelToken;
use signal_hook::consts::{SIGINT, SIGTERM};
use signal_hook::flag;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// The exit code of a run that was stopped.
pub const EXIT: u8 = 130;
const POLL: Duration = Duration::from_millis(10);

/// How long finished results may still take to download after a stop.
const GRACE: Duration = Duration::from_secs(5);

#[cfg(unix)]
const SIGNALS: [(i32, &str); 4] = [
    (SIGINT, "SIGINT"), (SIGTERM, "SIGTERM"), (signal_hook::consts::SIGHUP, "SIGHUP"), (signal_hook::consts::SIGQUIT, "SIGQUIT"),
];
#[cfg(not(unix))]
const SIGNALS: [(i32, &str); 2] = [(SIGINT, "SIGINT"), (SIGTERM, "SIGTERM")];

/// `nohup` starts a program with SIGHUP ignored, and means it.
#[cfg(unix)]
fn is_ignored(signal: i32) -> bool {
    // SAFETY: asks for the current action and changes nothing. All zeros is
    // a valid value to be overwritten.
    unsafe {
        let mut current: libc::sigaction = std::mem::zeroed();
        signal == libc::SIGHUP && libc::sigaction(signal, std::ptr::null(), &mut current) == 0 && current.sa_sigaction == libc::SIG_IGN
    }
}

#[cfg(not(unix))]
fn is_ignored(_signal: i32) -> bool {
    false
}

/// A token that a signal cancels. A second signal ends the process at once.
pub fn cancel_token() -> CancelToken {
    let token = CancelToken::new();
    let (stopping, signal) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
    for (number, _) in SIGNALS.into_iter().filter(|(number, _)| !is_ignored(*number)) {
        // In this order: only a second signal finds the flag set. One that
        // cannot be watched keeps its usual effect.
        let _ = flag::register_conditional_shutdown(number, EXIT.into(), stopping.clone())
            .and_then(|_| flag::register(number, stopping.clone()))
            .and_then(|_| flag::register_usize(number, signal.clone(), number as usize));
    }
    // Little is allowed inside a signal handler, so a thread does the rest.
    let watched = token.clone();
    std::thread::spawn(move || {
        let name = loop {
            match signal.load(Ordering::Relaxed) {
                0 => std::thread::sleep(POLL),
                number => break SIGNALS.into_iter().find(|(known, _)| *known == number as i32).map_or("signal", |(_, name)| name),
            }
        };
        // First: the message can fail or wait for a reader that is gone.
        watched.cancel_with(format!("run cancelled ({name})"));
        super::note(&format!(
            "{name}: stopping the run. Jobs already sent to NanoGPT keep running there and are billed; \
             the report lists their ids. Finished outputs are still saved. Press Ctrl-C again to quit now."
        ));
    });
    token
}

/// The token for the downloads after a run. It follows `run` a few seconds
/// later, so that a stop keeps what is quick to save and still ends soon.
pub fn saving_token(run: &CancelToken) -> CancelToken {
    let (run, saving) = (run.clone(), CancelToken::new());
    let token = saving.clone();
    std::thread::spawn(move || {
        while !run.is_cancelled() {
            std::thread::sleep(POLL);
        }
        std::thread::sleep(GRACE);
        saving.cancel_with("the run was stopped before the download was finished");
    });
    token
}
