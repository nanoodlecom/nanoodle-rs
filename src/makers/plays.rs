//! Plays pages that a model wrote, each in a fresh browser context.

use super::loop_page::{Play, Played, Tell};
use crate::chromium::{ClosedBrowser, Given, PageFault};
use crate::stop::{self, Patience};
use crate::{ErrorCode, NanoodleError, Result};
use serde_json::Value;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

/// The errors of a played page name it, and the chat model reads them.
const ADDRESS: &str = "http://game.invalid/";
pub(super) const PLAY_LIMIT: Duration = Duration::from_secs(120);
/// Characters of the files in one page. It goes to Chromium in base64, and in
/// one message, which may have 100 MB at most.
const MOST_FILES: u64 = 78_000_000;

pub(super) struct Plays {
    step: &'static str,
    browser: ClosedBrowser,
    pub limit: Duration,
}

impl Plays {
    /// `size`: the characters of the files in a page.
    pub fn open(step: &'static str, solid: bool, size: u64) -> Result<Self> {
        if size > MOST_FILES {
            return Err(NanoodleError::with_code(ErrorCode::BodyTooLarge, format!(
                "{step}: the wired files are too large to be tried out in a page ({} MB, 55 MB fit). Use a shorter sound, as MP3, or smaller files",
                (size as f64 * 0.75 / 1_048_576.0).ceil()
            )));
        }
        Ok(Plays { step, browser: ClosedBrowser::start(step, solid)?, limit: PLAY_LIMIT })
    }

    /// Play them all, a few at a time, and tell the result of each.
    pub fn play(&self, plays: &[Play], tell: Tell) -> Result<()> {
        let most = std::thread::available_parallelism().map_or(1, |cores| cores.get().saturating_sub(1)).clamp(2, 4);
        let next = AtomicUsize::new(0);
        // Ends the others when the step cannot go on.
        let patience = Patience::new(self.limit * (plays.len() as u32 + 1), NanoodleError::new("the plays took too long"));
        let stop = stop::current().with_patience(patience.clone());
        std::thread::scope(|scope| {
            let (played, results) = channel();
            for _ in 0..most.min(plays.len()) {
                let (played, stop, next) = (played.clone(), stop.clone(), &next);
                scope.spawn(move || {
                    let _current = stop::enter(stop);
                    while let Some((at, play)) = Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|at| Some((at, plays.get(at)?))) {
                        if played.send((at, self.play_one(play))).is_err() {
                            return;
                        }
                    }
                });
            }
            drop(played);
            let told = results.iter().try_for_each(|(at, result)| {
                stop::current().check()?;
                tell(at, result)
            });
            if told.is_err() {
                patience.restart(Duration::ZERO, NanoodleError::new("the step has ended"));
            }
            told
        })
    }

    fn play_one(&self, play: &Play) -> Played {
        let limit = Instant::now() + self.limit;
        let method = Value::from(play.method.as_str());
        // What the page gives stays text, which nobody here reads.
        let expression = format!(
            "window.__kit && location.href === '{ADDRESS}' ? Promise.resolve(window.__kit[{method}](...{})).then(JSON.stringify) : 'loading'", play.args
        );
        let given = Given { address: ADDRESS, text: play.page.clone(), own: false };
        let played = self.browser.open(&given, limit).and_then(|mut page| loop {
            match page.evaluate(&expression, limit)? {
                Value::String(text) if text == "loading" => stop::current().sleep(Duration::from_millis(20)).map_err(PageFault::Broken)?,
                text @ Value::String(_) => return Ok(text),
                _ => return Ok(Value::Null),
            }
        });
        played.map_err(|fault| match fault {
            PageFault::Threw(why) => NanoodleError::new(why),
            PageFault::Silent => NanoodleError::new("the page stopped answering (an endless loop?)"),
            // The code tells the loop page that no repair can be seen any more.
            PageFault::Broken(_) => NanoodleError::with_code(ErrorCode::MediaFailed, format!("{}: Chromium disconnected", self.step)),
        })
    }
}
