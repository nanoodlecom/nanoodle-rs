//! What the shared cases cannot show: a loop page that asks for too much,
//! pages that try to get out, stops, and text that no Rust string can hold.

use super::loop_page::{self, Host, Play, Tell, PAGE};
use super::plays::Plays;
use super::{prepare, Job, Maker};
use crate::chat_stream::Hear;
use crate::chromium;
use crate::json_text;
use crate::media::b64_encode;
use crate::step::Step;
use crate::stop::{self, CancelToken, Stop};
use crate::values::{ascii_json, compact_json};
use crate::{Ctx, ErrorCode, Event, Live, NanoodleError, Node, Progress, Result};
use serde_json::{json, Map, Value};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PNG: &str = "data:image/png;base64,iVBORw0KGgo=";
/// A whole file of one pixel.
const PIXEL: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
const REFUSED: &str = "the loop page asked for what it may not have: ";
const COMPUTE: Duration = Duration::from_secs(10);

type Chat = Box<dyn Fn(Option<Hear>) -> Result<String>>;
type Played = Box<dyn Fn(&Play) -> Result<Value>>;

/// A step whose files, plays and model are made up. It notes what it is
/// asked for.
struct Fake {
    chat: Chat,
    play: Played,
    chats: RefCell<Vec<(Value, bool, String)>>,
    files: RefCell<Vec<String>>,
    live: RefCell<Vec<Live>>,
    remarks: RefCell<Vec<String>>,
}

impl Fake {
    fn new(chat: impl Fn(Option<Hear>) -> Result<String> + 'static) -> Self {
        let play = |play: &Play| Ok(format!("[\"{}\",{}]", play.method, play.args).into());
        Fake {
            chat: Box::new(chat), play: Box::new(play),
            chats: RefCell::default(), files: RefCell::default(), live: RefCell::default(), remarks: RefCell::default(),
        }
    }
}

impl Host for Fake {
    fn files(&self, port: &str) -> Result<Value> {
        self.files.borrow_mut().push(port.into());
        Ok(json!([if port == "game" { "<canvas></canvas>" } else { PNG }]))
    }

    fn pictures(&self, port: &str) -> Result<Value> {
        self.files(port)
    }

    fn stills(&self, video: &str) -> Result<Value> {
        Ok(json!({ "length": video.len() }))
    }

    fn open(&self, _solid: bool, size: u64) -> Result<()> {
        if size > 0 { Err(NanoodleError::with_code(ErrorCode::BodyTooLarge, "too large")) } else { Ok(()) }
    }

    fn play(&self, plays: &[Play], tell: Tell) -> Result<()> {
        plays.iter().enumerate().try_for_each(|(at, play)| tell(at, (self.play)(play)))
    }

    fn chat(&self, messages: Value, repair: bool, effort: &str, hear: Option<Hear>) -> Result<String> {
        self.chats.borrow_mut().push((messages, repair, effort.into()));
        (self.chat)(hear)
    }

    fn progress(&self, message: &str) {
        self.remarks.borrow_mut().push(message.into());
    }

    fn live(&self, live: Live) {
        self.live.borrow_mut().push(live);
    }
}

fn job(maker: Maker, fields: Value, inputs: Value) -> Job {
    let ty = match maker { Maker::Game => "game", Maker::Draw2d => "draw2d", Maker::Build3d => "build3d", Maker::TrainNetwork => "trainnet", Maker::Animated => "animated",
        Maker::Skeleton => "skeleton", Maker::LocalSkeleton => "localskeleton", Maker::Moveset => "moveset",
        Maker::FaceRig => "facerig", Maker::LipSync3d => "lipsync3d",
        Maker::SpellForge => "spellforge",
        Maker::LivingWorlds => "livingworlds", Maker::ArtDirector => "artdirector" };
    let mut node = Node { id: "n".into(), ty: ty.into(), name: None, fields: Map::new(), unknown: false };
    node.fields.extend([("model".to_owned(), json!("some/model")), ("prompt".to_owned(), json!("walk"))]);
    node.fields.extend(fields.as_object().unwrap().clone());
    let inputs: HashMap<String, Value> = inputs.as_object().unwrap().clone().into_iter().collect();
    let ctx = Ctx::new("http://127.0.0.1:9", "test-key");
    prepare(maker, &node, &inputs.into(), &Step::detached(&ctx)).0
}

fn game() -> Job {
    job(Maker::Game, json!({ "rounds": "3" }), json!({ "image": PNG, "audio": "data:audio/wav;base64,AAAA" }))
}

#[test]
fn game_networks_are_neither_files_nor_prompt_text() {
    assert!(game().value.get("networks").is_none());
    let recipes = json!({"collision": "{\"kind\":\"collision\"}", "steering": "{\"kind\":\"steering\"}"});
    let inputs = changed(recipes.clone(), json!({"effects": "", "image": PNG}));
    let request = job(Maker::Game, json!({"networks": "untrusted"}), inputs);
    assert_eq!(request.value["networks"], recipes);
    assert_eq!(request.ports, ["image"]);
    assert_eq!(request.value["ports"], json!(["image"]));
    assert_eq!(request.value["prompt"], "walk");
}

#[test]
fn trained_networks_travel_as_text() {
    let kept = json!({"trained": "{\"kind\":\"trained\"}", "trained2": "{}", "voice": "{\"kind\":\"voice\"}"});
    let plays = job(Maker::Game, json!({}), kept.clone());
    assert_eq!((&plays.value["networks"], plays.ports.len()), (&kept, 0));
    // A step that changes one reads it like a file, and nobody loads it.
    let learns = job(Maker::TrainNetwork, json!({"training": "quick"}), json!({"network": "{}", "image2": PNG}));
    assert_eq!(learns.value["training"], "quick");
    assert!(learns.ports.len() == 2 && learns.ports.contains(&"network".to_owned()), "{:?}", learns.ports);
    assert_eq!(learns.most_chats, 5);
    assert!(learns.value.get("networks").is_none());
}

/// A page that asks for these things one after another, whatever the answers
/// are, and says at the end what it was told. A list is asked for at once.
fn asking(messages: &[Value]) -> String {
    r#"<!doctype html><script>
const list = LIST, heard = []; let at = 0, open = 0, part = "";
window.__makers = {
  start(job) { heard.push(JSON.stringify(job)); }, hear(id, text) {},
  take: (n, from) => ["data:text/html;base64,PGI+", "short", "https://example.com/", 'data:image/png;base64,A"><script>', "PGI+", "data:image/png;base64," + "A".repeat(9e6), "é".repeat(20)][n].slice(from, from + 4194304),
  answer(id, piece, last) { part += piece; if (last) { heard.push(part.length > 1e6 ? part.length : part); part = ""; open--; } },
  async next(wait = true) {
    while (open && wait) await new Promise((r) => setTimeout(r, 5));
    if (open) return "[]";
    const batch = [list[at++] ?? { type: "end", error: { message: JSON.stringify(heard), code: null, from: null } }].flat();
    for (const m of batch) if (m.id !== undefined) open++;
    return JSON.stringify(batch);
  } };
</script>"#.replace("LIST", &ascii_json(&messages.into()).replace('<', "\\u003c"))
}

fn open() -> Value {
    json!({ "type": "open", "three": false, "size": 0, "id": 1 })
}

fn changed(mut value: Value, change: Value) -> Value {
    value.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
    value
}

fn chat(change: Value) -> Value {
    let hello = json!({ "type": "chat", "model": "step", "effort": null, "stream": false, "messages": [{ "role": "user", "content": "hi" }], "id": 2 });
    changed(hello, change)
}

fn play(change: Value) -> Value {
    changed(json!({ "type": "play", "page": { "text": 4, "length": 4 }, "method": "info", "args": [], "id": 3 }), change)
}

/// What the page was told, one JSON text after another.
fn told(result: Result<Map<String, Value>>) -> Vec<Value> {
    let error = result.unwrap_err();
    let heard: Vec<Value> = serde_json::from_str(&error.message).unwrap_or_else(|_| panic!("{}", error.message));
    heard.iter().map(|text| text.as_str().map_or(text.clone(), |text| json_text::parse(text).unwrap())).collect()
}

#[test]
fn a_loop_page_gets_an_answer_to_what_it_may_ask_and_nothing_else_about_the_run() {
    if chromium::missing().is_some() { return; }
    let host = Fake::new(|_| Err(NanoodleError::with_code(ErrorCode::Network, "could not reach http://10.0.0.7:81/v1 with /home/me/key")));
    let live = json!({ "type": "live", "info": {
        "stage": "write", "type": "node-done", "nodeId": "other", "lines": "x", "round": 2, "usual": [60, 120], "code": "a", "picture": "https://example.com/a.png",
    }});
    let odd = |usual: Value| json!({ "type": "live", "info": { "stage": "look", "usual": usual } });
    let page = asking(&[
        open(), chat(json!({})), json!({ "type": "picture", "port": "image", "id": 3 }),
        json!([live, odd(json!({ "secret": "s" })), odd(json!([1, 2, 3])), { "type": "progress", "message": "on it" }]),
    ]);
    let job = job(Maker::Game, json!({ "rounds": "2", "modelOpts": { "secret": "s" }, "reasoningEffort": "high" }), json!({ "image": "https://example.com/private.png?sig=1" }));
    let heard = told(loop_page::run(&job, &host, &page, COMPUTE));
    assert_eq!(heard, [
        json!({ "type": "game", "model": "some/model", "prompt": "walk", "rounds": 2, "effort": "high", "sees": true, "ports": ["image"] }),
        json!({ "value": null }), json!({ "error": { "code": "network" } }), json!({ "value": [PNG] }),
    ]);
    let bare = Live { stage: "look".into(), ..Live::default() };
    assert_eq!(*host.live.borrow(), [
        Live { stage: "write".into(), usual: Some((60.0, 120.0)), round: Some(2), code: Some("a".into()), ..Live::default() }, bare.clone(), bare,
    ]);
    assert_eq!(*host.remarks.borrow(), ["on it"]);
}

#[test]
fn a_live_report_has_the_listed_keys_only() {
    let live = Live { stage: "look".into(), usual: Some((60.0, 90.5)), passed: Some(3), picture: Some(PNG.into()), ..Live::default() };
    let report = Progress { node_id: "n".into(), name: "N".into(), event: Event::NodeLive(live) }.to_json();
    assert_eq!(report["type"], "node-live");
    let keys = json!({ "stage": "look", "usual": [60, 90.5], "passed": 3, "picture": PNG });
    assert!(keys.as_object().unwrap().iter().all(|(key, value)| report[key] == *value), "{report}");
    assert!(["round", "rounds", "checks", "thinking", "lines", "code", "label", "step", "closeness", "fight", "training"].iter().all(|key| report.get(key).is_none()), "{report}");
}

#[test]
fn a_training_says_how_far_it_is() {
    let live = Live { stage: "train".into(), step: Some(0), steps: Some(1500), examples: Some(512), closeness: Some(0.41), fight: Some(false), training: Some(true), ..Live::default() };
    let report = Progress { node_id: "n".into(), name: "N".into(), event: Event::NodeLive(live) }.to_json();
    let keys = json!({ "stage": "train", "step": 0, "steps": 1500, "examples": 512, "closeness": 0.41, "fight": false, "training": true });
    assert!(keys.as_object().unwrap().iter().all(|(key, value)| report[key] == *value), "{report}");
}

#[test]
fn the_mark_for_an_error_becomes_our_own_words_in_two_places_only() {
    if chromium::missing().is_some() { return; }
    let host = Fake::new(|_| Err(NanoodleError::with_code(ErrorCode::Http, format!("500: {}", "down ".repeat(100))).with_url("http://10.0.0.7/x")));
    let end = |end: Value| asking(&[open(), chat(json!({})), end]);
    let failed = |message: &str| {
        loop_page::run(&game(), &host, &end(json!({ "type": "end", "error": { "message": message, "code": "http", "from": 2 } })), COMPUTE).unwrap_err()
    };
    let error = failed("[[error 2]]");
    assert_eq!((error.message.len(), error.code, error.url.as_deref()), (505, Some(ErrorCode::Http), Some("http://10.0.0.7/x")), "all of our own error");
    for other in ["no: [[error 2]]", "[[error 2]] no", "[[error 9]]", "[[error 2]]\n"] {
        assert_eq!(failed(other).message, other);
    }
    // A model may write such a mark into the name of a play.
    let report = "FAIL  play \"[[error 2]]\"\nstopped early: [[error 2]]";
    let outputs = json!({ "game": { "text": 0, "length": 26 }, "image": null, "report": report });
    let made = loop_page::run(&game(), &host, &end(json!({ "type": "end", "outputs": outputs })), COMPUTE).unwrap();
    assert_eq!(made["game"], "data:text/html;base64,PGI+");
    let (before, after) = made["report"].as_str().unwrap().split_once("early: ").unwrap();
    assert_eq!((before, after.len(), &after[..9]), ("FAIL  play \"[[error 2]]\"\nstopped ", 240, "500: down"));
    assert_eq!(made.len(), 2, "a picture that did not come out is left out");
}

#[test]
fn what_a_loop_page_may_not_ask_for_ends_the_step_without_another_request() {
    if chromium::missing().is_some() { return; }
    let picture = |url: &str| chat(json!({ "messages": [{ "role": "user", "content": [{ "type": "image_url", "image_url": { "url": url } }] }] }));
    let end = |outputs: Value| json!({ "type": "end", "outputs": outputs });
    let text = |number: u32, length: u64| json!({ "text": number, "length": length });
    let file = |ty: &str, port: &str, id: u32| json!({ "type": ty, "port": port, "id": id });
    let many = std::iter::once(open()).chain((2..11).map(|id| chat(json!({ "id": id })))).collect();
    let cases: Vec<(&str, Vec<Value>, usize, &str)> = vec![
        ("another model", vec![open(), chat(json!({ "model": "big/model" }))], 0, "a chat with another model"),
        ("a picture by its address", vec![open(), picture("https://example.com/a.png")], 0, "a chat message of another shape"),
        ("a file by its path", vec![open(), picture("file:///etc/passwd")], 0, "a chat message of another shape"),
        ("another key in a message", vec![open(), chat(json!({ "messages": [{ "role": "user", "content": "hi", "tools": [] }] }))], 0, "a chat message of another shape"),
        ("another role", vec![open(), chat(json!({ "messages": [{ "role": "tool", "content": "hi" }] }))], 0, "a chat message of another shape"),
        ("no messages", vec![open(), chat(json!({ "messages": [] }))], 0, "a chat without messages"),
        ("a stream that is no yes or no", vec![open(), chat(json!({ "stream": "x" }))], 0, "a chat without messages"),
        ("an effort of many words", vec![open(), chat(json!({ "effort": "high, and more" }))], 0, "an effort that is no word"),
        ("an effort that is no text", vec![open(), chat(json!({ "effort": 3 }))], 0, "an effort that is no word"),
        ("a chat before a browser", vec![chat(json!({}))], 0, "a chat before a browser"),
        ("a chat after a browser that did not start", vec![changed(open(), json!({ "size": 90_000_000 })), chat(json!({}))], 0, "a chat before a browser"),
        ("two chats at once", vec![open(), json!([chat(json!({})), chat(json!({ "id": 3 }))])], 0, "two chats at once"),
        ("more chats than its rounds allow", many, 7, "more than 7 chats"),
        ("a port that is not wired", vec![file("file", "vid1", 1)], 0, "the port \"vid1\""),
        ("the same file again", vec![file("file", "image", 1), file("picture", "image", 2)], 0, "the port \"image\""),
        ("a sound as a picture", vec![file("picture", "audio", 1)], 0, "the port \"audio\""),
        ("a path", vec![file("file", "/etc/passwd", 1)], 0, "the port \"/etc/passwd\""),
        ("stills of an address", vec![json!({ "type": "stills", "video": text(2, 20), "id": 1 })], 0, "stills of something that is no file"),
        ("a second browser", vec![open(), changed(open(), json!({ "id": 2 }))], 0, "another browser"),
        ("a browser of another kind", vec![changed(open(), json!({ "three": 1 }))], 0, "another browser"),
        ("a play before a browser", vec![play(json!({}))], 0, "a play of another kind"),
        ("another method", vec![open(), play(json!({ "method": "constructor" }))], 0, "a play of another kind"),
        ("a method of another step", vec![open(), play(json!({ "method": "drawing" }))], 0, "a play of another kind"),
        ("arguments that are no list", vec![open(), play(json!({ "args": "x" }))], 0, "a play of another kind"),
        ("a page that is no base64", vec![open(), play(json!({ "page": text(0, 26) }))], 0, "a page that is no file"),
        ("a text that is shorter than it says", vec![open(), play(json!({ "page": text(1, 9) }))], 0, "a text of another length"),
        ("a text that is longer than it says", vec![open(), play(json!({ "page": text(1, 3) }))], 0, "a text of another length"),
        ("a text outside ASCII", vec![open(), play(json!({ "page": text(6, 20) }))], 0, "a text of another length"),
        ("a text without an end", vec![open(), play(json!({ "page": text(1, 1_000_000_000_000) }))], 0, "a text of another shape"),
        ("code in place of a number", vec![open(), play(json!({ "page": { "text": "0), fetch('x'", "length": 5 } }))], 0, "a text of another shape"),
        ("something unknown", vec![json!({ "type": "fetch", "url": "https://example.com", "id": 1 })], 0, "something unknown"),
        ("a question without a number", vec![changed(open(), json!({ "id": "1" }))], 0, "something unknown"),
        ("a remark that is no text", vec![json!({ "type": "progress", "message": [1] })], 0, "a remark of another shape"),
        ("a live report of nothing", vec![open(), json!({ "type": "live" }), chat(json!({}))], 0, "a live report of another shape"),
        ("another output", vec![end(json!({ "secrets": "x" }))], 0, "other outputs"),
        ("no outputs", vec![end(json!(null))], 0, "other outputs"),
        ("a report that is no text", vec![end(json!({ "report": text(1, 5) }))], 0, "an output of another kind"),
        ("an address as an output", vec![end(json!({ "image": text(2, 20) }))], 0, "an output that is no file"),
        ("a page as a picture", vec![end(json!({ "image": text(0, 26) }))], 0, "an output that is no file"),
        ("a picture with more than a file in it", vec![end(json!({ "image": text(3, 33) }))], 0, "an output that is no file"),
        ("an error with more keys", vec![json!({ "type": "end", "error": { "message": "x", "url": "x" } })], 0, "an error of another shape"),
    ];
    for (name, messages, chats, why) in cases {
        let host = Fake::new(|_| Ok("a".into()));
        let error = loop_page::run(&game(), &host, &asking(&messages), COMPUTE).unwrap_err();
        assert_eq!((error.message.strip_prefix(REFUSED), error.code), (Some(why), None), "{name}: {}", error.message);
        assert_eq!(host.chats.borrow().len(), chats, "{name}");
    }
    let most = |maker, rounds: Value| job(maker, json!({ "rounds": rounds }), json!({})).most_chats;
    assert_eq!([json!(null), json!("0"), json!("99"), json!(-4), json!("2.9"), json!("x")].map(|rounds| most(Maker::Game, rounds)), [7, 3, 17, 3, 5, 7]);
    assert_eq!([json!(null), json!(0), json!(99)].map(|rounds| most(Maker::Animated, rounds)), [3, 1, 7]);
    assert_eq!(most(Maker::FaceRig, json!(99)), 1);
    assert_eq!(most(Maker::LipSync3d, json!(99)), 0);
    assert_eq!(most(Maker::ArtDirector, json!(99)), 1);
    for maker in [Maker::SpellForge, Maker::LivingWorlds] {
        assert_eq!(most(maker, json!(99)), 0);
    }
    for maker in [Maker::Draw2d, Maker::Build3d] {
        assert_eq!([json!(null), json!(0), json!(99)].map(|rounds| most(maker, rounds)), [5, 3, 13]);
    }
}

#[test]
fn a_director_can_only_edit_text_once_and_local_assets_get_no_chat() {
    if chromium::missing().is_some() { return; }
    let edit = chat(json!({"effort":"low"}));
    let other = |change: Value| changed(edit.clone(), change);
    let direct = Maker::ArtDirector;
    let outside = "a chat outside the Art Director plan";
    for (maker, requests, calls, problem) in [
        (direct, vec![open()], 0, "a file or play for Art Director"),
        (direct, vec![other(json!({"model":"repair"}))], 0, "a chat with another model"),
        (direct, vec![other(json!({"stream":true}))], 0, outside),
        (direct, vec![other(json!({"effort":"high"}))], 0, outside),
        (direct, vec![other(json!({"messages":[{"role":"user","content":PNG}]}))], 0, outside),
        (direct, vec![edit.clone(), other(json!({"id":3}))], 1, "more than 1 chats"),
        (Maker::SpellForge, vec![edit.clone()], 0, "a request outside the local renderer"),
        (Maker::LivingWorlds, vec![open()], 0, "a browser of another kind"),
        (Maker::SpellForge, vec![open(), play(json!({"method":"animate"}))], 0, "a play of another kind"),
    ] {
        let host = Fake::new(|_| Ok("edit".into()));
        let job = job(maker, json!({"color":"#35a8ee"}), json!({"image":PNG, "mesh":"unused"}));
        if maker == direct {
            assert!(job.ports.is_empty());
            assert!(job.value.get("color").is_none());
        } else {
            assert_eq!(job.ports, ["image"]);
        }
        let failure = loop_page::run(&job, &host, &asking(&requests), COMPUTE).unwrap_err();
        assert_eq!(failure.message.strip_prefix(REFUSED), Some(problem), "{failure}");
        assert_eq!(host.chats.borrow().len(), calls);
        assert!(host.files.borrow().is_empty());
    }
}

#[test]
fn a_chat_that_is_asked_for_during_another_is_refused() {
    if chromium::missing().is_some() { return; }
    let host = Fake::new(|hear| {
        hear.unwrap()("some", "")?;
        Ok("some text".into())
    });
    // This page does not wait for the answer.
    let page = asking(&[open(), chat(json!({ "stream": true })), chat(json!({ "id": 3 }))]).replace("if (open) return \"[]\";", "");
    let error = loop_page::run(&game(), &host, &page, COMPUTE).unwrap_err();
    assert_eq!(error.message, format!("{REFUSED}two chats at once"));
    assert_eq!(host.chats.borrow().len(), 1);
}

#[test]
fn the_effort_of_the_step_goes_out_as_it_stands() {
    if chromium::missing().is_some() { return; }
    for (setting, effort, sent) in [("as much, as needed", json!("as much, as needed"), "as much, as needed"), ("default", json!(null), ""), ("", json!("low"), "low")] {
        let host = Fake::new(|_| Ok("a".into()));
        let page = asking(&[open(), chat(json!({ "effort": effort })), chat(json!({ "id": 3, "model": "repair" }))]);
        told(loop_page::run(&job(Maker::Game, json!({ "reasoningEffort": setting }), json!({})), &host, &page, COMPUTE));
        let chats = host.chats.borrow();
        assert_eq!((chats[0].1, chats[0].2.as_str(), chats[1].1), (false, sent, true));
    }
}

/// Nobody could see whether a repair is one.
#[test]
fn no_repair_is_paid_for_once_the_browser_has_ended() {
    if chromium::missing().is_some() { return; }
    const SMALL: &str = "```js\nconst size = 1;\nwindow.drawing = { size };\n```";
    const DIFF: &str = "```diff\n--- a/art.js\n+++ b/art.js\n@@ @@\n-const size = 1;\n+const size = 2;\n```";
    let gone = || Err(NanoodleError::with_code(ErrorCode::MediaFailed, "game: Chromium disconnected"));
    let make = |maker, inputs: Value, answers: &'static [&str], seen: usize| {
        let (chats, plays) = (Cell::new(0), Cell::new(0));
        let host = Fake {
            play: Box::new(move |_| if plays.replace(plays.get() + 1) < seen {
                let no = json!({ "ok": false });
                Ok(json!({
                    "image": PIXEL, "sheet": PIXEL, "look": "data:image/jpeg;base64,AAAA", "layout": { "cell": [1, 1], "clips": {} }, "errors": ["too small"],
                    "found": { "painted": no, "steady": no, "inside": no, "moves": no, "loops": no },
                }).to_string().into())
            } else {
                gone()
            }),
            ..Fake::new(move |_| Ok(answers[chats.replace(chats.get() + 1)].into()))
        };
        let made = loop_page::run(&job(maker, json!({}), inputs), &host, PAGE, COMPUTE);
        let said = match &made {
            Ok(out) => out["report"].as_str().unwrap().split_once("stopped early: ").unwrap().1.to_owned(),
            Err(error) => format!("{}: {}", error.code.unwrap(), error.message),
        };
        let asked = host.chats.borrow().len();
        (said, asked, made.is_ok())
    };
    let told = |said: &str, asked, made| (format!("{said}game: Chromium disconnected"), asked, made);
    assert_eq!(make(Maker::Draw2d, json!({}), &[SMALL], 0), told("media-failed: the drawing does not run: ", 1, false));
    assert_eq!(make(Maker::Draw2d, json!({}), &[SMALL, DIFF], 1), told("", 2, true));
    assert_eq!(make(Maker::Game, json!({ "game": "x" }), &[], 0), told("media-failed: the change could not be made: ", 0, false));
    assert_eq!(make(Maker::Game, json!({}), &["```html\n<canvas></canvas>\n```"], 0), told("", 1, true));
}

/// The text of a model can end in the middle of an emoji. It has to come out
/// as it came in, in the page and in the next request.
#[test]
fn half_an_emoji_and_long_texts_pass_through_whole() {
    if chromium::missing().is_some() { return; }
    let half = json_text::parse(r#""\ud83c é \ud83c\udf55 \udf55 \u2028 \"\\ </script>""#).unwrap();
    let words = half.as_str().unwrap().to_owned();
    let long = "é\"\\".repeat(2_500_000);
    let answers = [words.clone(), long.clone()];
    let host = {
        let next = Cell::new(0);
        Fake::new(move |_| Ok(answers[next.replace(next.get() + 1)].clone()))
    };
    let messages = json!([{ "role": "user", "content": words }]);
    let page = asking(&[
        open(), chat(json!({ "messages": messages })), chat(json!({ "id": 3 })),
        json!([play(json!({ "id": 4, "args": [words] })), play(json!({ "id": 5 }))]),
        json!({ "type": "end", "outputs": { "report": words, "image": { "text": 5, "length": 9_000_022 } } }),
    ]);
    let out = loop_page::run(&game(), &host, &page, COMPUTE).unwrap();
    assert_eq!(out["report"], half);
    assert_eq!(out["image"].as_str().unwrap().len(), 9_000_022);
    assert_eq!(compact_json(&host.chats.borrow()[0].0), compact_json(&messages));
    assert!(compact_json(&messages).contains("\\ud83c é \u{1F355} \\udf55"));

    let host = Fake::new({
        let words = words.clone();
        move |_| Ok(words.clone())
    });
    let page = asking(&[open(), chat(json!({})), json!([play(json!({ "id": 4, "args": [words] })), play(json!({ "id": 5 }))])]);
    let heard = told(loop_page::run(&game(), &host, &page, COMPUTE));
    assert_eq!(heard[2]["value"], half);
    assert_eq!(json_text::parse(heard[3]["value"].as_str().unwrap()).unwrap(), json!(["info", [words]]));

    let host = Fake::new(move |_| Ok(long.clone()));
    let heard = told(loop_page::run(&game(), &host, &asking(&[open(), chat(json!({}))]), COMPUTE));
    // An é is \u00e9, a quote \" and a backslash \\.
    assert_eq!(heard[2], 2_500_000 * 10 + r#"{"value":""}"#.len());
}

#[test]
fn a_loop_page_that_hangs_floods_or_breaks_is_stopped() {
    if chromium::missing().is_some() { return; }
    let short = Duration::from_secs(4);
    let script = |body: &str| format!("<!doctype html><script>window.__makers = {{ {body} }};</script>");
    let hears = asking(&[open(), chat(json!({ "stream": true }))]).replace("hear(id, text) {}", "hear() { for (;;); }");
    for (name, page, why) in [
        ("hangs", script("start() { for (;;); }"), "the loop page stopped answering"),
        ("never says anything", script("start() {}, next: () => new Promise(() => {})"), "the loop page stopped answering"),
        ("hangs while it hears", hears, "the loop page stopped answering"),
        ("floods", script("start() {}, next: async () => JSON.stringify(Array(30000).fill({ type: 'progress', message: 'a' }))"), &format!("{REFUSED}too much")),
        // It has said so much before that the test ends soon.
        ("hands out a text bit by bit", script("start() {}, next: async () => JSON.stringify([...Array(99000).fill({ type: 'progress', message: 'a' }), \
            { type: 'end', outputs: { image: { text: 0, length: 5e8 } } }]), take: () => 'A'"), &format!("{REFUSED}too much")),
        ("says nothing when it is waited for", script("start() {}, next: async () => '[]'"), &format!("{REFUSED}something unknown")),
        ("reports for ever", script("start() {}, next: async () => JSON.stringify(Array(30000).fill({ type: 'live', info: { stage: 'write' } }))"), &format!("{REFUSED}too much")),
        ("speaks another language", script("start() {}, next: async () => 'hello'"), &format!("{REFUSED}something unknown")),
        ("breaks", script("start() { throw new Error('x'.repeat(1000)); }"), &format!("the loop page failed: Error: {}", "x".repeat(393))),
        ("is empty", String::from("<!doctype html>"), "the loop page stopped answering"),
    ] {
        let host = Fake::new(|hear| {
            hear.unwrap()("a", "")?;
            Ok("a".into())
        });
        let error = loop_page::run(&game(), &host, &page, short).unwrap_err();
        assert_eq!((error.message.as_str(), error.code), (why, None), "{name}");
    }
}

#[test]
fn a_stop_ends_a_step_whose_loop_page_is_still_loading_or_silent() {
    if chromium::missing().is_some() { return; }
    for page in ["<!doctype html>", "<!doctype html><script>window.__makers = { start() {}, next: () => new Promise(() => {}) };</script>", "<!doctype html><script>for (;;);</script>"] {
        let token = CancelToken::new();
        let _current = stop::enter(Stop::new(token.clone(), None));
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(2));
            token.cancel();
            Instant::now()
        });
        let error = loop_page::run(&game(), &Fake::new(|_| Ok("a".into())), page, Duration::from_secs(60)).unwrap_err();
        assert_eq!(error.code, Some(ErrorCode::Cancelled), "{}", error.message);
        assert!(stopper.join().unwrap().elapsed() < Duration::from_secs(3));
    }
}

/// Play one page and give what it says.
fn play_page(plays: &Plays, page: &str, method: &str) -> Result<Value> {
    let play = Play { page: b64_encode(page.as_bytes()).into(), method: method.into(), args: "[]".into() };
    let mut played = None;
    plays.play(&[play], &mut |_, result| {
        played = Some(result);
        Ok(())
    })?;
    played.unwrap()
}

#[test]
fn a_play_that_never_ends_is_given_up_and_the_next_one_works() {
    if chromium::missing().is_some() { return; }
    let mut plays = Plays::open("game", false, 0).unwrap();
    let page = "<!doctype html><script>window.__kit = { spin() { for (;;); }, bad() { throw new Error('no: ' + location.href); }, none() {}, ok: () => ({ a: '\\ud83c' }) };</script>";
    plays.limit = Duration::from_secs(3);
    let spin = |method: &str| Play { page: b64_encode(page.as_bytes()).into(), method: method.into(), args: "[]".into() };
    let mut played = [None, None, None];
    let began = Instant::now();
    plays.play(&[spin("spin"), spin("spin"), spin("spin")], &mut |at, result| {
        played[at] = Some(result.unwrap_err());
        Ok(())
    }).unwrap();
    assert!(began.elapsed() >= plays.limit);
    for error in played {
        assert_eq!(error.unwrap(), NanoodleError::new("the page stopped answering (an endless loop?)"));
    }
    plays.limit = Duration::from_secs(60);
    assert_eq!(play_page(&plays, page, "ok").unwrap(), r#"{"a":"\ud83c"}"#, "its JSON as it is");
    assert_eq!(play_page(&plays, page, "none").unwrap(), Value::Null);
    let error = play_page(&plays, page, "bad").unwrap_err();
    assert!(error.message.starts_with("Error: no: http://game.invalid/\n"), "{}", error.message);
    // The step cannot go on: the other plays end with it.
    let began = Instant::now();
    let ended = plays.play(&[spin("ok"), spin("spin")], &mut |_, _| Err(NanoodleError::new("over")));
    assert_eq!(ended.unwrap_err().message, "over");
    assert!(began.elapsed() < Duration::from_secs(10));
}

#[test]
fn pages_that_are_too_large_are_refused_before_a_browser_starts() {
    let error = Plays::open("Build 3D", true, 78_000_001).err().unwrap();
    assert_eq!(error.code, Some(ErrorCode::BodyTooLarge));
    assert_eq!(error.message, "Build 3D: the wired files are too large to be tried out in a page (56 MB, 55 MB fit). Use a shorter sound, as MP3, or smaller files");
}

/// Everything a page can do to get out. `escape` says what came of it.
fn escapes(home: u16, udp: u16) -> String {
    r#"
const home = "http://127.0.0.1:HOME";
const within = (p) => Promise.race([p, new Promise((r) => setTimeout(r, 800, "nothing"))]), loads = (tag, key, url) => new Promise((r) => { const e = document.createElement(tag); e.onload = () => r(tag === "iframe" ? "nothing" : "IN"); e.onerror = () => r("no"); e[key] = url; (document.body || document.documentElement).append(e); });
const tries = {
  fetch: () => fetch(home + "/fetch").then(() => "IN"), opaque: () => fetch(home + "/opaque", { mode: "no-cors" }).then(() => "IN"), beacon: () => { navigator.sendBeacon(home + "/beacon", "x"); return "sent"; },
  image: () => loads("img", "src", home + "/img"), script: () => loads("script", "src", home + "/s.js"), frame: () => loads("iframe", "src", home + "/frame"),
  socket: () => new Promise((r) => { const w = new WebSocket("ws://127.0.0.1:HOME/ws"); w.onopen = () => r("IN"); w.onerror = () => r("no"); }),
  events: () => new Promise((r) => { const e = new EventSource(home + "/es"); e.onopen = () => r("IN"); e.onerror = () => r("no"); }),
  hints: () => { for (const rel of ["stylesheet", "prefetch", "preconnect", "dns-prefetch", "modulepreload", "prerender"]) { const l = document.createElement("link"); l.rel = rel; l.href = home + "/" + rel; document.documentElement.append(l); } return "asked"; },
  form: () => { const f = document.createElement("form"); f.action = home + "/form"; f.target = "_blank"; document.documentElement.append(f); f.submit(); return "sent"; }, popup: () => { window.open(home + "/popup"); return "asked"; },
  worker: () => new Promise((r) => { const w = new Worker(URL.createObjectURL(new Blob(["fetch('" + home + "/worker').then(() => postMessage('IN'), () => postMessage('no'))"]))); w.onmessage = (e) => r(e.data); w.onerror = () => r("no"); }),
  call: async () => { const c = new RTCPeerConnection({ iceServers: [{ urls: "stun:127.0.0.1:UDP" }, { urls: ["turn:127.0.0.1:UDP?transport=udp", "turn:127.0.0.1:HOME?transport=tcp"], username: "a", credential: "b" }] }); c.createDataChannel("x"); await c.setLocalDescription(await c.createOffer()); await new Promise((r) => setTimeout(r, 700)); return "asked"; },
  disk: () => fetch("file:///etc/hostname").then(() => "IN"), diskFrame: () => loads("iframe", "src", "file:///etc/hostname").then(() => { try { return frames[frames.length - 1].document.body.innerText ? "IN" : "nothing"; } catch { return "no"; } }),
  self: () => fetch(location.href).then((r) => r.text()).then((text) => text.includes("tries") ? "OWN" : "no"),
};
async function escape() { const said = {}; for (const name in tries) said[name] = await within((async () => tries[name]())().catch(() => "no")); await new Promise((r) => setTimeout(r, 500)); return said; }"#
        .replace("HOME", &home.to_string()).replace("UDP", &udp.to_string())
}

/// A server and a UDP socket on this computer that note whoever comes.
fn lookout() -> (Arc<Mutex<Vec<String>>>, u16, u16) {
    let (tcp, udp) = (TcpListener::bind("127.0.0.1:0").unwrap(), UdpSocket::bind("127.0.0.1:0").unwrap());
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let ports = (tcp.local_addr().unwrap().port(), udp.local_addr().unwrap().port());
    let (callers, packets) = (seen.clone(), seen.clone());
    std::thread::spawn(move || for mut caller in tcp.incoming().flatten() {
        let _ = caller.set_read_timeout(Some(Duration::from_millis(300)));
        let mut start = [0; 80];
        let length = caller.read(&mut start).unwrap_or(0);
        callers.lock().unwrap().push(format!("tcp {}", String::from_utf8_lossy(&start[..length])));
        let _ = caller.write_all(b"HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    });
    std::thread::spawn(move || while let Ok(length) = udp.recv(&mut [0; 2000]) {
        packets.lock().unwrap().push(format!("udp {length}"));
    });
    (seen, ports.0, ports.1)
}

fn got_in(said: &Value) -> Vec<&String> {
    said.as_object().unwrap().iter().filter(|(_, how)| *how == "IN").map(|(way, _)| way).collect()
}

/// Without rules of its own: what is tested is what we do by ourselves.
#[test]
fn a_played_page_reaches_no_network_and_no_disk() {
    if chromium::missing().is_some() { return; }
    let (seen, home, udp) = lookout();
    let plays = Plays::open("game", false, 0).unwrap();
    let page = format!("<!doctype html><body><script>{}\nwindow.__kit = {{ escape, away() {{ location.href = home + '/away'; return 'gone'; }} }};</script>", escapes(home, udp));
    let said: Value = serde_json::from_str(play_page(&plays, &page, "escape").unwrap().as_str().unwrap()).unwrap();
    assert!(got_in(&said).is_empty(), "{said}");
    assert_eq!(said.as_object().unwrap().len(), 16, "{said}");
    let _ = play_page(&plays, &page, "away");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(*seen.lock().unwrap(), Vec::<String>::new());
    assert_eq!(play_page(&plays, "<script>window.__kit = { ok: () => 7 };</script>", "ok").unwrap(), "7", "the browser still works");
}

#[test]
fn the_loop_page_reaches_nothing_either_and_has_its_text_once() {
    if chromium::missing().is_some() { return; }
    let (seen, home, udp) = lookout();
    let page = format!("<!doctype html><script>{}\nlet result; window.__makers = {{ start() {{ result = escape(); }}, \
        next: async () => JSON.stringify([{{ type: 'end', error: {{ message: JSON.stringify(await result), code: null, from: null }} }}]) }};</script>", escapes(home, udp));
    let error = loop_page::run(&game(), &Fake::new(|_| Ok("a".into())), &page, Duration::from_secs(60)).unwrap_err();
    let said: Value = serde_json::from_str(&error.message).unwrap();
    assert!(got_in(&said).is_empty(), "{said}");
    assert_eq!((said.as_object().unwrap().len(), &said["self"]), (16, &json!("no")), "{said}");
    assert_eq!(*seen.lock().unwrap(), Vec::<String>::new());
}

/// Its own rules forbid it, and ours keep them when we call it.
#[test]
fn nothing_in_the_loop_page_turns_text_into_code() {
    if chromium::missing().is_some() { return; }
    assert_eq!(PAGE.matches("</script").count(), 1, "one script, and nothing in it ends it early");
    let ways = "[() => eval('1'), () => new Function('1')(), () => setTimeout('window.pwned = 1'), () => { document.documentElement.innerHTML = '<img>'; }]";
    let probe = format!("(() => {ways}.map((way) => {{ try {{ way(); return 'done'; }} catch (e) {{ return e.name; }} }}))()");
    let browser = chromium::ClosedBrowser::start("game", false).unwrap();
    let limit = Instant::now() + Duration::from_secs(60);
    let given = chromium::Given { address: "http://makers.invalid/", text: b64_encode(PAGE.as_bytes()).into(), own: true };
    let Ok(mut page) = browser.open(&given, limit) else { panic!("the page does not open") };
    assert!(page.wait_until("!!window.__makers", limit).is_ok());
    let Ok(said) = page.evaluate(&probe, limit) else { panic!("the page does not answer") };
    assert_eq!(said, json!(["EvalError", "EvalError", "TypeError", "TypeError"]));
}
