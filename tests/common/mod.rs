//! A provider on this machine, for tests that run whole workflows.
#![allow(dead_code)] // Each test file uses its own part of this.

use nanoodle::{Ctx, Workflow};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The command line program, unable to spend: it knows no key, and the
/// address it falls back to answers nothing. A test that forgets
/// `--base-url` must not reach NanoGPT with the developer's own key.
pub fn cli() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_nanoodle-rs"));
    command.env_remove("NANOGPT_API_KEY").env("NANOGPT_BASE_URL", "http://127.0.0.1:9");
    command
}

pub fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|folder| folder.join(name)).find(|file| file.is_file())
}

pub fn chromium() -> Option<PathBuf> {
    std::env::var_os("NANOODLE_CHROME").map(PathBuf::from).or_else(|| on_path("chromium"))
}

/// A request as it arrived.
#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    pub path: String,
    /// Names in lowercase.
    pub headers: Vec<(String, String)>,
    pub raw: Vec<u8>,
    /// Null when `raw` is not JSON.
    pub body: Value,
    /// Which connection it came on, counted from 0.
    pub connection: usize,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(header, _)| header == name).map(|(_, value)| value.as_str())
    }

    /// `"GET /path"`
    pub fn route(&self) -> String {
        format!("{} {}", self.method, self.path)
    }
}

pub struct Reply {
    pub status: u16,
    pub body: Value,
    pub delay: Duration,
    /// A Content-Type here replaces the JSON one.
    pub headers: Vec<(&'static str, String)>,
    /// Sent in place of `body`.
    pub raw: Option<Vec<u8>>,
    /// Hang up without an answer.
    pub drop: bool,
    /// Answer more requests on the same connection.
    pub keep_alive: bool,
}

impl Default for Reply {
    fn default() -> Self {
        Reply { status: 200, body: Value::Null, delay: Duration::ZERO, headers: Vec::new(), raw: None, drop: false, keep_alive: false }
    }
}

impl From<Value> for Reply {
    fn from(body: Value) -> Self {
        Reply { body, ..Reply::default() }
    }
}

impl Reply {
    pub fn status(status: u16) -> Self {
        Reply { status, ..Reply::default() }
    }

    pub fn file(mime: &str, bytes: impl Into<Vec<u8>>) -> Self {
        Reply { raw: Some(bytes.into()), ..Reply::default() }.header("Content-Type", mime)
    }

    pub fn redirect(status: u16, to: impl Into<String>) -> Self {
        Reply::status(status).header("Location", to)
    }

    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }
}

/// Answers every request with what `answer` returns, each on its own thread.
pub struct Provider {
    pub url: String,
    requests: Arc<Mutex<Vec<Request>>>,
}

impl Provider {
    pub fn start<R: Into<Reply>>(answer: impl Fn(&Request) -> R + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (seen, answer) = (requests.clone(), Arc::new(answer));
        std::thread::spawn(move || {
            for (connection, stream) in listener.incoming().flatten().enumerate() {
                let (seen, answer) = (seen.clone(), answer.clone());
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream);
                    while serve(&mut reader, connection, &seen, &*answer) {}
                });
            }
        });
        Provider { url, requests }
    }

    /// The model's name comes back as the text, at a price of 0.01.
    pub fn echo() -> Self {
        Provider::start(|request| chat(request.body["model"].as_str().unwrap_or_default(), 0.01))
    }

    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }

    /// `"GET /path"` of each request, in order.
    pub fn routes(&self) -> Vec<String> {
        self.requests().iter().map(Request::route).collect()
    }

    /// A client that asks about jobs without real pauses.
    pub fn ctx(&self) -> Ctx {
        let mut ctx = Ctx::new(&self.url, "test-key");
        ctx.polling.video_interval = Duration::from_millis(2);
        ctx.polling.audio_interval = Duration::from_millis(2);
        ctx
    }

    /// The graph, ready to run against this provider.
    pub fn workflow(&self, graph: Value) -> Workflow {
        Workflow::from_json(&graph.to_string()).unwrap().with_ctx(self.ctx())
    }
}

/// Answer one request. False when the connection is done.
fn serve<R: Into<Reply>>(reader: &mut BufReader<TcpStream>, connection: usize, seen: &Mutex<Vec<Request>>, answer: &dyn Fn(&Request) -> R) -> bool {
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return false;
    }
    let mut words = line.split_whitespace().map(str::to_owned);
    let (method, path) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
    let mut headers = Vec::new();
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).unwrap_or(0) == 0 || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
        }
    }
    let length = headers.iter().find(|(name, _)| name == "content-length").map_or(0, |(_, length)| length.parse().unwrap());
    let mut raw = vec![0; length];
    reader.read_exact(&mut raw).unwrap();
    let request = Request { method, path, headers, body: serde_json::from_slice(&raw).unwrap_or_default(), raw, connection };
    seen.lock().unwrap().push(request.clone());
    let reply: Reply = answer(&request).into();
    std::thread::sleep(reply.delay);
    if reply.drop {
        return false;
    }
    let body = reply.raw.unwrap_or_else(|| reply.body.to_string().into_bytes());
    let mut head = format!("HTTP/1.1 {} X\r\nContent-Length: {}\r\n", reply.status, body.len());
    if !reply.headers.iter().any(|(name, _)| *name == "Content-Type") {
        head.push_str("Content-Type: application/json\r\n");
    }
    for (name, value) in &reply.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str(if reply.keep_alive { "\r\n" } else { "Connection: close\r\n\r\n" });
    // The run may have given up on the answer.
    let stream = reader.get_mut();
    stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(&body)).is_ok() && reply.keep_alive
}

pub fn chat(text: &str, cost: f64) -> Value {
    json!({ "choices": [{ "message": { "content": text } }], "cost": cost })
}

pub fn node(id: &str, ty: &str, fields: Value) -> Value {
    json!({ "id": id, "type": ty, "fields": fields })
}

/// `"a.text > b.prompt"`
pub fn wire(ends: &str) -> Value {
    let end = |text: &str| {
        let (node, port) = text.trim().split_once('.').unwrap();
        json!({ "node": node, "port": port })
    };
    let (from, to) = ends.split_once('>').unwrap();
    json!({ "from": end(from), "to": end(to) })
}

pub fn graph(nodes: &[Value], wires: &[&str]) -> Value {
    json!({ "nodes": nodes, "links": wires.iter().map(|ends| wire(ends)).collect::<Vec<_>>() })
}
