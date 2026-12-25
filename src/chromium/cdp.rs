//! Drive one local Chromium process through its loopback DevTools endpoint.

use super::{failed, out_of_time, Site};
use crate::local_media::ffmpeg::{command, Program};
use crate::{NanoodleError, Result};
use serde_json::{json, Value};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};
use tungstenite::{client, protocol::WebSocketConfig, Message, WebSocket};

/// Holds the largest picture, 8192 × 8192 pixels, even if its PNG does not
/// get smaller than the pixels.
const MAX_MESSAGE: usize = 360 * 1024 * 1024;
const STARTUP_LIMIT: Duration = Duration::from_secs(30);
/// A socket path holds 107 bytes, and Chromium adds up to 45 to its folder:
/// "/org.chromium.Chromium.XXXXXX/SingletonSocket".
const MAX_TEMP_PATH: usize = 62;
const CLOSE_WAIT: Duration = Duration::from_millis(300);

fn remaining(deadline: Instant) -> io::Result<Duration> {
    let time = deadline.saturating_duration_since(Instant::now());
    if time.is_zero() || crate::stop::current().check().is_err() {
        return Err(io::Error::from(io::ErrorKind::TimedOut));
    }
    Ok(time)
}

fn startup_timeout(step: &str, phase: &str) -> NanoodleError {
    failed(step, format!("Chromium startup timed out during {phase}"))
}

// Apply the absolute deadline to each socket read/write, including a Chrome
// response split across several TCP packets or WebSocket frames.
struct DeadlineSocket {
    stream: TcpStream,
    deadline: Instant,
}

// A process signal can interrupt a socket operation before it transfers
// any bytes. Retry that operation only, with the original command deadline.
// Resending the entire DevTools command could duplicate a completed write.
// Waiting in short turns lets a cancelled run end while Chrome is silent.
fn socket_io<T>(deadline: Instant, mut operation: impl FnMut(Duration) -> io::Result<T>) -> io::Result<T> {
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

struct Cdp {
    step: &'static str,
    socket: WebSocket<DeadlineSocket>,
    id: u64,
    startup_limited: bool,
}

impl Cdp {
    fn timeout(&self, method: &str) -> NanoodleError {
        if self.startup_limited {
            startup_timeout(self.step, method)
        } else {
            out_of_time(self.step)
        }
    }

    fn check_deadline(&self, method: &str) -> Result<()> {
        remaining(self.socket.get_ref().deadline)
            .map(|_| ())
            .map_err(|_| self.timeout(method))
    }

    fn transport_error(&self, method: &str, error: tungstenite::Error) -> NanoodleError {
        if Instant::now() >= self.socket.get_ref().deadline
            || matches!(&error, tungstenite::Error::Io(e)
                if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock))
        {
            self.timeout(method)
        } else {
            failed(self.step, format!("Chromium connection failed: {error}"))
        }
    }

    fn send(&mut self, method: &str, params: Value, session: Option<&str>) -> Result<Value> {
        self.check_deadline(method)?;
        self.id += 1;
        let mut request = json!({"id": self.id, "method": method, "params": params});
        if let Some(session) = session {
            request["sessionId"] = json!(session);
        }
        self.socket
            .send(Message::text(request.to_string()))
            .map_err(|error| self.transport_error(method, error))?;
        loop {
            self.check_deadline(method)?;
            let message = self
                .socket
                .read()
                .map_err(|error| self.transport_error(method, error))?;
            let Message::Text(text) = message else {
                continue;
            };
            let mut response: Value = serde_json::from_str(&text)
                .map_err(|error| failed(self.step, format!("invalid Chromium response: {error}")))?;
            if response["id"].as_u64() != Some(self.id) {
                continue;
            }
            if let Some(error) = response.pointer("/error/message").and_then(Value::as_str) {
                return Err(failed(self.step, format!("{method}: {error}")));
            }
            self.check_deadline(method)?;
            return Ok(response["result"].take());
        }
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
                .map_err(|_| failed(self.step, "Chromium did not open its initial page"))?;
            std::thread::sleep(Duration::from_millis(20).min(time));
        }
    }
}

pub(super) struct Browser {
    step: &'static str,
    program: Program,
    failure: &'static str,
    cdp: Option<Cdp>,
    session: String,
}

impl Browser {
    /// Start it and open the page of `site` at `url`.
    pub(super) fn open(step: &'static str, exe: &Path, profile: &Path, site: &Site, url: &str, deadline: Instant) -> Result<Self> {
        remaining(deadline).map_err(|_| out_of_time(step))?;
        let startup_deadline = deadline.min(Instant::now() + STARTUP_LIMIT);
        let startup_limited = startup_deadline < deadline;
        let connect_timeout = |phase| {
            if startup_limited {
                startup_timeout(step, phase)
            } else {
                out_of_time(step)
            }
        };
        let mut profile_arg = std::ffi::OsString::from("--user-data-dir=");
        profile_arg.push(profile);
        let mut start = command(exe);
        // Chromium makes folders of its own, and leaves them when it is
        // killed. Beside the profile they go with it. On Linux only: its
        // socket in there needs a short path.
        if let Some(folder) = profile.parent().filter(|folder| cfg!(target_os = "linux") && folder.as_os_str().len() <= MAX_TEMP_PATH) {
            start.env("TMPDIR", folder);
        }
        start
            .args([
                "--headless=new",
                "--remote-debugging-port=0",
                "--remote-debugging-address=127.0.0.1",
                "--no-sandbox",
                "--incognito",
                "--no-first-run",
                "--no-proxy-server",
                "--disable-background-networking",
                // Full Chrome still calls its maker without this.
                "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
                "--disable-dev-shm-usage",
                "--use-angle=swiftshader",
                "--enable-unsafe-swiftshader",
            ])
            .arg(profile_arg)
            .arg("about:blank")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let program = Program::start(&mut start)
            .map_err(|error| failed(step, format!("could not launch Chromium: {error}")))?;
        let mut browser = Self {
            step,
            program,
            failure: site.failure,
            cdp: None,
            session: String::new(),
        };
        let (address, path) = browser.endpoint(profile, startup_deadline, deadline)?;
        let time =
            remaining(startup_deadline).map_err(|_| connect_timeout("DevTools TCP connection"))?;
        let stream = TcpStream::connect_timeout(&address, time).map_err(|error| {
            if error.kind() == io::ErrorKind::TimedOut {
                connect_timeout("DevTools TCP connection")
            } else {
                failed(step, format!("could not reach Chromium: {error}"))
            }
        })?;
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE))
            .max_frame_size(Some(MAX_MESSAGE));
        let (socket, _) = client::client_with_config(
            format!("ws://{address}{path}"),
            DeadlineSocket {
                stream,
                deadline: startup_deadline,
            },
            Some(config),
        )
        .map_err(|error| {
            if Instant::now() >= startup_deadline {
                connect_timeout("DevTools WebSocket handshake")
            } else {
                failed(step, format!("could not connect to Chromium: {error}"))
            }
        })?;
        browser.cdp = Some(Cdp {
            step,
            socket,
            id: 0,
            startup_limited,
        });
        let cdp = browser.cdp.as_mut().expect("Chromium connected");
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
        cdp.socket.get_mut().deadline = deadline;
        cdp.startup_limited = false;
        let navigation = browser.command("Page.navigate", json!({"url": url}))?;
        if navigation["isDownload"] == true {
            return Err(failed(step, "page navigation started an unexpected download"));
        }
        if let Some(error) = navigation["errorText"].as_str() {
            return Err(failed(step, format!("page navigation failed: {error}")));
        }
        browser.wait_for_page(site.api, url, deadline)?;
        Ok(browser)
    }

    fn endpoint(
        &mut self,
        profile: &Path,
        startup_deadline: Instant,
        deadline: Instant,
    ) -> Result<(SocketAddr, String)> {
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
                        return Ok((SocketAddr::from(([127, 0, 0, 1], port)), path.to_string()));
                    }
                }
            }
            if self
                .program
                .has_ended()
                .map_err(|error| failed(self.step, error))?
            {
                return Err(failed(self.step, "Chromium exited during startup"));
            }
            let time = remaining(startup_deadline).map_err(|_| {
                if Instant::now() >= deadline {
                    out_of_time(self.step)
                } else {
                    startup_timeout(self.step, "DevTools endpoint discovery")
                }
            })?;
            std::thread::sleep(Duration::from_millis(20).min(time));
        }
    }

    fn command(&mut self, method: &str, params: Value) -> Result<Value> {
        self.cdp
            .as_mut()
            .expect("Chromium connected")
            .send(method, params, Some(&self.session))
    }

    /// The value of a JavaScript expression, or the one its promise brings.
    pub(super) fn evaluate(&mut self, expression: &str, await_promise: bool) -> Result<Value> {
        let mut response = self.command(
            "Runtime.evaluate",
            json!({"expression": expression, "returnByValue": true, "awaitPromise": await_promise}),
        )?;
        if let Some(error) = response.get("exceptionDetails") {
            let detail = error
                .pointer("/exception/description")
                .and_then(Value::as_str)
                .or_else(|| error["text"].as_str())
                .unwrap_or("unknown error");
            return Err(failed(self.step, format!("{}: {detail}", self.failure)));
        }
        Ok(response
            .pointer_mut("/result/value")
            .map(Value::take)
            .unwrap_or(Value::Null))
    }

    fn wait_for_page(&mut self, api: &str, url: &str, deadline: Instant) -> Result<()> {
        // Each probe is synchronous, so a probe on the initial about:blank
        // context cannot wait forever or be mistaken for the navigated page.
        let probe = format!(
            "({{url: location.href, loaded: document.readyState === 'complete', initialized: !!window.{api}, ready: !!window.{api}?.ready, error: window.{api}?.error}})"
        );
        loop {
            match self.evaluate(&probe, false) {
                Ok(state) if state["url"].as_str() == Some(url) => {
                    if let Some(error) = state["error"].as_str() {
                        return Err(failed(self.step, format!("{}: {error}", self.failure)));
                    }
                    if state["loaded"] == true && state["initialized"] == false {
                        return Err(failed(self.step, "the page did not start"));
                    }
                    if state["loaded"] == true && state["ready"] == true {
                        return Ok(());
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    let text = error.message.to_ascii_lowercase();
                    if !text.contains("execution context was destroyed")
                        && !text.contains("cannot find context")
                        && !text.contains("cannot find default execution context")
                    {
                        return Err(error);
                    }
                }
            }
            let time = remaining(deadline).map_err(|_| out_of_time(self.step))?;
            std::thread::sleep(Duration::from_millis(30).min(time));
        }
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        if let Some(cdp) = &mut self.cdp {
            let limit = Instant::now() + CLOSE_WAIT;
            cdp.socket.get_mut().deadline = limit;
            let _ = cdp
                .socket
                .send(Message::text(r#"{"id":0,"method":"Browser.close"}"#));
            while matches!(self.program.has_ended(), Ok(false)) && Instant::now() < limit {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        // Helpers can outlive it.
        let _ = self.program.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use tungstenite::protocol::Role;

    #[test]
    fn interrupted_socket_operations_keep_the_deadline_and_stop_on_other_errors() {
        let deadline = Instant::now() + Duration::from_secs(10);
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
        let expired = socket_io::<()>(Instant::now(), |_| panic!("past deadline"));
        assert_eq!(expired.unwrap_err().kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn stalled_cdp_commands_report_the_deadline_in_use() {
        for (method, startup_limited, expected) in [
            (
                "Target.getTargets",
                true,
                "render3d: Chromium startup timed out during Target.getTargets",
            ),
            (
                "Target.attachToTarget",
                true,
                "render3d: Chromium startup timed out during Target.attachToTarget",
            ),
            ("Runtime.evaluate", false, "render3d exceeded the two-minute limit"),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (_unresponsive_peer, _) = listener.accept().unwrap();
            let socket = WebSocket::from_raw_socket(
                DeadlineSocket {
                    stream,
                    deadline: Instant::now() + Duration::from_millis(40),
                },
                Role::Client,
                None,
            );
            let mut cdp = Cdp {
                step: "render3d",
                socket,
                id: 0,
                startup_limited,
            };
            let error = cdp.send(method, json!({}), None).unwrap_err();
            assert_eq!(error.message, expected);
        }
    }
}
