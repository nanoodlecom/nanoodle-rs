//! Start a local Chromium and drive it through its loopback DevTools endpoint.

use super::closed::Given;
use super::{failed, Site, TempDir};
use crate::local_media::ffmpeg::{command, Program};
use crate::{json_text, stop, ErrorCode, NanoodleError, Result};
use serde_json::{json, Value};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tungstenite::{client, protocol::WebSocketConfig, Message, WebSocket};

/// Holds the largest picture, 8192 × 8192 pixels, even if its PNG does not
/// get smaller than the pixels.
const MAX_MESSAGE: usize = 360 * 1024 * 1024;
pub(super) const STARTUP_LIMIT: Duration = Duration::from_secs(30);
/// A socket path holds 107 bytes on Linux and 103 on macOS. Allow for
/// "/org.chromium.Chromium.XXXXXX/SingletonSocket".
const MAX_TEMP_PATH: usize = (if cfg!(target_os = "macos") { 103 } else { 107 })
    - "/org.chromium.Chromium.XXXXXX/SingletonSocket".len();
const CLOSE_WAIT: Duration = Duration::from_millis(300);

/// How long to wait until `deadline`, if there is one. It is an error when
/// that has passed, or the step has to stop.
fn remaining(deadline: Option<Instant>) -> io::Result<Duration> {
    let time = deadline.map_or(Duration::MAX, |deadline| deadline.saturating_duration_since(Instant::now()));
    if time.is_zero() || stop::current().check().is_err() {
        return Err(io::Error::from(io::ErrorKind::TimedOut));
    }
    Ok(time)
}

/// A Chromium that does not start is as good as missing.
fn not_started(step: &str, message: impl std::fmt::Display) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::MissingTool, format!("{step}: {message}."))
}

/// Why there was no time left.
fn out_of_time(step: &str, phase: &str) -> NanoodleError {
    let startup = || not_started(step, format!("Chromium startup timed out during {phase}"));
    stop::current().check().err().unwrap_or_else(startup)
}

// Apply the absolute deadline to each socket read/write, including a Chrome
// response split across several TCP packets or WebSocket frames.
struct DeadlineSocket {
    stream: TcpStream,
    /// For starting up. After that only the step's own limits count.
    deadline: Option<Instant>,
}

// A process signal can interrupt a socket operation before it transfers
// any bytes. Retry that operation only, with the original command deadline.
// Resending the entire DevTools command could duplicate a completed write.
// Waiting in short turns lets a cancelled run end while Chrome is silent.
fn socket_io<T>(deadline: Option<Instant>, mut operation: impl FnMut(Duration) -> io::Result<T>) -> io::Result<T> {
    loop {
        match operation(remaining(deadline)?.min(Duration::from_millis(100))) {
            Err(e) if matches!(e.kind(), io::ErrorKind::Interrupted | io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => continue,
            result => return result,
        }
    }
}

impl Read for DeadlineSocket {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        socket_io(self.deadline, |left| {
            self.stream.set_read_timeout(Some(left))?;
            self.stream.read(buf)
        })
    }
}

impl Write for DeadlineSocket {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        socket_io(self.deadline, |left| {
            self.stream.set_write_timeout(Some(left))?;
            self.stream.write(buf)
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

pub(super) struct Cdp {
    step: &'static str,
    socket: WebSocket<DeadlineSocket>,
    id: u64,
    /// The page that this connection opens and gives its text to. No other
    /// request of it is answered.
    pub given: Option<Given>,
}

impl Cdp {
    /// None waits until the step has to stop.
    pub fn set_deadline(&mut self, deadline: Option<Instant>) {
        self.socket.get_mut().deadline = deadline;
    }

    fn check_deadline(&self, method: &str) -> Result<()> {
        remaining(self.socket.get_ref().deadline)
            .map(|_| ())
            .map_err(|_| out_of_time(self.step, method))
    }

    fn transport_error(&self, method: &str, error: tungstenite::Error) -> NanoodleError {
        if remaining(self.socket.get_ref().deadline).is_err()
            || matches!(&error, tungstenite::Error::Io(e)
                if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock))
        {
            out_of_time(self.step, method)
        } else {
            failed(self.step, format!("Chromium connection failed: {error}"))
        }
    }

    /// Send a command and return its number, which its answer has too.
    fn post(&mut self, method: &str, params: Value, session: Option<&str>) -> Result<u64> {
        self.id += 1;
        let mut request = json!({"id": self.id, "method": method, "params": params});
        if let Some(session) = session {
            request["sessionId"] = json!(session);
        }
        self.socket
            .send(Message::text(request.to_string()))
            .map_err(|error| self.transport_error(method, error))?;
        Ok(self.id)
    }

    /// Send a command and wait for its answer. The inner error is what
    /// Chromium says against it.
    pub fn ask(&mut self, method: &str, params: Value, session: Option<&str>) -> Result<std::result::Result<Value, String>> {
        self.check_deadline(method)?;
        let id = self.post(method, params, session)?;
        loop {
            self.check_deadline(method)?;
            let message = self
                .socket
                .read()
                .map_err(|error| self.transport_error(method, error))?;
            let Message::Text(text) = message else {
                continue;
            };
            let mut response = json_text::parse(&text)
                .map_err(|error| failed(self.step, format!("invalid Chromium response: {error}")))?;
            if response["method"] == "Fetch.requestPaused" {
                self.answer_request(&response)?;
            }
            if response["id"].as_u64() != Some(id) {
                continue;
            }
            if let Some(error) = response.pointer("/error/message").and_then(Value::as_str) {
                return Ok(Err(error.to_owned()));
            }
            self.check_deadline(method)?;
            return Ok(Ok(response["result"].take()));
        }
    }

    pub fn send(&mut self, method: &str, params: Value, session: Option<&str>) -> Result<Value> {
        self.ask(method, params, session)?.map_err(|error| failed(self.step, format!("{method}: {error}")))
    }

    /// The page wants to load something. It gets its own text and nothing
    /// else. Nobody waits for what Chromium says to that.
    fn answer_request(&mut self, event: &Value) -> Result<()> {
        let (request, session) = (&event["params"]["requestId"], event["sessionId"].as_str());
        let text = self.given.as_mut().and_then(|given| given.text_for(&event["params"]["request"]["url"]));
        let (method, params) = match text {
            Some(text) => ("Fetch.fulfillRequest", json!({
                "requestId": request, "responseCode": 200, "body": &*text,
                "responseHeaders": [{"name": "Content-Type", "value": "text/html; charset=utf-8"}],
            })),
            None => ("Fetch.failRequest", json!({"requestId": request, "errorReason": "BlockedByClient"})),
        };
        self.post(method, params, session).map(drop)
    }

    fn initial_target(&mut self) -> Result<String> {
        loop {
            let targets = self.send("Target.getTargets", json!({}), None)?;
            let page = targets["targetInfos"].as_array().and_then(|entries| {
                entries
                    .iter()
                    .find(|t| t["type"] == "page" && t["url"] == "about:blank")
            });
            if let Some(id) = page.and_then(|target| target["targetId"].as_str()) {
                return Ok(id.to_string());
            }
            let time = remaining(self.socket.get_ref().deadline)
                .map_err(|_| not_started(self.step, "Chromium did not open its initial page"))?;
            std::thread::sleep(Duration::from_millis(20).min(time));
        }
    }
}

/// A Chromium that takes orders on a port of this computer. It and all it
/// started end when this is dropped.
pub(super) struct Chromium {
    step: &'static str,
    program: Program,
    address: SocketAddr,
    path: String,
    _lifeline: Lifeline,
}

/// The ends of two pipes that a Chromium holds as its files 3 and 4, a second
/// way to be driven. It quits when they are closed. So it stops by itself when
/// this process is killed, because then nobody is left to stop it. Nothing is
/// sent there.
#[cfg(unix)]
type Lifeline = (io::PipeWriter, io::PipeReader);
#[cfg(not(unix))]
type Lifeline = ();

#[cfg(unix)]
fn lifeline(start: &mut Command) -> io::Result<Lifeline> {
    use std::os::fd::AsRawFd;
    let ((orders, ours), (heard, answers)) = (io::pipe()?, io::pipe()?);
    // SAFETY: runs in the new process before the program starts, and only
    // makes system calls. The first two move the ends out of the way of 3 and
    // 4. The copies that the program gets are the only ones that stay open in
    // it.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(start, move || {
            let moved = [orders.as_raw_fd(), answers.as_raw_fd()].map(|file| libc::fcntl(file, libc::F_DUPFD_CLOEXEC, 5));
            for (file, place) in moved.into_iter().zip([3, 4]) {
                if file < 0 || libc::dup2(file, place) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    Ok((ours, heard))
}

#[cfg(not(unix))]
fn lifeline(_: &mut Command) -> io::Result<Lifeline> {
    Ok(())
}

/// A Chromium that was started, and does not take orders yet.
pub(super) struct Launched {
    pub program: Program,
    lifeline: Lifeline,
}

/// Keep the socket beside the profile, or in a short private directory that lives as long as Chromium.
/// Inheriting a long TMPDIR prevents Chromium from starting.
pub(super) fn chromium(exe: &Path, profile: &Path, flags: &[&str]) -> Result<(Command, Option<TempDir>)> {
    let mut profile_arg = std::ffi::OsString::from("--user-data-dir=");
    profile_arg.push(profile);
    let mut start = command(exe);
    let mut sockets = None;
    if let Some(folder) = profile.parent().filter(|_| cfg!(unix)) {
        if folder.as_os_str().len() <= MAX_TEMP_PATH {
            start.env("TMPDIR", folder);
        } else {
            let short = TempDir::new_in(Path::new("/tmp"))?;
            start.env("TMPDIR", short.path(""));
            sockets = Some(short);
        }
    }
    start
        .args(["--headless=new", "--remote-debugging-port=0", "--remote-debugging-address=127.0.0.1", "--no-first-run", "--disable-background-networking"])
        .args(cfg!(unix).then_some("--remote-debugging-pipe"))
        .args(flags)
        .arg(profile_arg)
        .arg("about:blank")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok((start, sockets))
}

impl Chromium {
    pub fn launch(step: &'static str, start: &mut Command) -> Result<Launched> {
        stop::current().check()?;
        let started = lifeline(start).and_then(|lifeline| Ok(Launched { program: Program::start(start)?, lifeline }));
        started.map_err(|error| not_started(step, format!("could not launch Chromium: {error}")))
    }

    /// Wait until this one takes orders.
    pub fn ready(step: &'static str, launched: Launched, profile: &Path, deadline: Option<Instant>) -> Result<Self> {
        let Launched { mut program, lifeline } = launched;
        let active_port = profile.join("DevToolsActivePort");
        loop {
            if let Ok(file) = std::fs::read_to_string(&active_port) {
                let mut lines = file.lines();
                let port = lines
                    .next()
                    .and_then(|line| line.trim().parse::<u16>().ok());
                let path = lines.next().map(str::trim);
                if let (Some(port), Some(path)) = (port, path) {
                    if port != 0
                        && path.strip_prefix("/devtools/browser/").is_some_and(|id| {
                            !id.is_empty()
                                && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                        })
                    {
                        let address = SocketAddr::from(([127, 0, 0, 1], port));
                        return Ok(Chromium { step, program, address, path: path.to_string(), _lifeline: lifeline });
                    }
                }
            }
            if program.has_ended().map_err(|error| failed(step, error))? {
                return Err(not_started(step, "Chromium exited during startup"));
            }
            let time = remaining(deadline).map_err(|_| out_of_time(step, "DevTools endpoint discovery"))?;
            std::thread::sleep(Duration::from_millis(20).min(time));
        }
    }

    /// A connection of its own, for one thread. It keeps the deadline.
    pub fn connect(&self, deadline: Option<Instant>) -> Result<Cdp> {
        let Chromium { step, address, path, .. } = self;
        let time =
            remaining(deadline).map_err(|_| out_of_time(step, "DevTools TCP connection"))?;
        let stream = TcpStream::connect_timeout(address, time.min(STARTUP_LIMIT)).map_err(|error| {
            if error.kind() == io::ErrorKind::TimedOut {
                out_of_time(step, "DevTools TCP connection")
            } else {
                not_started(step, format!("could not reach Chromium: {error}"))
            }
        })?;
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE))
            .max_frame_size(Some(MAX_MESSAGE));
        let (socket, _) = client::client_with_config(
            format!("ws://{address}{path}"),
            DeadlineSocket { stream, deadline },
            Some(config),
        )
        .map_err(|error| {
            if remaining(deadline).is_err() {
                out_of_time(step, "DevTools WebSocket handshake")
            } else {
                not_started(step, format!("could not connect to Chromium: {error}"))
            }
        })?;
        Ok(Cdp { step, socket, id: 0, given: None })
    }
}

/// One of our own pages in a Chromium of its own.
pub(super) struct Browser {
    chromium: Chromium,
    _sockets: Option<TempDir>,
    failure: &'static str,
    cdp: Cdp,
    session: String,
}

impl Browser {
    /// Start it and open the page of `site` at `url`.
    pub(super) fn open(step: &'static str, exe: &Path, profile: &Path, site: &Site, url: &str) -> Result<Self> {
        let deadline = Some(Instant::now() + STARTUP_LIMIT);
        let (mut start, sockets) = chromium(exe, profile, &[
            "--no-sandbox",
            "--incognito",
            "--no-proxy-server",
            // Full Chrome still calls its maker without this.
            "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
            "--disable-dev-shm-usage",
            "--use-angle=swiftshader",
            "--enable-unsafe-swiftshader",
        ])?;
        let chromium = Chromium::ready(step, Chromium::launch(step, &mut start)?, profile, deadline)?;
        let cdp = chromium.connect(deadline)?;
        let mut browser = Self { chromium, _sockets: sockets, failure: site.failure, cdp, session: String::new() };
        let cdp = &mut browser.cdp;
        // A newly created target can belong to Chromium's dormant regular
        // context. Navigate the incognito page started by our command line.
        let target_id = cdp.initial_target()?;
        let attached = cdp.send(
            "Target.attachToTarget",
            json!({"targetId": target_id, "flatten": true}),
            None,
        )?;
        browser.session = attached["sessionId"]
            .as_str()
            .ok_or_else(|| failed(step, "Chromium did not attach to the target"))?
            .into();
        cdp.set_deadline(None);
        // Chromium drops what it loads, also from this computer, when a
        // network comes or goes, such as that of a container.
        let navigation = loop {
            let navigation = browser.command("Page.navigate", json!({"url": url}))?;
            if navigation["errorText"] != "net::ERR_NETWORK_CHANGED" {
                break navigation;
            }
        };
        if navigation["isDownload"] == true {
            return Err(failed(step, "page navigation started an unexpected download"));
        }
        if let Some(error) = navigation["errorText"].as_str() {
            return Err(failed(step, format!("page navigation failed: {error}")));
        }
        browser.wait_for_page(site.api, url)?;
        Ok(browser)
    }

    fn command(&mut self, method: &str, params: Value) -> Result<Value> {
        self.cdp.send(method, params, Some(&self.session))
    }

    /// The value of a JavaScript expression, or the one its promise brings.
    pub(super) fn evaluate(&mut self, expression: &str, await_promise: bool) -> Result<Value> {
        let mut response = self.command(
            "Runtime.evaluate",
            json!({"expression": expression, "returnByValue": true, "awaitPromise": await_promise}),
        )?;
        if let Some(detail) = thrown(&response) {
            return Err(failed(self.chromium.step, format!("{}: {detail}", self.failure)));
        }
        Ok(value_of(&mut response))
    }

    fn wait_for_page(&mut self, api: &str, url: &str) -> Result<()> {
        // Each probe is synchronous, so a probe on the initial about:blank
        // context cannot wait forever or be mistaken for the navigated page.
        let probe = format!(
            "({{url: location.href, loaded: document.readyState === 'complete', initialized: !!window.{api}, ready: !!window.{api}?.ready, error: window.{api}?.error}})"
        );
        loop {
            match self.evaluate(&probe, false) {
                Ok(state) if state["url"].as_str() == Some(url) => {
                    if let Some(error) = state["error"].as_str() {
                        return Err(failed(self.chromium.step, format!("{}: {error}", self.failure)));
                    }
                    if state["loaded"] == true && state["initialized"] == false {
                        return Err(failed(self.chromium.step, "the page did not start"));
                    }
                    if state["loaded"] == true && state["ready"] == true {
                        return Ok(());
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    if !is_between_pages(&error.message) {
                        return Err(error);
                    }
                }
            }
            stop::current().sleep(Duration::from_millis(30))?;
        }
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let limit = Instant::now() + CLOSE_WAIT;
        self.cdp.set_deadline(Some(limit));
        let _ = self
            .cdp
            .socket
            .send(Message::text(r#"{"id":0,"method":"Browser.close"}"#));
        while matches!(self.chromium.program.has_ended(), Ok(false)) && Instant::now() < limit {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// What a script threw, as Chromium describes it.
pub(super) fn thrown(response: &Value) -> Option<&str> {
    let error = response.get("exceptionDetails")?;
    let description = error.pointer("/exception/description").and_then(Value::as_str).filter(|text| !text.is_empty());
    Some(description.or_else(|| error["text"].as_str()).unwrap_or("unknown error"))
}

/// What a script gave. A value that is not there is null.
pub(super) fn value_of(response: &mut Value) -> Value {
    response.pointer_mut("/result/value").map(Value::take).unwrap_or_default()
}

/// Does this error only say that one page has gone and the next is not there
/// yet?
pub(super) fn is_between_pages(message: &str) -> bool {
    let text = message.to_ascii_lowercase();
    ["execution context was destroyed", "cannot find context", "cannot find default execution context"].iter().any(|said| text.contains(said))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stop::Patience;
    use std::net::TcpListener;
    use tungstenite::protocol::Role;

    #[test]
    fn interrupted_socket_operations_keep_the_deadline_and_stop_on_other_errors() {
        let deadline = Some(Instant::now() + Duration::from_secs(10));
        let mut attempts = 0;
        let transferred = socket_io(deadline, |_| {
            attempts += 1;
            if attempts == 1 {
                return Err(io::ErrorKind::Interrupted.into());
            }
            Ok(7)
        });
        assert_eq!(transferred.unwrap(), 7);
        assert_eq!(attempts, 2);
        let reset = socket_io::<()>(deadline, |_| {
            attempts += 1;
            Err(io::ErrorKind::ConnectionReset.into())
        });
        assert_eq!(reset.unwrap_err().kind(), io::ErrorKind::ConnectionReset);
        assert_eq!(attempts, 3);
        let expired = socket_io::<()>(Some(Instant::now()), |_| panic!("past deadline"));
        assert_eq!(expired.unwrap_err().kind(), io::ErrorKind::TimedOut);
    }

    /// It says where it listens, and nothing listens there.
    #[cfg(unix)]
    #[test]
    fn a_chromium_that_cannot_be_reached_is_as_good_as_missing() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let profile = std::env::temp_dir().join(format!("nanoodle-unreachable-{}", std::process::id()));
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(profile.join("DevToolsActivePort"), format!("{port}\n/devtools/browser/abc\n")).unwrap();
        let deadline = Some(Instant::now() + STARTUP_LIMIT);
        let program = Chromium::launch("render3d", command(Path::new("sleep")).arg("20")).unwrap();
        let connected = Chromium::ready("render3d", program, &profile, deadline).and_then(|chromium| chromium.connect(deadline).map(drop));
        std::fs::remove_dir_all(&profile).unwrap();
        let error = connected.unwrap_err();
        assert_eq!(error.code, Some(crate::ErrorCode::MissingTool), "{error}");
        assert!(error.message.contains("could not reach Chromium"), "{error}");
    }

    /// A program that does what a killed one cannot: it closes the pipes.
    #[cfg(unix)]
    #[test]
    fn chromium_ends_by_itself_when_nobody_holds_its_pipes() {
        let Some(exe) = crate::chromium::find_chromium() else { return };
        let folder = crate::local_media::TempDir::new().unwrap();
        let profile = folder.path("chrome-profile");
        let (mut start, _sockets) = chromium(&exe, &profile, &["--no-sandbox"]).unwrap();
        let limit = Instant::now() + 10 * STARTUP_LIMIT;
        let started = Chromium::ready("test", Chromium::launch("test", &mut start).unwrap(), &profile, Some(limit)).unwrap();
        let Chromium { mut program, _lifeline, .. } = started;
        assert!(!program.has_ended().unwrap());
        drop(_lifeline);
        while !program.has_ended().unwrap() {
            assert!(Instant::now() < limit, "it still runs");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// A stand-in for Chromium, which drops the first page that it loads.
    #[cfg(unix)]
    #[test]
    fn a_page_that_chromium_drops_because_a_network_came_or_went_is_opened_again() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let folder = crate::local_media::TempDir::new().unwrap();
        std::fs::write(folder.path("DevToolsActivePort"), format!("{}\n/devtools/browser/abc\n", listener.local_addr().unwrap().port())).unwrap();
        let chromium = std::thread::spawn(move || {
            let mut socket = tungstenite::accept(listener.accept().unwrap().0).unwrap();
            let mut opened = 0;
            while let Ok(message) = socket.read() {
                let Message::Text(text) = message else { continue };
                let asked: Value = serde_json::from_str(&text).unwrap();
                let result = match asked["method"].as_str().unwrap() {
                    "Target.getTargets" => json!({"targetInfos": [{"type": "page", "url": "about:blank", "targetId": "t"}]}),
                    "Target.attachToTarget" => json!({"sessionId": "s"}),
                    "Page.navigate" => {
                        opened += 1;
                        if opened == 1 { json!({"errorText": "net::ERR_NETWORK_CHANGED"}) } else { json!({}) }
                    }
                    "Runtime.evaluate" => json!({"result": {"value": {"url": "u", "loaded": true, "initialized": true, "ready": true}}}),
                    _ => break,
                };
                socket.send(Message::text(json!({"id": asked["id"], "result": result}).to_string())).unwrap();
            }
            opened
        });
        let site = Site { assets: &[], page: "", api: "api", failure: "" };
        drop(Browser::open("test", Path::new("true"), &folder.path(""), &site, "u").unwrap());
        assert_eq!(chromium.join().unwrap(), 2);
    }

    #[test]
    fn stalled_cdp_commands_report_the_deadline_in_use() {
        let limit = Duration::from_millis(40);
        for (method, starting, expected) in [
            (
                "Target.getTargets",
                true,
                "render3d: Chromium startup timed out during Target.getTargets.",
            ),
            (
                "Target.attachToTarget",
                true,
                "render3d: Chromium startup timed out during Target.attachToTarget.",
            ),
            ("Runtime.evaluate", false, "render3d exceeded the two-minute limit"),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (_unresponsive_peer, _) = listener.accept().unwrap();
            let deadline = starting.then(|| Instant::now() + limit);
            let socket = WebSocket::from_raw_socket(DeadlineSocket { stream, deadline }, Role::Client, None);
            let mut cdp = Cdp { step: "render3d", socket, id: 0, given: None };
            let patience = Patience::new(if starting { limit * 100 } else { limit }, NanoodleError::new("render3d exceeded the two-minute limit"));
            let _current = stop::enter(stop::Stop::default().with_patience(patience));
            let error = cdp.send(method, json!({}), None).unwrap_err();
            assert_eq!(error.message, expected);
        }
    }
}
