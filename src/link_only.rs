//! Inputs that take a public link and no file, because the provider opens the
//! file itself. Which steps are sure to hand on a file is known before a run,
//! so a run that would stop at such an input stops before anything is paid.

use crate::audio::CLEANVOICE_FILE;
use crate::audio_params::{opens_track, track_link};
use crate::linked_sound::{CLIP_FILE, SONG_FILE};
use crate::local_links::is_local_link;
use crate::nodes::model_of;
use crate::preflight::Plan;
use crate::requirements::held_media;
use crate::values::{has_prefix, number};
use crate::{cat_item, ErrorCode, Link, NanoodleError, Node, Result};
use serde_json::{Map, Value};

/// Steps that always make a new file here. What a model makes can be a link or
/// a file, which shows only when it has run.
const MAKES_FILE: [&str; 21] = [
    "trim", "extractaudio", "mixaudio", "soundtrack", "combine", "overlayvideo", "vlettering", "vframes", "resize", "mask", "composite", "lettering", "qr",
    "draw2d", "build3d", "game", "render3d", "slice-3d", "sprite-stack-render", "depthshift", "videosound",
];

/// What a wire brings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Address {
    Https,
    Http,
    File,
}

impl Address {
    /// None when the text is neither a link nor a file.
    pub fn of(text: &str) -> Option<Self> {
        let schemes = [("https:", Address::Https), ("http:", Address::Http), ("data:", Address::File), ("blob:", Address::File)];
        schemes.into_iter().find(|(scheme, _)| has_prefix(text, scheme)).map(|(_, address)| address)
    }
}

/// What the wires of a graph are sure to bring.
pub(crate) struct SureLinks<'p> {
    plan: &'p Plan<'p>,
    /// The provider runs on the user's own network and opens the links there.
    opens_all: bool,
    /// What each step makes. None when only the run can tell.
    made: Vec<Option<Address>>,
}

impl<'p> SureLinks<'p> {
    pub fn new(plan: &'p Plan, opens_all: bool, catalog: Option<&Value>) -> Self {
        let mut links = SureLinks { plan, opens_all, made: vec![None; plan.nodes.len()] };
        for &index in &plan.order {
            links.made[index] = links.make(index, catalog);
        }
        links
    }

    fn make(&self, index: usize, catalog: Option<&Value>) -> Option<Address> {
        let node = &self.plan.nodes[index];
        let known = |field: &str| !self.plan.is_pending(index, field);
        match node.ty.as_str() {
            ty if MAKES_FILE.contains(&ty) || self.plan.is_joined(index, catalog) => Some(Address::File),
            // A small MP4 that needs no cut goes on as it came, link included.
            "trimvideo" => {
                let is_cut = known("start") && node.fields.get("start").and_then(number).is_some_and(|start| start >= 0.01);
                if is_cut { Some(Address::File) } else { self.at(index, "video").filter(|video| *video == Address::File) }
            }
            ty @ ("upload" | "aupload" | "vupload") => held_media(ty).filter(|(field, _)| known(field)).and_then(|(field, _)| self.held(node, field)),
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
    /// field `url`. None as well when they differ.
    pub fn at(&self, node: usize, port: &str) -> Option<Address> {
        if port == "url" {
            return if self.plan.is_pending(node, port) { None } else { self.held(&self.plan.nodes[node], port) };
        }
        let mut brought = self.plan.bringing(node).filter(|link| link.to_port == port).map(|link: &Link| self.made[self.plan.wiring.source(link)]);
        let first = brought.next()?;
        first.filter(|_| brought.all(|other| other == first))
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
    if !matches!(options.get("output_format").and_then(Value::as_str), None | Some("" | "mp4")) {
        return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, "Choose MP4 to use a background image."));
    }
    match link {
        Some(Address::File | Address::Http) => Err(refusal("Use the sample background or connect an image with a public HTTPS URL.")),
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
    use crate::spec::{node_spec, node_type_names, Runs};
    use crate::{Graph, Kind, Workflow};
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
        SureLinks::new(&Plan::unchecked(&graph), false, None).at(steps.len() - 1, port)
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
