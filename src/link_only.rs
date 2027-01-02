//! Inputs that take a public link and no file, because the provider opens the
//! file itself. Which steps are sure to hand on a file is known before a run,
//! so a run that would stop at such an input stops before anything is paid.

use crate::audio::CLEANVOICE_FILE;
use crate::audio_params::{opens_track, track_link};
use crate::linked_sound::{CLIP_FILE, SONG_FILE};
use crate::local_links::is_local_link;
use crate::model_lists::ModelClients;
use crate::nodes::model_of;
use crate::nodes::decide::Mode;
use crate::planned_settings::Settled;
use crate::preflight::Plan;
use crate::requirements::held_media;
use crate::spec::port_number;
use crate::unset::js_trim;
use crate::values::{has_prefix, number, truthy};
use crate::{cat_item, ErrorCode, Link, NanoodleError, Node, Result};
use serde_json::{Map, Value};

/// Steps that always make a new file here. A default model may instead
/// return a link, which shows only when it has run.
const MAKES_FILE: &[&str] = &[
    "trim", "extractaudio", "mixaudio", "soundtrack", "combine", "transitionvideo", "overlayvideo", "animate2d", "particles", "transitionimage",
    "vlettering", "vframes", "resize", "mask", "composite", "lettering", "qr",
    "skeleton", "localskeleton", "moveset", "draw2d", "build3d", "trainnet", "animated", "facerig", "lipsync3d", "spellforge", "livingworlds",
    "game", "render3d", "slice-3d", "sprite-stack-render", "depthshift", "videosound",
];

/// What a wire brings. An input that takes one of these takes every later one
/// too.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub(crate) enum Address {
    File,
    Http,
    /// The picture of a model, which answers with the file itself.
    Drawn,
    Https,
    /// No link and no file.
    Words,
}

impl Address {
    /// None when the text is neither a link nor a file.
    pub fn of(text: &str) -> Option<Self> {
        let schemes = [("https:", Address::Https), ("http:", Address::Http), ("data:", Address::File), ("blob:", Address::File)];
        schemes.into_iter().find(|(scheme, _)| has_prefix(text, scheme)).map(|(_, address)| address)
    }

    /// The same for a text that is known before the run. None when it is
    /// empty.
    pub fn of_text(text: &str) -> Option<Self> {
        (!text.is_empty()).then(|| Address::of(js_trim(text)).unwrap_or(Address::Words))
    }
}

/// What the wires of a graph are sure to bring. Of several wires the best
/// counts.
pub(crate) struct SureLinks<'p> {
    plan: &'p Plan<'p>,
    /// The steps with their fields as far as they are known.
    settled: &'p [Settled<'p>],
    /// The provider runs on the user's own network and opens the links there.
    opens_all: bool,
    /// What each step makes. None when only the run can tell.
    made: Vec<Option<Address>>,
}

impl<'p> SureLinks<'p> {
    pub fn new(plan: &'p Plan, settled: &'p [Settled], opens_all: bool, clients: &ModelClients) -> Self {
        let mut links = SureLinks { plan, settled, opens_all, made: vec![None; plan.nodes.len()] };
        for &index in &plan.order {
            links.made[index] = links.make(index, clients);
        }
        links
    }

    fn make(&self, index: usize, clients: &ModelClients) -> Option<Address> {
        let Settled { node, later } = &self.settled[index];
        let known = |field: &str| !later.contains(&field);
        match node.ty.as_str() {
            // A routed model must return media inline, whatever the model
            // name or how many parts a speech request takes.
            "tts" | "image" | "edit" | "inpaint" if clients.host.endpoints.contains_key(&node.id) => Some(Address::File),
            ty if MAKES_FILE.contains(&ty) || known("extraJson") && self.plan.is_joined(index, node, clients.catalog(node)) => Some(Address::File),
            // Some of these models answer with a link.
            "image" | "edit" | "inpaint" => Some(Address::Drawn).filter(|_| known("model") && !has_prefix(&model_of(node), "recraft-ai/")),
            "decide" => self.best(self.handed_on(index).into_iter()),
            // A small MP4 that needs no cut goes on as it came, link included.
            "trimvideo" => {
                let is_cut = known("start") && node.fields.get("start").and_then(number).is_some_and(|start| start >= 0.01);
                if is_cut { Some(Address::File) } else { self.at(index, "video").filter(|video| *video == Address::File) }
            }
            ty @ ("upload" | "aupload" | "vupload" | "mupload") => held_media(ty).filter(|(field, _)| known(field)).and_then(|(field, _)| self.held(node, field)),
            _ => None,
        }
    }

    /// What a field holds. A paid step gets the file behind a link that leads
    /// to the user's own network, and an object is a texture recipe.
    fn held(&self, node: &Node, field: &str) -> Option<Address> {
        match node.fields.get(field)? {
            Value::String(link) if !self.opens_all && is_local_link(link) => Some(Address::File),
            Value::String(link) => Address::of(link),
            value => value.is_object().then_some(Address::File),
        }
    }

    /// What the wires into this port are sure to bring, or the link in the
    /// field `url`.
    pub fn at(&self, node: usize, port: &str) -> Option<Address> {
        if port == "url" {
            let Settled { node, later } = &self.settled[node];
            return if later.contains(&port) { None } else { self.held(node, port) };
        }
        self.best(self.plan.bringing(node).filter(|link| link.to_port == port))
    }

    fn best<'l>(&self, wires: impl Iterator<Item = &'l Link>) -> Option<Address> {
        let is_text = |link: &Link| matches!(link.from_port.as_str(), "text" | "yes" | "no");
        let brought: Option<Vec<Address>> = wires.map(|link| self.made[self.plan.wiring.source(link)].filter(|_| !is_text(link))).collect();
        brought?.into_iter().reduce(|best, other| if other > best { other } else { best })
    }

    /// The pictures that a Decide can hand on: any one to pick from, else the
    /// first that comes.
    fn handed_on(&self, index: usize) -> Vec<&Link> {
        let Settled { node, later } = &self.settled[index];
        let mut pictures: Vec<(u32, &Link)> = self.plan.bringing(index).filter_map(|link| Some((port_number(&link.to_port, "img")?, link))).collect();
        pictures.sort_by_key(|(number, _)| *number);
        let picks = later.contains(&"mode") || Mode::of(node) == Mode::Pick;
        let first = pictures.iter().position(|(_, link)| self.plan.is_sure(link)).filter(|_| !picks);
        pictures.truncate(first.map_or(usize::MAX, |first| first + 1));
        pictures.into_iter().map(|(_, link)| link).collect()
    }
}

fn refusal(message: impl Into<String>) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::InvalidInput, message)
}

/// Fails when a step that takes only a link gets a file for its recording.
/// `known` says which fields are known. A voice sample: `voice_sample.rs`.
pub(crate) fn check_no_file(node: &Node, known: impl Fn(&str) -> bool, catalog: Option<&Value>) -> Result<()> {
    match node.ty.as_str() {
        "cleanvoice" => Err(refusal(CLEANVOICE_FILE)),
        "splitsong" => Err(refusal(SONG_FILE)),
        "videosound" => Err(refusal(CLIP_FILE)),
        "remix" if known("model") && known("extraJson") => {
            let model = model_of(node);
            let row = catalog.and_then(|catalog| cat_item(catalog, "audio", &model));
            if !opens_track(&model, row) || track_link(node)?.is_some() {
                return Ok(());
            }
            Err(NanoodleError::with_code(
                ErrorCode::UnsupportedModelInput, "This model needs a hosted track. Wire one from a Music step, or pick another model.",
            ))
        }
        _ => Ok(()),
    }
}

/// Fails when the background of a Video edit cannot go out: only a public link
/// can, and only into an MP4.
pub(crate) fn check_background(options: &Map<String, Value>, link: Option<Address>) -> Result<()> {
    if truthy(options.get("output_format")).is_some_and(|format| format != "mp4") {
        return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, "Choose MP4 to use a background image."));
    }
    match link {
        Some(Address::File | Address::Http | Address::Drawn) => Err(refusal("Use the sample background or connect an image with a public HTTPS URL.")),
        _ => Ok(()),
    }
}

/// The error for a file on a port of a video step whose model opens a link.
pub(crate) fn takes_links_only(port: &str) -> NanoodleError {
    refusal(format!("“{port}” only takes a file with a public web link. Connect one made by another step, or pick another model."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{Provider, Reply};
    use crate::spec::{node_spec, node_type_names, Runs};
    use crate::{run, Graph, Kind, ModelEndpoint, Workflow};
    use serde_json::json;

    const FILE: &str = "data:video/mp4;base64,AAAA";
    const LINK: &str = "https://cdn.example/v.mp4";

    /// Steps `(id, type, fields)`, and wires `from.port > to.port`.
    fn graph(steps: &[(&str, &str, Value)], wires: &[&str]) -> Graph {
        let nodes: Vec<Value> = steps.iter().map(|(id, ty, fields)| json!({ "id": id, "type": ty, "fields": fields })).collect();
        let end = |end: &str| { let (node, port) = end.split_once('.').unwrap(); json!({ "node": node, "port": port }) };
        let links: Vec<Value> = wires.iter().map(|wire| { let (from, to) = wire.split_once(" > ").unwrap(); json!({ "from": end(from), "to": end(to) }) }).collect();
        Workflow::from_json(&json!({ "nodes": nodes, "links": links }).to_string()).unwrap().graph().clone()
    }

    /// What comes to the last step.
    fn brought(steps: &[(&str, &str, Value)], wires: &[&str], port: &str) -> Option<Address> {
        let graph = graph(steps, wires);
        let plan = Plan::unchecked(&graph);
        let settled: Vec<_> = (0..steps.len()).map(|step| plan.saved(step)).collect();
        let ctx = crate::Ctx::new("", "");
        SureLinks::new(&plan, &settled, false, &ModelClients::new(&ctx)).at(steps.len() - 1, port)
    }

    #[test]
    fn every_step_that_makes_a_file_here_is_known_to_make_one() {
        // These hand on what they hold or what comes in, or call a server.
        let other = ["upload", "aupload", "vupload", "mupload", "trimvideo", "endpoint"];
        for ty in node_type_names() {
            let spec = node_spec(ty).unwrap();
            let is_file = |kind| matches!(kind, Kind::Image | Kind::Audio | Kind::Video);
            let Some(output) = spec.outputs.iter().find(|output| is_file(output.kind)).filter(|_| spec.runs != Runs::Network) else { continue };
            // An Edit takes a picture on `image`, a Clean voice the rest.
            let (reader, port) = if output.kind == Kind::Image { ("edit", "image") } else { ("cleanvoice", output.kind.as_str()) };
            let came = brought(&[("a", ty, json!({})), ("n", reader, json!({}))], &[&format!("a.{} > n.{port}", output.name)], port);
            assert_eq!(came, (!other.contains(&ty)).then_some(Address::File), "{ty}");
        }
    }

    #[test]
    fn a_file_is_certain_only_when_every_way_to_it_brings_one() {
        let clip = |video: &str| ("a", "vupload", json!({ "video": video }));
        let reader = || ("n", "cleanvoice", json!({}));
        let at = |source| brought(&[source, reader()], &["a.video > n.video"], "video");
        assert_eq!(at(clip(FILE)), Some(Address::File));
        assert_eq!(at(clip(LINK)), Some(Address::Https));
        // A paid step gets the file behind it.
        assert_eq!(at(clip("http://192.168.1.2/v.mp4")), Some(Address::File));
        assert_eq!(brought(&[("t", "llm", json!({})), clip(FILE), reader()], &["t.text > a.video", "a.video > n.video"], "video"), None);
        // Two sides of an answer can share the port.
        let two = |second| {
            let steps = [("d", "compare", json!({})), ("x", "vlettering", json!({})), ("y", second, json!({})), reader()];
            brought(&steps, &["d.yes > x.runIf", "d.no > y.runIf", "x.video > n.video", "y.video > n.video"], "video")
        };
        assert_eq!(two("vlettering"), Some(Address::File));
        assert_eq!(two("tvideo"), None);
        // The best of several counts.
        let steps = [("d", "compare", json!({})), ("x", "vlettering", json!({})), ("a", "vupload", json!({ "video": LINK })), reader()];
        assert_eq!(brought(&steps, &["d.yes > x.runIf", "d.no > a.runIf", "x.video > n.video", "a.video > n.video"], "video"), Some(Address::Https));
    }

    #[test]
    fn a_background_needs_an_mp4() {
        let goes = |format: Value| check_background(json!({ "output_format": format }).as_object().unwrap(), Some(Address::Https)).is_ok();
        assert!([json!("mp4"), json!(""), json!(null), json!(0)].into_iter().all(goes));
        assert!(![json!("webm"), json!("MP4"), json!(5), json!(["mp4"])].into_iter().any(goes));
    }

    #[test]
    fn short_routed_speech_cannot_feed_clean_voice_even_without_a_catalog() {
        let graph = graph(&[
            ("s", "tts", json!({ "model": "voice", "prompt": "Hello" })), ("c", "cleanvoice", json!({})),
        ], &["s.audio > c.audio"]);
        let default = Provider::start(|_| json!({ "audioUrl": "https://files.example/talk.mp3", "cost": 0.01 }));
        let routed = Provider::start(|_| Reply::file("audio/mpeg", b"ID3").header("x-cost", "0.06"));
        let mut ctx = default.ctx();
        ctx.set_model_endpoint("s", ModelEndpoint::new(&routed.url).unwrap());
        let error = run(&graph, &ctx).unwrap_err();
        assert_eq!(error.code, Some(ErrorCode::InvalidInput));
        assert!(error.message.contains("Clean voice needs a hosted file"), "{error}");
        assert!(routed.routes().is_empty(), "{:?}", routed.routes());
        assert!(default.routes().is_empty());
        assert!(error.result.is_none());

        // A default model may still return a hosted recording.
        run(&graph, &default.ctx()).unwrap();
        assert_eq!(default.routes(), ["POST /api/v1/audio/speech", "POST /api/v1/audio/speech"]);
        assert_eq!(default.requests()[1].body["audio"], "https://files.example/talk.mp3");
    }

    #[test]
    fn routed_pictures_are_files_even_for_models_that_normally_return_links() {
        let routed = Provider::start(|_| json!({ "data": [{ "b64_json": "iVBORw0KGgo=" }], "cost": 0.01 }));
        let picture = crate::media::bytes_to_data_url(include_bytes!("../tests/fixtures/media/pixel.png"), Some("image/png"));
        for ty in ["image", "edit", "inpaint"] {
            let default = Provider::start(|request| match request.path.as_str() {
                "/v1/images/generations" => json!({ "data": [{ "url": "https://files.example/p.png" }], "cost": 0.01 }).into(),
                "/api/v1/audio/speech" => Reply::file("audio/mpeg", b"ID3"),
                _ => Reply::status(400),
            });
            let client = || default.ctx().with_catalog(json!({ "audio": [{ "id": "picture", "supported_parameters": { "image_url": {} } }] }));
            let mut ctx = client();
            ctx.set_model_endpoint("p", ModelEndpoint::new(&routed.url).unwrap());
            let mut source = json!({ "model": "recraft-ai/test", "prompt": "a drawing" });
            let mut wires = vec!["p.image > m.image"];
            if ty == "inpaint" {
                source["mask"] = json!(picture);
            }
            if ty != "image" {
                wires.push("input.image > p.image");
            }
            let graph = graph(&[
                ("input", "upload", json!({ "image": picture })), ("p", ty, source),
                ("m", "music", json!({ "model": "picture", "prompt": "rain" })),
            ], &wires);
            let error = run(&graph, &ctx).unwrap_err();
            assert_eq!(error.code, Some(ErrorCode::InvalidInput), "{ty}: {error}");
            assert!(error.message.contains("picture by public link only"), "{ty}: {error}");
            assert!(routed.routes().is_empty(), "{ty}: {:?}", routed.routes());
            assert!(default.routes().is_empty());
            assert!(error.result.is_none());

            run(&graph, &client()).unwrap();
            assert_eq!(default.routes(), ["POST /v1/images/generations", "POST /api/v1/audio/speech"]);
            assert_eq!(default.requests()[1].body["image_url"], "https://files.example/p.png");
        }
    }

    #[test]
    fn a_clip_that_needs_no_cut_goes_on_as_it_came() {
        let cut = |video: &str, start: Value, wires: &[&str]| brought(&[
            ("a", "vupload", json!({ "video": video })), ("s", "llm", json!({})), ("t", "trimvideo", json!({ "start": start })), ("n", "cleanvoice", json!({})),
        ], &[&["a.video > t.video", "t.video > n.video"], wires].concat(), "video");
        assert_eq!(cut(LINK, json!("0.009"), &[]), None);
        assert_eq!(cut(LINK, json!("0.01"), &[]), Some(Address::File));
        assert_eq!(cut(LINK, json!("2"), &["s.text > t.start"]), None);
        assert_eq!(cut(FILE, json!(""), &[]), Some(Address::File));
    }
}
