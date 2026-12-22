//! Ctrl-C and SIGTERM stop the run instead of killing the process: a job
//! NanoGPT already accepted keeps running and billing there, so its id has to
//! reach the report, and finished outputs were paid for.

use nanoodle::CancelToken;
use signal_hook::consts::{SIGINT, SIGTERM};
use signal_hook::flag;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// The exit code of a run that was stopped.
pub const EXIT: u8 = 130;
const POLL: Duration = Duration::from_millis(10);

/// A token that a signal cancels. A second signal ends the process at once.
pub fn cancel_token() -> CancelToken {
    let token = CancelToken::new();
    let (stopping, signal) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
    for number in [SIGINT, SIGTERM] {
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
                number => break if number == SIGINT as usize { "SIGINT" } else { "SIGTERM" },
            }
        };
        eprintln!(
            "{name}: stopping the run. Jobs already sent to NanoGPT keep running there and are billed; \
             the report lists their ids. Press Ctrl-C again to quit now."
        );
        watched.cancel_with(format!("run cancelled ({name})"));
    });
    token
}
