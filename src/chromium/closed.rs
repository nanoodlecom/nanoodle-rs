//! Pages that reach nothing: no network, no file and not their own browser.
//! For the pages that a model wrote, and for the loop page, which reads what
//! models wrote. The rules are in `src/page-assets/makers/README.md`.

use super::cdp::{chromium, is_between_pages, thrown, value_of, Cdp, Chromium, STARTUP_LIMIT};
use super::{failed, find_chromium, no_chromium_error};
use crate::local_media::ffmpeg::keep_tail;
use crate::local_media::TempDir;
use crate::stop;
use crate::{ErrorCode, NanoodleError, Result};
use serde_json::{json, Value};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Request interception does not see popups, WebSockets and WebRTC. The
/// headless shell knows the other name of the last flag.
const NO_WAY_OUT: [&str; 4] = [
    "--mute-audio",
    "--host-resolver-rules=MAP * ~NOTFOUND",
    "--webrtc-ip-handling-policy=disable_non_proxied_udp",
    "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
];
/// Drawing in 3D on the processor, which Chromium does not offer by itself.
const SOLID: [&str; 2] = ["--use-angle=swiftshader", "--enable-unsafe-swiftshader"];
const FLAT: [&str; 1] = ["--disable-gpu"];

/// A page and its text. It gets that at an address that leads nowhere.
#[derive(Clone)]
pub(crate) struct Given {
    pub address: &'static str,
    /// In base64.
    pub text: Arc<str>,
    /// This is our own page. It gets its text once, and its rule against
    /// `eval` also counts for what we evaluate in it.
    pub own: bool,
}

impl Given {
    pub(super) fn text_for(&mut self, url: &Value) -> Option<Arc<str>> {
        let text = Some(self.text.clone()).filter(|_| url == self.address);
        if self.own {
            self.address = "";
        }
        text
    }
}

/// A Chromium for such pages, with its sandbox. It ends when this is dropped.
pub(crate) struct ClosedBrowser {
    step: &'static str,
    chromium: Chromium,
    /// Gone after the program.
    _folder: TempDir,
}

/// One page, in a browser context of its own that ends with it.
pub(crate) struct ClosedPage {
    cdp: Cdp,
    session: String,
    own: bool,
}

/// Why a page gave no value.
#[derive(Debug)]
pub(crate) enum PageFault {
    /// Its script threw, or Chromium said why there is no value.
    Threw(String),
    /// Its time was up.
    Silent,
    /// Everything else, a stop included.
    Broken(NanoodleError),
}

impl ClosedBrowser {
    /// `solid`: its pages draw in 3D.
    pub fn start(step: &'static str, solid: bool) -> Result<Self> {
        let exe = find_chromium().ok_or_else(|| {
            let error = no_chromium_error();
            NanoodleError { message: error.message.replacen("this step", step, 1), ..error }
        })?;
        let folder = TempDir::new()?;
        let profile = folder.path("chrome-profile");
        let unlocked = std::env::var_os("NANOODLE_CHROME_NO_SANDBOX").is_some_and(|value| value == "1");
        let mut flags = NO_WAY_OUT.to_vec();
        flags.extend(if solid { &SOLID[..] } else { &FLAT });
        flags.extend(unlocked.then_some("--no-sandbox"));
        let mut start = chromium(&exe, &profile, &flags);
        for (name, _) in std::env::vars_os().filter(|(name, _)| is_secret(&name.to_string_lossy())) {
            start.env_remove(name);
        }
        let mut program = Chromium::launch(step, start.stderr(Stdio::piped()))?;
        let said = keep_tail(program.child.stderr.take().expect("piped"));
        let chromium = Chromium::ready(step, program, &profile, Some(Instant::now() + STARTUP_LIMIT)).map_err(|error| {
            // It has ended by now, and with it what it had to say. A program
            // that got away from it could still hold the pipe.
            let since = Instant::now();
            while !said.is_finished() && since.elapsed() < Duration::from_secs(1) {
                std::thread::sleep(Duration::from_millis(5));
            }
            let said = if said.is_finished() { said.join().unwrap_or_default() } else { Vec::new() };
            if stop::current().check().is_err() || !String::from_utf8_lossy(&said).to_ascii_lowercase().contains("sandbox") {
                return error;
            }
            NanoodleError::with_code(ErrorCode::MissingTool, format!(
                "{step}: Chromium could not start its sandbox on this computer. The page is code that a model wrote, so it is not run without one. \
                 Allow unprivileged user namespaces, or set NANOODLE_CHROME_NO_SANDBOX=1 if this already runs in a container of its own."
            ))
        })?;
        Ok(ClosedBrowser { step, chromium, _folder: folder })
    }

    /// Open a page in a window of 1100 × 700. Any thread can.
    pub fn open(&self, given: &Given, limit: Instant) -> std::result::Result<ClosedPage, PageFault> {
        let opened = || {
            let mut cdp = self.chromium.connect(Some(limit))?;
            let mut made = |method: &str, params: Value, id: &str| -> Result<String> {
                let made = cdp.send(method, params, None)?;
                made[id].as_str().map(str::to_owned).ok_or_else(|| failed(self.step, format!("{method}: no {id}")))
            };
            // It ends with this connection, also while its page hangs.
            let context = made("Target.createBrowserContext", json!({"disposeOnDetach": true}), "browserContextId")?;
            let window = json!({"url": "about:blank", "browserContextId": context, "width": 1100, "height": 700});
            let target = made("Target.createTarget", window, "targetId")?;
            let session = made("Target.attachToTarget", json!({"targetId": target, "flatten": true}), "sessionId")?;
            cdp.given = Some(given.clone());
            cdp.send("Fetch.enable", json!({}), Some(&session))?;
            cdp.send("Page.navigate", json!({"url": given.address}), Some(&session))?;
            Ok(ClosedPage { cdp, session, own: given.own })
        };
        opened().map_err(|error| PageFault::of(error, limit))
    }
}

impl ClosedPage {
    /// The value of an expression, or the one that its promise brings.
    pub fn evaluate(&mut self, expression: &str, limit: Instant) -> std::result::Result<Value, PageFault> {
        self.cdp.set_deadline(Some(limit));
        let mut params = json!({"expression": expression, "awaitPromise": true, "returnByValue": true});
        if self.own {
            params["allowUnsafeEvalBlockedByCSP"] = false.into();
        }
        let answer = self.cdp.ask("Runtime.evaluate", params, Some(&self.session)).map_err(|error| PageFault::of(error, limit))?;
        let mut response = answer.map_err(PageFault::Threw)?;
        match thrown(&response) {
            Some(detail) => Err(PageFault::Threw(detail.into())),
            None => Ok(value_of(&mut response)),
        }
    }

    /// Wait until this expression is true.
    pub fn wait_until(&mut self, expression: &str, limit: Instant) -> std::result::Result<(), PageFault> {
        loop {
            match self.evaluate(expression, limit) {
                Ok(Value::Bool(true)) => return Ok(()),
                Err(PageFault::Threw(message)) if !is_between_pages(&message) => return Err(PageFault::Threw(message)),
                Err(fault @ (PageFault::Silent | PageFault::Broken(_))) => return Err(fault),
                _ => stop::current().sleep(Duration::from_millis(20)).map_err(PageFault::Broken)?,
            }
        }
    }
}

impl PageFault {
    fn of(error: NanoodleError, limit: Instant) -> Self {
        match stop::current().check() {
            Err(reason) => PageFault::Broken(reason),
            Ok(()) if Instant::now() >= limit => PageFault::Silent,
            Ok(()) => PageFault::Broken(error),
        }
    }
}

/// Could this variable hold a key? A page that a model wrote gets none.
fn is_secret(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["key", "token", "secret", "passw", "credential"].iter().any(|word| name.contains(word))
}
