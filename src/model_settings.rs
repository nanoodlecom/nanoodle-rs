//! The settings of paid steps that only some models take. A step keeps them
//! under one name (aspect, steps, fps, …). The catalog row of its model says
//! whether the model takes them, under which key and with which values, as in
//! the editor. Sound: `audio_params.rs`.

use crate::air::is_air_model;
use crate::model_rules::{lookup, lookup_start, SampleCount, ASPECT_RATIO_MODELS, EXTRA_IMAGE_SIZES, SAMPLE_COUNT_MODELS};
use crate::nodes::{model_of, trimmed};
use crate::own_mask::{own_mask, OwnMask};
use crate::source_shape::{digits, sides_of, source_shape, Shape};
use crate::step::Step;
use crate::unset::{is_unset, js_parse_float, js_space, js_trim};
use crate::values::{json_number, number, number_text, quoted_start, text_number, value_text, yes_no};
use crate::{ErrorCode, Node};
use serde_json::{json, Map, Value};

/// The request keys that a step's settings make, and a warning for every
/// chosen value that the model does not get.
pub(crate) struct Settings {
    model: String,
    keys: Map<String, Value>,
    warnings: Vec<String>,
    /// At least one choice was left out solely for want of a catalog row.
    needs_row: bool,
}

impl Settings {
    pub fn new(node: &Node) -> Self {
        Settings::of_model(model_of(node))
    }

    pub fn of_model(model: String) -> Self {
        Settings { model, keys: Map::new(), warnings: Vec::new(), needs_row: false }
    }

    pub fn put(&mut self, key: &str, value: impl Into<Value>) {
        self.keys.insert(key.into(), value.into());
    }

    /// What goes out under this key.
    pub fn sent(&self, key: &str) -> Option<&Value> {
        self.keys.get(key)
    }

    /// `used` goes out for the chosen value.
    pub fn choose(&mut self, field: &str, key: &str, chosen: &Value, used: Value) {
        if *chosen != used && !is_same(&value_text(chosen), &value_text(&used)) {
            self.replaced(field, chosen, Some(&value_text(&used)));
        }
        self.put(key, used);
    }

    /// The model uses another value. None is its own default, which the
    /// catalog does not name.
    pub fn replaced(&mut self, field: &str, chosen: &Value, used: Option<&str>) {
        let used = used.map_or_else(|| "its default".to_owned(), |used| Value::from(used).to_string());
        self.warnings.push(format!(
            "{field} {} is not offered by {}, so {used} is used. Change or clear the setting.{}",
            quoted_start(&value_text(chosen)), self.model, by_hand(field, chosen)
        ));
    }

    /// The setting only counts beside others, which are named here with their
    /// values.
    pub fn idle(&mut self, field: &str, beside: &[(String, Value)]) {
        let named: Vec<String> = beside.iter().map(|(key, value)| {
            let values = value.as_array().map_or(std::slice::from_ref(value), Vec::as_slice);
            format!("{key} {}", values.iter().map(value_text).collect::<Vec<_>>().join(" or "))
        }).collect();
        self.warnings.push(format!(
            "{field} was not sent, because {} takes it only with {}. Set that too, or clear {field}.", self.model, named.join(" and ")
        ));
    }

    /// Forget what was said about this setting. False when nothing was.
    pub fn takes_back(&mut self, field: &str) -> bool {
        let said = self.warnings.len();
        self.warnings.retain(|warning| warning.strip_prefix(field).is_none_or(|rest| !rest.starts_with(' ')));
        self.warnings.len() < said
    }

    /// Should the run look for a row before sending these settings?
    pub fn needs_row(&self) -> bool {
        self.needs_row
    }

    /// Nothing says that the model takes the setting.
    pub fn left_out(&mut self, field: &str, chosen: &Value) {
        self.needs_row = true;
        self.warnings.push(format!(
            "{field} was not sent, because nothing says that {} takes it. Pass a model catalog that has this model with --catalog.{}",
            self.model, by_hand(field, chosen)
        ));
    }

    /// Nobody chose this value.
    pub fn filled_in(&mut self, field: &str, value: &Value) {
        self.warnings.push(format!(
            "{field} {} was not sent, because the editor used to fill it in by itself. {} detects the language.{}",
            quoted_start(&value_text(value)), self.model, by_hand(field, value)
        ));
    }

    /// Values in modelOpts give way to what the step itself has put so far.
    fn overrule(&mut self, copies: &Map<String, Value>) {
        for (key, used) in &self.keys {
            let Some(copy) = copies.get(key).filter(|copy| !is_unset(Some(copy))) else { continue };
            let (copy, used) = (value_text(copy), value_text(used));
            if !is_same(&copy, &used) {
                self.warnings.push(format!(
                    "{key} {} in modelOpts gave way to {}, the step's own value. Remove it there, or change the step.",
                    quoted_start(&copy), Value::from(used)
                ));
            }
        }
    }

    /// The request keys so far.
    pub fn take_keys(&mut self) -> Map<String, Value> {
        std::mem::take(&mut self.keys)
    }

    /// The request keys. The step passes the warnings on.
    pub fn send(self, step: &Step) -> Map<String, Value> {
        self.warnings.into_iter().for_each(|warning| step.warn(ErrorCode::SettingDropped, warning));
        self.keys
    }
}

/// A step has no field that sends a language against the list.
fn by_hand(field: &str, value: &Value) -> String {
    if field != "language" {
        return String::new();
    }
    format!(" To ask for it all the same, put {{\"language\": {value}}} into extraJson.")
}

// ---- values that a row offers ----

/// What a row says the model takes. None when it says nothing about that.
pub(crate) fn supported(row: Option<&Value>) -> Option<&Value> {
    listing(row, "supported_parameters")
}

fn listing<'c>(row: Option<&'c Value>, key: &str) -> Option<&'c Value> {
    row?.get(key).filter(|listed| listed.is_object() || listed.is_array())
}

type Range = (f64, f64);

pub(crate) fn clamp(n: f64, (min, max): Range) -> f64 {
    n.max(min).min(max)
}

/// JavaScript's Math.round: halves go up.
pub(crate) fn round(n: f64) -> f64 {
    (n + 0.5).floor()
}

/// The range of a catalog entry that gives both ends.
pub(crate) fn range_of(listed: &Value) -> Option<Range> {
    Some((number(&listed["min"])?, number(&listed["max"])?)).filter(|(min, max)| min < max)
}

fn first_number(text: &str) -> Option<f64> {
    let first = text.find(|c: char| c.is_ascii_digit())?;
    let start = first - usize::from(text[..first].ends_with('-'));
    let mut end = first + digits(&text[first..]);
    if let Some(fraction) = text[end..].strip_prefix('.').map(digits).filter(|fraction| *fraction > 0) {
        end += 1 + fraction;
    }
    text[start..end].parse().ok()
}

/// The option closest in shape, else closest to the first number in the
/// text, else the first one.
fn closest<'o>(text: &str, options: &'o [String]) -> Option<&'o String> {
    fn nearest<'o, M: Copy>(text: &str, options: &'o [String], measure: fn(&str) -> Option<M>, distance: fn(M, M) -> f64) -> Option<&'o String> {
        let wanted = measure(text)?;
        let distances = options.iter().filter_map(|option| Some((option, distance(wanted, measure(option)?))));
        distances.reduce(|best, next| if next.1 < best.1 { next } else { best }).map(|(option, _)| option)
    }
    nearest(text, options, Shape::of, Shape::unlike).or_else(|| nearest(text, options, first_number, |a, b| (a - b).abs())).or(options.first())
}

/// The same text, or the same number ("3.0" is 3)?
pub(crate) fn is_same(value: &str, other: &str) -> bool {
    js_trim(value) == js_trim(other) || text_number(value).is_some_and(|value| text_number(other) == Some(value))
}

/// What goes out for a chosen value: itself when it is in the list, else the
/// default. When that is "auto", pixels of a listed shape keep their shape:
/// older pictures were saved with pixels.
pub(crate) fn from_list(value: &Value, options: &[String], default: Option<&str>) -> Value {
    let text = value_text(value);
    let text = js_trim(&text);
    if let Some(listed) = options.iter().find(|option| is_same(text, option)) {
        return if value.is_number() { value.clone() } else { json!(listed) };
    }
    let find = |fits: &dyn Fn(&str) -> bool| options.iter().find(|option| fits(option));
    let is_pixels = digits(text) > 0 && text[digits(text)..].trim_start_matches(js_space).starts_with(['x', '×', '*']);
    let ratio = |text: &str| Shape::of(text).map(|shape| shape.ratio);
    let same_shape = if default == Some("auto") && is_pixels { find(&|option| option.contains(':') && ratio(option) == ratio(text)) } else { None };
    json!(same_shape.or_else(|| find(&|option| Some(option) == default)).or_else(|| closest(text, options)))
}

/// The choices that a video parameter lists, in `options` or else in `enum`,
/// as value and label. Some are only there for some sizes.
pub(crate) fn choices_of(parameter: &Value, size: Option<&Value>) -> Vec<(String, String)> {
    let listed = ["options", "enum"].iter().filter_map(|key| parameter[*key].as_array()).find(|listed| !listed.is_empty());
    let is_there = |option: &&Value| option["showWhen"]["size"].as_array().is_none_or(|sizes| size.is_some_and(|size| sizes.contains(size)));
    let pair = |option: &'_ Value| -> Option<(String, String)> {
        let value = if option.is_object() { &option["value"] } else { option };
        let label = option.get("label").filter(|label| !label.is_null()).unwrap_or(value);
        (!value.is_null() && *value != "").then(|| (value_text(value), value_text(label)))
    };
    listed.into_iter().flatten().filter(is_there).filter_map(pair).collect()
}

fn listed_values(parameter: &Value, size: Option<&Value>) -> Vec<String> {
    choices_of(parameter, size).into_iter().map(|(value, _)| value).collect()
}

fn step_of(parameter: &Value) -> f64 {
    number(&parameter["step"]).filter(|step| *step > 0.0).unwrap_or(1.0)
}

/// Every value of a range that is short enough for a list, else none.
pub(crate) fn range_values(parameter: &Value) -> Vec<String> {
    /// More steps than this in a range are too many for a list.
    const LIST_STEPS: f64 = 120.0;
    let (min, max, step) = (number(&parameter["min"]), number(&parameter["max"]), step_of(parameter));
    let Some((min, max)) = min.zip(max).filter(|(min, max)| (max - min) / step <= LIST_STEPS) else { return Vec::new() };
    let places = (0..).map(|place| min + f64::from(place) * step).take_while(|n| *n <= max + 1e-9);
    places.map(|n| number_text(round(n * 1000.0) / 1000.0)).collect()
}

/// How a video parameter of the catalog is chosen.
struct Choice {
    default: Option<Value>,
    offered: Offered,
}

enum Offered {
    /// Nothing is listed, so any value is good as it was saved.
    Any,
    List(Vec<String>),
    /// Too many numbers for a list.
    Numbers { range: Range, step: f64, default: f64 },
}

impl Choice {
    /// `size` is the one that goes out: some values are only there for some.
    fn of(parameter: &Value, size: Option<&Value>) -> Choice {
        let default = Some(&parameter["default"]).filter(|default| !default.is_null());
        let mut listed = listed_values(parameter, size);
        if listed.is_empty() {
            let Some(range) = range_of(parameter) else { return Choice { default: default.cloned(), offered: Offered::Any } };
            listed = range_values(parameter);
            if listed.is_empty() {
                let step = step_of(parameter);
                let start = on_step(default.and_then(number).unwrap_or(range.0), range, step);
                return Choice { default: default.map(|_| json_number(start)), offered: Offered::Numbers { range, step, default: start } };
            }
        }
        Choice { default: default.map(|default| json!(value_text(default))), offered: Offered::List(listed) }
    }

    /// What goes out for a chosen value.
    fn fit(&self, value: &Value) -> Value {
        match &self.offered {
            Offered::Any => value.clone(),
            Offered::List(options) => from_list(value, options, self.default.as_ref().and_then(Value::as_str)),
            Offered::Numbers { range, step, default } => {
                json_number(js_parse_float(&value_text(value)).map_or(*default, |n| on_step(n, *range, *step)))
            }
        }
    }
}

/// The nearest step of the range, with as many decimals as a step has.
fn on_step(n: f64, range: Range, step: f64) -> f64 {
    let decimals = number_text(step).split_once('.').map_or(0, |(_, decimals)| decimals.len());
    let nearest = clamp(range.0 + round((clamp(n, range) - range.0) / step) * step, range);
    format!("{nearest:.decimals$}").parse().unwrap_or(nearest)
}

// ---- chat ----

/// Only a declared range shared by automatic routes applies to the model.
/// A missing end inherits the usual bound, but an invalid one voids the range.
pub(crate) fn temperature_range(row: Option<&Value>) -> Option<Range> {
    let sampling = &row?["sampling_parameters"];
    if sampling["status"] != "declared" || sampling["scope"] != "automatic_routes" {
        return None;
    }
    let keys = sampling["supported_parameters"].as_array()?;
    if !keys.iter().all(Value::is_string) || !keys.iter().any(|key| key == "temperature") {
        return None;
    }
    let limits = sampling["constraints"]["temperature"].as_object()?;
    if !limits.contains_key("minimum") && !limits.contains_key("maximum") {
        return None;
    }
    let min = limits.get("minimum").map_or(Some(0.0), Value::as_f64)?;
    let max = limits.get("maximum").map_or(Some(2.0), Value::as_f64)?;
    (0.0 <= min && min <= max && max <= 2.0).then_some((min, max))
}

/// Can the model think? One that says nothing about it may.
pub(crate) fn reasons(row: Option<&Value>) -> bool {
    listing(row, "capabilities").is_none_or(|can| can.get("reasoning").is_some_and(is_yes))
}

/// What to say when the model of this row does not offer the step's effort,
/// and so gets none.
pub(crate) fn refused_effort(node: &Node, row: &Value) -> Option<String> {
    let mut out = chat_settings(node, Some(row));
    out.warnings.pop()?;
    out.replaced("reasoningEffort", &trimmed(node, "reasoningEffort").into(), None);
    out.warnings.pop()
}

/// For an LLM step. A blank effort is left to the provider.
pub(crate) fn chat_settings(node: &Node, row: Option<&Value>) -> Settings {
    let mut out = Settings::new(node);
    let effort = trimmed(node, "reasoningEffort");
    if !effort.is_empty() && effort != "default" && reasons(row) {
        let listed = row.and_then(|row| row["reasoning_efforts"].as_array()).filter(|listed| !listed.is_empty());
        let efforts: Vec<String> = listed.map_or_else(|| vec![effort.clone()], |listed| listed.iter().map(value_text).collect());
        let own = row.and_then(|row| row["reasoning"]["default_effort"].as_str());
        let default = [own, Some("medium")].into_iter().flatten().find(|default| efforts.iter().any(|effort| effort == default));
        // A first "none" would switch the thinking off.
        let default = default.or(efforts.first().map(String::as_str).filter(|first| *first != "none"));
        let used = efforts.iter().find(|listed| is_same(&effort, listed)).map(String::as_str).or(default);
        if used != Some(&effort) {
            out.replaced("reasoningEffort", &effort.as_str().into(), used);
        }
        used.into_iter().for_each(|used| out.put("reasoning_effort", used));
    }
    out
}

/// Does the row list this at all? It may say true, or how the thing is set.
fn is_yes(listed: &Value) -> bool {
    !matches!(listed, Value::Null | Value::Bool(false))
}

// ---- pictures ----

/// The texts of a list in the catalog, without empty ones.
fn texts(list: Option<&Value>) -> Vec<String> {
    let list = list.and_then(Value::as_array).into_iter().flatten();
    list.filter(|text| !is_unset(Some(text))).filter_map(Value::as_str).map(str::to_owned).collect()
}

fn own_mask_of(node: &Node) -> Option<OwnMask> {
    own_mask(&model_of(node)).filter(|_| node.ty == "inpaint")
}

/// What a picture model lists: its sizes, and the shapes that it takes as
/// `aspect_ratio` beside them. A list that only repeats the sizes is none:
/// then the size carries the shape.
pub(crate) fn image_lists(node: &Node, row: Option<&Value>) -> (Vec<String>, Option<Vec<String>>) {
    if own_mask_of(node).is_some() {
        return (vec!["auto".into()], None);
    }
    let listed = |key: &str| texts(supported(row).and_then(|supported| supported.get(key)));
    let (mut sizes, shapes) = (listed("resolutions"), listed("aspect_ratio"));
    let shapes = Some(shapes).filter(|shapes| shapes.len() > 1 && shapes.iter().any(|shape| !sizes.contains(shape)));
    if !sizes.is_empty() {
        sizes.extend(lookup(EXTRA_IMAGE_SIZES, &model_of(node)).unwrap_or_default().iter().map(|&size| size.to_owned()));
    }
    (sizes, shapes)
}

/// The field of a picture step that holds the shape for the model of this
/// row.
pub(crate) fn shape_field(node: &Node, row: &Value) -> &'static str {
    if image_lists(node, Some(row)).1.is_some() { "aspect" } else { "size" }
}

/// For a picture step. A size always goes out. `taken` are the keys that go
/// out already: those of modelOpts, of a LoRA and of an AIR model. `source`
/// tells how large the first picture of an edit is.
pub(crate) fn image_settings(node: &Node, row: Option<&Value>, taken: &Map<String, Value>, source: impl FnOnce() -> Option<(u32, u32)>) -> Settings {
    let mut out = Settings::new(node);
    let supported = supported(row);
    let row_lists = |key: &str| supported.and_then(|supported| supported.get(key));
    let chosen = |field: &str| node.fields.get(field).filter(|value| !is_unset(Some(value)));
    let model = model_of(node);
    let ((sizes, shapes), mask) = (image_lists(node, row), own_mask_of(node));

    const USUAL: &str = "1024x1024";
    let mut size = match (chosen("size"), sizes.first()) {
        (Some(size), Some(first)) => from_list(size, &sizes, Some(first)),
        (Some(size), None) => size.clone(),
        (None, Some(first)) if !sizes.iter().any(|size| size == USUAL) => json!(first),
        (None, _) => json!(USUAL),
    };
    let aspect = chosen("aspect").map(|aspect| json!(value_text(aspect)));
    let copied = !is_unset(taken.get("aspect_ratio"));
    let own_shape = lookup(ASPECT_RATIO_MODELS, &model).filter(|_| supported.is_none());
    // Older graphs keep their shape among the settings.
    let old_shape = |shapes: &'_ [String]| shapes.iter().position(|shape| taken.get("aspect_ratio").is_some_and(|old| old == shape)).unwrap_or(0);
    let mut shape = match (&aspect, &shapes, own_shape) {
        (None, ..) if copied => None,
        (Some(aspect), Some(shapes), _) => Some(from_list(aspect, shapes, Some(&shapes[old_shape(shapes)]))),
        (None, Some(shapes), _) => Some(json!(shapes[0])),
        (Some(aspect), None, Some(_)) => Some(aspect.clone()),
        (None, None, Some(shape)) => Some(json!(shape)),
        _ => None,
    };

    // The shape of the picture takes the place of a chosen one.
    let (mut chosen_size, mut chosen_aspect) = (chosen("size"), aspect.as_ref());
    let follows = node.fields.get("matchSource") == Some(&Value::Bool(true)) && node.ty != "image";
    if follows {
        let (listed, now) = match &shapes {
            Some(shapes) => (shapes, shape.as_ref().or(taken.get("aspect_ratio"))),
            None => (&sizes, Some(&size)),
        };
        if let Some(found) = source_shape(listed, now.map(value_text).as_deref(), source) {
            if shapes.is_some() {
                (shape, chosen_aspect) = (Some(found.into()), None);
            } else {
                (size, chosen_size) = (found.into(), None);
            }
        }
    }
    match chosen_size {
        Some(chosen) => out.choose("size", "size", chosen, size),
        None => out.put("size", size),
    }
    match (chosen_aspect, shape) {
        (Some(chosen), Some(shape)) => out.choose("aspect", "aspect_ratio", chosen, shape),
        (None, Some(shape)) => out.put("aspect_ratio", shape),
        (Some(chosen), None) if supported.is_none() && !copied && mask.is_none() => out.left_out("aspect", chosen),
        _ => {}
    }
    if follows && supported.is_none() && mask.is_none() {
        out.left_out("matchSource", &Value::Bool(true));
    }
    out.overrule(taken);
    if let Some(mask) = mask {
        let mut options = taken.clone();
        options.extend(chosen("aspect").map(|aspect| ("aspect_ratio".to_owned(), aspect.clone())));
        mask.lost(&options).into_iter().for_each(|(key, value, used)| out.replaced(key, value, used));
    }

    // What goes out for a chosen value when the row lists its key like this.
    type Offer = fn(&Value, &Value) -> Option<Value>;
    let mut knob = |field: &str, key: &str, chosen: Option<Value>, offer: Offer| {
        let Some(chosen) = chosen.filter(|_| !taken.contains_key(key)) else { return };
        if let Some(used) = row_lists(key).and_then(|listed| offer(listed, &chosen)) {
            out.choose(field, key, &chosen, used);
        } else if supported.is_none() && !(field == "negativePrompt" && is_air_model(&model)) {
            // An AIR model of the FLUX family has no use for a negative
            // prompt (air.rs).
            out.left_out(field, &chosen);
        }
    };
    let number_of = |field: &str| node.fields.get(field).and_then(number).map(json_number);
    let negative = Some(trimmed(node, "negativePrompt")).filter(|text| !text.is_empty()).map(Value::from);
    let expansion = node.fields.get("promptExpansion").and_then(yes_no).map(Value::from);
    knob("negativePrompt", "negative_prompt", negative, |listed, text| (*listed == true).then(|| text.clone()));
    knob("steps", "num_inference_steps", number_of("steps"), |listed, steps| Some(json_number(round(within(listed, steps)?))));
    knob("guidance", "guidance_scale", number_of("guidance"), |listed, guidance| Some(json_number(within(listed, guidance)?)));
    knob("promptExpansion", "enable_prompt_expansion", expansion, |listed, wanted| (*listed == true || listed.is_object()).then(|| wanted.clone()));
    out
}

/// A number held to the range of a catalog entry, if that has one.
fn within(listed: &Value, value: &Value) -> Option<f64> {
    Some(clamp(number(value)?, range_of(listed)?))
}

// ---- video ----

/// Field, and the keys that catalogs use for it.
const VIDEO_KEYS: [(&str, &[&str]); 4] = [
    ("resolution", &["resolution"]),
    ("aspect", &["aspect_ratio", "orientation", "resolution_ratio"]),
    ("duration", &["duration", "seconds"]),
    ("fps", &["fps", "frames_per_second"]),
];

/// A size in parts: `1080p_9:16`, `720*1280` or `portrait`.
struct Size<'t> {
    /// `1080p`, or nothing.
    tier: &'t str,
    /// Width times height. 0 where no pixels are named.
    area: f64,
    shape: Option<f64>,
}

impl<'t> Size<'t> {
    fn of(text: &'t str) -> Self {
        const NAMED: &[(&str, &str)] = &[("landscape", "16:9"), ("portrait", "9:16"), ("square", "1:1")];
        let text = js_trim(text);
        let tier = digits(text);
        let (tier, rest) = text.split_at(if tier > 0 && text[tier..].starts_with('p') { tier + 1 } else { 0 });
        let rest = rest.strip_prefix('_').unwrap_or(rest);
        let sides = sides_of(lookup(NAMED, &rest.to_lowercase()).unwrap_or(rest));
        let area = sides.filter(|(_, bare)| !bare).map_or(0.0, |((width, height), _)| width * height);
        Size { tier, area, shape: sides.map(|((width, height), _)| width / height) }
    }
}

/// The listed size with the shape of `value`, a size or an aspect, that is
/// otherwise as large as the default.
fn size_in_shape<'o>(value: &str, sizes: &'o [String], default: &str) -> Option<&'o String> {
    let (shape, like) = (Size::of(value).shape?, Size::of(default));
    sizes.iter().find(|size| {
        let size = Size::of(size);
        size.shape == Some(shape) && size.tier == like.tier && size.area == like.area
    })
}

/// For a video step: tvideo, ivideo, vedit or lipsync. `copies` are its
/// modelOpts, with the job that its wires ask for (`video_reference.rs`).
pub(crate) fn video_settings(node: &Node, row: Option<&Value>, copies: &Map<String, Value>) -> Settings {
    let mut out = Settings::new(node);
    let supported = supported(row);
    let copy = |key: &str| copies.get(key);
    let parameter = |key: &str| supported?.get("parameters")?.get(key).filter(|listed| is_yes(listed));
    let chosen = |field: &str| node.fields.get(field).filter(|value| !is_unset(Some(value)));
    // One list of sizes can hold the shape, and the resolution too. It takes
    // the place of an aspect.
    let sizes = parameter("size").map(|listed| listed_values(listed, None)).unwrap_or_default();
    match (sizes.first(), chosen("size"), chosen("aspect")) {
        (Some(first), size, aspect) => {
            let default = parameter("size").map(|listed| &listed["default"]).filter(|default| !default.is_null()).map_or_else(|| first.clone(), value_text);
            if let Some(value) = size.or(aspect) {
                let text = value_text(value);
                let same = sizes.iter().find(|size| is_same(&text, size)).or_else(|| size_in_shape(&text, &sizes, &default));
                let used = json!(same.unwrap_or(&default));
                if size.is_some() {
                    out.choose("size", "size", value, used);
                } else {
                    if same.is_none() {
                        out.replaced("aspect", value, Some(&default));
                    }
                    out.put("size", used);
                }
            } else if is_unset(copy("size")) {
                out.put("size", default);
            }
        }
        (None, Some(size), _) if supported.is_none() && copy("size").is_none() => out.left_out("size", size),
        _ => {}
    }
    let size = out.keys.get("size").or(copy("size")).cloned();
    // Text→Video and Image→Video always have a length, and an aspect when no
    // row says anything. Those go out unlisted too.
    let makes_clip = matches!(node.ty.as_str(), "tvideo" | "ivideo");
    for (field, keys) in VIDEO_KEYS {
        let always = matches!(field, "aspect" | "duration");
        let chosen = chosen(field);
        let listed = keys.iter().find_map(|key| Some((*key, Choice::of(parameter(key)?, size.as_ref()))));
        match (chosen, listed) {
            (Some(value), Some((key, choice))) => out.choose(field, key, value, choice.fit(value)),
            (None, Some((key, choice))) => {
                if let Some(default) = choice.default.filter(|default| !is_unset(Some(default)) && (always || is_unset(copy(key)))) {
                    out.put(key, default);
                }
            }
            (Some(value), None) if makes_clip && (field == "duration" || field == "aspect" && supported.is_none()) => out.put(keys[0], value.clone()),
            (Some(value), None) if supported.is_none() && !keys.iter().any(|key| copy(key).is_some()) => out.left_out(field, value),
            _ => {}
        }
    }
    let samples = samples_of(node, row);
    if let Some(count) = samples.count.or(samples.default.filter(|_| is_unset(copy(&samples.key)))) {
        out.put(&samples.key, json_number(count));
    }
    if samples.count.is_some() || copy(&samples.key).is_none() {
        samples.note(&mut out);
    }
    out.overrule(copies);
    out
}

// ---- video and music ----

/// How many samples a step asks for. Each one is billed.
pub(crate) struct Samples {
    /// The request key and the field in the graph.
    pub key: String,
    pub default: Option<f64>,
    /// What goes out for the chosen number.
    pub count: Option<f64>,
    chosen: Option<f64>,
}

impl Samples {
    pub fn note(&self, out: &mut Settings) {
        match (self.chosen, self.count) {
            (Some(chosen), Some(count)) if chosen != count => out.replaced(&self.key, &json_number(chosen), Some(&number_text(count))),
            (Some(chosen), None) => out.left_out(&self.key, &json_number(chosen)),
            _ => {}
        }
    }
}

pub(crate) fn samples_of(node: &Node, row: Option<&Value>) -> Samples {
    let is_known = supported(row).is_some() || listing(row, "pricing").is_some();
    let rule = sample_rule(node, row);
    let key = rule.map_or("num_samples", |rule| rule.key);
    let chosen = node.fields.get(key).filter(|count| !is_unset(Some(count)) && (rule.is_some() || !is_known)).and_then(number);
    let count = chosen.zip(rule).map(|(chosen, rule)| clamp(round(chosen), (rule.min, rule.max)));
    Samples { key: key.to_owned(), default: rule.and_then(|rule| rule.default), count, chosen }
}

/// How the number of samples is set. None when the model has no such
/// setting, or nothing says.
pub(crate) fn sample_rule<'c>(node: &Node, row: Option<&'c Value>) -> Option<SampleCount<'c>> {
    let (supported, pricing) = (supported(row), listing(row, "pricing"));
    if supported.is_none() && pricing.is_none() {
        return lookup_start(SAMPLE_COUNT_MODELS, &model_of(node));
    }
    let pricing = pricing?;
    let key = pricing["multiplier_parameter"].as_str().filter(|key| !key.is_empty())?;
    let parameter = supported.and_then(|supported| supported.get("parameters")?.get(key));
    let read = |name: &str| {
        let priced = pricing.get(format!("multiplier_{name}")).filter(|value| !value.is_null());
        priced.or_else(|| parameter?.get(name)).and_then(number)
    };
    let min = read("min").unwrap_or(1.0).max(1.0);
    Some(SampleCount { key, min, max: read("max").unwrap_or(f64::INFINITY).max(min), default: read("default") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temperature_limits_must_be_numeric_and_cover_automatic_routes() {
        let mut row = json!({ "sampling_parameters": {
            "status": "declared", "scope": "automatic_routes", "supported_parameters": ["top_p", "temperature"],
            "providers": [{ "constraints": { "temperature": { "minimum": 1 } } }]
        }});
        assert_eq!(temperature_range(Some(&row)), None);
        for (limits, expected) in [
            (json!({ "minimum": 0.25 }), Some((0.25, 2.0))),
            (json!({ "maximum": 0 }), Some((0.0, 0.0))),
            (json!({ "minimum": 2, "maximum": 2 }), Some((2.0, 2.0))),
            (json!({ "minimum": 1.5, "maximum": 1 }), None),
            (json!({}), None),
        ] {
            row["sampling_parameters"]["constraints"]["temperature"] = limits;
            assert_eq!(temperature_range(Some(&row)), expected, "{row}");
        }
        for bad in [Value::Null, json!(false), json!("0.5"), json!([1]), json!({}), json!(-0.1), json!(2.01)] {
            for limits in [json!({ "minimum": bad, "maximum": 1 }), json!({ "minimum": 1, "maximum": bad })] {
                row["sampling_parameters"]["constraints"]["temperature"] = limits;
                assert_eq!(temperature_range(Some(&row)), None, "{row}");
            }
        }
        row["sampling_parameters"]["constraints"]["temperature"] = json!({ "maximum": 1 });
        for keys in [json!("temperature"), json!(["top_p"]), json!(["temperature", null])] {
            row["sampling_parameters"]["supported_parameters"] = keys;
            assert_eq!(temperature_range(Some(&row)), None, "{row}");
        }
    }

    #[track_caller]
    fn check(parameter: Value, cases: &[(Value, Value)]) {
        let choice = Choice::of(&parameter, None);
        for (chosen, used) in cases {
            assert_eq!(choice.fit(chosen), *used, "{chosen} of {parameter}");
        }
    }

    /// The values are those of nanoodle-js.
    #[test]
    fn a_value_that_is_not_offered_gives_way_to_one_that_is() {
        let number = [(json!("2.1"), json!(2)), (json!("2.13"), json!(2.25)), (json!("1000"), json!(100)), (json!("abc"), json!(5)), (json!(7), json!(7))];
        check(json!({"min": 0, "max": 100, "step": 0.25, "default": 5}), &number);
        let closest = [(json!("6"), json!("5")), (json!("7.6"), json!("10")), (json!("abc"), json!("5")), (json!(10), json!(10)), (json!("10.0"), json!("10"))];
        check(json!({"options": ["5", "10"], "default": "7"}), &closest);
        check(json!({"options": ["1:1", "2:3", "3:2", "16:9"]}), &[
            (json!("1920x1080"), json!("16:9")), (json!("Portrait"), json!("2:3")), (json!("1024 × 1500"), json!("2:3")), (json!("1:0"), json!("1:1")),
        ]);
        check(json!({"options": ["auto", "16:9", "2:3"], "default": "auto"}), &[
            (json!("1024×1536"), json!("2:3")), (json!("1000x1"), json!("auto")), (json!("4:6"), json!("auto")), (json!("1080p"), json!("auto")),
        ]);
        check(json!({}), &[(json!("9999p"), json!("9999p"))]);
    }

    #[test]
    fn a_value_that_goes_out_as_chosen_gives_no_warning() {
        let mut settings = Settings::of_model("m".into());
        settings.choose("size", "size", &json!(" 4K "), json!(" 4K "));
        settings.choose("aspect", "aspect_ratio", &json!(" 3:2"), json!("3:2"));
        assert!(settings.warnings.is_empty(), "{:?}", settings.warnings);
    }
}
