//! What a run saves, spends and reports when something around it breaks: the
//! log, the terminal, the network, the provider.

mod common;

use common::{chat, cli, graph, node, Provider, Reply};
use nanoodle::{CancelToken, ErrorCode, NanoodleError, RunOptions, Workflow};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

const PNG_URL: &str = "data:image/png;base64,iVBORw0KGgo=";

/// A graph file and an output folder, gone when dropped.
struct Files(PathBuf);

impl Files {
    fn new(graph: &Value) -> Files {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let number = COUNTER.fetch_add(1, Ordering::Relaxed);
        let folder = std::env::temp_dir().join(format!("nanoodle-unhappy-{}-{number}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("graph.json"), graph.to_string()).unwrap();
        Files(folder)
    }

    fn run(&self, base_url: &str, flags: &[&str]) -> Command {
        let mut command = cli();
        command.arg("run").arg(self.0.join("graph.json")).arg("--out").arg(self.0.join("out"))
            .args(["--base-url", base_url, "--key", "k", "--poll-interval-ms", "20"]).args(flags)
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        command
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn report(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|e| panic!("{e}: {:?} {}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)))
}

/// Wait for the program, but not forever.
fn finish(mut child: Child, limit: Duration) -> Output {
    let mut stdout = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut text = Vec::new();
        stdout.read_to_end(&mut text).unwrap();
        text
    });
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if start.elapsed() > limit {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("still running after {limit:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    Output { status, stdout: reader.join().unwrap(), stderr: Vec::new() }
}

fn wait_until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(unix)]
fn signal(child: &Child, name: &str) {
    assert!(Command::new("kill").args([&format!("-{name}"), &child.id().to_string()]).status().unwrap().success());
}

/// Accepts connections and never answers. Sends what it was asked.
fn silent_host() -> (String, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (asked, requests) = mpsc::channel();
    std::thread::spawn(move || {
        let mut open = Vec::new();
        for mut stream in listener.incoming().flatten() {
            let mut head = [0; 1024];
            let length = stream.read(&mut head).unwrap_or(0);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: 1000\r\n\r\nabc");
            let _ = asked.send(String::from_utf8_lossy(&head[..length]).into_owned());
            open.push(stream);
        }
    });
    (url, requests)
}

/// A paid picture, and a paid video whose status check says `status`.
fn picture_and_video(status: Value) -> Provider {
    Provider::start(move |request| match request.path.split('?').next().unwrap() {
        "/v1/images/generations" => json!({ "data": [{ "url": PNG_URL }], "cost": 0.2 }),
        "/api/generate-video" => json!({ "runId": "job-1", "cost": 0.5 }),
        "/api/video/status" => status.clone(),
        _ => chat("hello", 0.3),
    })
}

fn picture_and_video_graph() -> Value {
    let fields = json!({ "model": "m", "prompt": "p" });
    graph(&[node("i", "image", fields.clone()), node("v", "tvideo", fields)], &[])
}

#[test]
#[cfg(target_os = "linux")]
fn a_full_log_does_not_lose_a_paid_run() {
    let provider = picture_and_video(json!({ "status": "COMPLETED", "output": { "url": "data:video/mp4;base64,AAAA" } }));
    let files = Files::new(&picture_and_video_graph());
    for (flags, cost) in [(&["--json"][..], "costUsd"), (&[], "cost")] {
        let full = std::fs::File::options().write(true).open("/dev/full").unwrap();
        let output = files.run(&provider.url, flags).stderr(full).output().unwrap();
        assert_eq!(output.status.code(), Some(0));
        let report = report(&output);
        assert_eq!(report[cost], 0.7);
        assert_eq!(report["errors"], json!([]));
    }
}

#[test]
#[cfg(unix)]
fn a_stop_works_when_nobody_reads_the_log() {
    let provider = picture_and_video(json!({ "status": "IN_PROGRESS" }));
    let files = Files::new(&picture_and_video_graph());
    for name in ["INT", "HUP"] {
        let before = provider.requests().len();
        let mut child = files.run(&provider.url, &["--json"]).spawn().unwrap();
        drop(child.stderr.take());
        wait_until("a status check", || provider.routes()[before..].iter().any(|route| route.contains("/api/video/status")));
        signal(&child, name);
        let output = finish(child, Duration::from_secs(10));
        assert_eq!(output.status.code(), Some(130));
        let report = report(&output);
        assert_eq!(report["runError"]["message"], format!("run cancelled (SIG{name})"));
        assert_eq!((&report["costUsd"], &report["nodes"]["v"]["runId"]), (&json!(0.7), &json!("job-1")));
    }
}

#[test]
#[cfg(unix)]
fn a_hangup_that_is_ignored_stays_ignored() {
    let (url, asked) = silent_host();
    let files = Files::new(&graph(&[node("a", "llm", json!({ "model": "m", "prompt": "p" }))], &[]));
    let command = files.run(&url, &["--json", "--timeout-ms", "1500"]);
    let mut nohup = Command::new("sh");
    nohup.args(["-c", "trap '' HUP; exec \"$@\"", "sh"]).arg(command.get_program()).args(command.get_args());
    let child = nohup.env_remove("NANOGPT_API_KEY").stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    asked.recv_timeout(Duration::from_secs(20)).unwrap();
    signal(&child, "HUP");
    assert_eq!(report(&finish(child, Duration::from_secs(10)))["runError"]["code"], "timeout");
}

#[test]
#[cfg(unix)]
fn a_stop_while_saving_ends_the_download_and_still_reports() {
    let (host, asked) = silent_host();
    let link = format!("{host}/v.mp4?signature=s1");
    let provider = picture_and_video(json!({ "status": "COMPLETED", "output": { "url": link } }));
    let mut data = picture_and_video_graph();
    data["nodes"].as_array_mut().unwrap().push(node("t", "llm", json!({ "model": "m", "prompt": "p" })));
    let files = Files::new(&data);
    let child = files.run(&provider.url, &["--json"]).spawn().unwrap();
    asked.recv_timeout(Duration::from_secs(20)).unwrap();
    signal(&child, "INT");
    let output = finish(child, Duration::from_secs(15));
    assert_eq!(output.status.code(), Some(130));
    let report = report(&output);
    assert_eq!((&report["costUsd"], &report["outputs"]["LLM"]), (&json!(1), &json!("hello")), "{report}");
    let [error] = &report["errors"].as_array().unwrap()[..] else { panic!("{report}") };
    assert_eq!((&error["code"], &error["url"]), (&json!("output-save-failed"), &json!(link)));
    assert!(!error["message"].as_str().unwrap().contains("s1"));
}

fn lipsync_graph() -> Value {
    let track = {
        // Twenty seconds of silence, 8 kHz mono.
        let data = vec![0_u8; 2 * 8000 * 20];
        let mut wav = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data".to_vec();
        wav.extend((data.len() as u32).to_le_bytes());
        wav.extend(data);
        use base64::Engine;
        format!("data:audio/wav;base64,{}", base64::engine::general_purpose::STANDARD.encode(wav))
    };
    let nodes = [
        node("i", "text", json!({ "text": "https://files.example.test/i.png" })),
        node("a", "text", json!({ "text": track })),
        node("v", "lipsync", json!({ "model": "m", "prompt": "p" })),
    ];
    graph(&nodes, &["i.text > v.image", "a.text > v.audio"])
}

#[test]
fn lipsync_goes_out_again_only_after_a_free_refusal() {
    let html = "<html><style>p{display:inline-block}</style>gateway timeout</html>";
    let long = "audio duration may be up to 10 seconds";
    for (status, message, price, submits) in [
        (504, html, None, 1),
        (500, long, None, 1),
        (429, long, None, 1),
        (409, long, None, 1),
        // These do not say what would fit.
        (400, "audio too large", None, 1),
        (400, "FUNCTION_PAYLOAD_TOO_LARGE", None, 1),
        (400, "over the ~4 MB limit", None, 1),
        (413, "MEDIA_INLINE limit", None, 1),
        (400, "the video may be up to 10 seconds", None, 1),
        (400, "audio ünïtsßß dürätion: up to 10 seconds", None, 1),
        (400, r#"{"error":"audio duration: up to 10 seconds","id":"job-7"}"#, None, 1),
        (400, long, Some("0.4"), 1),
        (400, r#"{"error":"audio duration: up to 10 seconds","cost":0.4}"#, None, 1),
        (400, long, Some("0"), 2),
        (400, long, None, 2),
        (413, long, None, 2),
        (415, long, None, 2),
        (422, "INVALID_AUDIO_DURATION: up to 10 seconds", None, 2),
    ] {
        let count = AtomicUsize::new(0);
        let provider = Provider::start(move |request| match request.path.split('?').next().unwrap() {
            "/api/generate-video" if count.fetch_add(1, Ordering::SeqCst) == 0 => {
                let reply = Reply { raw: Some(message.into()), ..Reply::status(status) };
                match price {
                    Some(price) => reply.header("x-cost", price),
                    None => reply,
                }
            }
            "/api/generate-video" => json!({ "runId": "r", "cost": 0.5 }).into(),
            _ => json!({ "status": "COMPLETED", "output": { "url": "https://files.example.test/v.mp4" } }).into(),
        });
        let outcome = provider.workflow(lipsync_graph()).run(RunOptions::new());
        let sent = provider.routes().iter().filter(|route| *route == "POST /api/generate-video").count();
        assert_eq!((sent, outcome.is_ok()), (submits, submits == 2), "{status} {message} {price:?}");
    }
}

#[test]
fn a_step_that_was_given_up_is_not_sent_on() {
    let provider = Provider::start(|request| match &*request.path {
        "/again" => Reply::from(chat("late", 0.5)),
        _ => Reply { delay: Duration::from_millis(600), ..Reply::redirect(307, "/again") },
    });
    let step = node("a", "llm", json!({ "model": "m", "prompt": "p", "timeoutMs": 200 }));
    let failure = provider.workflow(graph(&[step], &[])).run(RunOptions::new()).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::Timeout));
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(provider.requests().len(), 1);
}

/// While the queue of a server is full, connecting to it takes a second or more.
#[test]
#[cfg(target_os = "linux")]
fn a_step_given_up_while_it_connects_sends_and_costs_nothing() {
    use std::os::fd::AsRawFd;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    // SAFETY: a plain system call on a socket this test owns.
    assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 0) }, 0);
    let mut queue = Vec::new();
    while let Ok(stream) = TcpStream::connect_timeout(&address, Duration::from_millis(300)) {
        queue.push(stream);
        assert!(queue.len() < 100, "the queue never fills");
    }
    let step = node("a", "llm", json!({ "model": "m", "prompt": "p" }));
    let workflow = Workflow::from_json(&graph(&[step], &[]).to_string()).unwrap()
        .with_ctx(nanoodle::Ctx::new(&format!("http://{address}"), "k"));
    let failure = workflow.run(RunOptions::new().timeout(Duration::from_millis(300))).unwrap_err();
    let result = failure.result.unwrap();
    assert_eq!((failure.code, result.cost_usd, result.cost_exact), (Some(ErrorCode::Timeout), 0.0, true));

    drop(queue);
    listener.set_nonblocking(true).unwrap();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(4) {
        if let Ok((mut stream, _)) = listener.accept() {
            stream.set_nonblocking(false).unwrap();
            stream.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
            let mut text = Vec::new();
            let _ = stream.read_to_end(&mut text);
            // A server that got no body has no request to work on.
            let text = String::from_utf8_lossy(&text);
            assert!(!text.contains("\"messages\""), "{text}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_request_that_never_left_costs_nothing_for_sure() {
    let files = Files::new(&graph(&[node("a", "llm", json!({ "model": "m", "prompt": "p" }))], &[]));
    let plain = Provider::echo();
    let refusing = Provider::start(|_| Reply::status(403));
    for (base_url, proxy) in [
        ("http://nano-gpt.invalid", None),
        (&*plain.url.replace("http:", "https:"), None),
        ("https://nano-gpt.invalid", Some(&refusing.url)),
    ] {
        let mut command = files.run(base_url, &["--json"]);
        for name in ["ALL_PROXY", "HTTPS_PROXY", "HTTP_PROXY", "all_proxy", "https_proxy", "http_proxy", "NO_PROXY", "no_proxy"] {
            command.env_remove(name);
        }
        if let Some(proxy) = proxy {
            command.env("ALL_PROXY", proxy);
        }
        let report = report(&command.output().unwrap());
        assert_eq!((&report["costUsd"], &report["costExact"]), (&json!(0), &json!(true)), "{base_url}: {report}");
        assert_eq!(report["runError"]["code"], "network", "{report}");
    }
    assert!(plain.requests().iter().all(|request| request.method != "POST"));
}

#[test]
fn an_answer_that_stalls_past_the_submit_limit_may_have_been_billed() {
    let (url, _asked) = silent_host();
    let step = node("a", "llm", json!({ "model": "m", "prompt": "p" }));
    let mut ctx = nanoodle::Ctx::new(&url, "k");
    ctx.request_timeout = Duration::from_millis(400);
    let failure = Workflow::from_json(&graph(&[step], &[]).to_string()).unwrap().with_ctx(ctx).run(RunOptions::new()).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::Timeout));
    assert!(failure.message.contains("no answer after 0.4s — the request may have been billed"), "{failure}");
    assert!(!failure.result.unwrap().cost_exact);
}

/// Answers with these pictures. Links to them lead nowhere.
fn pictures(urls: &'static [&'static str]) -> Provider {
    Provider::start(move |request| match &*request.method {
        "POST" => json!({ "data": urls.iter().map(|url| json!({ "url": url })).collect::<Vec<_>>(), "cost": 0.3 }).into(),
        _ => Reply::status(404),
    })
}

#[test]
fn a_paid_picture_that_cannot_be_fetched_can_still_be_found() {
    let provider = pictures(&["/v1/media/content?rid=PAID&id=file-7"]);
    let files = Files::new(&graph(&[node("i", "image", json!({ "model": "m", "prompt": "p" }))], &[]));
    let link = format!("{}/v1/media/content?rid=PAID&id=file-7", provider.url);
    let output = files.run(&provider.url, &["--json"]).output().unwrap();
    let report = report(&output);
    assert_eq!((&report["errors"][0]["code"], &report["errors"][0]["url"]), (&json!("download"), &json!(link)), "{report}");
    assert_eq!(report["nodes"]["i"].get("unfetched"), None);
    assert!(report["errors"][0]["message"].as_str().unwrap().ends_with("— NanoGPT file id file-7"), "{report}");
    assert_eq!(report["costUsd"], 0.3);
    assert!(!format!("{}{}", report["errors"][0]["message"], String::from_utf8_lossy(&output.stderr)).contains("PAID"));
}

#[test]
fn a_local_step_names_the_address_of_a_file_that_it_cannot_download_but_not_what_is_secret_in_it() {
    for (reply, why) in [
        (Reply::status(404), "http status: 404 — its link may have expired"), (Reply::file("image/png", ""), "the link answered with nothing instead of a file"),
        (Reply::file("text/html", "<html>"), "the link answered with a page or message instead of a file"),
    ] {
        let reply = std::sync::Mutex::new(Some(reply));
        let server = Provider::start(move |_| -> Reply { reply.lock().unwrap().take().unwrap() });
        let link = format!("{}/a.png?sig=SECRET", server.url);
        let nodes = [node("u", "upload", json!({ "image": link })), node("r", "resize", json!({ "width": 5 }))];
        let result = server.workflow(graph(&nodes, &["u.image > r.image"])).run(RunOptions::new()).unwrap_err().result.unwrap();
        assert_eq!(result.errors[0].message, format!("can't download media from {}/a.png: {why}", server.url));
        assert_eq!((result.errors[0].code, result.errors[0].url.as_deref()), (Some(ErrorCode::Download), Some(&*link)));
    }
}

/// JavaScript keeps half of an emoji in a text. A Rust text shows U+FFFD.
#[test]
fn a_text_cut_in_an_emoji_is_shown_with_a_replacement_character() {
    let provider = Provider::start(|_| Reply::file("audio/mpeg", "ID3"));
    let run = |ty: &str, fields: Value| {
        let graph = graph(&[node("n", ty, fields)], &[]).to_string().replace("CUT", r"\ud83d");
        Workflow::from_json(&graph).unwrap().with_ctx(provider.ctx()).run(RunOptions::new())
    };
    let refused = run("music", json!({ "model": "CUT/generate-song", "prompt": "p" })).unwrap_err();
    assert!(refused.message.starts_with("\u{fffd}/generate-song needs Lyrics"), "{refused}");
    let speech = run("tts", json!({ "model": "mCUT", "prompt": "p", "language": "en" })).unwrap();
    assert!(speech.warnings[0].message.contains("that m\u{fffd} takes it"), "{:?}", speech.warnings);
}

#[test]
fn a_batch_goes_on_with_the_pictures_that_arrived() {
    for (urls, place) in [(&[PNG_URL, "/v1/media/content?rid=PAID"], 2), (&["/v1/media/content?rid=PAID", PNG_URL], 1)] {
        let provider = pictures(urls);
        let step = node("i", "image", json!({ "model": "m", "prompt": "p", "variations": 2 }));
        let result = provider.workflow(graph(&[step], &[])).run(RunOptions::new()).unwrap();
        let record = &result.nodes["i"];
        assert_eq!((&record.out["image"], &record.out["images"]), (&json!(PNG_URL), &json!([PNG_URL])), "{place}");
        assert_eq!(record.unfetched, [format!("{}/v1/media/content?rid=PAID", provider.url)]);
        let [warning] = &result.warnings[..] else { panic!("{:?}", result.warnings) };
        assert_eq!((warning.code, warning.node_id.as_deref()), (Some(ErrorCode::Download), Some("i")));
        assert!(warning.message.starts_with(&format!("picture {place} of 2 could not be collected and is left out")), "{}", warning.message);
        assert_eq!(warning.url.as_ref(), record.unfetched.first());
        assert!(!warning.message.contains("PAID"));
        let asked = provider.requests().iter().filter(|request| request.path.starts_with("/v1/media/")).count();
        assert_eq!(asked, 1, "the chosen picture is one of the batch");
    }
}

#[test]
#[cfg(unix)]
fn a_stop_while_a_picture_is_fetched_keeps_the_others() {
    let provider = Provider::start(|request| match &*request.method {
        "POST" => json!({ "data": [{ "url": "/v1/media/content?rid=PAID" }, { "url": PNG_URL }], "cost": 0.3 }).into(),
        _ if request.path.contains("rid=PAID") => Reply { delay: Duration::from_secs(8), ..Reply::status(404) },
        _ => Reply::status(404), // The list of models.
    });
    let files = Files::new(&graph(&[node("i", "image", json!({ "model": "m", "prompt": "p", "variations": 2 }))], &[]));
    let child = files.run(&provider.url, &["--json"]).spawn().unwrap();
    wait_until("the download", || provider.requests().iter().any(|request| request.path.contains("rid=PAID")));
    signal(&child, "INT");
    let report = report(&finish(child, Duration::from_secs(5)));
    assert_eq!((&report["runError"]["code"], &report["costUsd"]), (&json!("cancelled"), &json!(0.3)), "{report}");
    assert_eq!(report["errors"][0]["url"], json!(format!("{}/v1/media/content?rid=PAID", provider.url)));
    let kept = report["stepFiles"]["i"]["image1"].as_str().unwrap_or_else(|| panic!("{report}"));
    assert_eq!(std::fs::read(kept).unwrap(), b"\x89PNG\r\n\x1a\n");
}

#[test]
fn a_price_in_the_headers_counts_when_the_body_never_ends() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.read(&mut [0; 4096]);
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nx-cost: 0.3\r\nContent-Length: 1000\r\n\r\n{");
        std::thread::sleep(Duration::from_secs(10));
    });
    let step = node("a", "llm", json!({ "model": "m", "prompt": "p" }));
    let workflow = Workflow::from_json(&graph(&[step], &[]).to_string()).unwrap().with_ctx(nanoodle::Ctx::new(&url, "k"));
    let result = workflow.run(RunOptions::new().timeout(Duration::from_millis(700))).unwrap_err().result.unwrap();
    assert_eq!((result.cost_usd, result.cost_exact), (0.3, true));
}

#[test]
fn a_download_ends_with_its_token() {
    let (host, asked) = silent_host();
    let media = nanoodle::MediaRef::new(format!("{host}/v.mp4")).unwrap();
    let cancel = CancelToken::new();
    std::thread::scope(|scope| {
        let reading = scope.spawn(|| media.read_until(&cancel, None).unwrap_err());
        asked.recv_timeout(Duration::from_secs(10)).unwrap();
        cancel.cancel();
        assert_eq!(reading.join().unwrap().code, Some(ErrorCode::Cancelled));
    });
    let inline = nanoodle::MediaRef::new(PNG_URL).unwrap();
    assert_eq!(inline.read_until(&cancel, None).unwrap().mime, "image/png");
}

#[test]
fn a_question_mark_passes_on_the_failure_of_a_run() {
    fn text(workflow: &Workflow) -> nanoodle::Result<String> {
        Ok(workflow.run(RunOptions::new())?.text("t")?.to_owned())
    }
    let failing = Workflow::from_json(&graph(&[node("t", "llm", json!({ "prompt": "p" }))], &[]).to_string()).unwrap();
    let error: NanoodleError = text(&failing.api_key("k")).unwrap_err();
    assert_eq!((error.code, error.node_id.as_deref()), (Some(ErrorCode::NoModel), Some("t")));
    assert!(std::mem::size_of::<nanoodle::RunFailure>() <= 128);
}

#[test]
fn a_key_or_address_that_cannot_be_sent_is_refused_before_the_run() {
    let provider = Provider::echo();
    let workflow = |base_url: &str, key: &str| {
        let graph = graph(&[node("t", "llm", json!({ "model": "m", "prompt": "p" }))], &[]);
        Workflow::from_json(&graph.to_string()).unwrap().with_ctx(nanoodle::Ctx::new(base_url, "")).api_key(key)
    };
    let spaced = workflow(&format!(" {}/ ", provider.url), "sk-1\n").run(RunOptions::new()).unwrap();
    assert_eq!(spaced.outputs["t"], "m");
    assert_eq!(provider.requests()[0].header("authorization"), Some("Bearer sk-1"));
    for (base_url, key, code) in [
        (&*provider.url, "sk\n1", ErrorCode::Auth),
        (&provider.url, "sk-é", ErrorCode::Auth),
        ("nano-gpt.com", "k", ErrorCode::InvalidSetting),
        ("http://a b", "k", ErrorCode::InvalidSetting),
    ] {
        let failure = workflow(base_url, key).run(RunOptions::new()).unwrap_err();
        assert_eq!((failure.code, failure.result.is_none()), (Some(code), true), "{base_url} {key:?}");
        assert!(!failure.message.contains("sk"), "{failure}");
    }
    assert_eq!(provider.requests().len(), 1);
}

/// Runs that were given up end their threads and connections, too.
#[test]
#[cfg(target_os = "linux")]
fn runs_that_were_given_up_leave_nothing_behind() {
    // In a process of its own, because other tests start threads as well.
    if std::env::var_os("NANOODLE_LEAK_TEST").is_none() {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "runs_that_were_given_up_leave_nothing_behind", "--nocapture"])
            .env("NANOODLE_LEAK_TEST", "1").output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        return;
    }
    let (url, asked) = silent_host();
    let step = node("a", "llm", json!({ "model": "m", "prompt": "p" }));
    let workflow = Arc::new(Workflow::from_json(&graph(&[step], &[]).to_string()).unwrap().with_ctx(nanoodle::Ctx::new(&url, "k")));
    let threads = || {
        let names = std::fs::read_dir("/proc/self/task").unwrap().flatten().filter_map(|task| std::fs::read_to_string(task.path().join("comm")).ok());
        names.filter(|name| name.starts_with("nanoodle-io")).count()
    };
    for _ in 0..10 {
        let cancel = CancelToken::new();
        let (running, token) = (workflow.clone(), cancel.clone());
        let run = std::thread::spawn(move || running.run(RunOptions::new().cancel(&token)).unwrap_err().code);
        asked.recv_timeout(Duration::from_secs(10)).unwrap();
        cancel.cancel();
        assert_eq!(run.join().unwrap(), Some(ErrorCode::Cancelled));
    }
    let start = Instant::now();
    while threads() > 0 {
        assert!(start.elapsed() < Duration::from_secs(5), "{} threads are still waiting", threads());
        std::thread::sleep(Duration::from_millis(10));
    }
}
