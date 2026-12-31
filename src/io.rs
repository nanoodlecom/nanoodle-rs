//! The inputs, settings and outputs a graph offers, and the names they go by.

use crate::branches::{is_answer, is_run_if};
use crate::client::takes_no_prompt;
use crate::endpoint;
use crate::graph::{Node, Wiring};
use crate::spec::{port_number, FieldSpec, Kind, MAX_FRAMES};
use crate::split_text::split_names;
use crate::texture_recipe::saved_file;
use crate::unset::js_trim;
use crate::values::{has_prefix, hex_color, is_blank, is_word, js_string, lines, truthy, value_text, whole_number, yes_no_word};
use crate::documents::{check_document, store_document, wrong_kind};
use crate::media::{b64_decode, bytes_to_data_url};
use crate::model3d_request::model3d_input_mods;
use crate::nodes::model_of;
use crate::public_link::link_of;
use crate::video::model_opts;
use crate::video_reference::VideoModel;
use crate::{json_text, ErrorCode, Graph, Link, NanoodleError, Result};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::Hash;

pub use crate::spec::Port;

/// Something the workflow asks its user for.
#[derive(Clone, Debug, PartialEq)]
pub struct Input {
    /// The name to supply it by. `nodeId.field` works too.
    pub key: String,
    /// The id of the step it belongs to.
    pub node_id: String,
    /// The field of that step.
    pub field: String,
    /// What it takes.
    pub kind: Kind,
    /// What the editor calls the field.
    pub label: String,
    /// The run goes ahead without it.
    pub optional: bool,
    /// Used when the caller supplies nothing. A Texture maker recipe is an
    /// object, and the step draws its picture.
    pub default: Option<Value>,
    /// The choices, for [`Kind::Choice`]. Empty when they arrive on a wire.
    pub options: Vec<String>,
    /// The name of the step it belongs to.
    pub title: String,
}

/// A value the workflow makes: a step nothing else uses.
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    /// Its name in [`RunResult::outputs`](crate::RunResult::outputs). The node id works too.
    pub key: String,
    /// The id of the step that makes it.
    pub node_id: String,
    /// The type of that step.
    pub node_type: String,
    /// The first port is the one the output shows.
    pub ports: Vec<Port>,
}

/// A stored choice of a step, such as its model, that a run can override.
#[derive(Clone, Debug, PartialEq)]
pub struct Setting {
    /// `nodeId.field`
    pub key: String,
    /// The id of the step it belongs to.
    pub node_id: String,
    /// The field of that step.
    pub field: String,
    /// What it takes.
    pub kind: Kind,
    /// What the editor calls the field.
    pub label: String,
    /// The stored value, or what the step uses without one.
    pub default: Option<Value>,
    /// The usual values, if there is a list.
    pub options: Vec<String>,
    /// Values outside `options` are allowed too.
    pub open: bool,
    /// The smallest number allowed.
    pub min: Option<f64>,
    /// The largest number allowed.
    pub max: Option<f64>,
    /// It counts only while this field of the step has this value. A form can
    /// hide it otherwise.
    pub when: Option<(String, Value)>,
    /// The name of the step it belongs to.
    pub title: String,
    /// The author locked the step: listed for reading, but a run refuses to override it.
    pub locked: bool,
}

/// Hands out unique names: the first of "Name", "Name 2", "Name 3", … that
/// is not used yet and not reserved for another owner, ignoring case.
///
/// `hints` remembers, per lowercase name, the first suffix that is neither
/// used nor reserved at all. Names are only ever added, so every suffix below
/// it stays taken, and thousands of equal names stay linear. A name reserved
/// for this very owner can lie below the hint, so it is looked at separately.
struct KeyAllocator {
    used: HashSet<String>,
    /// Lowercase address → its owner, or None when several claim it.
    reserved: HashMap<String, Option<usize>>,
    owned: HashMap<usize, Vec<String>>,
    hints: HashMap<String, usize>,
}

impl KeyAllocator {
    fn new(claims: impl IntoIterator<Item = (String, Option<usize>)>) -> Self {
        let mut reserved: HashMap<String, Option<usize>> = HashMap::new();
        for (address, owner) in claims {
            reserved.entry(address).and_modify(|held| if *held != owner { *held = None }).or_insert(owner);
        }
        let mut owned: HashMap<usize, Vec<String>> = HashMap::new();
        for (address, owner) in &reserved {
            if let Some(owner) = owner {
                owned.entry(*owner).or_default().push(address.clone());
            }
        }
        KeyAllocator { used: HashSet::new(), reserved, owned, hints: HashMap::new() }
    }

    fn allocate(&mut self, base: &str, owner: usize) -> String {
        let lower = base.to_lowercase();
        let candidate = |suffix: usize| if suffix == 1 { base.to_owned() } else { format!("{base} {suffix}") };
        let mut suffix = self.hints.get(&lower).copied().unwrap_or(1);
        loop {
            let key = candidate(suffix).to_lowercase();
            if !self.used.contains(&key) && !self.reserved.contains_key(&key) {
                break;
            }
            suffix += 1;
        }
        self.hints.insert(lower.clone(), suffix);
        for own in self.owned.get(&owner).into_iter().flatten().filter(|own| !self.used.contains(*own)) {
            let own_suffix = if *own == lower {
                Some(1)
            } else {
                own.strip_prefix(lower.as_str())
                    .and_then(|tail| tail.strip_prefix(' '))
                    .filter(|tail| !tail.starts_with('0') && tail.bytes().all(|b| b.is_ascii_digit()))
                    .and_then(|tail| tail.parse::<usize>().ok())
                    .filter(|&n| n >= 2)
            };
            if let Some(n) = own_suffix.filter(|&n| n < suffix && candidate(n).to_lowercase() == *own) {
                suffix = n;
            }
        }
        let key = candidate(suffix);
        self.used.insert(key.to_lowercase());
        key
    }
}

/// An input while a run is being prepared. It borrows its default, which can
/// be a large picture.
pub(crate) struct InputEntry<'g> {
    pub node: usize,
    pub field: &'static str,
    pub key: String,
    pub label: &'static str,
    pub kind: Kind,
    pub optional: bool,
    pub default: Option<Cow<'g, Value>>,
    pub options: Vec<String>,
}

/// A director's target must stay visible even when invalid. For other
/// fields an empty text, an empty list or a list of nothing is absent.
fn stored<'g>(node: &'g Node, field: &str) -> Option<&'g Value> {
    let value = node.fields.get(field)?;
    if crate::motion_director::is_target(node, field) || crate::asset_design::is_target(node, field) {
        return Some(value);
    }
    (!value.is_null() && *value != "" && !(value.is_array() && js_string(value).is_empty())).then_some(value)
}

pub(crate) fn input_entries<'g>(graph: &'g Graph, catalog: Option<&Value>) -> Vec<InputEntry<'g>> {
    let wired: HashSet<(&str, &str)> = graph.links.iter().map(|l| (l.to_node.as_str(), l.to_port.as_str())).collect();
    let mut entries: Vec<InputEntry> = Vec::new();
    for (index, node) in graph.nodes.iter().enumerate() {
        let Some(spec) = node.spec().filter(|_| !node.locked()) else { continue };
        let fed = |port: &str| wired.contains(&(node.id.as_str(), port));
        let has_wire = |family: &str| graph.links.iter().any(|link| link.to_node == node.id && port_number(&link.to_port, family).is_some());
        let mut offer = |field: &'static str, label, kind, optional, fallback: Option<&'static Value>| {
            // The public link of a 3D input stands in for the file.
            let link = Some(node).filter(|node| node.ty == "mupload").and_then(link_of);
            entries.push(InputEntry {
                node: index,
                field,
                key: String::new(),
                label,
                kind,
                optional: optional || node.optional(),
                default: saved_file(node).map(|(_, value)| Cow::Owned(value)).or(match stored(node, field) {
                    Some(v @ (Value::Number(_) | Value::Bool(_))) => Some(Cow::Owned(value_text(v).into())),
                    Some(v) => Some(Cow::Borrowed(v)),
                    None => link.map(|link| Cow::Owned(link.into())).or(fallback.map(Cow::Borrowed)),
                }),
                options: Vec::new(),
            });
        };
        match node.ty.as_str() {
            "model3d" => {
                let (image, text, mesh) = model3d_input_mods(catalog, &node.field_str("model").unwrap_or_default());
                // A text-or-image model lists its picture only when there is a reason to expect one.
                // The wire can bring a 3D file, or the name of a model that
                // needs something else.
                let (mesh, model_wired) = (mesh == Some(true), fed("model"));
                let has_picture = || has_wire("image") || node.fields.get("image").is_some_and(|image| !js_trim(&js_string(image)).is_empty());
                let expected = mesh || !text || catalog.is_some() || stored(node, "image").is_some();
                if image && expected && !fed("image") {
                    offer("image", "Image", Kind::Image, text || mesh || model_wired || has_wire("image"), None);
                }
                if text && !fed("prompt") {
                    offer("prompt", "Prompt", Kind::Textarea, image && has_picture() || model_wired, None);
                }
            }
            "choice" => {
                if fed("selected") {
                    continue;
                }
                // Options that arrive on a wire are not known yet, so neither
                // is the choice.
                let unknown = fed("options");
                offer("selected", "Choice", Kind::Choice, unknown, None);
                if unknown {
                    continue;
                }
                let entry = entries.last_mut().expect("just offered");
                entry.options = choice_options(node.fields.get("options"));
                // A select always holds a value: an unset or stale one shows the first option.
                if !entry.default.as_ref().is_some_and(|v| entry.options.iter().any(|option| v.as_str() == Some(option))) {
                    entry.default = entry.options.first().map(|option| Cow::Owned(option.as_str().into()));
                }
            }
            ty => {
                let model = || model_of(node);
                // A list of shots takes the place of the prompt at some models.
                let has_shots = ty == "tvideo" && !fed("model") && fed("multi_prompt")
                    && VideoModel::new(ty, catalog, &model()).takes_shots_as_prompt(&model_opts(node));
                for input in spec.inputs.iter().filter(|input| !fed(input.field)) {
                    let label = if ty == "inpaint" && input.field == "image" && fed("mask") { "Image" } else { input.label };
                    // An endpoint can be asked about a file alone.
                    let asked = ty == "endpoint" && input.field == "prompt" && ["text", "image", "audio", "video"].into_iter().any(fed);
                    let alone = ty == "inpaint" && input.field == "prompt" && !fed("model")
                        && takes_no_prompt(catalog, &node.field_str("model").unwrap_or_default());
                    let optional = input.optional || has_shots || asked || alone;
                    offer(input.field, label, input.kind, optional, input.default);
                }
            }
        }
    }
    name_inputs(graph, &mut entries);
    entries
}

/// A step's own name labels its input when it asks for exactly one required
/// thing, or for exactly one thing at all. Otherwise the generic label does.
fn name_inputs(graph: &Graph, entries: &mut [InputEntry]) {
    let mut asked: HashMap<usize, (usize, usize)> = HashMap::new();
    for entry in entries.iter() {
        let (all, required) = asked.entry(entry.node).or_default();
        *all += 1;
        *required += usize::from(!entry.optional);
    }
    let id = |entry: &InputEntry| graph.nodes[entry.node].id.as_str();
    let claims = entries.iter().enumerate().flat_map(|(index, entry)| {
        let alone = asked[&entry.node].0 == 1;
        [Some(format!("{}.{}", id(entry), entry.field)), alone.then(|| id(entry).to_owned())]
            .into_iter().flatten().map(move |address| (address, Some(index)))
    });
    let wires = graph.links.iter().map(|link| (format!("{}.{}", link.to_node, link.to_port), None));
    let mut names = KeyAllocator::new(claims.chain(wires).map(|(address, owner)| (clean(&address), owner)));
    for (index, entry) in entries.iter_mut().enumerate() {
        let (all, required) = asked[&entry.node];
        let names_it = if required == 0 { all == 1 } else { required == 1 && !entry.optional };
        let own_name = graph.nodes[entry.node].own_name().filter(|_| names_it);
        entry.key = names.allocate(own_name.unwrap_or(entry.label), index);
    }
}

/// The lines to choose from. A list or an object holds none, and neither does
/// false or zero, as in JavaScript.
pub(crate) fn choice_options(field: Option<&Value>) -> Vec<String> {
    let holds_lines = |field: &&Value| !field.is_array() && !field.is_object();
    lines(&truthy(field).filter(holds_lines).map(value_text).unwrap_or_default())
}

pub(crate) fn derive_inputs(graph: &Graph, catalog: Option<&Value>) -> Vec<Input> {
    input_entries(graph, catalog).into_iter().map(|entry| describe(graph, entry)).collect()
}

/// A stored value as its reader sees it.
fn shown(mut value: Value) -> Value {
    json_text::make_readable(&mut value);
    value
}

fn describe(graph: &Graph, entry: InputEntry) -> Input {
    let node = &graph.nodes[entry.node];
    Input {
        key: entry.key,
        node_id: node.id.clone(),
        field: entry.field.to_owned(),
        kind: entry.kind,
        label: entry.label.to_owned(),
        optional: entry.optional,
        default: entry.default.map(Cow::into_owned).map(shown),
        options: entry.options.iter().map(|option| json_text::readable(option).into_owned()).collect(),
        title: node.display_name(),
    }
}

/// The input that goes by this name.
pub(crate) fn find_input(graph: &Graph, catalog: Option<&Value>, name: &str) -> Result<Input> {
    let mut entries = input_entries(graph, catalog);
    let names = InputNames::new(graph, &entries);
    let entry = match names.unlisted_image(name, catalog) {
        Some(entry) => entry,
        None => {
            let index = names.find(name)?;
            entries.swap_remove(index)
        }
    };
    Ok(describe(graph, entry))
}

/// The setting that goes by this name.
pub(crate) fn find_setting(graph: &Graph, name: &str) -> Result<Setting> {
    let mut settings = derive_settings(graph);
    let index = SettingNames::new(graph, &Wiring::new(graph), &settings).find(name)?;
    Ok(settings.swap_remove(index))
}

/// Outputs keyed by display name, in the order the steps can run.
pub(crate) fn derive_outputs(graph: &Graph) -> Vec<Output> {
    let wiring = Wiring::new(graph);
    // A looped graph still gets names; running it says what is wrong.
    let order = wiring.order(graph).unwrap_or_else(|_| (0..graph.nodes.len()).collect());
    outputs_in_order(graph, &wiring, &order).into_iter().map(|(_, output)| output).collect()
}

/// Those of the steps whose result nothing uses. A wire into "run only if"
/// uses nothing, unless it takes the answer of a step.
pub(crate) fn outputs_in_order(graph: &Graph, wiring: &Wiring, order: &[usize]) -> Vec<(usize, Output)> {
    let is_answer = |link: &Link| wiring.by_id.get(link.from_node.as_str()).is_some_and(|&source| is_answer(link, &graph.nodes[source]));
    let used: HashSet<&str> = graph.links.iter().filter(|link| !is_run_if(link) || is_answer(link)).map(|link| link.from_node.as_str()).collect();
    let sinks: Vec<_> = order.iter().copied()
        .filter(|&node| !used.contains(graph.nodes[node].id.as_str()))
        .filter(|&node| !graph.nodes[node].outputs().is_empty())
        .collect();
    // Every sink's id addresses it, so no other sink may take that id as its key.
    let mut names = KeyAllocator::new(sinks.iter().map(|&node| (graph.nodes[node].id.to_lowercase(), Some(node))));
    sinks.iter().map(|&index| {
        let node = &graph.nodes[index];
        let least_frames = if node.ty == "vframes" { wiring.frame_floor(graph, index) } else { 1 };
        let ports = output_ports(node, least_frames);
        let output = Output { key: names.allocate(&node.display_name(), index), node_id: node.id.clone(), node_type: node.ty.clone(), ports };
        (index, output)
    }).collect()
}

/// What a step makes, as far as its stored fields tell. A wire or a setting
/// can still change it.
fn output_ports(node: &Node, least_frames: i64) -> Vec<Port> {
    let Some(spec) = node.spec() else { return Vec::new() };
    match node.ty.as_str() {
        "vframes" => {
            let stored = whole_number(node.fields.get("frames"), 1).clamp(1, MAX_FRAMES);
            (1..=stored.max(least_frames)).map(|n| Port { name: format!("frame{n}"), kind: Kind::Image }).collect()
        }
        "endpoint" => vec![endpoint::stored_output_port(node)],
        "split" => split_names(&node.fields).into_iter().map(|name| Port { name, kind: Kind::Text }).collect(),
        "render3d" if node.field_str("mode").is_some_and(|mode| is_word(&mode, "video")) => spec.outputs.iter().rev().cloned().collect(),
        _ => spec.outputs.clone(),
    }
}

impl Node {
    /// What the step makes, as far as its stored fields tell. The first port
    /// is the main one. Empty for a note and for an unknown step.
    pub fn outputs(&self) -> Vec<Port> {
        output_ports(self, 1)
    }
}

/// The ports of a Mix audio step among these, in the order their sounds play.
pub(crate) fn sound_ports<'p>(ports: impl Iterator<Item = &'p str>) -> impl Iterator<Item = &'p str> {
    in_order(ports, "audio")
}

/// The ports of this family among these, in the order of their numbers.
fn in_order<'p>(ports: impl Iterator<Item = &'p str>, family: &str) -> impl Iterator<Item = &'p str> {
    let found: BTreeSet<_> = ports.filter_map(|port| Some((port_number(port, family)?, port.len(), port))).collect();
    found.into_iter().map(|(_, _, port)| port)
}

/// Only hide a control if every writer supplies it. A Motion director
/// fills the whole plan. A Choice of path names replaces just the path.
fn plan_sets(graph: &Graph, wiring: &Wiring, index: usize, control: &FieldSpec) -> bool {
    if crate::asset_design::is_local(&graph.nodes[index].ty) {
        if control.field == "plan" {
            return false;
        }
        let sources = |port| wiring.inbound[index].iter().map(|&i| &graph.links[i]).filter(move |link| link.to_port == port);
        if control.field == "color" && sources("image").any(|link| {
            let source = &graph.nodes[wiring.source(link)];
            !(source.ty == "upload" && source.optional())
        }) {
            return true;
        }
        let mut plans = sources("plan").peekable();
        return plans.peek().is_some() && plans.all(|link| {
            link.from_port == "plan" && crate::asset_design::is_step(&graph.nodes[wiring.source(link)].ty)
        });
    }
    if graph.nodes[index].ty != "animate2d" || !matches!(control.field, "path" | "size" | "travel") {
        return false;
    }
    let mut plans = wiring.inbound[index].iter().map(|&i| &graph.links[i]).filter(|link| link.to_port == "plan").peekable();
    plans.peek().is_some() && plans.all(|link| {
        let source = &graph.nodes[wiring.source(link)];
        match source.ty.as_str() {
            "motiondirector" => true,
            "choice" if control.field == "path" => {
                let choices = choice_options(source.fields.get("options"));
                !choices.is_empty() && choices.iter().all(|choice| control.options.iter().any(|path| path.eq_ignore_ascii_case(choice)))
            }
            _ => false,
        }
    })
}

pub(crate) fn derive_settings(graph: &Graph) -> Vec<Setting> {
    let mut wired: HashMap<&str, HashSet<&str>> = HashMap::new();
    for link in &graph.links {
        wired.entry(&link.to_node).or_default().insert(&link.to_port);
    }
    let wiring = Wiring::new(graph);
    let mut settings = Vec::new();
    for (index, node) in graph.nodes.iter().enumerate() {
        let Some(spec) = node.spec() else { continue };
        let setting = |field: &str, kind, label: &str, default: Option<Value>| Setting {
            key: format!("{}.{field}", node.id),
            node_id: node.id.clone(),
            field: field.to_owned(),
            kind,
            label: label.to_owned(),
            default: default.map(shown),
            options: Vec::new(),
            open: false,
            min: None,
            max: None,
            when: None,
            title: node.display_name(),
            locked: node.locked(),
        };
        let stored = |field: &str| stored(node, field).cloned();
        // A wired setting is decided upstream.
        let ports = wired.get(node.id.as_str());
        let is_wired = |field: &str| ports.is_some_and(|ports| ports.contains(field));
        let preset = node.field_str(if node.ty == "transitionimage" { "effect" } else { "preset" });
        // A second picture replaces the end word, unless the upload can be left empty.
        let fixed_end = node.ty == "transitionimage" && wiring.inbound[index].iter().any(|&i| {
            let link = &graph.links[i];
            let source = &graph.nodes[wiring.source(link)];
            link.to_port == "image2" && !(source.ty == "upload" && source.optional())
        });
        let is_set = |field: &str| stored(field).is_some();
        let is_replaced = |by: &[&str]| !by.is_empty() && by.iter().all(|field| is_set(field) || is_wired(field));
        for item in spec.settings.iter().filter(|item| !is_wired(item.field)) {
            if item.only_set && !is_set(item.field) || is_replaced(&item.unless_set) || item.needs.is_some_and(|port| !is_wired(port))
                || fixed_end && item.field == "word" || plan_sets(graph, &wiring, index, item) {
                continue;
            }
            // The number of stills may not drop below the highest wired one.
            let min = if node.ty == "vframes" && item.field == "frames" {
                Some(item.min.unwrap_or(1.0).max(wiring.frame_floor(graph, index) as f64))
            } else {
                item.min
            };
            settings.push(Setting {
                options: item.options.iter().map(|&option| option.to_owned()).collect(),
                open: item.open,
                min,
                max: item.max,
                when: item.when.filter(|_| !item.always.is_some_and(is_wired)).map(|(field, value)| (field.to_owned(), value.clone())),
                ..setting(item.field, item.kind, item.label, stored(item.field).or_else(|| spec.default_for(item, preset.as_deref())))
            });
        }
        if node.ty == "composite" {
            let slots: BTreeSet<_> = ports.into_iter().flatten()
                .filter_map(|port| port_number(port, "image")).map(|n| n.max(1)).collect();
            let many = slots.len() > 2;
            for slot in slots.into_iter().skip(1) {
                let mut offer = |axis: &str, label: &str, default: Value| {
                    let field = format!("{axis}{slot}");
                    if is_wired(&field) || (!many || is_wired(axis)) && node.fields.get(&field).is_none_or(Value::is_null) {
                        return;
                    }
                    let name = format!("Image {slot} · {label}");
                    settings.push(Setting {
                        when: Some(("layout".to_owned(), "layer".into())),
                        ..setting(&field, Kind::Number, &name, Some(stored(&field).unwrap_or(default)))
                    });
                };
                for item in spec.settings.iter().filter(|s| s.when.is_some()) {
                    offer(item.field, item.label, stored(item.field).unwrap_or_else(|| "50".into()));
                }
                if many {
                    offer("z", "Stack order", (slot - 1).to_string().into());
                }
            }
        }
        if node.ty == "vedit" {
            // Multiple saved wire names can refer to one keyframe time.
            let mut times = HashSet::new();
            for port in in_order(ports.into_iter().flatten().copied(), "keyframe") {
                let number = port_number(port, "keyframe").filter(|number| *number > 1);
                if !times.insert(number) {
                    continue;
                }
                let field = format!("keyframeTime{}", number.map_or(String::new(), |number| number.to_string()));
                if !is_wired(&field) {
                    // The first one starts at 0, the others need a time.
                    let default = stored(&field).or_else(|| number.is_none().then(|| "0".into()));
                    settings.push(setting(&field, Kind::Number, &format!("Keyframe {} at (s)", number.unwrap_or(1)), default));
                }
            }
        }
        if node.ty == "mixaudio" {
            for number in sound_ports(ports.into_iter().flatten().copied()).map(|port| &port["audio".len()..]) {
                let nth = if number.is_empty() { "1" } else { number };
                let mut offer = |name: &str, label: String, default: &str, when| {
                    let field = format!("{name}{number}");
                    if !is_wired(&field) {
                        let default = stored(&field).unwrap_or_else(|| default.into());
                        settings.push(Setting { when, ..setting(&field, Kind::Number, &label, Some(default)) });
                    }
                };
                offer("volume", format!("Volume {nth} (%)"), "100", None);
                offer("start", format!("Start {nth} (s)"), "0", Some(("mode".to_owned(), "together".into())));
            }
        }
        if node.ty == "image" && node.fields.get("model").and_then(Value::as_str) == Some("custom-civitai") {
            let default = stored("customCivitaiAir").unwrap_or_else(|| "".into());
            settings.push(setting("customCivitaiAir", Kind::Text, "CivitAI model", Some(default)));
        }
    }
    settings
}

// ---------------------------------------------------------------- looking names up

fn clean(text: &str) -> String {
    js_trim(text).to_lowercase()
}

/// Lowercase name → what goes by it. A name an item has twice counts once.
fn group<K: Hash + Eq, T: Copy + PartialEq>(names: impl IntoIterator<Item = (K, T)>) -> HashMap<K, Vec<T>> {
    let mut groups: HashMap<K, Vec<T>> = HashMap::new();
    for (name, item) in names {
        let group = groups.entry(name).or_default();
        if group.last() != Some(&item) {
            group.push(item);
        }
    }
    groups
}

fn ambiguous(what: &str, given: &str, matches: Vec<String>, hint: &str) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::AmbiguousName, format!("{what} \"{given}\" is ambiguous — matches {}{hint}", matches.join(", ")))
}

/// Pick the one address that fits, or the one written with the exact node id.
fn addressed<'a, T: Copy>(found: &[(&'a str, Option<T>)], exact: &str) -> Vec<(&'a str, Option<T>)> {
    // A wire reserves an address even when the list leaves it out, so it wins.
    let mut by_node: Vec<(&str, Option<T>)> = Vec::new();
    for &(id, item) in found {
        match by_node.iter_mut().find(|(seen, _)| *seen == id) {
            Some(seen) => seen.1 = item,
            None => by_node.push((id, item)),
        }
    }
    match by_node.iter().find(|(id, _)| *id == exact) {
        Some(&found) => vec![found],
        None => by_node,
    }
}

/// Every way to name an input, gathered once so that many names cost one
/// pass over the graph.
pub(crate) struct InputNames<'a, 'g> {
    graph: &'g Graph,
    entries: &'a [InputEntry<'g>],
    keys: HashMap<String, Vec<usize>>,
    /// `nodeId.field` → the node id, and the entry unless a wire decides it.
    addresses: HashMap<String, Vec<(&'g str, Option<usize>)>>,
    nodes: HashMap<String, Vec<usize>>,
    names: HashMap<String, Vec<usize>>,
    labels: HashMap<String, Vec<usize>>,
}

impl<'a, 'g> InputNames<'a, 'g> {
    pub fn new(graph: &'g Graph, entries: &'a [InputEntry<'g>]) -> Self {
        let id = |entry: &InputEntry| graph.nodes[entry.node].id.as_str();
        let each = |name: &dyn Fn(&InputEntry) -> String| group(entries.iter().enumerate().map(|(index, entry)| (name(entry), index)));
        let fields = entries.iter().enumerate()
            .map(|(index, entry)| (clean(&format!("{}.{}", id(entry), entry.field)), (id(entry), Some(index))));
        let wires = graph.links.iter().filter(|link| !link.to_node.is_empty())
            .map(|link| (clean(&format!("{}.{}", link.to_node, link.to_port)), (link.to_node.as_str(), None)));
        InputNames {
            graph,
            entries,
            keys: each(&|entry| entry.key.to_lowercase()),
            addresses: group(fields.chain(wires)),
            nodes: each(&|entry| clean(id(entry))),
            names: each(&|entry| graph.nodes[entry.node].own_name().unwrap_or("").to_lowercase()),
            labels: group(entries.iter().enumerate()
                .flat_map(|(index, entry)| [(entry.label.to_lowercase(), index), (entry.field.to_lowercase(), index)])),
        }
    }

    fn address(&self, index: usize) -> String {
        format!("{}.{}", self.graph.nodes[self.entries[index].node].id, self.entries[index].field)
    }

    fn several(&self, given: &str, found: &[usize]) -> NanoodleError {
        let matches = found.iter().map(|&index| format!("{} (\"{}\")", self.address(index), self.entries[index].key)).collect();
        ambiguous("input", given, matches, "; use the nodeId.field form to disambiguate")
    }

    /// Order: listed key, `nodeId.field`, node id, the step's name, then a
    /// label or field name that only one input has.
    pub fn find(&self, given: &str) -> Result<usize> {
        let spelling = js_trim(given);
        let name = clean(given);
        let found = |groups: &HashMap<String, Vec<usize>>| groups.get(&name).cloned().unwrap_or_default();
        if let [index] = found(&self.keys)[..] {
            return Ok(index);
        }
        if let Some((head, field)) = spelling.rsplit_once('.').filter(|(head, _)| !head.is_empty()) {
            let here = self.addresses.get(&name).map(Vec::as_slice).unwrap_or_default();
            match addressed(here, head)[..] {
                [] => {}
                [(_, Some(index))] => return Ok(index),
                [(id, None)] => return Err(NanoodleError::with_code(ErrorCode::Wired, format!(
                    "\"{given}\" is wired from another node in this workflow and can't be supplied as an input"
                )).at_node(id)),
                ref several => return Err(ambiguous("input", given, several.iter().map(|&(id, entry)| match entry {
                    Some(index) => self.address(index),
                    None => format!("{id}.{} (wired)", field.to_lowercase()),
                }).collect(), "")),
            }
        }
        let mut of_node = found(&self.nodes);
        if let Some(&index) = of_node.iter().find(|&&index| self.graph.nodes[self.entries[index].node].id == spelling) {
            let node = self.entries[index].node;
            of_node.retain(|&index| self.entries[index].node == node);
        }
        let named = if name.is_empty() { Vec::new() } else { found(&self.names) };
        for matches in [of_node, named, found(&self.labels)] {
            match matches[..] {
                [] => {}
                [index] => return Ok(index),
                _ => return Err(self.several(given, &matches)),
            }
        }
        if let Some(node) = locked_target(self.graph, given) {
            return Err(NanoodleError::with_code(ErrorCode::Locked, format!(
                "input \"{given}\" targets locked node {} ({}) — a locked node always runs with its stored fields", node.id, node.display_name()
            )).blaming(&node.id));
        }
        let listed: Vec<_> = self.entries.iter().map(|entry| format!("\"{}\"", entry.key)).collect();
        let listed = if listed.is_empty() { "(none)".into() } else { listed.join(", ") };
        Err(NanoodleError::with_code(ErrorCode::UnknownInput, format!("unknown input \"{given}\" — available inputs: {listed}")))
    }

    /// A photo for a text-or-image 3D step. It is not listed, so that the
    /// step's one listed input keeps the step's name, but `nodeId.image`
    /// reaches it.
    pub fn unlisted_image(&self, given: &str, catalog: Option<&Value>) -> Option<InputEntry<'g>> {
        let name = clean(given);
        if self.addresses.contains_key(&name) {
            return None;
        }
        let node = self.graph.nodes.iter().position(|node| {
            node.ty == "model3d" && !node.locked() && clean(&format!("{}.image", node.id)) == name
                && model3d_input_mods(catalog, &node.field_str("model").unwrap_or_default()).0
        })?;
        Some(InputEntry {
            node, field: "image", key: given.to_owned(), label: "Image", kind: Kind::Image, optional: true, default: None, options: Vec::new(),
        })
    }
}

/// The locked step whose input would go by this name if it had any.
fn locked_target<'g>(graph: &'g Graph, given: &str) -> Option<&'g Node> {
    let unlocked = Graph {
        nodes: graph.nodes.iter().filter(|node| node.locked()).cloned()
            .map(|mut node| { node.fields.remove("locked"); node }).collect(),
        links: graph.links.clone(),
        warnings: Vec::new(),
    };
    if unlocked.nodes.is_empty() {
        return None;
    }
    let entries = input_entries(&unlocked, None);
    let names = InputNames::new(&unlocked, &entries);
    let node = match names.unlisted_image(given, None) {
        Some(entry) => entry.node,
        None => entries[names.find(given).ok()?].node,
    };
    let id = &unlocked.nodes[node].id;
    graph.nodes.iter().find(|node| node.id == *id)
}

/// Every way to name a setting, gathered once.
pub(crate) struct SettingNames<'a> {
    settings: &'a [Setting],
    keys: HashMap<String, Vec<(&'a str, Option<usize>)>>,
    titles: HashMap<String, Vec<usize>>,
    fields: HashMap<String, Vec<usize>>,
    wired_titles: HashSet<String>,
}

impl<'a> SettingNames<'a> {
    pub fn new(graph: &'a Graph, wiring: &Wiring, settings: &'a [Setting]) -> Self {
        let listed = settings.iter().enumerate().map(|(index, s)| (s.key.to_lowercase(), (s.node_id.as_str(), Some(index))));
        let wires = graph.links.iter().map(|link| (format!("{}.{}", link.to_node, link.to_port).to_lowercase(), (link.to_node.as_str(), None)));
        SettingNames {
            settings,
            keys: group(listed.chain(wires)),
            titles: group(settings.iter().enumerate().map(|(index, s)| (format!("{}.{}", s.title, s.field).to_lowercase(), index))),
            fields: group(settings.iter().enumerate().flat_map(|(index, s)| [(s.field.to_lowercase(), index), (s.label.to_lowercase(), index)])),
            wired_titles: graph.links.iter().filter_map(|link| {
                let target: &Node = &graph.nodes[*wiring.by_id.get(link.to_node.as_str())?];
                Some(format!("{}.{}", target.display_name(), link.to_port).to_lowercase())
            }).collect(),
        }
    }

    /// Order: `nodeId.field`, then "Step name.field", then a field or label
    /// that only one setting has.
    pub fn find(&self, given: &str) -> Result<usize> {
        let spelling = js_trim(given);
        let name = clean(given);
        let several = |keys: Vec<String>| ambiguous("setting", given, keys, "");
        let key = |index: usize| self.settings[index].key.clone();
        let mut groups = vec![&self.fields];
        if let Some((head, field)) = spelling.rsplit_once('.') {
            let wired = || NanoodleError::with_code(ErrorCode::Wired, format!(
                "setting \"{given}\": that field is wired from another node and can't be overridden"
            ));
            let here = self.keys.get(&name).map(Vec::as_slice).unwrap_or_default();
            match addressed(here, head)[..] {
                [] => {}
                [(_, Some(index))] => return Ok(index),
                [(id, None)] => return Err(wired().at_node(id)),
                ref found => return Err(several(found.iter()
                    .map(|&(id, index)| index.map_or_else(|| format!("{id}.{} (wired)", field.to_lowercase()), key)).collect())),
            }
            if !self.titles.contains_key(&name) && self.wired_titles.contains(&name) {
                return Err(wired());
            }
            groups.insert(0, &self.titles);
        }
        if let Some(found) = groups.into_iter().find_map(|names| names.get(&name)) {
            return match found[..] {
                [index] => Ok(index),
                _ => Err(several(found.iter().map(|&index| key(index)).collect())),
            };
        }
        let listed: Vec<_> = self.settings.iter().map(|s| s.key.as_str()).collect();
        let listed = if listed.is_empty() { "(none)".into() } else { listed.join(", ") };
        Err(NanoodleError::with_code(ErrorCode::UnknownSetting, format!("unknown setting \"{given}\" — available settings: {listed}")))
    }
}

// ---------------------------------------------------------------- values the caller supplies

/// An override in the form the graph stores it, or why it cannot run. Only
/// what is knowable offline is refused: model ids and lists that depend on
/// the model are left to the provider. A stored value is accepted unless
/// it is an invalid director target.
pub(crate) fn setting_value(setting: &Setting, value: &Value, node: &Node) -> std::result::Result<Value, String> {
    if crate::motion_director::is_target(node, &setting.field) {
        return crate::motion_director::read_target(value).map(Value::from).map_err(|error| error.message);
    }
    if crate::asset_design::is_target(node, &setting.field) {
        return crate::asset_design::read_target(value).map(Value::from)
            .map_err(|error| format!("setting \"{}\": {}", setting.key, error.message));
    }
    let stored = node.fields.get(&setting.field).filter(|saved| crate::values::not_scalar(saved).is_none());
    let key = &setting.key;
    if let Some(shape) = crate::values::not_scalar(value) {
        return Err(format!("setting \"{key}\" expects a scalar — got {shape}"));
    }
    if value.is_null() {
        return Ok(Value::Null);
    }
    let text = value_text(value);
    let trimmed = js_trim(&text);
    let is_stored = trimmed == js_trim(&stored.map(value_text).unwrap_or_default());
    if trimmed.is_empty() {
        return Ok(text.into());
    }
    let refuse = |expected: String| if is_stored { Ok(text.clone().into()) } else { Err(format!("setting \"{key}\" expects {expected} — got {}", Value::from(text.as_str()))) };
    match setting.kind {
        Kind::Number => match crate::values::number(value) {
            None => refuse("a number".into()),
            Some(number) if setting.min.is_some_and(|min| number < min) => refuse(format!("at least {}", setting.min.unwrap_or_default())),
            Some(number) if setting.max.is_some_and(|max| number > max) => refuse(format!("at most {}", setting.max.unwrap_or_default())),
            Some(_) => Ok(text.into()),
        },
        Kind::Color => hex_color(value).map_or_else(|| refuse("a color such as #efe6d2".into()), |color| Ok(color.into())),
        Kind::Boolean => yes_no_word(trimmed).map_or_else(|| refuse("true or false".into()), |word| Ok(word.into())),
        Kind::Select if !setting.options.is_empty() && !setting.open => setting.options.iter()
            .find(|option| is_word(trimmed, option))
            .map_or_else(|| refuse(format!("one of {}", setting.options.join(", "))), |option| Ok(option.as_str().into())),
        _ => Ok(text.into()),
    }
}

/// The bytes of a file that comes with its name, as [`media_from_file`](crate::media_from_file)
/// gives one whose ending says nothing about media: `{"data": base64, "name": …, "mime": …}`.
fn named_file(value: &Value) -> Option<(Vec<u8>, &str, Option<&str>)> {
    let text = |key: &str| value.get(key).and_then(Value::as_str);
    Some((b64_decode(text("data")?).ok()?, text("name").unwrap_or_default(), text("mime")))
}

/// Only documents use the name of a file.
fn file_value(value: Value) -> Value {
    named_file(&value).map(|(bytes, _, mime)| bytes_to_data_url(&bytes, mime).into()).unwrap_or(value)
}

/// A supplied document as a graph keeps it: a file with its name, or a `data:`
/// URL that the editor made.
fn document_value(key: &str, value: Value) -> Result<Value> {
    let refused = |error: NanoodleError| NanoodleError { message: format!("input \"{key}\": {}", error.message), ..error };
    if let Some((bytes, name, mime)) = named_file(&value) {
        return store_document(&bytes, name, mime.unwrap_or_default()).map(Value::from).map_err(refused);
    }
    match &value {
        // A file whose ending says what it is comes without its name.
        Value::String(url) if ["image", "audio", "video", "model"].iter().any(|kind| has_prefix(url, &format!("data:{kind}/"))) => Err(refused(wrong_kind())),
        Value::String(url) if has_prefix(url, "data:") => check_document(url, false).map(|()| value).map_err(refused),
        value if is_blank(Some(value)) => Ok("".into()),
        _ => Err(refused(NanoodleError::with_code(
            ErrorCode::InvalidInput,
            "expected a file with its name, as media_from_file(\"report.pdf\") gives it, or --input KEY=@report.pdf does",
        ))),
    }
}

/// A supplied input in the form the graph stores it.
pub(crate) fn input_value(entry: &InputEntry, value: Value) -> Result<Value> {
    let key = &entry.key;
    let invalid = |why: String| Err(NanoodleError::with_code(ErrorCode::InvalidInput, format!("input \"{key}\"{why}")));
    let value = if entry.kind == Kind::Document { document_value(key, value)? } else { file_value(value) };
    if entry.kind.is_media() {
        // Blank means no file, or the stored one when the step cannot go
        // without.
        if is_blank(Some(&value)) {
            return Ok("".into());
        }
        return match &value {
            Value::String(url) if ["data:", "http:", "https:"].iter().any(|scheme| has_prefix(url, scheme)) => Ok(value),
            Value::String(text) => {
                let start: String = text.chars().take(60).collect();
                invalid(format!(": expected a data: URL, an http(s) URL or media_from_file(path) — got a plain string. For a local file use media_from_file(\"{start}\")."))
            }
            _ => invalid(": expected a data: URL, an http(s) URL or media_from_file(path)".into()),
        };
    }
    if let Some(shape) = crate::values::not_scalar(&value) {
        return invalid(format!(" expects text — got {shape}"));
    }
    let text = match value {
        Value::String(_) | Value::Null => value,
        scalar => value_text(&scalar).into(),
    };
    if entry.kind == Kind::Choice && !entry.options.is_empty() && !entry.options.iter().any(|option| text.as_str() == Some(option)) {
        return invalid(format!(": \"{}\" is not one of the choices ({})", value_text(&text), entry.options.join(", ")));
    }
    Ok(text)
}

