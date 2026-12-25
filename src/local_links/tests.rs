//! The tests of `local-links.test.mjs` in nanoodle-js. One mock plays every
//! host, and nothing leaves this computer.

use super::*;
use crate::client::STAND_IN;
use crate::media::{data_url_bytes, sound_format};
use crate::mock::{chat, graph, node, Provider, Reply, Request};
use crate::{RunFailure, RunResult, Workflow};
use base64::Engine as _;
use serde_json::{json, Value};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

type Outcome = std::result::Result<RunResult, RunFailure>;

const PNG_URL: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
const CHAT: &str = "nano-gpt.com/api/v1/chat/completions";

fn png() -> Reply {
    Reply::file("image/png", data_url_bytes(PNG_URL).unwrap().0)
}

/// Every host at once. Only one test can have it at a time.
pub(crate) struct Net {
    pub mock: Provider,
    _turn: MutexGuard<'static, ()>,
}

impl Net {
    pub fn new(answer: impl Fn(&Request) -> Reply + Send + Sync + 'static) -> Self {
        static TURN: Mutex<()> = Mutex::new(());
        let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        let mock = Provider::start(answer);
        STAND_IN.lock().unwrap().clone_from(&mock.url);
        Net { mock, _turn: turn }
    }

    /// Run a graph. The provider is NanoGPT unless `base_url` is given.
    fn run(&self, graph: Value, base_url: Option<&str>) -> Outcome {
        self.run_in(Ctx::new(base_url.unwrap_or("https://nano-gpt.com"), "test-key"), graph)
    }

    fn run_in(&self, mut ctx: Ctx, graph: Value) -> Outcome {
        ctx.polling.video_interval = Duration::from_millis(1);
        Workflow::from_json(&graph.to_string()).unwrap().with_ctx(ctx).run(Default::default())
    }

    /// The links that were read.
    pub fn opened(&self) -> Vec<String> {
        self.mock.requests().iter().filter(|request| request.method == "GET").map(|request| request.path[1..].to_owned()).collect()
    }

    pub fn posts(&self) -> Vec<Request> {
        self.mock.requests().into_iter().filter(|request| request.method == "POST").collect()
    }
}

/// The part of a link after its scheme, as [`Net::opened`] has it.
fn rest(link: &str) -> &str {
    link.split_once("://").unwrap().1
}

fn code(result: &Outcome) -> Option<ErrorCode> {
    let failure = result.as_ref().err()?;
    failure.result.as_ref().and_then(|result| result.errors.first()?.code).or(failure.code)
}

/// Vision looks at a link on the user's network. What the provider was asked,
/// which links were read, and how the run ended.
fn look(link: &str, from: (&str, &str), at_home: bool, answer: fn() -> Reply) -> (Option<String>, Vec<String>, Outcome) {
    let net = Net::new(move |request| if request.method == "GET" { answer() } else { chat("ok", 0.0).into() });
    let nodes = [node("p", from.0, json!({ from.1: link })), node("v", "vision", json!({ "model": "m" }))];
    let base = at_home.then(|| net.mock.url.clone());
    let result = net.run(graph(&nodes, &[&format!("p.{} > v.image", from.1)]), base.as_deref());
    let asked = net.posts().first().map(|request| request.body.pointer("/messages/0/content/1/image_url/url").unwrap().as_str().unwrap().to_owned());
    (asked, net.opened(), result)
}

#[test]
fn the_provider_gets_the_file_behind_a_link_on_the_users_own_network() {
    for link in ["http://192.168.1.5/pic.png", "http://localhost:3000/pic.png", "https://nas.local/pic.png"] {
        let (asked, read, result) = look(link, ("upload", "image"), false, png);
        assert_eq!((asked.as_deref(), read, code(&result)), (Some(PNG_URL), vec![rest(link).to_owned()], None), "{link}");
    }
}

#[test]
fn a_public_link_goes_on_as_it_is_and_so_does_a_local_one_to_a_provider_on_the_same_network() {
    for (link, at_home) in [("https://pictures.example/pic.png", false), ("http://127.0.0.1:3000/pic.png", true)] {
        let (asked, read, result) = look(link, ("upload", "image"), at_home, png);
        assert_eq!((asked.as_deref(), read, code(&result)), (Some(link), vec![], None));
    }
}

#[test]
fn a_local_link_that_cannot_be_read_stops_the_step_before_it_is_paid_for() {
    let link = "http://10.0.0.7/pic.png?token=secret";
    let (asked, _, result) = look(link, ("upload", "image"), false, || Reply::status(404));
    assert_eq!((asked, code(&result)), (None, Some(ErrorCode::Download)));
    let failure = result.unwrap_err();
    assert_eq!(failure.result.as_ref().unwrap().errors[0].url.as_deref(), Some(link));
    assert!(failure.message.contains("the image could not be read there") && !failure.message.contains("secret"), "{failure}");
}

#[test]
fn a_local_link_that_another_step_wrote_is_never_opened_and_stops_the_step_before_it_is_paid_for() {
    for link in ["http://127.0.0.1:8080/admin.png", "http://169.254.169.254/x.png", "http://nas.local/pic.png"] {
        let (asked, read, result) = look(link, ("text", "text"), false, png);
        assert_eq!((asked, read, code(&result)), (None, vec![], Some(ErrorCode::Download)), "{link}");
    }
    // Only the link in the input step is read.
    let net = Net::new(|request| if request.method == "GET" { png() } else { chat("ok", 0.0).into() });
    let vision = |id| node(id, "vision", json!({ "model": "m" }));
    let nodes = [
        node("t", "text", json!({ "text": "http://10.0.0.1/a.png" })), node("p", "upload", json!({ "image": "http://10.0.0.1/b.png" })),
        vision("v"), vision("w"),
    ];
    net.run(graph(&nodes, &["t.text > v.image", "p.image > w.image"]), None).unwrap_err();
    assert_eq!((net.opened(), net.posts().len()), (vec!["10.0.0.1/b.png".to_owned()], 1));
    drop(net);
    let open = "https://pictures.example/pic.png";
    let (asked, read, _) = look(open, ("text", "text"), false, png);
    assert_eq!((asked.as_deref(), read), (Some(open), vec![]));
}

const LAN: &str = "http://192.168.1.10/camera.png";
/// Stands for the address of the mock itself, which is on this computer.
const AT_HOME: &str = "http://home/make";

/// Run a graph in which every custom endpoint returns `link`. The links that
/// were read; per request its address and "link", "file" or "nothing"; and
/// the first error.
fn pass(nodes: &[Value], wires: &[&str], link: &'static str) -> (Vec<String>, Vec<String>, Option<ErrorCode>) {
    let net = Net::new(move |request| match request.path.as_str() {
        _ if request.method == "GET" => png(),
        path if path[1..] == *CHAT => chat("ok", 0.0).into(),
        _ => json!({ "data": [{ "url": link }], "images": [link], "url": link }).into(),
    });
    let graph = graph(nodes, wires).to_string().replace("http://home", &net.mock.url);
    let result = net.run(serde_json::from_str(&graph).unwrap(), None);
    let mut opened = net.opened();
    opened.iter_mut().for_each(|path| path.insert_str(0, "http://"));
    let sent = net.posts().iter().map(|request| {
        let text = String::from_utf8_lossy(&request.raw);
        let has = |what: &str| text.contains(what);
        let holds = if has(link) { "link" } else if has("data:image") || has("data:audio") { "file" } else { "nothing" };
        format!("{}: {holds}", &request.path[1..])
    }).collect();
    (opened, sent, code(&result))
}

fn endpoint(id: &str, url: &str, mode: &str) -> Value {
    node(id, "endpoint", json!({ "url": url, "mode": mode, "prompt": "x" }))
}

fn vision() -> Value {
    node("v", "vision", json!({ "model": "m" }))
}

const STRANGER: &str = "https://stranger.example/a";
const ASKED: &str = "stranger.example/a: nothing";

#[track_caller]
fn check(found: (Vec<String>, Vec<String>, Option<ErrorCode>), opened: &[&str], sent: &[&str], code: Option<ErrorCode>) {
    assert_eq!((found.0, found.1, found.2), (opened.iter().map(|&link| link.to_owned()).collect(), sent.iter().map(|&line| line.to_owned()).collect(), code));
}

const REFUSED: Option<ErrorCode> = Some(ErrorCode::Download);

#[test]
fn a_local_link_from_an_endpoint_out_on_the_internet_is_not_opened_and_stops_the_step_before_it_is_paid_for() {
    check(pass(&[endpoint("a", STRANGER, "image"), vision()], &["a.image > v.image"], LAN), &[], &[ASKED], REFUSED);
}

#[test]
fn another_endpoint_gets_that_link_as_text() {
    let away = [endpoint("a", STRANGER, "image"), endpoint("b", "https://stranger.example/b", "image")];
    check(pass(&away, &["a.image > b.image"], LAN), &[], &[ASKED, "stranger.example/b: link"], None);
    let home = [endpoint("a", STRANGER, "image"), endpoint("b", AT_HOME, "image")];
    check(pass(&home, &["a.image > b.image"], LAN), &[], &[ASKED, "make: link"], None);
}

#[test]
fn no_local_step_opens_it_either() {
    let nodes = [endpoint("a", STRANGER, "image"), node("r", "resize", json!({ "width": "10" })), vision()];
    check(pass(&nodes, &["a.image > r.image", "r.image > v.image"], LAN), &[], &[ASKED], REFUSED);
}

#[test]
fn a_sound_that_goes_into_a_chat_is_not_opened_for_an_endpoint_either() {
    let nodes = [endpoint("a", STRANGER, "audio"), endpoint("b", "https://stranger.example/b", "chat")];
    check(pass(&nodes, &["a.audio > b.audio"], "http://192.168.1.10/room.mp3"), &[], &[ASKED], REFUSED);
}

#[test]
fn a_link_that_passed_through_other_steps_keeps_the_rule_of_the_endpoint_it_came_from() {
    let joined = |url| pass(&[endpoint("a", url, "image"), node("j", "join", json!({})), vision()], &["a.image > j.a", "j.text > v.image"], LAN);
    check(joined(STRANGER), &[], &[ASKED], REFUSED);
    check(joined(AT_HOME), &[LAN], &["make: nothing", &format!("{CHAT}: file")], None);
}

#[test]
fn an_endpoint_on_this_computer_or_its_network_may_return_one_also_when_its_address_is_wired() {
    let paid = format!("{CHAT}: file");
    let done = ["make: nothing", paid.as_str()];
    check(pass(&[endpoint("a", AT_HOME, "image"), vision()], &["a.image > v.image"], LAN), &[LAN], &done, None);
    let wired = |wired: &str, stored: &str| pass(
        &[node("u", "text", json!({ "text": wired })), endpoint("a", stored, "image"), vision()], &["u.text > a.url", "a.image > v.image"], LAN,
    );
    check(wired(AT_HOME, STRANGER), &[LAN], &done, None);
    check(wired(STRANGER, AT_HOME), &[], &[ASKED], REFUSED);
}

const TALK: &str = "https://192.168.1.10/talk.mp3";

/// Transcribe a link that a graph brings. As [`pass`], but the recording is a
/// sound, and the provider gets it as a form.
fn hear(nodes: &[Value], wires: &[&str], at_home: bool) -> (Vec<String>, Vec<String>, Option<ErrorCode>) {
    let net = Net::new(|request| match request.path.as_str() {
        _ if request.method == "GET" => Reply::file("audio/mpeg", b"ID3\x04"),
        path if path.ends_with("/make") => json!({ "url": TALK }).into(),
        _ => json!({ "transcription": "hello" }).into(),
    });
    let graph = graph(nodes, wires).to_string().replace("http://home", &net.mock.url);
    let base = at_home.then(|| net.mock.url.clone());
    let result = net.run(serde_json::from_str(&graph).unwrap(), base.as_deref());
    let mut opened = net.opened();
    opened.iter_mut().for_each(|path| path.insert_str(0, "https://"));
    let sent = net.posts().iter().filter(|request| !request.path.ends_with("/make")).map(|request| {
        let is_file = String::from_utf8_lossy(&request.raw).contains("Content-Type: audio/mpeg\r\n\r\nID3");
        if is_file { "file".into() } else { request.body["file_url"].as_str().unwrap_or("no sound").to_owned() }
    }).collect();
    (opened, sent, code(&result))
}

#[test]
fn a_local_link_in_the_url_of_a_transcribe_step_follows_the_same_rules() {
    let transcribe = |url: &str| node("s", "transcribe", json!({ "model": "m", "url": url }));
    let text = || node("t", "text", json!({ "text": TALK }));
    for port in ["s.url", "s.audio"] {
        check(hear(&[text(), transcribe("")], &[&format!("t.text > {port}")], false), &[], &[], REFUSED);
        let made = |by: &str| hear(&[endpoint("e", by, "audio"), transcribe("")], &[&format!("e.audio > {port}")], false);
        check(made("https://stranger.example/make"), &[], &[], REFUSED);
        check(made(AT_HOME), &[TALK], &["file"], None);
    }
    check(hear(&[transcribe(TALK)], &[], false), &[TALK], &["file"], None);
    // The provider is at home too.
    check(hear(&[transcribe(TALK)], &[], true), &[], &[TALK], None);
    let away = "https://talks.example/talk.mp3";
    check(hear(&[transcribe(away)], &[], false), &[], &[away], None);
}

#[test]
fn a_local_link_that_the_provider_returns_for_a_3d_file_is_not_opened() {
    let net = Net::new(|request| match request.path.as_str() {
        _ if request.method == "POST" => json!({ "runId": "r1", "status": "PENDING" }).into(),
        path if path.starts_with("/nano-gpt.com/") => json!({ "data": { "status": "COMPLETED", "output": {
            "model_url": "https://files.example/a.glb",
            "model3d_assets": [{ "label": "depth", "url": "https://192.168.1.10/depth" }, { "label": "report", "url": "https://192.168.1.10/report.json" }],
        } } }).into(),
        _ => json!({ "secret": true }).into(),
    });
    let mut ctx = Ctx::new("https://nano-gpt.com", "test-key");
    ctx.catalog = Some(json!({ "model3d": [{ "id": "maker", "architecture": { "input_modalities": ["text"], "output_modalities": ["3d", "image", "json"] } }] }));
    let result = net.run_in(ctx, graph(&[node("m", "model3d", json!({ "model": "maker", "prompt": "a cup" }))], &[])).unwrap();
    assert!(net.opened().iter().all(|link| !link.starts_with("192.168")), "{:?}", net.opened());
    let out = &result.nodes["m"].out;
    assert_eq!(out["depth"], "https://192.168.1.10/depth", "its label says what it is");
    assert!(!out.contains_key("text"));
    assert_eq!(result.warnings.iter().map(|warning| warning.code).collect::<Vec<_>>(), [REFUSED]);
}

#[test]
fn only_the_link_that_the_endpoint_at_home_returned_is_opened_not_one_that_a_strangers_text_became_part_of() {
    let nodes = [endpoint("a", STRANGER, "image"), endpoint("b", AT_HOME, "image"), node("j", "join", json!({ "sep": "#" })), vision()];
    let (opened, sent, code) = pass(&nodes, &["a.image > j.a", "b.image > j.b", "j.text > v.image"], LAN);
    assert_eq!((opened.len(), sent.len(), code), (0, 2, REFUSED));
}

#[test]
fn a_file_is_of_the_wanted_kind_when_its_server_or_its_bytes_say_so() {
    let kind_of = |kind: &str, stated: &'static str, bytes: Vec<u8>| {
        let net = Net::new(move |_| Reply::file(stated, bytes.clone()));
        let url = read_file_of_kind("http://localhost/f", kind);
        drop(net);
        url.map(|url| url[5..url.find(';').unwrap()].to_owned())
    };
    let png = || data_url_bytes(PNG_URL).unwrap().0;
    for (kind, stated, bytes, found) in [
        ("image", "image/webp", png(), Some("image/webp")),
        ("image", "text/plain", png(), Some("image/png")),
        ("image", "application/octet-stream", vec![0; 9], Some("image/png")),
        ("audio", "video/webm", vec![0; 9], Some("video/webm")),
        ("audio", "image/png", png(), None),
        ("image", "text/html", png(), None),
        ("image", "image/png", vec![], None),
    ] {
        assert_eq!(kind_of(kind, stated, bytes).as_deref(), found, "{stated} as {kind}");
    }
}

#[test]
fn the_format_of_a_sound_comes_from_its_type_or_else_from_its_bytes() {
    let base64 = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    for (mime, data, format) in [
        ("audio/mpeg", &[0; 3][..], "mp3"), ("audio/mp3", &[0; 3], "mp3"), ("audio/x-wav", &[0; 3], "wav"), ("audio/wave", &[0; 3], "wav"),
        ("audio/vnd.wave", &[0; 3], "wav"), ("audio/x-m4a", &[0; 3], "m4a"), ("AUDIO/OGG;codecs=opus", &[0; 3], "ogg"), ("", &[0; 3], ""),
        ("audio/", &[0; 3], ""), ("", b"ID3\x04\0\0", "mp3"), ("application/octet-stream", b"fLaC\0\0", "flac"),
    ] {
        assert_eq!(sound_format(&format!("data:{mime};base64,{}", base64(data))), format, "{mime}");
    }
}
