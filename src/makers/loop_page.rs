//! Drives the loop page: starts it with a job, does what it asks for, and
//! reads what it made. The page reads what models wrote, so it gets nothing
//! that its rules do not allow (`src/page-assets/makers/README.md`).

use super::{Effort, Job, Maker};
use crate::chat_stream::Hear;
use crate::chromium::{ClosedBrowser, ClosedPage, Given, PageFault};
use crate::json_text::{self, readable};
use crate::media::{b64_encode, data_url_bytes};
use crate::stop;
use crate::values::{ascii_json, has_prefix, start_of};
use crate::{ErrorCode, Live, NanoodleError, Result};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(super) const PAGE: &str = include_str!("../page-assets/makers/page.html");
const ADDRESS: &str = "http://makers.invalid/";
/// How long the page may compute at a time.
pub(super) const COMPUTE_LIMIT: Duration = Duration::from_secs(60);
/// Characters of an answer in one message. Quotes in it are escaped twice on
/// their way, and Chromium takes no message of 100 MB.
const PIECE: usize = 4 * 1024 * 1024;
const MOST_TEXT: u64 = 512 * 1024 * 1024;
/// Messages, and pieces of long texts.
const MOST_MESSAGES: usize = 100_000;
const HEAR_EVERY: Duration = Duration::from_millis(200);

/// A page to play, and what to call in it.
pub(super) struct Play {
    /// The page in base64.
    pub page: Arc<str>,
    pub method: String,
    /// A list, as JSON in ASCII.
    pub args: String,
}

/// What a play gave: the JSON text of its result, or null. What went wrong
/// in one is told to the chat model.
pub(super) type Played = Result<Value>;

/// Gets the result of each play as it comes.
pub(super) type Tell<'a> = &'a mut dyn FnMut(usize, Played) -> Result<()>;

/// Answers the questions of the page.
pub(super) trait Host {
    /// The files that came in on a port, as `data:` URLs.
    fn files(&self, port: &str) -> Result<Value>;
    /// The same for pictures, small enough for a request.
    fn pictures(&self, port: &str) -> Result<Value>;
    /// What is in a video, a `data:` URL.
    fn stills(&self, video: &str) -> Result<Value>;
    /// Get ready to play pages with files of so many characters.
    fn open(&self, solid: bool, size: u64) -> Result<()>;
    /// Play these side by side. Fails only when the step has to end.
    fn play(&self, plays: &[Play], tell: Tell) -> Result<()>;
    /// `repair` asks the small model. `effort` is empty when it stays open.
    fn chat(&self, messages: Value, repair: bool, effort: &str, hear: Option<Hear>) -> Result<String>;
    fn progress(&self, message: &str);
    fn live(&self, live: Live);
}

fn open(browser: &ClosedBrowser, html: &str, compute: Duration) -> Result<ClosedPage> {
    let given = Given { address: ADDRESS, text: b64_encode(html.as_bytes()).into(), own: true };
    let limit = Instant::now() + compute;
    let ready = format!("location.href === '{ADDRESS}' && !!window.__makers");
    browser.open(&given, limit).and_then(|mut page| page.wait_until(&ready, limit).map(|()| page)).map_err(broken)
}

/// A cheap marker check avoids opening Chromium for ordinary edits. Only
/// the shared unpacker decides which networks the saved page contains.
fn may_have_networks(start: &str) -> bool {
    let marked = |text: &str| text.contains("<script id=\"nanoodle-files-networks\">") && text.contains(";const trained=");
    if start.starts_with('<') { return marked(start); }
    data_url_bytes(start).is_ok_and(|(bytes, _)| marked(&String::from_utf8_lossy(&bytes)))
}

/// Give the trusted loop page the saved game only as string data. There
/// is no maker job, host, model, file lookup or browser for playing it.
pub(crate) fn check_game_networks(mut start: &str, ports: &[&str]) -> Result<()> {
    if ports.is_empty() || !may_have_networks(start) { return Ok(()); }
    let browser = ClosedBrowser::start(Maker::Game.step(), false)?;
    let mut page = open(&browser, PAGE, COMPUTE_LIMIT)?;
    let limit = Instant::now() + COMPUTE_LIMIT;
    while !start.is_empty() {
        let (piece, rest) = start.split_at(start.floor_char_boundary(PIECE));
        let part = ascii_json(&Value::from(piece));
        page.evaluate(&format!("void (globalThis.__savedGame ??= []).push({part})"), limit).map_err(broken)?;
        start = rest;
    }
    let call = format!("__makers.checkGameNetworks(__savedGame.join(''), {})", ascii_json(&json!(ports)));
    let answer = page.evaluate(&call, limit).map_err(broken)?;
    if answer == json!({}) { return Ok(()); }
    let error = &answer["error"];
    match (error["code"].as_str(), error["message"].as_str()) {
        (Some("invalid-input"), Some(message)) => Err(NanoodleError::with_code(ErrorCode::InvalidInput, message)),
        _ => refuse("an unknown saved network check"),
    }
}

/// Make what the job asks for: the outputs by port.
pub(super) fn run(job: &Job, host: &dyn Host, html: &str, compute: Duration) -> Result<Map<String, Value>> {
    let browser = ClosedBrowser::start(job.maker.step(), false)?;
    let page = open(&browser, html, compute)?;
    let mut driver = Driver {
        job, host, page, compute,
        waiting: VecDeque::new(), messages: 0, given: HashSet::new(), failures: HashMap::new(), pages: Vec::new(), plays: None, chats: 0,
    };
    driver.call(&format!("start({})", ascii_json(&job.value)))?;
    loop {
        if driver.waiting.is_empty() {
            driver.listen(true)?;
        }
        let Some(message) = driver.waiting.pop_front() else { continue };
        if message["type"] == "end" {
            return driver.finish(message);
        }
        driver.answer(message)?;
    }
}

struct Driver<'a> {
    job: &'a Job,
    host: &'a dyn Host,
    page: ClosedPage,
    compute: Duration,
    /// Questions, and the end, in the order in which they came.
    waiting: VecDeque<Value>,
    messages: usize,
    /// The ports whose files the page has.
    given: HashSet<String>,
    /// The errors behind the questions that failed.
    failures: HashMap<u64, NanoodleError>,
    /// The two newest pages to play, by their number.
    pages: Vec<(u64, Arc<str>)>,
    /// Was a browser for the plays asked for, and is it there?
    plays: Option<bool>,
    chats: usize,
}

fn refuse<T>(why: impl std::fmt::Display) -> Result<T> {
    Err(NanoodleError::new(format!("the loop page asked for what it may not have: {why}")))
}

/// The loop page itself went wrong, which ends the step.
fn broken(fault: PageFault) -> NanoodleError {
    match fault {
        PageFault::Threw(why) => NanoodleError::new(format!("the loop page failed: {}", readable(&start_of(&why, 400)))),
        PageFault::Silent => NanoodleError::new("the loop page stopped answering"),
        PageFault::Broken(error) => error,
    }
}

/// Is this an object with these keys at most?
fn only(value: &Value, keys: &[&str]) -> bool {
    value.as_object().is_some_and(|entries| entries.keys().all(|key| keys.contains(&key.as_str())))
}

impl Driver<'_> {
    /// Call a function of the page. It only computes then.
    fn call(&mut self, call: &str) -> Result<Value> {
        self.page.evaluate(&format!("__makers.{call}"), Instant::now() + self.compute).map_err(broken)
    }

    /// Take the new messages. Remarks are passed on at once. With `wait` there
    /// is at least one.
    fn listen(&mut self, wait: bool) -> Result<()> {
        let news = self.call(if wait { "next()" } else { "next(false)" })?;
        let news = news.as_str().and_then(|news| json_text::parse(news).ok()).filter(|news| !wait || *news != json!([]));
        let Some(Value::Array(news)) = news else { return refuse("something unknown") };
        self.count(news.len())?;
        for message in news {
            match message["type"].as_str() {
                Some("progress") => match message["message"].as_str() {
                    Some(remark) => self.host.progress(remark),
                    None => return refuse("a remark of another shape"),
                },
                Some("live") => match live(&message["info"]) {
                    Some(report) => self.host.live(report),
                    None => return refuse("a live report of another shape"),
                },
                _ => self.waiting.push_back(message),
            }
        }
        Ok(())
    }

    /// The page said this many things. Saying nothing counts as well, or it
    /// could go on for ever.
    fn count(&mut self, things: usize) -> Result<()> {
        self.messages += things.max(1);
        if self.messages > MOST_MESSAGES { refuse("too much") } else { Ok(()) }
    }

    /// Answer a question, or several plays at once.
    fn answer(&mut self, message: Value) -> Result<()> {
        let Some(id) = message["id"].as_u64() else { return refuse("something unknown") };
        let kind = message["type"].as_str().unwrap_or_default();
        match self.job.maker {
            Maker::ArtDirector if kind != "chat" => return refuse("a file or play for Art Director"),
            maker if maker.draws_asset() && !matches!(kind, "file" | "open" | "play") =>
                return refuse("a request outside the local renderer"),
            _ => {}
        }
        let value = match kind {
            kind @ ("file" | "picture") => self.files(kind, &message["port"])?,
            "stills" => {
                let video = self.take(&message["video"])?;
                if !has_prefix(&video, "data:") {
                    return refuse("stills of something that is no file");
                }
                self.host.stills(&video)
            }
            "open" => {
                let (Some(solid), Some(size), None) = (message["three"].as_bool(), message["size"].as_u64(), self.plays) else {
                    return refuse("another browser");
                };
                if self.job.maker.draws_asset() && solid != (self.job.maker != Maker::SpellForge) {
                    return refuse("a browser of another kind");
                }
                let opened = self.host.open(solid, size);
                self.plays = Some(opened.is_ok());
                opened.map(|()| Value::Null)
            }
            "play" => return self.play(id, message),
            "chat" => self.chat(id, message)?.map(Value::from),
            _ => return refuse("something unknown"),
        };
        self.tell(id, value, false)
    }

    /// Hand over the answer to a question, or say that there is none. Only of
    /// a play may the page know why.
    fn tell(&mut self, id: u64, value: Result<Value>, play: bool) -> Result<()> {
        let answer = match value {
            Ok(value) => json!({ "value": value }),
            Err(error) => {
                // Nothing else matters when the step has to stop.
                stop::current().check()?;
                let mut told = json!({ "code": error.code.map(ErrorCode::as_str) });
                if play {
                    told["message"] = error.message.as_str().into();
                }
                self.failures.insert(id, error);
                json!({ "error": told })
            }
        };
        let answer = ascii_json(&answer);
        let mut rest = answer.as_str();
        while !rest.is_empty() {
            let (piece, more) = rest.split_at(rest.len().min(PIECE));
            self.call(&format!("answer({id}, {}, {})", Value::from(piece), more.is_empty()))?;
            rest = more;
        }
        Ok(())
    }

    /// A long text of the page, piece by piece.
    fn take(&mut self, text: &Value) -> Result<String> {
        let number = |key: &str| text[key].as_u64();
        let (true, Some(id), Some(length)) = (only(text, &["text", "length"]), number("text"), number("length").filter(|length| *length <= MOST_TEXT)) else {
            return refuse("a text of another shape");
        };
        let mut whole = String::new();
        while (whole.len() as u64) < length {
            self.count(1)?;
            let piece = self.call(&format!("take({id}, {})", whole.len()))?;
            // All of it is ASCII, so that bytes are characters.
            match piece.as_str() {
                Some(piece) if !piece.is_empty() && piece.is_ascii() && (whole.len() + piece.len()) as u64 <= length => whole.push_str(piece),
                _ => return refuse("a text of another length"),
            }
        }
        Ok(whole)
    }

    fn files(&mut self, kind: &str, port: &Value) -> Result<Result<Value>> {
        let known = port.as_str().filter(|port| self.job.ports.iter().any(|own| own == port));
        let is_picture = |port: &&str| port.strip_prefix("image").is_some_and(|number| number.bytes().all(|c| c.is_ascii_digit()));
        let Some(port) = known.filter(|port| kind == "file" || is_picture(port)).filter(|port| self.given.insert((*port).to_owned())) else {
            return refuse(format_args!("the port {}", start_of(&readable(&port.to_string()), 60)));
        };
        Ok(if kind == "file" { self.host.files(port) } else { self.host.pictures(port) })
    }

    /// The plays that were asked for together are played together.
    fn play(&mut self, id: u64, message: Value) -> Result<()> {
        let mut asked = vec![(id, message)];
        while let Some(id) = self.waiting.front().filter(|next| next["type"] == "play").and_then(|next| next["id"].as_u64()) {
            asked.extend(self.waiting.pop_front().map(|next| (id, next)));
        }
        let (mut ids, mut plays) = (Vec::new(), Vec::new());
        for (id, message) in asked {
            let method = message["method"].as_str().filter(|method| self.job.maker.methods().contains(method));
            let (Some(true), Some(method), true) = (self.plays, method, message["args"].is_array()) else {
                return refuse("a play of another kind");
            };
            ids.push(id);
            plays.push(Play { page: self.page_of(&message["page"])?, method: method.into(), args: ascii_json(&message["args"]) });
        }
        let host = self.host;
        host.play(&plays, &mut |at, played| {
            self.tell(ids[at], played, true)?;
            self.listen(false)
        })
    }

    /// A page to play. The two newest are kept, as in the loop page.
    fn page_of(&mut self, page: &Value) -> Result<Arc<str>> {
        let number = page["text"].as_u64();
        if let Some((_, kept)) = self.pages.iter().find(|(kept, _)| Some(*kept) == number) {
            return Ok(kept.clone());
        }
        let text: Arc<str> = self.take(page)?.into();
        if !is_base64(&text) {
            return refuse("a page that is no file");
        }
        if self.pages.len() == 2 {
            self.pages.remove(0);
        }
        self.pages.extend(number.map(|number| (number, text.clone())));
        Ok(text)
    }

    fn chat(&mut self, id: u64, mut message: Value) -> Result<Result<String>> {
        let another = |waiting: &VecDeque<Value>| waiting.iter().any(|next| next["type"] == "chat");
        self.chats += 1;
        let most = self.job.most_chats;
        if self.job.maker == Maker::Skeleton && message["model"] != "step" {
            return refuse("a chat with another model");
        }
        if let Some(fault) = chat_fault(&message, &self.job.effort) {
            return refuse(fault);
        }
        if matches!(self.job.maker, Maker::Animated | Maker::FaceRig | Maker::ArtDirector) && message["model"] != "step" {
            return refuse("a chat with another model");
        }
        if another(&self.waiting) {
            return refuse("two chats at once");
        }
        if self.job.maker == Maker::ArtDirector {
            // This step only edits a JSON document in the original sealed page.
            // It needs no second browser and may never pay for media or repairs.
            let text_only = message["messages"].as_array().is_some_and(|rows| rows.iter().all(|row| {
                row["content"].as_str().is_some_and(|text| !crate::motion_director::inline_file(text))
            }));
            if !text_only || message["stream"] != false || message["effort"] != "low" {
                return refuse("a chat outside the Art Director plan");
            }
        } else if self.plays != Some(true) {
            return refuse("a chat before a browser");
        }
        if self.chats > most {
            return refuse(format_args!("more than {most} chats"));
        }
        let (messages, repair, streams) = (message["messages"].take(), message["model"] == "repair", message["stream"] == true);
        let (mut last, mut fault): (Option<Instant>, _) = (None, None);
        let host = self.host;
        let mut hear = |text: &str, reasoning: &str| {
            if last.is_some_and(|last| last.elapsed() < HEAR_EVERY) {
                return Ok(());
            }
            last = Some(Instant::now());
            let heard = self.call(&format!("hear({id}, {}, {})", ascii_json(&text.into()), ascii_json(&reasoning.into())))
                .and_then(|_| self.listen(false))
                .and_then(|()| if another(&self.waiting) { refuse("two chats at once") } else { Ok(()) });
            heard.inspect_err(|error| fault = Some(error.clone()))
        };
        let answer = host.chat(messages, repair, message["effort"].as_str().unwrap_or_default(), streams.then_some(&mut hear));
        // What went wrong with the loop page is no answer to it.
        fault.map_or(Ok(answer), Err)
    }

    fn finish(&mut self, mut end: Value) -> Result<Map<String, Value>> {
        if end.get("error").is_some_and(|error| !error.is_null()) {
            return Err(self.failure(&end["error"])?);
        }
        let Value::Object(made) = end["outputs"].take() else { return refuse("other outputs") };
        let mut outputs = Map::new();
        for (port, value) in made {
            if !self.job.maker.outputs().contains(&port.as_str()) {
                return refuse("other outputs");
            }
            if matches!(port.as_str(), "report" | "guide" | "network" | "layout" | "controls" | "cues" | "plan")
                || port == "map" && self.job.maker == Maker::LivingWorlds {
                let Value::String(text) = value else { return refuse("an output of another kind") };
                outputs.insert(port, self.with_words(&text, "\nstopped early: ", 240).into());
            } else if !value.is_null() {
                let file = self.take(&value)?;
                if !is_file_for(&port, &file) {
                    return refuse("an output that is no file");
                }
                outputs.insert(port, file.into());
            }
        }
        Ok(outputs)
    }

    /// Our own error knows more than the page: a status, an address, a price.
    /// What it says is what the page says of it.
    fn failure(&self, told: &Value) -> Result<NanoodleError> {
        let (true, Some(message)) = (only(told, &["message", "code", "from"]), told["message"].as_str()) else {
            return refuse("an error of another shape");
        };
        let own = told["from"].as_u64().and_then(|id| self.failures.get(&id)).cloned();
        let code = ErrorCode::ALL.iter().copied().find(|code| told["code"] == code.as_str());
        let words = self.with_words(message, "", usize::MAX);
        let error = own.unwrap_or_else(|| NanoodleError { code, ..NanoodleError::new("") });
        Ok(NanoodleError { message: readable(&words).into_owned(), ..error })
    }

    /// The page does not know what an error said. It leaves a mark for it at
    /// the end of a text, after `before`. Anywhere else, a model wrote it.
    /// Without `before`, the mark has to be all of the text.
    fn with_words(&self, text: &str, before: &str, most: usize) -> String {
        let marked = || {
            let (start, mark) = text.rsplit_once("[[error ")?;
            let right_place = if before.is_empty() { start.is_empty() } else { start.ends_with(before) };
            let id = mark.strip_suffix("]]").filter(|id| right_place && id.bytes().all(|c| c.is_ascii_digit()))?;
            let error = self.failures.get(&id.parse().ok()?)?;
            Some(format!("{start}{}", start_of(&error.message, most)))
        };
        marked().unwrap_or_else(|| text.to_owned())
    }
}

/// Why this is no chat request that the page may send.
fn chat_fault(chat: &Value, own: &Effort) -> Option<&'static str> {
    if !matches!(chat["model"].as_str(), Some("step" | "repair")) {
        return Some("a chat with another model");
    }
    let is_word = |word: &str| (1..=20).contains(&word.len()) && word.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'));
    if !match &chat["effort"] {
        Value::Null => true,
        Value::String(effort) => *effort == own.0 || is_word(effort),
        _ => false,
    } {
        return Some("an effort that is no word");
    }
    let messages = chat["messages"].as_array().filter(|messages| !messages.is_empty() && chat["stream"].is_boolean());
    let Some(messages) = messages else { return Some("a chat without messages") };
    let is_part = |part: &Value| match part["type"].as_str() {
        Some("text") => only(part, &["type", "text"]) && part["text"].is_string(),
        // Never an address, to which the provider would go.
        Some("image_url") => only(part, &["type", "image_url"]) && only(&part["image_url"], &["url"])
            && part["image_url"]["url"].as_str().is_some_and(|url| has_prefix(url, "data:")),
        _ => false,
    };
    let is_message = |message: &Value| {
        let content = &message["content"];
        only(message, &["role", "content"]) && matches!(message["role"].as_str(), Some("system" | "user" | "assistant"))
            && (content.is_string() || content.as_array().is_some_and(|parts| parts.iter().all(is_part)))
    };
    (!messages.iter().all(is_message)).then_some("a chat message of another shape")
}

/// The keys of a live report that the shared spec lists, each with a value
/// of its type. None without a stage.
fn live(info: &Value) -> Option<Live> {
    let usual = info["usual"].as_array().and_then(|usual| match &usual[..] {
        [from, to] => from.as_f64().zip(to.as_f64()),
        _ => None,
    });
    let text = |key: &str| info[key].as_str().map(|text| readable(text).into_owned());
    let count = |key: &str| info[key].as_u64();
    Some(Live {
        stage: text("stage")?,
        usual,
        round: count("round"),
        rounds: count("rounds"),
        passed: count("passed"),
        checks: count("checks"),
        thinking: count("thinking"),
        lines: count("lines"),
        step: count("step"),
        steps: count("steps"),
        examples: count("examples"),
        closeness: info["closeness"].as_f64(),
        fight: info["fight"].as_bool(),
        training: info["training"].as_bool(),
        code: text("code"),
        picture: text("picture").filter(|picture| picture.starts_with("data:image/")),
        label: text("label"),
    })
}

fn is_base64(text: &str) -> bool {
    let data = text.trim_end_matches('=');
    !data.is_empty() && data.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/'))
}

/// Is this a whole file of a type that this output has?
fn is_file_for(port: &str, url: &str) -> bool {
    let types: &[&str] = match port {
        "game" | "preview" => &["text/html"],
        "model" => &["model/gltf-binary"],
        _ => &["image/png", "image/jpeg"],
    };
    let head = url.strip_prefix("data:").and_then(|rest| rest.split_once(";base64,"));
    head.is_some_and(|(mime, data)| {
        let valid = if port == "audio" {
            mime.strip_prefix("audio/").is_some_and(|sub| !sub.is_empty() && sub.bytes().all(|c|
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'+' | b'-')))
        } else { types.contains(&mime) };
        valid && is_base64(data)
    })
}

impl Maker {
    /// What the page may call in a page that it lets us play.
    fn methods(self) -> &'static [&'static str] {
        match self {
            Maker::Game => &["info", "basics", "view", "play", "replay", "sheet", "survey"],
            Maker::Draw2d => &["drawing", "survey"],
            Maker::Build3d => &["sculpture", "survey"],
            Maker::TrainNetwork => &["examples", "dataset", "survey"],
            Maker::Animated => &["survey", "animate"],
            Maker::Skeleton | Maker::LocalSkeleton | Maker::Moveset => &["humanoid"],
            Maker::FaceRig => &["preview"],
            Maker::LipSync3d => &["decode", "preview"],
            Maker::SpellForge | Maker::LivingWorlds => &["palette", "preview"],
            Maker::ArtDirector => &[],
        }
    }

    fn outputs(self) -> &'static [&'static str] {
        match self {
            Maker::Game => &["game", "image", "map", "cast", "report"],
            Maker::Draw2d => &["image", "sheet", "layout", "report"],
            Maker::Skeleton | Maker::LocalSkeleton | Maker::Moveset | Maker::Animated | Maker::Build3d => &["model", "image", "sheet", "report"],
            Maker::TrainNetwork => &["network", "preview", "image", "sheet", "guide", "report"],
            Maker::FaceRig => &["model", "image", "sheet", "controls", "report"],
            Maker::LipSync3d => &["model", "image", "sheet", "controls", "report", "audio", "cues"],
            Maker::SpellForge => &["image", "sheet", "layout", "plan", "report"],
            Maker::LivingWorlds => &["model", "image", "sheet", "map", "plan", "report"],
            Maker::ArtDirector => &["plan"],
        }
    }
}
