//! A provider on this machine, for tests that run whole workflows.
#![allow(dead_code)] // Each test file uses its own part of this.

use nanoodle::{Ctx, Workflow};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A request as it arrived.
#[derive(Clone, Debug)]
pub struct Request {
    pub path: String,
    pub body: Value,
}

pub struct Reply {
    pub status: u16,
    pub body: Value,
    pub delay: Duration,
}

impl From<Value> for Reply {
    fn from(body: Value) -> Self {
        Reply { status: 200, body, delay: Duration::ZERO }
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
            for stream in listener.incoming().flatten() {
                let (seen, answer) = (seen.clone(), answer.clone());
                std::thread::spawn(move || serve(stream, &seen, &*answer));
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

    pub fn ctx(&self) -> Ctx {
        Ctx::new(&self.url, "test-key")
    }

    /// The graph, ready to run against this provider.
    pub fn workflow(&self, graph: Value) -> Workflow {
        Workflow::from_json(&graph.to_string()).unwrap().with_ctx(self.ctx())
    }
}

fn serve<R: Into<Reply>>(mut stream: TcpStream, seen: &Mutex<Vec<Request>>, answer: &dyn Fn(&Request) -> R) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let path = line.split_whitespace().nth(1).unwrap_or_default().to_owned();
    let mut length = 0;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).unwrap_or(0) == 0 || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap();
            }
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let request = Request { path, body: serde_json::from_slice(&body).unwrap_or_default() };
    seen.lock().unwrap().push(request.clone());
    let Reply { status, body, delay } = answer(&request).into();
    std::thread::sleep(delay);
    let body = body.to_string();
    // The run may have given up on the answer.
    let _ = write!(
        stream,
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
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
