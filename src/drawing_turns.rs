//! Without a graphics chip Chromium draws on the processor, and one drawing
//! keeps every core busy for up to a minute. Several at once only share the
//! cores, until all of them are over their time limit. So they take turns,
//! those of all runs in this process, in the order in which they were asked
//! for.

use crate::{stop, Result};
use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// The drawings that are made or wait, each by its number. The first one has
/// its turn.
struct Line {
    waiting: VecDeque<u64>,
    next: u64,
}

static LINE: Mutex<Line> = Mutex::new(Line { waiting: VecDeque::new(), next: 0 });

fn line() -> MutexGuard<'static, Line> {
    LINE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The place of a drawing in the line. Its turn is over when this is dropped,
/// and so is its wait: then the next one moves up.
pub(crate) struct Turn(u64);

impl Drop for Turn {
    fn drop(&mut self) {
        line().waiting.retain(|number| *number != self.0);
    }
}

/// Wait until the drawings before this one have ended. Fails when the step has
/// to stop first.
pub(crate) fn wait() -> Result<Turn> {
    let turn = {
        let mut line = line();
        let number = line.next;
        line.next += 1;
        line.waiting.push_back(number);
        Turn(number)
    };
    let stop = stop::current();
    stop.check()?;
    while line().waiting.front() != Some(&turn.0) {
        stop.sleep(Duration::from_millis(5))?;
    }
    Ok(turn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stop::{CancelToken, Deadline, Stop};
    use crate::ErrorCode;
    use std::sync::mpsc::channel;

    /// Those of all tests in this process stand in the same line.
    #[test]
    fn drawings_take_turns_and_one_that_is_stopped_leaves_the_line() {
        let first = wait().unwrap();
        let (say, said) = channel();
        let token = CancelToken::new();
        std::thread::scope(|scope| {
            let join = |name: &'static str, stop: Stop| {
                let (length, say) = (line().waiting.len(), say.clone());
                scope.spawn(move || {
                    let _current = stop::enter(stop);
                    let turn = wait();
                    say.send((name, turn.as_ref().err().and_then(|error| error.code))).unwrap();
                });
                while line().waiting.len() == length {
                    std::thread::yield_now();
                }
            };
            join("stopped", Stop::new(token.clone(), None));
            join("late", Stop::default().with_step_limit(Deadline::after(Duration::from_millis(500), "node")));
            join("second", Stop::default());
            join("third", Stop::default());
            token.cancel();
            assert_eq!(said.recv().unwrap(), ("stopped", Some(ErrorCode::Cancelled)));
            assert_eq!(said.recv().unwrap(), ("late", Some(ErrorCode::Timeout)));
            assert!(said.recv_timeout(Duration::from_millis(50)).is_err(), "nothing starts beside a drawing");
            drop(first);
            assert_eq!([said.recv().unwrap(), said.recv().unwrap()], [("second", None), ("third", None)]);
        });
    }
}
