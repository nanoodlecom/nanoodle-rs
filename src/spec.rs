//! What every node type looks like: ports, fields, inputs, settings.
//!
//! The table is `conformance/nodes.json`, written from the JavaScript source
//! and shared unchanged by the three executors, so there is no Rust copy of
//! it to keep in step. It is read once, on first use.

use crate::branches::RUN_IF;
use crate::setting_ports::option_key;
use crate::values::{is_word, Reading};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::OnceLock;

const TABLE: &str = include_str!("../conformance/nodes.json");
/// Steps of the shared table that this executor does not have yet. A graph with one stops with `unknown-node-type`.
pub(crate) const NOT_HERE_YET: [&str; 3] = ["circuit", "case", "program"];

/// The most still frames one Video → frames step makes.
pub(crate) const MAX_FRAMES: i64 = 48;

/// What a port or input carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Kind {
    /// Text on one line.
    Text,
    /// Text of any length.
    Textarea,
    /// A model id.
    Model,
    /// A number, given as one or as text.
    Number,
    /// Yes or no.
    Boolean,
    /// One of a list of options.
    Select,
    /// A color such as `#efe6d2`.
    Color,
    /// One of the options of a Choice step.
    Choice,
    /// A picture.
    Image,
    /// A sound file.
    Audio,
    /// A video.
    Video,
    /// A 3D file.
    Model3d,
    /// A browser game: an HTML page with everything in it.
    Game,
    /// A PDF or a text file, with its name.
    Document,
}

impl Kind {
    /// The shared spelling, such as `"textarea"`.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Textarea => "textarea",
            Kind::Model => "model",
            Kind::Number => "number",
            Kind::Boolean => "boolean",
            Kind::Select => "select",
            Kind::Color => "color",
            Kind::Choice => "choice",
            Kind::Image => "image",
            Kind::Audio => "audio",
            Kind::Video => "video",
            Kind::Model3d => "model3d",
            Kind::Game => "game",
            Kind::Document => "document",
        }
    }

    /// Is it a file, rather than text or a number?
    pub fn is_media(self) -> bool {
        matches!(self, Kind::Image | Kind::Audio | Kind::Video | Kind::Model3d | Kind::Game | Kind::Document)
    }

    fn parse(text: &str) -> Kind {
        [
            Kind::Text, Kind::Textarea, Kind::Model, Kind::Number, Kind::Boolean, Kind::Select,
            Kind::Color, Kind::Choice, Kind::Image, Kind::Audio, Kind::Video, Kind::Model3d, Kind::Game, Kind::Document,
        ]
        .into_iter()
        .find(|kind| kind.as_str() == text)
        .unwrap_or_else(|| panic!("nodes.json has an unknown kind {text:?}"))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Runs {
    /// On this machine.
    Local,
    /// Through NanoGPT, so it needs a key.
    Network,
    /// Against a server the graph names.
    Endpoint,
    /// Not at all: a note.
    Never,
}

/// Numbered ports such as img1, img2, …
pub(crate) struct Family {
    prefix: &'static str,
    /// The first number allowed, written without leading zeros. None accepts
    /// the bare prefix and any digits.
    first: Option<u32>,
    /// The most digits.
    digits: usize,
}

impl Family {
    /// The table spells families as anchored patterns of four shapes.
    fn parse(pattern: &'static str) -> Family {
        const ANY: usize = usize::MAX;
        let shapes = [(r"\d*$", None, ANY), (r"[1-9]\d*$", Some(1), ANY), (r"[1-9]\d?$", Some(1), 2), (r"(?:[2-9]|[1-9]\d+)$", Some(2), ANY)];
        let body = pattern.strip_prefix('^').expect("anchored pattern");
        shapes
            .into_iter()
            .filter_map(|(tail, first, digits)| Some(Family { prefix: body.strip_suffix(tail)?, first, digits }))
            .find(|family| family.prefix.bytes().all(|b| b.is_ascii_alphanumeric()))
            .unwrap_or_else(|| panic!("nodes.json has an unknown port family {pattern:?}"))
    }

    fn contains(&self, port: &str) -> bool {
        let Some(digits) = port.strip_prefix(self.prefix) else { return false };
        digits.len() <= self.digits && digits.bytes().all(|b| b.is_ascii_digit())
            && self.first.is_none_or(|first| !digits.starts_with('0') && digits.parse().is_ok_and(|n: u32| n >= first))
    }
}

/// One thing a step makes.
#[derive(Clone, Debug, PartialEq)]
pub struct Port {
    /// Its name in [`NodeRecord::out`](crate::NodeRecord::out).
    pub name: String,
    /// What it carries.
    pub kind: Kind,
}

/// A field a user can fill: an input or a setting.
pub(crate) struct FieldSpec {
    pub field: &'static str,
    pub label: &'static str,
    pub kind: Kind,
    pub optional: bool,
    pub default: Option<&'static Value>,
    pub options: Vec<&'static str>,
    /// Values outside `options` are allowed.
    pub open: bool,
    pub min: Option<f64>,
    pub max: Option<f64>,
    /// It counts only while this field has this value.
    pub when: Option<(&'static str, &'static Value)>,
    /// With a wire into this port it counts anyway.
    pub always: Option<&'static str>,
    /// Listed only with a wire into this port.
    pub needs: Option<&'static str>,
    /// Listed only when the workflow holds a value.
    pub only_set: bool,
    /// Not listed when each of these fields holds one or is wired.
    pub unless_set: Vec<&'static str>,
}

impl FieldSpec {
    fn reading(&self) -> Option<Reading<'_>> {
        match self.kind {
            Kind::Text | Kind::Textarea | Kind::Model | Kind::Choice => Some(Reading::Text),
            Kind::Number => Some(Reading::Number),
            Kind::Color => Some(Reading::Color),
            Kind::Boolean => Some(Reading::YesNo),
            Kind::Select if !self.options.is_empty() && !self.open => Some(Reading::OneOf(&self.options)),
            Kind::Select | Kind::Image | Kind::Audio | Kind::Video | Kind::Model3d | Kind::Game | Kind::Document => None,
        }
    }
}

pub(crate) struct NodeSpec {
    pub title: &'static str,
    pub runs: Runs,
    /// The first is the one a workflow output shows.
    pub outputs: Vec<Port>,
    pub inputs: Vec<FieldSpec>,
    pub settings: Vec<FieldSpec>,
    pub has_default_model: bool,
    /// These local steps validate saved values directly in preflight and at run time.
    raw_settings: bool,
    /// Text the step reads that is neither an input nor a setting.
    unlisted_text: &'static [&'static str],
    input_ports: Vec<&'static str>,
    input_families: Vec<Family>,
    wireable: Vec<&'static str>,
    /// A wire can fill one option of the model.
    pub wireable_options: bool,
    /// A wire can say whether the step runs.
    pub run_if: bool,
    extra_outputs: Vec<&'static str>,
    output_families: Vec<Family>,
    presets: Option<&'static Value>,
    aliases: Vec<(&'static str, Option<&'static Value>)>,
    port_aliases: Vec<(&'static str, &'static str)>,
}

impl NodeSpec {
    fn parse(ty: &str, node: &'static Value) -> NodeSpec {
        let fields = |key: &str| list(node, key).iter().map(field_spec).collect();
        let families = |key| texts(node, key).into_iter().map(Family::parse).collect();
        NodeSpec {
            title: text(node, "title"),
            runs: match text(node, "runs") {
                "local" => Runs::Local,
                "network" => Runs::Network,
                "endpoint" => Runs::Endpoint,
                "never" => Runs::Never,
                other => panic!("nodes.json has an unknown way to run {other:?}"),
            },
            outputs: list(node, "outputs")
                .iter()
                .map(|port| Port { name: text(port, "name").to_owned(), kind: Kind::parse(text(port, "type")) })
                .collect(),
            inputs: fields("inputs"),
            settings: fields("settings"),
            has_default_model: node["defaultModel"].is_string(),
            raw_settings: is_motion_film(ty) || ty == "transitionvideo" || crate::game_networks::is_step(ty),
            unlisted_text: match ty {
                "choice" => &["options", "selected"],
                "edit" => &["negativePrompt"],
                "inpaint" => &["prompt", "negativePrompt"],
                "endpoint" => &["system"],
                "split" => &["names"],
                "upload" | "aupload" | "vupload" => &["url"],
                _ => &[],
            },
            input_ports: texts(node, "inputPorts"),
            input_families: families("inputPortFamilies"),
            wireable: texts(node, "wireableFields"),
            wireable_options: match texts(node, "wireableFieldFamilies")[..] {
                [] => false,
                [r"^modelOpts\.[0-9A-Za-z_][0-9A-Za-z_-]*$"] => true,
                ref other => panic!("nodes.json has unknown fields to wire {other:?}"),
            },
            run_if: node["runIf"] == true,
            extra_outputs: texts(node, "extraOutputPorts"),
            output_families: families("outputPortFamilies"),
            presets: node.get("presetDefaults"),
            aliases: list(node, "aliases").iter().map(|alias| (text(alias, "type"), alias.get("sets"))).collect(),
            port_aliases: node["portAliases"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(from, to)| Some((from.as_str(), to.as_str()?)))
                .collect(),
        }
    }

    /// Is a wire landing here a data input, rather than a field override?
    pub fn is_input_port(&self, port: &str) -> bool {
        self.input_ports.contains(&port) || self.input_families.iter().any(|family| family.contains(port))
    }

    pub fn accepts_wire(&self, port: &str) -> bool {
        self.is_input_port(port) || self.wireable.contains(&port) || self.wireable_options && option_key(port).is_some()
            || self.run_if && port == RUN_IF
    }

    /// Could this port carry a value in some mode of the step?
    pub fn emits(&self, port: &str) -> bool {
        self.outputs.iter().any(|output| output.name == port)
            || self.extra_outputs.contains(&port)
            || self.output_families.iter().any(|family| {
                family.contains(port) && (family.prefix != "frame" || frame_index(port).is_some())
            })
    }

    /// Is it a port for files? `layers` only describes the pictures of a
    /// batch.
    pub fn emits_media(&self, port: &str) -> bool {
        self.emits(port) && port != "layers" && self.outputs.iter().all(|output| output.name != port || output.kind.is_media())
    }

    /// The name an old save's port goes by now.
    pub fn current_port<'a>(&self, port: &'a str) -> &'a str {
        self.port_aliases.iter().find(|(old, _)| *old == port).map_or(port, |(_, new)| new)
    }

    /// The fields whose stored value has one reading, and that reading. Files
    /// and lists that only suggest have none.
    pub fn readable_fields(&self) -> impl Iterator<Item = (&'static str, Reading<'_>)> {
        // A gate stops everything below it, so only true and "true" switch it on.
        let listed = self.inputs.iter().chain(&self.settings).filter(|spec| !self.raw_settings && spec.field != "gate");
        self.unlisted_text.iter().map(|&field| (field, Reading::Text)).chain(listed.filter_map(|spec| Some((spec.field, spec.reading()?))))
    }

    pub fn reading(&self, field: &str) -> Option<Reading<'_>> {
        self.readable_fields().find(|(name, _)| *name == field).map(|(_, reading)| reading)
    }

    /// A setting's default, which the chosen preset can change.
    pub fn default_for(&self, spec: &FieldSpec, preset: Option<&str>) -> Option<Value> {
        let presets = self.presets.and_then(Value::as_object).into_iter().flatten();
        let preset = presets.filter(|(name, _)| preset.is_some_and(|preset| is_word(preset, name))).find_map(|(_, values)| values.get(spec.field));
        match preset {
            Some(value) if spec.kind == Kind::Number => Some(Value::from(crate::value_text(value))),
            Some(value) => Some(value.clone()),
            None => spec.default.cloned(),
        }
    }
}

/// The index of a still-frame port, when it is one the step can make.
pub(crate) fn frame_index(port: &str) -> Option<i64> {
    let digits = port.strip_prefix("frame")?;
    if digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|index| (1..=MAX_FRAMES).contains(index))
}

/// The number of a port in a family: img is 1, img3 is 3. None when the port
/// is not `prefix` followed by digits.
pub(crate) fn port_number(port: &str, prefix: &str) -> Option<u32> {
    let digits = port.strip_prefix(prefix)?;
    if digits.is_empty() {
        return Some(1);
    }
    digits.bytes().all(|b| b.is_ascii_digit()).then(|| digits.parse().unwrap_or(u32::MAX))
}

struct Table {
    types: HashMap<&'static str, NodeSpec>,
    /// Old type name → the current one, and the fields it implies.
    aliases: HashMap<&'static str, (&'static str, Option<&'static Value>)>,
    /// Fields that decide how a run goes, so no step may set them.
    never_wired: Vec<&'static str>,
}

fn table() -> &'static Table {
    static TABLE_ONCE: OnceLock<Table> = OnceLock::new();
    TABLE_ONCE.get_or_init(|| {
        let root: &'static Value = Box::leak(Box::new(serde_json::from_str(TABLE).expect("conformance/nodes.json is JSON")));
        assert_eq!(root["maxFrames"], MAX_FRAMES, "nodes.json and MAX_FRAMES differ");
        let types: HashMap<_, _> = root["nodes"]
            .as_object()
            .expect("nodes.json lists nodes by type")
            .iter()
            .filter(|(ty, _)| !NOT_HERE_YET.contains(&ty.as_str()))
            .map(|(ty, node)| (ty.as_str(), NodeSpec::parse(ty, node)))
            .collect();
        let aliases = types
            .iter()
            .flat_map(|(ty, spec)| spec.aliases.iter().map(move |(old, sets)| (*old, (*ty, *sets))))
            .collect();
        Table { types, aliases, never_wired: texts(root, "neverWired") }
    })
}

/// Animation and transition steps that share the editor's film controls.
pub(crate) fn is_motion_film(ty: &str) -> bool {
    matches!(ty, "animate2d" | "particles" | "transitionimage")
}

pub(crate) fn is_motion_step(ty: &str) -> bool {
    ty == "motiondirector" || is_motion_film(ty)
}

pub(crate) fn node_spec(ty: &str) -> Option<&'static NodeSpec> {
    table().types.get(ty)
}

/// Fields that determine how to prepare the graph before wires arrive.
pub(crate) fn is_never_wired(field: &str) -> bool {
    table().never_wired.contains(&field)
}

/// The current name of a type a saved graph uses, and the fields an old name
/// implies.
pub(crate) fn current_type(ty: &str) -> (&str, Option<&'static Value>) {
    table().aliases.get(ty).copied().unwrap_or((ty, None))
}

/// Every node type this version can run, sorted.
pub fn node_type_names() -> Vec<&'static str> {
    let mut names: Vec<_> = table().types.keys().copied().collect();
    names.sort_unstable();
    names
}

fn list(v: &'static Value, key: &str) -> &'static [Value] {
    v.get(key).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

fn text(v: &'static Value, key: &str) -> &'static str {
    v[key].as_str().unwrap_or_else(|| panic!("nodes.json: {key} must be text in {v}"))
}

fn texts(v: &'static Value, key: &str) -> Vec<&'static str> {
    list(v, key).iter().filter_map(Value::as_str).collect()
}

fn field_spec(v: &'static Value) -> FieldSpec {
    FieldSpec {
        field: text(v, "field"),
        label: text(v, "label"),
        kind: Kind::parse(text(v, "kind")),
        optional: v["optional"] == true,
        default: v.get("default"),
        options: texts(v, "options"),
        open: v["open"] == true,
        min: v["min"].as_f64(),
        max: v["max"].as_f64(),
        when: v["when"].as_array().map(|when| (when[0].as_str().expect("a field"), &when[1])),
        always: v["always"].as_str(),
        needs: v["needs"].as_str(),
        only_set: v["onlySet"] == true,
        unless_set: texts(v, "unlessSet"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_families_follow_their_patterns() {
        for (pattern, yes, no) in [
            (r"^img\d*$", &["img", "img1", "img02"][..], &["imgs", "image1", "xi"][..]),
            (r"^image(?:[2-9]|[1-9]\d+)$", &["image2", "image10"], &["image", "image1", "image02"]),
            (r"^frame[1-9]\d*$", &["frame1", "frame48"], &["frame", "frame0", "frame01"]),
            (r"^picture[1-9]\d?$", &["picture1", "picture99"], &["picture", "picture0", "picture01", "picture100"]),
        ] {
            let family = Family::parse(pattern);
            assert!(yes.iter().all(|port| family.contains(port)), "{pattern}");
            assert!(!no.iter().any(|port| family.contains(port)), "{pattern}");
        }
    }

    #[test]
    fn the_shared_table_loads_and_knows_old_names() {
        assert_eq!(node_type_names().len(), 70);
        for (role, ty) in crate::game_networks::NETWORKS {
            let net = node_spec(ty).unwrap();
            assert_eq!(net.outputs, [Port { name: "network".into(), kind: Kind::Text }]);
            assert!(!net.emits_media("network"));
            assert!(node_spec("game").unwrap().is_input_port(role));
        }
        let animated = node_spec("animated").unwrap();
        for kind in ["skeleton", "localskeleton", "moveset"] {
            let spec = node_spec(kind).unwrap();
            assert!(spec.is_input_port("mesh"));
            assert_eq!(spec.outputs[0], animated.outputs[0]);
        }
        assert_eq!(current_type("audio").0, "tts");
        assert_eq!(current_type("decide-branch"), ("decide", Some(&serde_json::json!({"branch": true}))));
        let slicer = node_spec("slice-3d").unwrap();
        assert!(!slicer.is_input_port("clip"), "clip is a setting of Slice 3D, not a video input");
        assert_eq!(node_spec("music").unwrap().current_port("text"), "prompt");
    }
}

/// Some rules are lists of names in the code that uses them. These tests
/// compare each list with the table, so that a new step cannot be missed.
#[cfg(test)]
mod coverage {
    use super::*;
    use crate::{inputs, local_media, video_reference::JSON_PORTS, wires, Graph};

    fn specs() -> impl Iterator<Item = (&'static str, &'static NodeSpec)> {
        node_type_names().into_iter().map(|ty| (ty, node_spec(ty).unwrap()))
    }

    #[test]
    fn media_ports_are_known_by_name() {
        for (ty, spec) in specs() {
            for input in spec.inputs.iter().filter(|input| spec.is_input_port(input.field)) {
                // The text of a saved page is a game too.
                let is_media = input.kind.is_media() || input.field == "game";
                assert_eq!(inputs::is_media_port(input.field), is_media, "{ty}.{}", input.field);
            }
            for port in &spec.input_ports {
                let data = ["text", "prompt", "system", "a", "b", "in", "document"].contains(port)
                    || (matches!(ty, "game" | "trainnet") && crate::game_networks::is_network_port(port))
                    || JSON_PORTS.contains(port)
                    || spec.runs == Runs::Never;
                assert_ne!(inputs::is_media_port(port), data, "{ty}.{port}: is it media?");
            }
        }
    }

    #[test]
    fn a_port_a_step_may_leave_empty_is_not_counted_on() {
        for (ty, spec) in specs() {
            let extra = spec.extra_outputs.iter().map(|port| port.to_string());
            let numbered = spec.output_families.iter().map(|family| format!("{}{}", family.prefix, family.first.unwrap_or(1) + 1));
            for port in extra.chain(numbered) {
                // The batch holds at least the chosen picture, and a step that
                // waits for a picture that was not made fails. A route that a
                // Decide opens brings its value.
                let always = (port == "images" || port.starts_with("picture")) && ty != "endpoint" || ty == "decide";
                assert_eq!(wires::always_emits(ty, &port), always, "{ty}.{port}");
            }
        }
    }

    #[test]
    fn the_programs_of_every_local_step_are_decided() {
        for (ty, _) in specs().filter(|(_, spec)| spec.runs == Runs::Local) {
            let graph: Graph = crate::materialize(&serde_json::json!({ "nodes": [{ "id": "n", "type": ty }], "links": [] })).unwrap();
            let needs = !local_media::needed_tools(&graph.nodes[0], |_| true, |_| true, None, None).is_empty();
            let expected = match ty {
                "extractaudio" | "soundtrack" | "vframes" | "depthshift" | "combine" | "render3d" | "lettering" | "vlettering" | "qr"
                | "mixaudio" | "trimvideo" | "transitionvideo" | "overlayvideo" | "animate2d" | "particles" | "transitionimage" | "localskeleton" | "moveset" | "lipsync3d"
                | "spellforge" | "livingworlds" => true,
                "aupload" | "choice" | "compare" | "composite" | "dupload" | "join" | "mask" | "mupload" | "resize" | "slice-3d" | "split"
                | "sprite-stack-render" | "text" | "trim" | "upload" | "vupload" | "collisionnet" | "effectsnet" | "steeringnet" | "voicenet" => false,
                other => panic!("does {other} need a program? Add it to needed_tools and here"),
            };
            assert_eq!(needs, expected, "{ty}");
        }
    }
}
