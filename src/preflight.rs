//! Everything that can be settled before a run sends its first request: the
//! graph's shape, every name and value the caller gave, and whether a step is
//! already certain to fail.

use crate::audio_params::extra_json;
use crate::branches::{is_answer, is_run_if, BranchPlan};
use crate::fitted_sound::{check_held, held_too_large, Held};
use crate::graph::{is_field_wire, wire_issue, Wiring};
use crate::io::{derive_settings, input_entries, input_value, setting_value, InputEntry, InputNames, SettingNames};
use crate::inputs::{is_media_port, is_media_value, is_provider_path, no_file};
use crate::known_picture::{makes_jpeg, picture_head, KnownPicture};
use crate::link_only::SureLinks;
use crate::local_links::{is_local_link, takes_sound_link, LocalFiles};
use crate::local_media::Tool;
use crate::long_recording::limits_matter;
use crate::media::{is_svg_url, Sizes, MEDIA_INLINE_MAX};
use crate::mesh_file::held_mesh;
use crate::missing_outputs::{check_still_render, makes_still};
use crate::model_lists::{list_of, ModelClients};
use crate::model_rules::SVG_MODELS;
use crate::model3d_request::{is_mesh_link, needs_model3d_row, view_mover};
use crate::nodes::model_of;
use crate::nodes::pictures::inline_length;
use crate::picture_lists::takes_list;
use crate::picture_sets::{check_pictures_planned, counts_pictures, list_asked_for, picture_number, planned_list};
use crate::planned_settings::{
    brought_fields, brought_to, missing_list, needs_entry, planned_model, planned_settings, refuse_answers, refuse_unread, sure_text, Brought, Settled,
};
use crate::prompt_caps::{is_long_speech, listed_cap};
use crate::qr_code::{has_own_sides, or_plain};
use crate::requirements::{check_requirements, held_media, may_misread, mesh_source, normal_field, sound_too_long, Given, Portrait};
use crate::shared_inputs::static_competing_wires;
use crate::spec::{port_number, Kind, Runs};
use crate::speech_parts::{speech_input, texts_to_speak};
use crate::texture_recipe::{saved_file, texture_recipe};
use crate::unset::js_trim;
use crate::values::{has_prefix, is_blank, json_number, number, whole_number};
use crate::video::model_opts;
use crate::video_jobs::{fabric_versions, needs_video_list, speaker_option, FABRIC, MAGIXX};
use crate::video_reference::{JSON_PORTS, PIXVERSE_V7};
use crate::wires::{always_emits, conditional_nodes, foreign_writers, Known};
use crate::{cat_item, lettering, local_media, run_only_if, Ctx, ErrorCode, Graph, Link, NanoodleError, Node, Result};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Duration;

/// What the caller supplies for one run.
pub(crate) struct Supplied {
    pub inputs: Vec<(String, Value)>,
    pub settings: Vec<(String, Value)>,
    /// Fill the inputs nobody supplied with their defaults.
    pub defaults: bool,
}

/// A graph that is ready to run. Nodes are known by their position in it.
pub(crate) struct Plan<'g> {
    pub graph: &'g Graph,
    pub wiring: Wiring<'g>,
    pub order: Vec<usize>,
    pub branches: BranchPlan,
    /// Each node with the fields it runs with. Borrowed unless one changed,
    /// because a stored picture can be large.
    pub nodes: Vec<Cow<'g, Node>>,
    /// The fields of each node that a wire decides later.
    pending: Vec<Vec<&'g str>>,
    /// Is the node sure to run, and its failure sure to fail the run?
    certain: Vec<bool>,
    /// The custom endpoints that wrote what each node puts out.
    pub foreign: Vec<BTreeSet<usize>>,
    /// Inputs that nobody set get their defaults.
    pub defaults: bool,
    /// The steps that hold too large sounds, which have to be measured.
    sounds: Vec<(Node, Held)>,
}

/// New values for some fields of a node. None removes the field.
pub(crate) type Changes = HashMap<String, Option<Value>>;

/// The node with those fields. Fields that change are not copied first.
pub(crate) fn with_changes<'n>(node: &'n Node, changes: Changes) -> Cow<'n, Node> {
    if changes.is_empty() {
        return Cow::Borrowed(node);
    }
    let kept = node.fields.iter().filter(|(field, _)| !changes.contains_key(*field)).map(|(field, value)| (field.clone(), value.clone()));
    let mut fields: serde_json::Map<String, Value> = kept.collect();
    fields.extend(changes.into_iter().filter_map(|(field, value)| Some((field, value?))));
    Cow::Owned(Node { fields, id: node.id.clone(), ty: node.ty.clone(), name: node.name.clone(), unknown: node.unknown })
}

/// A step's own time limit. None or zero is no limit.
pub(crate) fn step_limit(node: &Node) -> Result<Option<Duration>> {
    time_limit(node.fields.get("timeoutMs")).map_err(|e| e.at_node(&node.id))
}

/// The time limit that this value of `timeoutMs` sets.
pub(crate) fn time_limit(value: Option<&Value>) -> Result<Option<Duration>> {
    const MAX_MS: f64 = 2_147_483_647.0;
    let limit = match value {
        None | Some(Value::Null) => Some(0.0),
        Some(Value::String(text)) if js_trim(text).is_empty() => Some(0.0),
        // Text such as "1e-400" is not zero, but rounds to it.
        Some(Value::String(text)) if text.split(['e', 'E']).next().unwrap_or_default().contains(|c| ('1'..='9').contains(&c)) => {
            number(&Value::from(text.as_str())).filter(|ms| *ms != 0.0)
        }
        Some(value) => number(value),
    };
    match limit.filter(|ms| (0.0..=MAX_MS).contains(ms)) {
        Some(0.0) => Ok(None),
        Some(ms) => Ok(Some(Duration::from_secs_f64(ms / 1000.0))),
        None => Err(NanoodleError::with_code(ErrorCode::InvalidTimeout, format!("timeoutMs expects milliseconds between 0 and {MAX_MS}"))),
    }
}

/// Check everything, then return what the engine needs.
pub(crate) fn plan<'g>(graph: &'g Graph, clients: &ModelClients, supplied: Supplied) -> Result<Plan<'g>> {
    let ctx = clients.host;
    check_nodes(graph)?;
    let wiring = Wiring::new(graph);
    if let Some(issue) = graph.links.iter().find_map(|link| wire_issue(graph, &wiring, link)) {
        return Err(issue);
    }

    // Resolve every name before anything else, so that a typo is the error.
    let catalog = ctx.catalog.as_ref();
    let mut entries = input_entries(graph, catalog);
    let inputs = resolve_inputs(graph, catalog, &mut entries, supplied.inputs)?;
    let settings = resolve_settings(graph, &wiring, supplied.settings)?;

    let order = wiring.order(graph)?;
    let branches = BranchPlan::new(graph, &wiring, &order)?;
    let saved = |node| saved_file(node).map(|(field, value)| (field.to_owned(), Some(value)));
    let mut changes: Vec<Changes> = graph.nodes.iter().map(|node| saved(node).into_iter().collect()).collect();
    for (node, field, value) in settings {
        if field == "language" {
            // Somebody picked it, which `audio_params` has to know.
            changes[node].insert("languagePicked".into(), value.clone());
        }
        changes[node].insert(field, value);
    }
    // The steps that may not run, once no two wires are sure to compete.
    let check_joins = |known: Known| {
        let conditional = conditional_nodes(graph, &wiring, &order, &known);
        match static_competing_wires(graph, &wiring, &order, &branches, &known, &conditional).into_iter().next() {
            Some(issue) => Err(issue),
            None => Ok(conditional),
        }
    };
    let mut conditional = check_joins(Known { field: &|node, field| field_of(graph, &changes, node, field), opens: None })?;

    let has_network = graph.nodes.iter().any(|node| node.spec().is_some_and(|spec| spec.runs == Runs::Network));
    let mut explicit = HashSet::new();
    let mut supplied_nodes = HashSet::new();
    for (index, value) in inputs {
        let entry = &entries[index];
        let node = &graph.nodes[entry.node].id;
        let value = input_value(entry, value).map_err(|e| e.at_node(node))?;
        if has_network && !is_checked_later(graph, &wiring, entry) {
            check_inline_size(entry, &value).map_err(|e| e.at_node(node))?;
        }
        changes[entry.node].insert(entry.field.to_owned(), Some(value));
        explicit.insert(index);
        supplied_nodes.insert(entry.node);
    }

    let mut pending = wired_fields(graph, &wiring);
    for (index, node) in graph.nodes.iter().enumerate() {
        // Art Director needs a target before it can interpret the other fields.
        if node.ty == "artdirector" {
            if let Some(value) = field_of(graph, &changes, index, "target") {
                crate::asset_design::read_target(value).map_err(|error| error.at_node(&node.id))?;
            }
        }
        for (field, reading) in node.spec().into_iter().flat_map(|spec| spec.readable_fields()) {
            // A wired field's value is decided upstream.
            if pending[index].contains(&field) {
                continue;
            }
            let normal = match field_of(graph, &changes, index, field) {
                // A director's target cannot be wired. Check it even when a
                // gate or onError could defer the rest of the step's checks.
                Some(value) if crate::motion_director::is_target(node, field) => {
                    let target = crate::motion_director::read_target(value).map_err(|error| error.at_node(&node.id))?;
                    (value != target).then(|| Some(target.into()))
                }
                Some(value) if crate::asset_design::is_local(&node.ty) && matches!(reading, crate::values::Reading::Number)
                    && (value.is_array() || !is_blank(Some(value))) && number(value).is_none() => {
                    let title = node.spec().expect("registered design step").title;
                    return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, format!("node {}: {title} needs a number for {field}.", node.id)).blaming(&node.id));
                }
                // An unreadable repair count must not default to more paid calls.
                Some(value) if node.ty == "lipsync3d" && matches!(field, "take" | "strength")
                    && (value.is_array() || !is_blank(Some(value))) && number(value).is_none() => {
                    return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, format!("Lip Sync 3D needs a number for {field}.")).at_node(&node.id));
                }
                Some(value) if node.ty == "animated" && matches!(field, "duration" | "rounds")
                    && (value.is_array() || !is_blank(Some(value))) && number(value).is_none() => {
                    return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, format!("Animated needs a number for {field}.")).at_node(&node.id));
                }
                Some(value) if node.ty == "moveset" && matches!(field, "take" | "speed")
                    && (value.is_array() || !is_blank(Some(value))) && number(value).is_none() => {
                    return Err(NanoodleError::with_code(ErrorCode::InvalidSetting,
                        format!("node {}: Moveset needs a number for {field}.", node.id)).blaming(&node.id));
                }
                Some(value) => normal_field(&node.id, field, reading, value)?,
                None => None,
            };
            if let Some(value) = normal {
                changes[index].insert(field.to_owned(), value);
            }
        }
    }
    for (index, node) in graph.nodes.iter().enumerate().filter(|(index, node)| node.ty == "mupload" && !pending[*index].contains(&"model")) {
        let field = |field: &str| field_of(graph, &changes, index, field);
        let source = mesh_source(field("model"), field("url")).map_err(|e| e.at_node(&node.id))?;
        // An empty value given for this run also takes the link away. A file has
        // another name than the saved one.
        if supplied_nodes.contains(&index) {
            changes[index].insert("modelFile".into(), None);
        } else {
            changes[index].insert("model".into(), Some(source.into()));
        }
        changes[index].insert("url".into(), None);
    }
    let blank = fill_inputs(graph, &mut changes, entries, &explicit, supplied.defaults);

    let nodes: Vec<Cow<Node>> = graph.nodes.iter().zip(changes).map(|(node, changes)| with_changes(node, changes)).collect();
    // Now it is known which wires into "run only if" start at an input that
    // was left empty.
    if graph.links.iter().any(is_run_if) {
        let opens = |link: &Link| {
            let source = wiring.source(link);
            run_only_if::opens(link, &nodes[source], !wiring.inbound[source].is_empty())
        };
        conditional = check_joins(Known { field: &|node, field| nodes[node].fields.get(field), opens: Some(&opens) })?;
    }
    // A list of shots can take the place of the prompt, which the row of the
    // model says, and a picture that of a 3D step. Its check says what is
    // missing.
    let can_do_without = |node: usize| graph.nodes[node].ty == "model3d" || wiring.inbound[node].iter().any(|&link| graph.links[link].to_port == "multi_prompt");
    if let Some((.., missing)) = blank.into_iter().find(|(node, field, _)| !conditional[*node] && !(*field == "prompt" && can_do_without(*node))) {
        return Err(missing);
    }
    for (node, pending) in nodes.iter().zip(&pending) {
        if !pending.contains(&"timeoutMs") {
            step_limit(node)?;
        }
    }
    // A step that is sure to run and whose failure is sure to fail the run
    // often fails only after earlier steps have billed. Find it first. A step
    // that an answer or "run only if" can keep from running, or that skips its
    // own failure, is checked when it runs.
    let certain: Vec<bool> = nodes.iter().zip(&conditional).map(|(node, conditional)| !conditional && !skips_failure(node)).collect();
    let foreign = foreign_writers(graph, &wiring, &order, |id| ctx.endpoints.contains_key(id));
    for link in &graph.links {
        let (source, target) = (wiring.source(link), wiring.target(link));
        if is_mesh_link(&graph.nodes[target], link, || sure_text(&nodes[source], &link.from_port, !wiring.inbound[source].is_empty()).text()) {
            pending[target].retain(|field| *field != "model");
        }
    }
    let mut plan = Plan { graph, wiring, order, branches, nodes, pending, certain, foreign, defaults: supplied.defaults, sounds: Vec::new() };
    let (tools, films, sounds) = plan.check_requirements(clients)?;
    plan.check_avatar_sounds(&supplied_nodes)?;
    check_tools(tools)?;
    plan.check_saved_games()?;
    for Film { node, fields, wired } in films {
        local_media::film::check_lettering(fields, wired).map_err(|e| e.at_node(node))?;
    }
    if has_network {
        let mut default_provider = false;
        for node in graph.nodes.iter().filter(|node| node.spec().is_some_and(|s| s.runs == Runs::Network)) {
            if !ctx.endpoints.contains_key(&node.id) {
                default_provider = true;
            } else if !matches!(list_of(&node.ty), Some("chat" | "image")) && !matches!(node.ty.as_str(), "tts" | "transcribe") {
                return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, "this step needs the default provider").at_node(&node.id));
            }
        }
        if default_provider {
            ctx.check()?;
        }
    }
    plan.sounds = sounds;
    Ok(plan)
}

/// The fields of each step that a wire decides.
fn wired_fields<'g>(graph: &'g Graph, wiring: &Wiring) -> Vec<Vec<&'g str>> {
    graph.nodes.iter().zip(&wiring.inbound).map(|(node, inbound)| {
        let mut fields = Vec::new();
        for link in inbound.iter().map(|&link| &graph.links[link]).filter(|link| is_field_wire(node, link, &graph.nodes[wiring.source(link)])) {
            if !fields.contains(&link.to_port.as_str()) {
                fields.push(&link.to_port);
            }
        }
        fields
    }).collect()
}

fn field_of<'a>(graph: &'a Graph, changes: &'a [Changes], node: usize, field: &str) -> Option<&'a Value> {
    match changes[node].get(field) {
        Some(changed) => changed.as_ref(),
        None => graph.nodes[node].fields.get(field),
    }
}

/// A program can edit a graph after it was loaded.
fn check_nodes(graph: &Graph) -> Result<()> {
    let mut seen = HashSet::with_capacity(graph.nodes.len());
    for (index, node) in graph.nodes.iter().enumerate() {
        if js_trim(&node.id).is_empty() {
            return Err(NanoodleError::with_code(ErrorCode::InvalidNodeRecord, format!("node at position {} has no id", index + 1)));
        }
        if !seen.insert(node.id.as_str()) {
            return Err(NanoodleError::with_code(ErrorCode::InvalidGraph, format!(
                "duplicate node id \"{}\" — every node must have a unique id", node.id
            )).blaming(&node.id));
        }
        if node.unknown || node.spec().is_none() {
            return Err(NanoodleError::with_code(ErrorCode::UnknownNodeType, format!(
                "node {}: unknown node type '{}' — this graph needs a newer nanoodle library", node.id, node.ty
            )).blaming(&node.id));
        }
    }
    Ok(())
}

fn resolve_inputs<'g>(
    graph: &'g Graph,
    catalog: Option<&Value>,
    entries: &mut Vec<InputEntry<'g>>,
    supplied: Vec<(String, Value)>,
) -> Result<Vec<(usize, Value)>> {
    if supplied.is_empty() {
        return Ok(Vec::new());
    }
    let mut unlisted = Vec::new();
    let mut resolved = Vec::with_capacity(supplied.len());
    {
        let names = InputNames::new(graph, entries);
        for (name, value) in supplied {
            let index = match names.unlisted_image(&name, catalog) {
                Some(entry) => {
                    unlisted.push(entry);
                    entries.len() + unlisted.len() - 1
                }
                None => names.find(&name)?,
            };
            resolved.push((index, value));
        }
    }
    entries.extend(unlisted);
    Ok(resolved)
}

/// Checked now: a step ignores a number it cannot parse, so a typo would
/// otherwise run, and bill, with the graph's own value.
fn resolve_settings(graph: &Graph, wiring: &Wiring, supplied: Vec<(String, Value)>) -> Result<Vec<(usize, String, Option<Value>)>> {
    if supplied.is_empty() {
        return Ok(Vec::new());
    }
    let settings = derive_settings(graph);
    let names = SettingNames::new(graph, wiring, &settings);
    let (mut resolved, mut problems) = (Vec::new(), Vec::new());
    for (name, value) in supplied {
        let mut setting = &settings[names.find(&name)?];
        let node = wiring.by_id[setting.node_id.as_str()];
        // Keep the old Particle morph override, including the check for a wire.
        let target = &graph.nodes[node];
        if setting.field == "fit"
            && target.ty == "transitionimage"
            && target.field_str("effect").as_deref() == Some("particlemorph")
            && matches!(value.as_str(), Some("auto" | "original"))
        {
            setting = &settings[names.find(&format!("{}.morphFit", target.id))?];
        }
        if setting.locked {
            let message = format!(
                "setting \"{name}\" targets locked node {} ({}) — a locked node always runs with its stored fields, so settings can't override {}",
                setting.node_id, setting.title, setting.key
            );
            return Err(NanoodleError::with_code(ErrorCode::Locked, message).blaming(&setting.node_id));
        }
        match setting_value(setting, &value, &graph.nodes[node]) {
            Ok(value) => resolved.push((node, setting.field.clone(), Some(value).filter(|value| !value.is_null()))),
            Err(problem) => problems.push(NanoodleError::with_code(ErrorCode::InvalidSetting, problem).at_node(&setting.node_id)),
        }
    }
    if problems.len() < 2 {
        return problems.pop().map_or(Ok(resolved), Err);
    }
    let listed: Vec<_> = problems.iter().map(|problem| problem.message.as_str()).collect();
    let error = NanoodleError::with_code(ErrorCode::InvalidSetting, format!("{} settings are invalid — {}", listed.len(), listed.join("; ")));
    let step = problems[0].node_id.as_deref().filter(|_| problems.iter().all(|problem| problem.node_id == problems[0].node_id));
    Err(match step {
        Some(id) => error.blaming(id),
        None => error,
    })
}

/// Fill inputs with their defaults. Returns the required ones that stay empty:
/// each with its step and field, and the error if that step has to run.
fn fill_inputs<'g>(
    graph: &Graph,
    changes: &mut [Changes],
    entries: Vec<InputEntry<'g>>,
    explicit: &HashSet<usize>,
    defaults: bool,
) -> Vec<(usize, &'g str, NanoodleError)> {
    let mut blank = Vec::new();
    for (index, entry) in entries.into_iter().enumerate() {
        if !is_blank(field_of(graph, changes, entry.node, entry.field)) {
            continue;
        }
        // An empty value given on purpose clears an optional input, such as
        // a system prompt.
        if entry.optional && (explicit.contains(&index) || !defaults) {
            continue;
        }
        match entry.default.filter(|default| defaults && **default != "") {
            Some(default) => {
                changes[entry.node].insert(entry.field.to_owned(), Some(default.into_owned()));
            }
            None if entry.optional => {}
            None => {
                let node = &graph.nodes[entry.node].id;
                let message = format!("missing required input \"{}\" ({node}.{})", entry.key, entry.field);
                blank.push((entry.node, entry.field, NanoodleError::with_code(ErrorCode::MissingInput, message).blaming(node)));
            }
        }
    }
    blank
}

/// Does this clip only feed steps that send something else than the clip, or
/// have a limit of their own? For avatars [`Plan::check_avatar_sounds`]
/// looks.
fn is_checked_later(graph: &Graph, wiring: &Wiring, entry: &InputEntry) -> bool {
    let steps: &[(&str, &[&str])] = match graph.nodes[entry.node].ty.as_str() {
        "aupload" => &[
            ("audio", &["trim", "mixaudio", "tts", "vlettering", "lipsync", "lipsync3d", "game", "transcribe", "remix", "vedit"]),
            ("refaudio", &["tvideo", "ivideo", "vedit"]), ("presenter_audio", &["tvideo", "vedit"]), ("guest_audio", &["tvideo", "vedit"]),
        ],
        "vupload" => &[("video", &["trimvideo", "transitionvideo", "overlayvideo", "extractaudio", "vframes", "vlettering"]), ("top", &["overlayvideo"]), ("vid", &["game"])],
        _ => &[],
    };
    let uses = &wiring.outbound[entry.node];
    !uses.is_empty() && uses.iter().all(|&link| {
        let (link, target) = (&graph.links[link], &graph.nodes[wiring.target(&graph.links[link])].ty);
        is_run_if(link) || steps.iter().any(|(port, steps)| port_number(&link.to_port, port).is_some() && steps.contains(&target.as_str()))
    })
}

/// Pictures may shrink before they are sent, and a 3D file can stay local.
fn check_inline_size(entry: &InputEntry, value: &Value) -> Result<()> {
    let inline = value.as_str().filter(|url| has_prefix(url, "data:"));
    match inline.filter(|url| matches!(entry.kind, Kind::Audio | Kind::Video) && url.len() > MEDIA_INLINE_MAX) {
        Some(url) => {
            let mut sizes = Sizes::default();
            sizes.add(url);
            let error = sizes.too_large();
            Err(NanoodleError { message: format!("input \"{}\": {}", entry.key, error.message), ..error })
        }
        None => Ok(()),
    }
}

/// A program that a run takes.
struct NeededTool<'n> {
    tool: Tool,
    /// A step that needs it.
    node: &'n Node,
    /// It is a QR code that could do without, in the plain look.
    by_look: bool,
}

/// A film whose words have times, so that all of them may come after its end.
struct Film<'n> {
    /// The id of its step.
    node: &'n str,
    /// The settings that are known by now.
    fields: Map<String, Value>,
    /// The ports that a wire fills later.
    wired: Vec<String>,
}

impl Plan<'_> {
    /// The model lists that some step needs and the catalog lacks.
    pub fn missing_lists(&self, ctx: &Ctx) -> Vec<&'static str> {
        let mut missing = Vec::new();
        let default_steps = (0..self.nodes.len()).filter(|&index| !ctx.endpoints.contains_key(&self.nodes[index].id));
        for kind in default_steps.filter_map(|index| self.missing_list(index, ctx.catalog.as_ref())) {
            if !missing.contains(&kind) {
                missing.push(kind);
            }
        }
        missing
    }

    /// Check again, now that the missing lists have been asked for.
    pub fn check_with_lists(&mut self, clients: &ModelClients) -> Result<()> {
        let (tools, _, sounds) = self.check_requirements(clients)?;
        check_tools(tools)?;
        self.sounds = sounds;
        Ok(())
    }

    /// Measure the sounds that are too large for a request, the last thing
    /// before the run.
    pub fn check_sounds(&self, clients: &ModelClients) -> Result<()> {
        self.sounds.iter().try_for_each(|(node, held)| check_held(node, held, clients.catalog(node)).map_err(|e| e.at_node(&node.id)))
    }

    /// Does a wire decide this field?
    pub fn is_pending(&self, node: usize, field: &str) -> bool {
        self.pending[node].contains(&field)
    }

    fn wires(&self, node: usize) -> impl Iterator<Item = &Link> {
        self.wiring.inbound[node].iter().map(|&link| &self.graph.links[link])
    }

    /// The step at the start of a wire.
    fn source(&self, link: &Link) -> &Node {
        &self.nodes[self.wiring.source(link)]
    }

    /// The wires into a step that bring something.
    pub fn bringing(&self, node: usize) -> impl Iterator<Item = &Link> {
        self.wires(node).filter(|link| self.brings(link))
    }

    /// Not when it comes from an optional input that was left empty.
    fn brings(&self, link: &Link) -> bool {
        !self.is_empty_upload(link) && self.sure_text(link) != Brought::Nothing
    }

    /// Those that set a field of the step, or those that bring it an input.
    fn wires_into(&self, node: usize, fields: bool) -> Vec<&Link> {
        let is_field = |link: &Link| {
            let node = &self.nodes[node];
            is_field_wire(node, link, self.source(link)) && !is_mesh_link(node, link, || self.sure_text(link).text())
        };
        self.wires(node).filter(|link| is_field(link) == fields).collect()
    }

    fn sure_text(&self, link: &Link) -> Brought {
        let source = self.wiring.source(link);
        sure_text(&self.nodes[source], &link.from_port, !self.wiring.inbound[source].is_empty())
    }

    /// A step with its fields as they are saved.
    pub fn saved(&self, index: usize) -> Settled<'_> {
        Settled { node: Cow::Borrowed(&*self.nodes[index]), later: self.pending[index].clone() }
    }

    /// Does a run that goes on have a value for this wire? A game can lack each
    /// of its pictures.
    pub fn is_sure(&self, link: &Link) -> bool {
        let source = self.wiring.source(link);
        let ty = &self.nodes[source].ty;
        self.certain[source] && ty != "game" && always_emits(ty, &link.from_port)
    }

    /// What a wire brings to a setting. A file that an input step holds is no
    /// text for one, which its base64 or its link tells before the run.
    fn setting_text(&self, link: &Link) -> Brought {
        match self.sure_text(link) {
            _ if !self.brings(link) => Brought::Nothing,
            Brought::Later => self.held(link).map_or(Brought::Later, |file| Brought::Text(file.to_owned())),
            text => text,
        }
    }

    /// Is this wire sure to bring a text? A Decide or a Compare can pass on
    /// nothing but its answer, an optional text can be blank, and an endpoint
    /// can return something else.
    fn brings_text(&self, link: &Link) -> bool {
        let source = self.source(link);
        match self.sure_text(link) {
            Brought::Later => !matches!(source.ty.as_str(), "decide" | "compare" | "endpoint") && !source.optional() && !skips_failure(source),
            text => text != Brought::Nothing,
        }
    }

    /// The model that a step will run, when that is known now.
    fn model(&self, node: usize) -> Option<String> {
        planned_model(&self.nodes[node], &self.wires_into(node, true), &|link| self.sure_text(link))
    }

    /// The list that a step waits for because its model is not in it.
    fn missing_list(&self, index: usize, catalog: Option<&Value>) -> Option<&'static str> {
        let node = &*self.nodes[index];
        list_of(&node.ty)?;
        let fields = self.wires_into(index, true);
        // settle reports any error that prevented reading a known wire.
        let stored = with_changes(node, self.brings_early(index, &fields).unwrap_or_default());
        self.list_for(index, &stored, &fields, catalog)
    }

    /// Only the row of a model says how to ask for some jobs of a video, what
    /// becomes of the prompt beside a list of shots, and how a 3D model takes
    /// more than one picture.
    fn list_for(&self, index: usize, stored: &Node, fields: &[&Link], catalog: Option<&Value>) -> Option<&'static str> {
        let kind = list_of(&stored.ty)?;
        let wires: Vec<&Link> = self.bringing(index).collect();
        let text_of = |link: &Link| self.sure_text(link);
        let model = planned_model(&self.nodes[index], fields, &text_of);
        let counts = counts_pictures(&self.nodes[index], self.wiring.outbound[index].iter().map(|&link| &self.graph.links[link]))
            || self.is_long(index, stored)
            || wires.iter().any(|link| link.to_port == "multi_prompt" || stored.ty == "model3d" && needs_model3d_row(link))
            || (kind == "video" && (needs_video_list(&stored.ty, model.as_deref(), &model_opts(stored))
                || brought_to("modelOpts", fields, &text_of) == Brought::Later))
            || needs_entry(stored, model.as_deref(), fields, &text_of);
        missing_list(&stored.ty, model.as_deref(), &wires, catalog, counts)
    }

    /// What the wires bring to a Speech step as its text.
    fn spoken(&self, node: usize) -> Brought {
        brought_to("prompt", &self.wires_into(node, true), &|link| self.sure_text(link))
    }

    /// The text of a Speech step, blank when only the run can tell.
    fn spoken_text(&self, index: usize, node: &Node) -> String {
        let prompt = || match self.spoken(index) {
            Brought::Later => String::new(),
            Brought::Text(text) => text,
            Brought::Nothing => node.field_str("prompt").unwrap_or_default(),
        };
        // check_requirements reports a malformed override.
        extra_json(node).and_then(|mut params| speech_input(node, &mut params, prompt)).unwrap_or_default()
    }

    /// Is this a text or a recording that may have to go out in parts? The
    /// list says how long they are.
    fn is_long(&self, index: usize, stored: &Node) -> bool {
        match self.nodes[index].ty.as_str() {
            "tts" => is_long_speech(&self.spoken_text(index, stored)),
            "transcribe" => {
                let uploads = self.wires(index).filter(|link| link.to_port == "audio" && held_media(&self.source(link).ty).is_some());
                let sound = uploads.filter_map(|link| self.held(link)).find(|sound| has_prefix(sound, "data:"));
                sound.is_some_and(|sound| limits_matter(&self.model(index).unwrap_or_default(), sound.len() * 3 / 4))
            }
            _ => false,
        }
    }

    /// Is this a Speech step that joins the sounds of a long text?
    pub fn is_joined(&self, index: usize, node: &Node, catalog: Option<&Value>) -> bool {
        if node.ty != "tts" {
            return false;
        }
        let Some(model) = self.model(index) else { return false };
        let row = catalog.and_then(|catalog| cat_item(catalog, "audio", &model));
        let node = with_changes(node, Changes::from([("model".to_owned(), Some(model.into()))]));
        texts_to_speak(&node, &self.spoken_text(index, &node), row, listed_cap(row)).is_ok_and(|speech| speech.is_joined())
    }

    /// Does this wire come from an optional file input that was left empty? It
    /// will bring a blank, not a file.
    fn is_empty_upload(&self, link: &Link) -> bool {
        let source = self.wiring.source(link);
        let node = &self.nodes[source];
        held_media(&node.ty).is_some_and(|(field, _)| !self.pending[source].contains(&field) && is_blank(node.fields.get(field)))
    }

    /// What a wire will deliver, when that is known now: the file that an
    /// input step holds or nothing, or the list that a Text step holds for a
    /// video step.
    fn held(&self, link: &Link) -> Option<&str> {
        let source = self.wiring.source(link);
        let field = match &*self.nodes[source].ty {
            "text" if JSON_PORTS.contains(&&*link.to_port) => "text",
            _ if link.from_port == "text" => return None,
            ty => held_media(ty)?.0,
        };
        if self.pending[source].contains(&field) {
            return None;
        }
        let value = self.nodes[source].fields.get(field);
        // Nobody has seen the picture of a recipe yet.
        (!value.is_some_and(Value::is_object)).then(|| value.and_then(Value::as_str).unwrap_or_default())
    }

    /// Is this wire from an input step that holds a picture, or the recipe of
    /// one?
    fn brings_picture(&self, link: &Link) -> bool {
        self.held(link).is_some_and(|file| !file.is_empty())
            || self.source(link).ty == "upload" && !self.pending[self.wiring.source(link)].contains(&"image") && self.source(link).fields.get("image").is_some_and(Value::is_object)
    }

    /// What is known of the picture that reaches the port `image`. Of several,
    /// one comes, because the others may fail.
    fn picture(&self, node: usize, settled: &[Settled], clients: &ModelClients) -> KnownPicture {
        let mut wires = self.wires(node).filter(|link| link.to_port == "image");
        let (Some(link), None) = (wires.next(), wires.next()) else { return KnownPicture::default() };
        let source = self.wiring.source(link);
        let Settled { node, later } = &settled[source];
        let drawn = |short| KnownPicture { solid: true, short };
        let before = || self.picture(source, settled, clients);
        match node.ty.as_str() {
            "upload" => match node.fields.get("image").and_then(texture_recipe) {
                Some(recipe) => drawn(Some(if recipe["size"] == 1024 { 1024 } else { 512 })),
                None => self.held(link).map(picture_head).unwrap_or_default(),
            },
            "image" | "edit" | "inpaint" => {
                let is_known = !["model", "modelOpts", "modelOpts.output_format"].iter().any(|field| later.contains(field));
                KnownPicture { solid: is_known && makes_jpeg(node, clients.catalog(node)), short: None }
            }
            "lettering" => {
                let can_be = |field: &str, value: &str| later.contains(&field) || node.fields.get(field).is_some_and(|own| own == value);
                let mut behind = self.wires(source).filter(|link| link.to_port == "background").peekable();
                let is_shaped = behind.peek().is_some() && can_be("shape", "background");
                let is_covered = behind.peek().is_some() && behind.all(|link| self.brings_picture(link));
                let is_cut = can_be("backing", "transparent") && !is_covered;
                KnownPicture { solid: !is_cut, short: Some(1024).filter(|_| !is_cut && !is_shaped) }
            }
            "qr" if self.wires(source).any(|link| link.to_port == "image") => drawn(before().short),
            "qr" => drawn(Some(1024)),
            "mask" => drawn(before().short),
            "resize" => KnownPicture { short: None, ..before() },
            _ => KnownPicture::default(),
        }
    }

    /// Does this step draw the SVG that the wire is sure to bring? The steps
    /// that work on pictures do, also one behind a link. The others at the
    /// provider draw one that they have as a file, and send a link on.
    fn draws_svg(&self, node: &Node, link: &Link) -> bool {
        let source = self.wiring.source(link);
        let (maker, pending) = (&self.nodes[source], &self.pending[source]);
        let draws_all = local_media::draws(&node.ty, &link.to_port);
        match maker.ty.as_str() {
            "upload" => (draws_all.unwrap_or_else(|| sends_picture(node, &link.to_port))) && self.held(link).is_some_and(is_svg_url),
            // Its result can come as a link.
            "image" | "edit" | "inpaint" => draws_all == Some(true) && (matches!(link.from_port.as_str(), "image" | "images") || picture_number(&maker.ty, &link.from_port).is_some())
                && !pending.contains(&"model") && SVG_MODELS.contains(&model_of(maker).as_str()),
            _ => false,
        }
    }

    /// A wire from frame5 always requires at least five frames, even when a
    /// wire into the count asks for fewer.
    pub fn with_wired_frames(&self, index: usize, changes: &mut Changes) {
        let node = &self.nodes[index];
        if node.ty == "vframes" {
            let floor = self.wiring.frame_floor(self.graph, index);
            let frames = changes.get("frames").map_or(node.fields.get("frames"), Option::as_ref);
            if floor > whole_number(frames, 1).max(1) {
                changes.insert("frames".into(), Some(json_number(floor as f64)));
            }
        }
    }

    /// Check known numbers, colors and JSON before a paid step runs. For a
    /// film and certain local steps we can also check the other inputs.
    fn brings_early(&self, index: usize, fields: &[&Link]) -> Result<Changes> {
        let node = &*self.nodes[index];
        let text_of = |link: &Link| self.sure_text(link);
        let looks_ahead = crate::spec::is_motion_step(&node.ty) || crate::asset_design::is_step(&node.ty)
            || crate::game_networks::is_step(&node.ty)
            || matches!(node.ty.as_str(), "vlettering" | "transitionvideo" | "upload" | "aupload" | "vupload" | "dupload" | "split" | "compare");
        let is_blank_text = |port: &str| matches!(brought_to(port, fields, &text_of), Brought::Text(text) if js_trim(&text).is_empty());
        let early: Vec<&Link> = fields.iter().copied().filter(|link| {
            looks_ahead || may_misread(node, &link.to_port) || is_blank_text(&link.to_port)
                // PixVerse V7 on fal counts the prompt in UTF-8 bytes.
                || link.to_port == "prompt" && matches!(node.ty.as_str(), "tvideo" | "ivideo") && self.model(index).as_deref() == Some(PIXVERSE_V7)
        }).collect();
        let mut brought = brought_fields(node, &early, &text_of, self.defaults)?;
        if brought.contains_key("frames") {
            self.with_wired_frames(index, &mut brought);
        }
        Ok(brought)
    }

    /// The step with the fields that are known by now. Fails for a wire that is
    /// sure to stop it. `is_last`: the lists that were missing have been asked
    /// for.
    fn settle(&self, index: usize, catalog: Option<&Value>, is_last: bool) -> Result<Settled<'_>> {
        let node = &*self.nodes[index];
        let (fields, text_of) = (self.wires_into(index, true), |link: &Link| self.sure_text(link));
        let mut brought = self.brings_early(index, &fields)?;
        let mut stored = with_changes(node, brought.clone());
        let is_unlisted = self.list_for(index, &stored, &fields, catalog).is_some();
        // A long recording can ask for the list even though Qwen's only language is known.
        let model = self.model(index);
        if is_unlisted && is_last && !(node.ty == "transcribe" && model.as_deref() == Some(crate::long_recording::QWEN_ASR)) {
            refuse_unread(&node.ty, &fields, |link| self.brings_text(link))?;
        }
        // Its list is asked for next, and then all this is checked again.
        let is_waiting = is_unlisted && !is_last;
        // A writer of the whole object can replace every saved option,
        // but an independent wire can still fix a provider, version or voice count.
        let fabric = node.ty == "lipsync" && catalog.and_then(|catalog| cat_item(catalog, "video", model.as_deref()?))
            .and_then(|row| fabric_versions(&node.ty, row)).is_some();
        let portrait = if fabric {
            Some(("version", "modelOpts.version"))
        } else {
            model.as_deref().and_then(|id| speaker_option(&node.ty, id))
        };
        let individual = if model.as_deref() == Some(PIXVERSE_V7) && matches!(node.ty.as_str(), "tvideo" | "ivideo" | "vedit" | "lipsync") {
            Some(("provider", "modelOpts.provider"))
        } else {
            portrait
        };
        if individual.is_some() && brought_to("modelOpts", &fields, &text_of) == Brought::Later {
            stored.to_mut().fields.shift_remove("modelOpts");
        }
        let (planned, known) = match model.filter(|_| !is_waiting) {
            Some(model) => planned_settings(&stored, &model, &fields, &|link| self.setting_text(link), catalog)?,
            None => (Cow::Borrowed(stored.as_ref()), Vec::new()),
        };
        let is_open = |field: &&str| {
            !brought.contains_key(*field) && !known.contains(field) && brought_to(field, &fields, &text_of) != Brought::Nothing
        };
        let mut later: Vec<_> = self.pending[index].iter().copied().filter(is_open).chain(is_waiting.then_some("model")).collect();
        if let Some((_, port)) = portrait.filter(|(_, port)| later.contains(&"modelOpts") && !known.contains(port) && !later.contains(port)) {
            later.push(port);
        }
        // A wire into the whole modelOpts object wins over saved settings.
        // As at execution, the individual wire applies last.
        if let Some(((key, _), options)) = individual.filter(|(_, port)| known.contains(port)).zip(brought.get_mut("modelOpts")) {
            let mut all = model_opts(&stored);
            all.shift_remove(key);
            if let Some(value) = planned.fields.get("modelOpts").and_then(|opts| opts.get(key)) {
                all.insert(key.into(), value.clone());
            }
            *options = Some(all.into());
        }
        let node = match planned {
            Cow::Borrowed(_) => stored,
            Cow::Owned(planned) if brought.is_empty() => Cow::Owned(planned),
            Cow::Owned(planned) => Cow::Owned(with_changes(&planned, brought).into_owned()),
        };
        Ok(Settled { node, later })
    }

    /// The director always returns JSON object text. For the film's
    /// scalar checks, "{}" fails exactly as a real plan does. Keep it in
    /// a temporary copy so it never reaches execution or another step.
    fn director_controls<'a>(&self, index: usize, settled: &'a [Settled]) -> Option<Settled<'a>> {
        let Settled { node, later } = &settled[index];
        if later.is_empty() || !crate::spec::is_motion_film(&node.ty) {
            return None;
        }
        let from_directors = |field: &str| {
            let mut wires = self.wires(index).filter(|link| link.to_port == field).peekable();
            wires.peek().is_some() && wires.all(|link| link.from_port == "text" && self.is_sure(link) && self.source(link).ty == "motiondirector")
        };
        let end_picture = || self.wires(index).filter(|link| link.to_port == "image2").any(|link| {
            if !self.is_sure(link) || !self.brings(link) {
                return false;
            }
            let Settled { node, later } = &settled[self.wiring.source(link)];
            if node.ty != "upload" {
                return true;
            }
            if later.contains(&"image") {
                return !node.optional() && !later.contains(&"optional");
            }
            !is_blank(node.fields.get("image"))
        });

        let mut changes = Changes::new();
        for &field in later {
            if crate::motion::checks_scalar(node, later, field) && from_directors(field)
                && (field != "morphFit" || end_picture()) {
                changes.insert(field.to_owned(), Some("{}".into()));
            }
        }
        if changes.is_empty() {
            return None;
        }
        let later = later.iter().copied().filter(|field| !changes.contains_key(*field)).collect();
        Some(Settled { node: with_changes(node, changes), later })
    }

    /// Fails when the text of a wire is sure to bring this step at the provider
    /// a link that it cannot open. The step would stop too, but after others
    /// were paid for. `ports` are those that take a file, and whether they do.
    fn check_written_links(&self, index: usize, ports: &[(&str, bool)], users: &LocalFiles) -> Result<()> {
        let text_of = |link: &Link| self.sure_text(link);
        // By itself or through an input step.
        let written = |link: &Link| {
            let source = self.wiring.source(link);
            match held_media(&self.nodes[source].ty).filter(|(field, _)| self.is_pending(source, field)) {
                Some((field, _)) => brought_to(field, &self.wires_into(source, true), &text_of),
                None => self.sure_text(link),
            }
        };
        let wires = self.wires_into(index, false);
        let links = ports.iter().filter(|(port, _)| is_media_port(port)).filter_map(|(port, _)| brought_to(port, &wires, &written).text());
        let is_linked = |link: &String| takes_sound_link(&self.nodes[index].ty, link) && !ports.iter().any(|(_, filled)| *filled);
        let sound = brought_to("url", &self.wires_into(index, true), &written).text().filter(is_linked);
        links.chain(sound).try_for_each(|link| users.check_written(&link))
    }

    /// A successful Train Network step fills a slot even before its output
    /// exists. On these data ports Text keeps spaces, even when optional.
    fn trained_input<'a>(&'a self, index: usize, link: &'a Link) -> Option<(&'a str, Option<&'a str>)> {
        if !crate::game_networks::trained::accepts(&self.nodes[index].ty, &link.to_port) || !self.is_sure(link) {
            return None;
        }
        let source = self.wiring.source(link);
        let text = match self.nodes[source].ty.as_str() {
            "trainnet" => None,
            "text" if !self.is_pending(source, "text") => Some(self.nodes[source].fields.get("text")?.as_str()?),
            _ => return None,
        };
        Some((&link.to_port, text))
    }

    /// Only a known, nonempty game wire replaces the saved page. When it
    /// could come from another step or branch, wait for the maker itself.
    fn known_game(&self, index: usize) -> Option<Cow<'_, str>> {
        let mut wires = self.wires(index).filter(|link| link.to_port == "game");
        let wired = match (wires.next(), wires.next()) {
            (None, _) => None,
            (Some(link), None) if self.is_sure(link) => match self.sure_text(link) {
                Brought::Text(text) => Some(Cow::Owned(text)),
                Brought::Nothing => None,
                Brought::Later => Some(Cow::Borrowed(self.held(link)?)),
            },
            _ => return None,
        };
        wired.filter(|text| !js_trim(text).is_empty()).or_else(|| Some(Cow::Borrowed(self.nodes[index].fields.get("game")?.as_str()?)))
    }

    /// Run once after tool checks, even if we still have to get a model list.
    fn check_saved_games(&self) -> Result<()> {
        for (index, node) in self.nodes.iter().enumerate().filter(|(i, n)| self.certain[*i] && n.ty == "game") {
            let ports: Vec<_> = self.wires(index).filter_map(|link| self.trained_input(index, link))
                .filter_map(|(port, text)| (text != Some("")).then_some(port)).collect();
            if ports.is_empty() { continue; }
            if let Some(start) = self.known_game(index) {
                crate::makers::check_game_networks(js_trim(&start), &ports).map_err(|e| e.at_node(&node.id))?;
            }
        }
        Ok(())
    }

    /// Check what each certain step needs. Returns the programs it takes, the
    /// films that only the page can check, and the steps with sounds that have
    /// to be measured.
    #[allow(clippy::type_complexity)]
    fn check_requirements(&self, clients: &ModelClients) -> Result<(Vec<NeededTool<'_>>, Vec<Film<'_>>, Vec<(Node, Held)>)> {
        let ctx = clients.host;
        let (mut tools, mut films, mut sounds) = (Vec::new(), Vec::new(), Vec::new());
        for (index, node) in self.nodes.iter().enumerate() {
            let answers: Vec<&Link> = self.wires(index).filter(|link| is_answer(link, self.source(link))).collect();
            if let Some(model) = self.model(index).filter(|_| !answers.is_empty()) {
                refuse_answers(node, &model, &answers, clients.catalog(node)).map_err(|e| e.at_node(&node.id))?;
            }
        }
        // The settings of all steps first: what one step needs can depend on
        // what another one makes. What is wrong with a step that may never run
        // is said at its turn.
        let settle = |(index, node): (usize, &'_ Cow<Node>)| match self.settle(index, clients.catalog(node), clients.final_catalog(node)) {
            Err(e) if self.certain[index] => Err(e.at_node(&node.id)),
            settled => Ok(settled.unwrap_or_else(|_| self.saved(index))),
        };
        let settled: Vec<Settled> = self.nodes.iter().enumerate().map(settle).collect::<Result<_>>()?;
        // A provider on this network can open the links that lead there.
        // Compute at most two views of the wires, even for many endpoints.
        let default_local = is_local_link(&ctx.base_url);
        let default_links = SureLinks::new(self, &settled, default_local, clients);
        let mut other_links = None;
        let users = LocalFiles::new(self.nodes.iter().map(Cow::as_ref));
        for (index, node) in self.nodes.iter().map(Cow::as_ref).enumerate().filter(|(index, _)| self.certain[*index]) {
            let catalog = clients.catalog(node);
            let at_node = |e: NanoodleError| e.at_node(&node.id);
            let film = self.director_controls(index, &settled);
            let Settled { node: own, later } = film.as_ref().unwrap_or(&settled[index]);
            // Data ports count as filled: only the run can tell what they
            // carry. One port with several suppliers counts once.
            let wires = self.wires_into(index, false);
            if matches!(node.ty.as_str(), "game" | "trainnet") {
                let known = wires.iter().filter_map(|link| self.trained_input(index, link));
                crate::game_networks::trained::check(&node.ty, known).map_err(at_node)?;
            }
            let mut ports: Vec<(&str, bool, Option<Cow<str>>)> = Vec::new();
            // A text where a file belongs.
            let as_file = |link: &Link| self.sure_text(link).text().filter(|_| is_media_port(&link.to_port)).map(|text| js_trim(&text).to_owned());
            let magixx = matches!(own.ty.as_str(), "tvideo" | "ivideo" | "vedit") && model_of(own) == MAGIXX;
            let checks_recording = own.ty == "lipsync" && matches!(model_of(own).as_str(),
                FABRIC | "heygen/avatar-6" | "heygen/avatar-6/turbo" | "pixverse/music-video/vibemv" | "pruna-ai/p-video-2-pro/text-to-video"
                | "davinci-magihuman" | "lightricks/ltx-2.5/fast" | "lightricks/ltx-2.5/pro"
            );
            for link in &wires {
                let file = as_file(link);
                let filled = self.brings(link) && file.as_ref().is_none_or(|text| !text.is_empty());
                let held = match node.ty.as_str() {
                    "split" | "compare" => match self.sure_text(link) {
                        Brought::Later => None,
                        text => Some(text.text().unwrap_or_default().into()),
                    },
                    "music" => brought_to(&link.to_port, &wires, &|link| self.sure_text(link)).text().map(Cow::Owned),
                    // A reference link from Text is known before a paid step writes the prompt.
                    _ if magixx && link.to_port.starts_with("ref") && file.is_some() => file.map(Cow::Owned),
                    // Check an inline recording from Text or Choice like an upload.
                    // The catalog supplies the audio limit, if any. Never open links here.
                    _ if checks_recording && link.to_port == "audio" && file.as_deref().is_some_and(|text| has_prefix(text, "data:")) => file.map(Cow::Owned),
                    _ => self.held(link).map(Cow::Borrowed),
                };
                let port = (link.to_port.as_str(), filled, held);
                match ports.iter_mut().find(|(name, ..)| *name == link.to_port) {
                    Some(known) => *known = port,
                    None => ports.push(port),
                }
            }
            let media: Vec<(&str, &str)> = ports.iter().filter_map(|(port, _, held)| Some((*port, held.as_deref()?))).collect();
            let mut lists: Vec<(&str, usize)> = Vec::new();
            for link in wires.iter().filter(|link| link.from_port == "images" && takes_list(own, &link.to_port, catalog)) {
                let source = &settled[self.wiring.source(link)];
                let count = if node.ty == "model3d" { list_asked_for } else { planned_list }(source, clients.catalog(&source.node));
                match lists.iter_mut().find(|(port, _)| *port == link.to_port) {
                    // Two sides of a Decide can share the port. Then one that
                    // nobody knows leaves it open.
                    Some((_, known)) => *known = if *known == 0 { 0 } else { count },
                    None => lists.push((&link.to_port, count)),
                }
            }

            // The ports of a 3D step show the sides of the saved model.
            let mover = Some(node).filter(|node| node.ty == "model3d").and_then(|node| view_mover(node, own, catalog));
            let name = |port: &str| mover.as_ref().map_or_else(|| Ok(port.to_owned()), |place| place(port));
            let names: Vec<String> = ports.iter().map(|(port, ..)| name(port)).collect::<Result<_>>().map_err(at_node)?;
            let filled: Vec<(&str, bool)> = names.iter().map(String::as_str).zip(ports.iter().map(|(_, filled, _)| *filled)).collect();
            let network = node.spec().is_some_and(|spec| spec.runs == Runs::Network);
            let opens_all = if network {
                ctx.endpoints.get(&node.id).map_or(default_local, |endpoint| is_local_link(&endpoint.url))
            } else {
                default_local
            };
            let links = if opens_all == default_local {
                &default_links
            } else {
                other_links.get_or_insert_with(|| SureLinks::new(self, &settled, opens_all, clients))
            };
            if !opens_all && network {
                let filled: Vec<(&str, bool)> = ports.iter().map(|(port, filled, _)| (*port, *filled)).collect();
                self.check_written_links(index, &filled, &users).map_err(at_node)?;
            }
            let spoken = Some(self.spoken(index)).filter(|_| node.ty == "tts").and_then(Brought::text);
            let design = crate::asset_design::is_step(&node.ty);
            let motion = crate::spec::is_motion_step(&node.ty);
            if design || motion {
                let sure = self.wires(index).filter(|link| self.certain[self.wiring.source(link)]);
                let sources = sure.map(|link| (link, self.source(link)));
                if design {
                    crate::asset_design::check_sources(own, sources).map_err(at_node)?;
                } else {
                    crate::motion_director::check_sources(own, sources, !later.contains(&"effect")).map_err(at_node)?;
                }
            }
            let origins: Vec<_> = if design || motion || node.ty == "lipsync3d" {
                self.wires(index)
                    .map(|link| crate::requirements::origin(link, self.source(link)))
                    .collect()
            } else {
                Vec::new()
            };
            let given = Given {
                sources: &origins,
                ports: &filled, lists: &lists, media: &media, link: &|port| links.at(index, port),
                meshes: &|port| held_meshes(self, index).into_iter().filter(|(wired, _)| *wired == port).map(|(_, kind)| kind).collect(),
                picture: &|| self.picture(index, &settled, clients), pending: later,
                catalog,
                taken: &|port| {
                    self.wiring.outbound[index]
                        .iter()
                        .any(|&link| self.graph.links[link].from_port == port)
                },
                spoken: spoken.as_deref(),
            };
            check_requirements(own, &given).map_err(at_node)?;
            // A link without a host belongs to the provider.
            let is_link = |text: &str| is_media_value(text) || is_provider_path(text);
            let words = wires.iter().find(|link| node.ty != "endpoint" && as_file(link).is_some_and(|text| !text.is_empty() && !is_link(&text)));
            if let Some(link) = words {
                return Err(at_node(no_file(&link.to_port, &self.source(link).display_name())));
            }
            let sources: Vec<(&Link, usize)> = self.wires(index).map(|link| (link, self.wiring.source(link))).collect();
            check_still_render(&sources, |source| makes_still(self, *source).then_some(self.nodes[*source].ty.as_str()), |_| true).map_err(at_node)?;
            if node.ty == "vlettering" && !later.contains(&"text") && own.field_str("text").is_some_and(|text| lettering::has_times(&text)) {
                let fields = own.fields.iter().filter(|(field, _)| !later.contains(&field.as_str()));
                films.push(Film {
                    node: &node.id,
                    fields: fields.map(|(field, value)| (field.clone(), value.clone())).collect(),
                    wired: names.iter().map(String::as_str).chain(later.iter().copied()).map(str::to_owned).collect(),
                });
            }

            let has = |family: &str| filled.iter().any(|(port, filled)| *filled && port_number(port, family).is_some());
            let sound = media.iter().find(|(port, _)| *port == "audio").map(|(_, sound)| *sound);
            let by_look = node.ty == "qr" && !has_own_sides(own, has);
            let mut needs = |tool| tools.push(NeededTool { tool, node, by_look });
            local_media::needed_tools(own, |field| !later.contains(&field), has, sound, catalog).iter().copied().for_each(&mut needs);
            let held = if later.contains(&"model") || later.contains(&"modelOpts") || later.contains(&"extraJson") { None } else { held_too_large(own, &media, catalog).map_err(at_node)? };
            let takes_sound = || self.wiring.outbound[index].iter().any(|&link| self.graph.links[link].from_port == "audio");
            if held.is_some() || node.ty == "videosound" && takes_sound() {
                needs(Tool::Ffmpeg);
            }
            sounds.extend(held.map(|held| (Node::clone(own), held)));
            // The fields that can hold a picture instead of the port.
            let pictures: &[&str] = match node.ty.as_str() {
                "inpaint" => &["image", "mask"],
                "model3d" => &["image"],
                _ => &[],
            };
            let own_pictures = pictures.iter().filter(|port| filled.iter().all(|(wired, _)| wired != *port));
            if wires.iter().any(|link| self.draws_svg(node, link))
                || own_pictures.filter_map(|port| own.fields.get(*port)?.as_str()).any(is_svg_url)
            {
                needs(Tool::Chromium);
            }
        }
        // A "run only if" that waits for a picture nobody makes would never let
        // its step run.
        for (index, node) in self.nodes.iter().enumerate() {
            let arriving = self.wiring.arriving[index].iter().map(|&link| &self.graph.links[link]);
            let wires = arriving.filter(|link| is_run_if(link) || self.certain[index]).map(|link| (link, &settled[self.wiring.source(link)]));
            check_pictures_planned(wires, clients).map_err(|e| e.at_node(&node.id))?;
        }
        Ok((tools, films, sounds))
    }

    /// Refuse an avatar whose sound is over the limit of a request by itself.
    /// A sound that was given for this run counts even for a step that may not
    /// run or whose failure would be skipped.
    fn check_avatar_sounds(&self, supplied: &HashSet<usize>) -> Result<()> {
        let too_long = |link: &&Link| self.held(link).is_some_and(|url| inline_length(url) > MEDIA_INLINE_MAX);
        for (index, node) in self.nodes.iter().enumerate().filter(|(_, node)| node.ty == "lipsync") {
            let sounds: Vec<&Link> = self.wires(index).filter(|link| link.to_port == "audio").collect();
            let sure = self.certain[index] && !sounds.is_empty() && sounds.iter().all(too_long);
            if sure || sounds.iter().any(|link| supplied.contains(&self.wiring.source(link)) && too_long(link)) {
                let portrait = match self.wires(index).find(|link| link.to_port == "image") {
                    Some(link) => self.held(link).map_or(Portrait::Pending, Portrait::Known),
                    None => Portrait::None,
                };
                return Err(sound_too_long(portrait, None).at_node(&node.id));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
impl<'g> Plan<'g> {
    /// For tests of single rules: nothing is checked, and every step has to
    /// run.
    pub fn unchecked(graph: &'g Graph) -> Self {
        let wiring = Wiring::new(graph);
        let order = wiring.order(graph).unwrap();
        Plan {
            branches: BranchPlan::new(graph, &wiring, &order).unwrap(), nodes: graph.nodes.iter().map(Cow::Borrowed).collect(),
            pending: wired_fields(graph, &wiring), certain: vec![true; graph.nodes.len()], foreign: foreign_writers(graph, &wiring, &order, |_| false),
            defaults: true, sounds: Vec::new(), graph, wiring, order,
        }
    }
}

/// Does this step at the provider send the picture on this port?
fn sends_picture(node: &Node, port: &str) -> bool {
    node.spec().is_some_and(|spec| spec.runs == Runs::Network)
        && (["image", "img", "ref", "keyframe", "middle"].iter().any(|family| port_number(port, family).is_some())
            || matches!(port, "endframe" | "look" | "reference" | "presenter_image" | "guest_image"))
}

/// The kinds of 3D file that input steps bring to the ports of a step, "" where
/// nobody knows.
pub(crate) fn held_meshes<'p>(plan: &'p Plan, index: usize) -> Vec<(&'p str, &'static str)> {
    let kind = |source: usize| {
        let node = &plan.nodes[source];
        if node.ty == "mupload" && plan.wiring.inbound[source].is_empty() { held_mesh(node) } else { "" }
    };
    plan.wires_into(index, false).into_iter().filter(|link| plan.brings(link)).map(|link| (link.to_port.as_str(), kind(plan.wiring.source(link)))).collect()
}

/// The first of these programs that is missing is the error.
fn check_tools(tools: Vec<NeededTool>) -> Result<()> {
    let mut found = HashSet::new();
    for NeededTool { tool, node, by_look } in tools {
        if found.insert(tool) {
            if let Some(e) = local_media::missing_tool(tool, &node.display_name())? {
                return Err(if by_look { or_plain(e) } else { e }.at_node(&node.id));
            }
        }
    }
    Ok(())
}

/// The author chose to go on without this step when it fails.
pub(crate) fn skips_failure(node: &Node) -> bool {
    node.fields.get("onError").and_then(Value::as_str) == Some("skip")
}

#[test]
fn saved_game_waits_for_an_uncertain_replacement() {
    let page = |source: &str, text: &str, certain: bool| {
        let graph = crate::graph::from_value(serde_json::json!({
            "nodes": [
                {"id":"p", "type":source, "fields":{"text":text}},
                {"id":"g", "type":"game", "fields":{"game":"<saved>"}},
            ],
            "links":[{"from":{"node":"p","port":"text"},"to":{"node":"g","port":"game"}}],
        })).unwrap();
        let mut plan = Plan::unchecked(&graph);
        plan.certain[0] = certain;
        plan.known_game(1).map(Cow::into_owned)
    };
    assert_eq!(page("text", "data:text/html,new", true).as_deref(), Some("data:text/html,new"));
    assert_eq!(page("text", "   ", true).as_deref(), Some("<saved>"));
    assert_eq!(page("llm", "", true), None);
    assert_eq!(page("text", "data:text/html,new", false), None);
}
