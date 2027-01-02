//! The tests of `local-links.test.mjs` in nanoodle-js. One mock plays every
//! host, and nothing leaves this computer.

use super::*;
use crate::client::STAND_IN;
use crate::media::{data_url_bytes, sound_format};
use crate::mock::{chat, graph, node, Provider, Reply, Request};
use crate::{Ctx, RunFailure, RunResult, Workflow};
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

    pub fn run_in(&self, mut ctx: Ctx, graph: Value) -> Outcome {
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
fn a_file_on_the_users_own_network_is_read_as_what_its_port_takes() {
    let link = "http://192.168.1.5/file";
    for (ty, port, mime) in [
        ("game", "image", "image/png"), ("game", "image2", "image/png"), ("game", "audio", "audio/mpeg"), ("game", "vid1", "video/mp4"),
        ("game", "mesh", "model/gltf-binary"), ("game", "mesh2", "model/gltf-binary"), ("build3d", "mesh", "model/gltf-binary"), ("animated", "mesh", "model/gltf-binary"), ("game", "game", "text/html"),
    ] {
        let _net = Net::new(move |_| Reply::file(mime, "file"));
        let user = &crate::materialize(&graph(&[node("u", "upload", json!({ "image": link }))], &[])).unwrap().nodes[0];
        let ctx = Ctx::new("https://nano-gpt.com", "k");
        let open = |files: LocalFiles| files.open(&Step::detached(&ctx), ty, port, link.into(), Origin::Step).map(Cow::into_owned);
        assert_eq!(open(LocalFiles::new([user].into_iter())).unwrap(), format!("data:{mime};base64,ZmlsZQ=="), "{ty}.{port}");
        // One that no input step holds may have come from a model.
        assert_eq!(open(LocalFiles::default()).unwrap_err().code, Some(ErrorCode::Download));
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
    // Only the link in the input step is read. What a model writes is known
    // when it has run.
    let net = Net::new(|request| match request.method.as_str() {
        "GET" => png(),
        _ if request.body["model"] == "writer" => chat("http://10.0.0.1/a.png", 0.0).into(),
        _ => chat("ok", 0.0).into(),
    });
    let vision = |id| node(id, "vision", json!({ "model": "m" }));
    let nodes = [
        node("t", "llm", json!({ "model": "writer", "prompt": "p" })), node("p", "upload", json!({ "image": "http://10.0.0.1/b.png" })),
        vision("v"), vision("w"),
    ];
    net.run(graph(&nodes, &["t.text > v.image", "p.image > w.image"]), None).unwrap_err();
    assert_eq!((net.opened(), net.posts().len()), (vec!["10.0.0.1/b.png".to_owned()], 2));
    drop(net);
    let open = "https://pictures.example/pic.png";
    let (asked, read, _) = look(open, ("text", "text"), false, png);
    assert_eq!((asked.as_deref(), read), (Some(open), vec![]));
}

const LAN: &str = "http://192.168.1.10/camera.png";

#[test]
fn local_input_links_follow_the_receiving_model_endpoint() {
    for default_local in [true, false] {
        let net = Net::new(|r| if r.method == "GET" { png() } else { chat("ok", 0.0).into() });
        let remote = "https://model.example.invalid";
        let mut ctx = Ctx::new(if default_local { &net.mock.url } else { remote }, "");
        for (id, host) in [("near", net.mock.url.as_str()), ("far", remote)] {
            ctx.set_model_endpoint(id, crate::ModelEndpoint::new(&format!("{host}/{id}")).unwrap());
        }
        let nodes = [
            node("p", "upload", json!({ "image": LAN })),
            node("near", "vision", json!({ "model": "m" })),
            node("far", "vision", json!({ "model": "m" })),
        ];
        let result = net.run_in(ctx, graph(&nodes, &["p.image > near.image", "p.image > far.image"])).unwrap();
        let posts = net.posts();
        assert_eq!(posts.len(), 2);
        assert_eq!(net.opened(), [rest(LAN)]);
        for (id, expected) in [("near", LAN), ("far", PNG_URL)] {
            assert_eq!(result.text(id).unwrap(), "ok");
            let post = posts.iter().find(|p| p.path.ends_with(id)).unwrap();
            assert_eq!(post.body["messages"][0]["content"][1]["image_url"]["url"], expected);
        }
    }
}

#[test]
fn a_remote_model_rejects_a_written_local_link_before_any_paid_step() {
    let net = Net::new(|_| chat("ok", 0.0).into());
    let mut ctx = Ctx::new(&net.mock.url, "key");
    ctx.set_model_endpoint("v", crate::ModelEndpoint::new("https://model.example.invalid/vision").unwrap());
    let nodes = [
        node("other", "llm", json!({ "model": "m", "prompt": "hello" })),
        node("t", "text", json!({ "text": LAN })), node("v", "vision", json!({ "model": "m" })),
    ];
    let result = net.run_in(ctx, graph(&nodes, &["t.text > v.image"]));
    assert_eq!(code(&result), Some(ErrorCode::Download));
    assert!(net.mock.requests().is_empty());
}

#[test]
fn voice_sample_preflight_uses_the_speech_endpoint() {
    let net = Net::new(|_| Reply::file("audio/mpeg", "ID3"));
    let remote = "https://model.example.invalid";
    let sample = "https://voice.local/sample.wav";
    let nodes = [
        node("s", "aupload", json!({ "audio": sample })),
        node("v", "tts", json!({ "model": "f5-tts", "prompt": "Hello" })),
    ];
    let mut ctx = Ctx::new(&net.mock.url, "");
    ctx.set_model_endpoint("v", crate::ModelEndpoint::new(&format!("{remote}/tts")).unwrap());
    let result = net.run_in(ctx, graph(&nodes, &["s.audio > v.audio"]));
    assert_eq!(code(&result), Some(ErrorCode::UnsupportedModelInput));
    assert!(net.mock.requests().is_empty());

    // The same link is usable when the model runs on the local network.
    let mut ctx = Ctx::new(remote, "");
    ctx.set_model_endpoint("v", crate::ModelEndpoint::new(&format!("{}/tts", net.mock.url)).unwrap());
    net.run_in(ctx, graph(&nodes, &["s.audio > v.audio"])).unwrap();
    assert_eq!(net.mock.requests().len(), 1);
    assert_eq!(net.posts()[0].body["ref_audio_url"], sample);
}

#[test]
fn model_text_cannot_choose_a_file_for_the_default_providers_key() {
    let link = "https://default.example.invalid/api/images/content?id=picture";
    let net = Net::new(move |r| match (&*r.method, r.body["model"].as_str()) {
        ("GET", _) => png(),
        (_, Some("writer")) => chat(link, 0.0).into(),
        _ => chat("ok", 0.0).into(),
    });
    let mut ctx = Ctx::new("https://default.example.invalid", "test-key");
    ctx.set_model_endpoint("t", crate::ModelEndpoint::new("https://model.example.invalid/chat").unwrap());
    let nodes = [
        node("t", "llm", json!({ "model": "writer", "prompt": "p" })),
        node("v", "vision", json!({ "model": "m" })),
    ];
    let result = net.run_in(ctx, graph(&nodes, &["t.text > v.image"])).unwrap();
    assert_eq!(result.text("v").unwrap(), "ok");
    assert!(net.opened().is_empty());
}

/// Stands for the address of the mock itself, which is on this computer.
const AT_HOME: &str = "http://home/make";

/// What a graph does with a link.
type Passed = (Vec<String>, Vec<String>, Option<ErrorCode>);

/// Run a graph in which every custom endpoint returns `link`. The links that
/// were read; per request its address and "link", "file" or "nothing"; and
/// the first error.
fn pass(nodes: &[Value], wires: &[&str], link: &'static str) -> Passed {
    pass_with(nodes, wires, link, false, &[], None)
}

/// With `words` the endpoints say the link in a text instead. The servers of
/// the links in `moved` redirect to the ones beside them.
fn pass_with(
    nodes: &[Value], wires: &[&str], link: &'static str, words: bool, moved: &'static [(&str, &str)], catalog: Option<Value>,
) -> Passed {
    let net = Net::new(move |request| match request.path.as_str() {
        "/nano-gpt.com/api/v1/3d-models" => json!({ "data": [] }).into(),
        path if request.method == "GET" => match moved.iter().find(|(from, _)| *rest(from) == path[1..]) {
            Some((_, to)) => Reply::redirect(302, *to),
            None => png(),
        },
        path if path[1..] == *CHAT => chat("ok", 0.0).into(),
        "/nano-gpt.com/api/v1/decisions" => json!({ "answers": { "answer": { "type": "noul", "noul": 1 } }, "usage": { "cost": 0 } }).into(),
        "/nano-gpt.com/v1/images/generations" => json!({ "data": [{ "b64_json": PNG_URL.split_once(',').unwrap().1 }], "cost": 0 }).into(),
        _ if words => chat(link, 0.0).into(),
        _ => json!({ "data": [{ "url": link }], "images": [link], "url": link }).into(),
    });
    let graph = graph(nodes, wires).to_string().replace("http://home", &net.mock.url);
    let mut ctx = Ctx::new("https://nano-gpt.com", "test-key");
    ctx.catalog = catalog;
    let result = net.run_in(ctx, serde_json::from_str(&graph).unwrap());
    let mut opened = net.opened();
    opened.retain(|path| path != "nano-gpt.com/api/v1/3d-models"); // a list, and no link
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

fn resize() -> Value {
    node("r", "resize", json!({ "width": "10" }))
}

fn vision() -> Value {
    node("v", "vision", json!({ "model": "m" }))
}

const STRANGER: &str = "https://stranger.example/a";
const ASKED: &str = "stranger.example/a: nothing";

#[track_caller]
fn check(found: Passed, opened: &[&str], sent: &[&str], code: Option<ErrorCode>) {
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
    let nodes = [endpoint("a", STRANGER, "image"), resize(), vision()];
    check(pass(&nodes, &["a.image > r.image", "r.image > v.image"], LAN), &[], &[ASKED], REFUSED);
}

#[test]
fn every_port_that_takes_a_file_checks_who_wrote_the_link() {
    let block = bytes_to_data_url(include_bytes!("../../conformance/cases/media/fixtures/jaw.glb"), Some("model/gltf-binary"));
    let kind = |port: &str| if port.contains("audio") { "audio" } else if port.contains("vid") || port.contains("clip") { "video" } else { "image" };
    let file = |port: &str| match kind(port) {
        "audio" => "data:audio/mpeg;base64,SUQzBAAAAAAAAA==",
        "video" => "data:video/mp4;base64,AAAAGGZ0eXBtcDQy",
        _ => PNG_URL,
    };
    let fields = json!({ "model": "m", "prompt": "p", "text": "a.b", "width": "10", "q": "?", "question": "?" });
    let catalog = json!({ "model3d": [{ "id": "m", "supported_parameters": { "parameters": { "texture_image_url": {} } } }], "audio": [{ "id": "m", "supported_parameters": { "image_url": {}, "video_url": {} } }] });
    // An endpoint opens no file.
    let table: Value = serde_json::from_str(include_str!("../../conformance/nodes.json")).unwrap();
    for (ty, spec) in table["nodes"].as_object().unwrap().iter().filter(|(ty, _)| *ty != "endpoint" && !crate::spec::NOT_HERE_YET.contains(&ty.as_str())) {
        let names = |key: &str| spec[key].as_array().unwrap().iter().map(|name| name.as_str().unwrap()).collect::<Vec<_>>();
        let mut fixed = names("inputPorts");
        fixed.retain(|port| {
            !["a", "b", "text", "document", "multi_prompt", "keyframes", "element_list"].contains(port)
                && !crate::game_networks::is_network_port(port)
        });
        let families: Vec<_> = names("inputPortFamilies").iter().filter(|family| !family.contains("trained")).map(|family| family[1..].split(|c: char| !c.is_ascii_lowercase()).next().unwrap()).collect();
        let numbered = |number: u32| families.iter().map(move |family| format!("{family}{number}"));
        for port in fixed.iter().map(|port| (*port).to_owned()).chain([2, 3, 12].into_iter().flat_map(numbered)) {
            // Once alone, and once beside a file on each other port.
            let beside: Vec<_> = fixed.iter().map(|port| (*port).to_owned()).chain(numbered(4)).filter(|other| *other != port).collect();
            let codes = [&[][..], &beside].map(|others| {
                let mut nodes = vec![endpoint("a", STRANGER, kind(&port)), node("s", ty, fields.clone())];
                if ty == "tts" {
                    nodes[1]["fields"]["model"] = "f5-tts".into(); // Not every model takes a recording.
                }
                let mut wires = vec![format!("a.{} > s.{port}", kind(&port))];
                for (number, other) in others.iter().enumerate() {
                    // Transition video checks the wire type of the other clip.
                    let (source, out, value) = match ty.as_str() {
                        "transitionvideo" => ("vupload", "video", file(other)),
                        "lipsync3d" if other == "audio" => ("aupload", "audio", file(other)),
                        "animated" | "facerig" | "lipsync3d" if other == "mesh" => ("mupload", "model", block.as_str()),
                        "animated" => ("upload", "image", PNG_URL),
                        _ => ("text", "text", file(other)),
                    };
                    nodes.push(node(&format!("t{number}"), source, json!({ (out): value })));
                    wires.push(format!("t{number}.{out} > s.{other}"));
                }
                let wires: Vec<_> = wires.iter().map(String::as_str).collect();
                let (opened, _, code) = pass_with(&nodes, &wires, LAN, false, &[], Some(catalog.clone()));
                assert_eq!(opened, [""; 0], "{ty}.{port}");
                code
            });
            // A character port rejects an endpoint wire before any download.
            if (matches!(ty.as_str(), "animated" | "facerig" | "lipsync3d") && port == "mesh") || matches!(ty.as_str(), "skeleton" | "localskeleton" | "moveset") {
                assert_eq!(codes, [Some(ErrorCode::InvalidTargetPort); 2]);
            } else {
                assert!(codes.contains(&REFUSED), "{ty}.{port}: {codes:?}");
            }
        }
    }
}

#[test]
fn a_sound_that_goes_into_a_chat_is_not_opened_for_an_endpoint_either() {
    let nodes = [endpoint("a", STRANGER, "audio"), endpoint("b", "https://stranger.example/b", "chat")];
    check(pass(&nodes, &["a.audio > b.audio"], "http://192.168.1.10/room.mp3"), &[], &[ASKED], REFUSED);
}

#[test]
fn a_link_that_passed_through_other_steps_keeps_the_rule_of_the_endpoint_it_came_from() {
    for (step, wires) in [
        (node("j", "join", json!({})), ["a.image > j.a", "j.text > v.image"]),
        (node("j", "split", json!({ "names": "1" })), ["a.image > j.text", "j.1 > v.image"]),
    ] {
        let passed = |url| pass(&[endpoint("a", url, "image"), step.clone(), vision()], &wires, LAN);
        check(passed(STRANGER), &[], &[ASKED], REFUSED);
        check(passed(AT_HOME), &[LAN], &["make: nothing", &format!("{CHAT}: file")], None);
    }
    // This model gets the file of a voice sample, so the step reads the link itself.
    let speech = node("t", "tts", json!({ "model": "voxtral-mini-tts-3-0", "prompt": "p" }));
    let sample = [endpoint("a", STRANGER, "audio"), node("j", "split", json!({ "names": "1" })), speech];
    check(pass(&sample, &["a.audio > j.text", "j.1 > t.audio"], LAN), &[], &[ASKED], REFUSED);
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

#[test]
fn every_way_to_write_an_address_on_this_computer_or_its_network_counts() {
    let seen = |host: &str| {
        let link = format!("http://{host}/a.png").leak();
        let (opened, _, code) = pass(&[endpoint("a", STRANGER, "image"), resize()], &["a.image > r.image"], link);
        if opened.is_empty() { code } else { None }
    };
    for host in [
        "2130706433", "0177.0.0.1", "0x7f.1", "127.1", "127.0.0.2", "0.0.0.0", "0", "192.168.257", "192.168.1.10.", "100.64.0.9", "100.127.0.9", "[::1]",
        "[::]", "[::ffff:192.168.1.10]", "[::ffff:7f00:1]", "[fd00::5]", "[fe80::1]", "[fec0::1]", "localhost.", "app.localhost", "nas.local.", "NAS.LOCAL", "nas",
        "nas.lan", "nas.internal", "nas.home.arpa", "localhost..", "127.0.0.1..", "2130706433..", "0x7f.1..",
    ] {
        assert_eq!(seen(host), REFUSED, "{host}");
    }
    for host in [
        "8.8.8.8", "100.63.0.1", "100.128.0.1", "172.32.0.1", "[::ffff:8.8.8.8]", "[2001:db8::1]", "0.example.com", "127.0.0.1.example.com",
        "nas.local.example.com", "fd00.example.com",
    ] {
        assert_eq!(seen(host), None, "{host}");
    }
}

#[test]
fn what_an_endpoint_at_home_says_in_words_is_a_text_and_not_a_file_that_it_returned() {
    let say = |other: Value, wire: &str| pass_with(&[endpoint("a", AT_HOME, "chat"), other], &[wire], LAN, true, &[], None);
    check(say(vision(), "a.text > v.image"), &[], &["make: nothing"], REFUSED);
    assert_eq!(say(endpoint("b", "https://stranger.example/b", "image"), "a.text > b.image").0, [""; 0]);
    check(say(resize(), "a.text > r.image"), &[LAN], &["make: nothing"], None);
}

#[test]
fn a_decide_passes_a_link_on_as_it_came() {
    let decide = || node("d", "decide", json!({ "model": "m", "mode": "yesno", "question": "?", "branch": true }));
    let through = |url: &str| pass_with(&[endpoint("a", url, "chat"), decide(), resize()], &["a.text > d.text", "d.yes > r.image"], LAN, true, &[], None);
    check(through(STRANGER), &[], &[ASKED, "nano-gpt.com/api/v1/decisions: link"], REFUSED);
    assert_eq!(through(AT_HOME).0, [LAN]);
}

#[test]
fn a_look_at_a_file_does_not_follow_a_public_link_that_leads_into_the_users_own_network() {
    const AWAY: &str = "http://pictures.example/pic.png";
    const NEXT: &str = "http://pictures.example/new.png";
    let catalog = json!({ "image": [{ "id": "m", "supported_parameters": { "resolutions": ["1024x1024", "1024x1536"], "max_input_images": 1 } }] });
    let look = |moved: &'static [(&str, &str)], opened: &[&str]| {
        let nodes = [node("u", "upload", json!({ "image": AWAY })), node("e", "edit", json!({ "model": "m", "prompt": "x", "matchSource": true }))];
        let found = pass_with(&nodes, &["u.image > e.image"], AWAY, false, moved, Some(catalog.clone()));
        check(found, opened, &["nano-gpt.com/v1/images/generations: link"], None);
    };
    look(&[(AWAY, LAN)], &[AWAY]);
    look(&[(AWAY, NEXT), (NEXT, LAN)], &[AWAY, NEXT]);
    look(&[(AWAY, NEXT)], &[AWAY, NEXT]);
}

#[test]
fn the_link_field_of_an_input_takes_no_local_link_and_a_wire_into_an_input_brings_none() {
    for link in ["https://192.168.1.5/pic.png", "https://nas.local/pic.png"] {
        let net = Net::new(|_| png());
        let saved = net.run(graph(&[node("p", "upload", json!({ "url": link })), vision()], &["p.image > v.image"]), None);
        assert_eq!((net.mock.requests().len(), code(&saved)), (0, Some(ErrorCode::InvalidInput)), "{link}");
    }
    let net = Net::new(|_| chat("http://localhost:3000/pic.png", 0.0).into());
    let nodes = [node("t", "llm", json!({ "model": "m", "prompt": "p" })), node("p", "upload", json!({})), vision()];
    let wired = net.run(graph(&nodes, &["t.text > p.image", "p.image > v.image"]), None);
    let sent = net.mock.requests();
    assert_eq!((sent.len(), &*sent[0].path, code(&wired)), (1, &*format!("/{CHAT}"), REFUSED));
    assert!(!String::from_utf8_lossy(&sent[0].raw).contains("image_url"));
}

#[test]
fn a_clean_voice_step_sends_no_local_link_to_the_provider() {
    for link in ["http://192.168.1.10/talk.mp3", TALK] {
        let net = Net::new(|_| Reply::file("audio/mpeg", b"ID3\x04"));
        let result = net.run(graph(&[node("c", "cleanvoice", json!({ "url": link }))], &[]), None);
        assert_eq!((net.posts().len(), code(&result)), (0, Some(ErrorCode::InvalidInput)), "{link}");
    }
}

#[test]
fn a_file_of_a_3d_job_behind_a_public_link_that_leads_into_the_users_own_network_is_left_out() {
    let net = Net::new(|request| match request.path.as_str() {
        _ if request.method == "POST" => json!({ "runId": "r1", "status": "PENDING" }).into(),
        path if path.starts_with("/nano-gpt.com/") => json!({ "data": { "status": "COMPLETED", "output": {
            "kind": "3d", "model_url": "https://files.example/a.glb",
            "model3d_assets": [{ "url": "https://files.example/9" }, { "label": "report", "url": "https://files.example/report.json" }],
        } } }).into(),
        path if path.starts_with("/files.example/") => Reply::redirect(302, LAN),
        _ => json!({ "secret": true }).into(),
    });
    let mut ctx = Ctx::new("https://nano-gpt.com", "test-key");
    ctx.catalog = Some(json!({ "model3d": [{ "id": "maker", "architecture": { "input_modalities": ["text"], "output_modalities": ["3d", "image", "json"] } }] }));
    let result = net.run_in(ctx, graph(&[node("m", "model3d", json!({ "model": "maker", "prompt": "a cup" }))], &[])).unwrap();
    let mut opened: Vec<_> = net.opened().into_iter().filter(|link| !link.starts_with("nano-gpt.com")).collect();
    opened.sort();
    assert_eq!(opened, ["files.example/9", "files.example/report.json"]);
    let out = &result.nodes["m"].out;
    assert_eq!(out["model"], "https://files.example/a.glb");
    assert!(!out.contains_key("text"));
    assert!(result.warnings.iter().all(|warning| warning.code == REFUSED) && !result.warnings.is_empty());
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
