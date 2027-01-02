//! What a step can take on a wire into a setting: the choices and ranges of
//! the controls that the editor shows for its model, read from the catalog
//! row. `wired_settings.rs` fits the text of a wire to them.

use crate::audio_params::{listed_formats, speed_range, track_modes, words};
use crate::image_options::{row_options, Declared};
use crate::lora::has_lora;
use crate::model_lists::list_of;
use crate::model_rules::{ignores_temperature, makes_sound_effects};
use crate::model_settings::{choices_of, image_lists, image_settings, range_of, range_values, sample_rule, supported, temperature_range, video_settings, Settings};
use crate::nodes::model_of;
use crate::source_shape::source_choice;
use crate::unset::js_space;
use crate::values::{has_word, number, truthy, value_text};
use crate::video::{model_opts, parameters};
use crate::video_jobs::{is_set, is_shown, job_row};
use crate::video_reference::VideoModel;
use crate::{cat_item, Node};
use serde_json::{Map, Value};

/// A choice of a setting: its value and what the editor calls it.
pub(crate) type Choice = (String, String);

/// The sizes offered for a picture model that lists none. Such a model gets
/// any other size as well.
const PICTURE_SIZES: [(&str, &str); 4] = [("1024x1024", "square"), ("1024x1536", "portrait"), ("1536x1024", "landscape"), ("auto", "auto")];
/// The same for a Text to video or Image to video model with a shape or a
/// length that its row does not describe.
const CLIP_SHAPES: [&str; 3] = ["16:9", "9:16", "1:1"];
const CLIP_LENGTHS: [&str; 2] = ["5", "10"];
const SOUND_TYPES: [&str; 6] = ["mp3", "opus", "aac", "flac", "wav", "pcm"];
/// More samples than this are no list of choices.
const MOST_SAMPLES: f64 = 16.0;

/// One setting, and what a wire can put into it: a choice, a number, or on
/// and off. One can change which choices another has.
#[derive(Default)]
pub(crate) struct Control<'c> {
    pub port: String,
    pub label: String,
    /// None for a number and for a switch.
    pub options: Option<Vec<Choice>>,
    /// On or off.
    pub is_switch: bool,
    pub min: Option<f64>,
    pub max: Option<f64>,
    /// A whole number.
    pub int: bool,
    /// A length.
    pub time: bool,
    /// "30%" is the number 30.
    pub percent: bool,
    /// The choices are numbers in the request.
    pub numeric: bool,
    /// What goes out for the value in the fields.
    pub saved: String,
    /// An edit can take the shape of its picture: the choice that says so, or
    /// an empty text.
    pub from_picture: Option<String>,
    /// Which other texts will do.
    pub also: Option<Box<dyn Fn(&str) -> bool + 'c>>,
    /// The model leaves no choice.
    pub locked: bool,
}

fn control<'c>(port: &str, label: &str) -> Control<'c> {
    Control { port: port.to_owned(), label: label.to_owned(), ..Control::default() }
}

fn choices<T: AsRef<str>>(values: impl IntoIterator<Item = T>) -> Option<Vec<Choice>> {
    Some(values.into_iter().map(|value| (value.as_ref().to_owned(), value.as_ref().to_owned())).collect())
}

fn up_to(min: f64, max: f64) -> Option<Vec<Choice>> {
    choices((0..).map(|place| min + f64::from(place)).take_while(|n| *n <= max).map(|n| value_text(&n.into())))
}

fn seconds<T: AsRef<str>>(values: impl IntoIterator<Item = T>) -> Option<Vec<Choice>> {
    Some(values.into_iter().map(|value| (value.as_ref().to_owned(), format!("{} sec", value.as_ref()))).collect())
}

fn sent(settings: &Settings, key: &str) -> String {
    settings.sent(key).map(value_text).unwrap_or_default()
}

/// The options that a model describes, each by its key.
enum Options<'c> {
    Picture { declared: Vec<(String, Declared)>, multiplier: &'c Value },
    Video(VideoModel<'c>),
}

/// What the model of a step takes.
pub(crate) struct SettingKit<'c> {
    ty: &'c str,
    model: String,
    /// None for the steps that cut a clip or a sound or change the size of a
    /// picture, and for a chat model that no list has.
    row: Option<&'c Value>,
    /// The list that the row is from.
    rows: &'c [Value],
    /// None for a step without ports for options.
    options: Option<Options<'c>>,
}

impl<'c> SettingKit<'c> {
    /// For a step of this type with this model. None when no list has the
    /// model, so that no text can be read.
    pub fn new(ty: &'c str, model: &str, catalog: Option<&'c Value>) -> Option<Self> {
        let own = |row| Some(SettingKit { ty, model: model.to_owned(), row, rows: &[], options: None });
        let Some(kind) = list_of(ty) else { return own(None) };
        if ty == "transcribe" && model == crate::long_recording::QWEN_ASR {
            return own(None);
        }
        if ty == "llm" {
            return own(catalog.and_then(|catalog| cat_item(catalog, kind, model)));
        }
        let catalog = catalog?;
        let row = cat_item(catalog, kind, model)?;
        let options = match kind {
            "image" => Some(Options::Picture { declared: row_options(row), multiplier: &row["pricing"]["multiplier_parameter"] }),
            "video" => Some(Options::Video(VideoModel::new(ty, Some(catalog), row["id"].as_str().unwrap_or_default()))),
            _ => None,
        };
        Some(SettingKit { ty, model: model.to_owned(), row: Some(row), rows: catalog[kind].as_array().map_or(&[], Vec::as_slice), options })
    }

    /// The plain settings that the model has, for a step with these fields.
    pub fn settings(&self, node: &Node) -> Vec<Control<'c>> {
        if node.ty == "transcribe" && self.model == crate::long_recording::QWEN_ASR {
            return vec![Control { options: choices(["auto"]), ..control("language", "language") }];
        }
        if node.ty == "llm" {
            return chat_settings(&self.model, self.row);
        }
        let Some(row) = self.row else { return local_settings(&node.ty) };
        match &self.options {
            Some(Options::Picture { .. }) => picture_settings(node, row),
            Some(Options::Video(_)) => clip_settings(node, row),
            None => sound_settings(node, row, self.rows),
        }
    }

    /// The model describes this option.
    pub fn has(&self, key: &str) -> bool {
        match &self.options {
            Some(Options::Picture { declared, .. }) => declared.iter().any(|(name, _)| name == key),
            Some(Options::Video(model)) => model.parameter(key).is_some(),
            None => false,
        }
    }

    /// Can a wire fill this option, or does the model lack one that others of
    /// the list have? Such a wire is left out of the run, so that changing the
    /// model does not break it.
    pub fn allows(&self, key: &str) -> bool {
        if self.has(key) {
            return self.option(key).is_some();
        }
        self.rows.iter().any(|row| match &self.options {
            Some(Options::Video(_)) => parameters(row).get(key).is_some(),
            _ => row_options(row).iter().any(|(name, _)| name == key),
        })
    }

    /// What the editor calls the option.
    pub fn label(&self, key: &str) -> String {
        match &self.options {
            Some(Options::Picture { declared, .. }) => {
                declared.iter().find(|(name, _)| name == key).map_or_else(|| key.to_owned(), |(_, option)| option.label.clone())
            }
            Some(Options::Video(model)) => {
                model.parameter(key).map(|option| value_text(&option["label"])).filter(|label| !label.is_empty()).unwrap_or_else(|| key.to_owned())
            }
            _ => key.to_owned(),
        }
    }

    /// What a wire can put into an option of the model: its choices, a
    /// number, or on and off. None for a set, a free text, and for one that
    /// has a port of its own or follows from what is wired in.
    pub fn option(&self, key: &str) -> Option<Control<'c>> {
        const OWN: [&str; 11] = [
            "task", "duration", "seconds", "aspect_ratio", "resolution", "resolution_ratio", "size", "orientation", "fps", "frames_per_second",
            "num_frames",
        ];
        // In the table of picture settings, such a name is something else.
        let is_more = matches!(&self.options, Some(Options::Picture { declared, .. }) if declared.iter().any(|(name, option)| name == key && option.more));
        if !is_more && (OWN.contains(&key) || key == "lora" || key.starts_with("lora_")) {
            return None;
        }
        let found = control(&format!("modelOpts.{key}"), &self.label(key));
        match self.options.as_ref()? {
            Options::Picture { declared, multiplier } => {
                let (_, option) = declared.iter().find(|(name, option)| name == key && !option.hidden && *multiplier != key)?;
                match (&option.values, option.range) {
                    (Some(values), _) => Some(values.iter().filter(|value| !value.is_empty())).map(choices).map(|options| Control { options, numeric: option.numeric, ..found }),
                    (None, Some((min, max))) => Some(Control { min: Some(min), max: Some(max), int: option.int, ..found }),
                    (None, None) => option.is_switch.then_some(Control { is_switch: true, ..found }),
                }
            }
            Options::Video(model) => {
                let option = model.parameter(key).filter(|_| *model.stated("/pricing/multiplier_parameter") != key)?;
                if !matches!(option["hidden"], Value::Null | Value::Bool(false)) || model.job(&Map::new(), false).is_some_and(|job| job.key == key) {
                    return None;
                }
                match option["type"].as_str()? {
                    ty @ ("number" | "integer") => Some(Control { min: number(&option["min"]), max: number(&option["max"]), int: ty == "integer", ..found }),
                    "switch" | "boolean" => Some(Control { is_switch: true, ..found }),
                    "select" | "string" | "text" => Some(choices_of(option, None)).filter(|listed| !listed.is_empty()).map(|listed| Control { options: Some(listed), ..found }),
                    _ => None,
                }
            }
        }
    }

    /// Can this step use the option?
    pub fn suits_step(&self, key: &str) -> bool {
        match &self.options {
            Some(Options::Picture { declared, .. }) => declared.iter().any(|(name, option)| name == key && option.suits_step(self.ty)),
            _ => true,
        }
    }

    /// Does the option need another choice?
    pub fn is_conditional(&self, key: &str) -> bool {
        match &self.options {
            Some(Options::Picture { declared, .. }) => declared.iter().any(|(name, option)| name == key && !option.only.is_empty()),
            Some(Options::Video(model)) => model.parameter(key).is_some_and(|option| option["showWhen"].is_object()),
            None => false,
        }
    }

    /// Are the other choices of the step such that the option counts?
    pub fn applies(&self, node: &Node, key: &str) -> bool {
        match &self.options {
            Some(Options::Picture { declared, .. }) => {
                let find = |key: &str| declared.iter().find(|(name, _)| name == key).map(|(_, option)| option);
                let options = model_opts(node);
                let is_chosen = |(on, allowed): &(String, Vec<Value>)| {
                    let chosen = options.get(on).filter(|value| is_set(value)).map(value_text);
                    let size = || (on == "size" && !options.contains_key(on)).then(|| sent(&image_settings(node, self.row, &options, || None), "size"));
                    let usual = || find(on).and_then(|option| {
                        let first = || option.values.as_ref().and_then(|values| values.first().cloned());
                        option.default.as_ref().map(value_text).or_else(first).or_else(|| option.is_switch.then(|| "false".into()))
                    });
                    chosen.or_else(size).or_else(usual).is_none_or(|now| allowed.iter().any(|value| value_text(value) == now))
                };
                find(key).is_none_or(|option| option.only.iter().all(is_chosen))
            }
            Some(Options::Video(_)) => self.row.is_none_or(|row| is_shown(row, &model_opts(node), key)),
            None => true,
        }
    }
}

/// The settings of the steps without a model.
fn local_settings<'c>(ty: &str) -> Vec<Control<'c>> {
    let side = |port, label| Control { min: Some(1.0), int: true, ..control(port, label) };
    let piece = |port, label| Control { min: Some(0.0), time: true, ..control(port, label) };
    let share = |port, label, min, max| Control { min: Some(min), max: Some(max), percent: true, ..control(port, label) };
    let spot = [share("x", "Left to right (%)", 0.0, 100.0), share("y", "Top to bottom (%)", 0.0, 100.0)];
    match ty {
        "resize" => vec![side("width", "width (px)"), side("height", "height (px)")],
        "overlayvideo" => [share("scale", "Size (%)", 1.0, 400.0)].into_iter().chain(spot).chain([piece("start", "Start (s)")]).collect(),
        "lettering" | "vlettering" => spot.into(),
        _ => vec![piece("start", "start (sec)"), piece("length", "length (sec)")],
    }
}

/// A chat model has these with or without a list that knows it.
fn chat_settings<'c>(model: &str, row: Option<&Value>) -> Vec<Control<'c>> {
    let mut out = Vec::new();
    if !ignores_temperature(model) {
        let (min, max) = temperature_range(row).unwrap_or((0.0, 2.0));
        out.push(Control { min: Some(min), max: Some(max), ..control("temperature", "temperature") });
    }
    let capabilities = row.and_then(|row| truthy(row.get("capabilities")));
    if capabilities.is_none_or(|listed| truthy(listed.get("reasoning")).is_some()) {
        out.push(Control { is_switch: true, ..control("showThinking", "show thinking") });
    }
    out
}

fn picture_settings<'c>(node: &Node, row: &Value) -> Vec<Control<'c>> {
    let (sizes, shapes) = image_lists(node, Some(row));
    let settings = image_settings(node, Some(row), &model_opts(node), || None);
    let mut size = Control { saved: sent(&settings, "size"), ..control("size", "size") };
    if sizes.is_empty() {
        size.options = Some(PICTURE_SIZES.map(|(value, label)| (value.to_owned(), label.to_owned())).to_vec());
        size.also = Some(Box::new(|_| true));
    } else {
        size.options = choices(&sizes);
    }
    let mut out = vec![size];
    if let Some(shapes) = &shapes {
        out.push(Control { options: choices(shapes), saved: sent(&settings, "aspect_ratio"), ..control("aspect", "aspect") });
    }
    if let Some(shape) = out.last_mut().filter(|_| node.ty != "image" && !sizes.is_empty()) {
        shape.from_picture = source_choice(shapes.as_ref().unwrap_or(&sizes)).map(str::to_owned);
    }
    let count = |key: &str| supported(Some(row)).and_then(|supported| supported.get(key)).and_then(Value::as_f64).filter(|count| *count > 1.0);
    let converts = || node.ty != "image" && model_opts(node).get("vector_operation").is_some_and(|operation| operation == "convert");
    if let Some(fixed) = count("fixed_image_count") {
        out.push(Control { options: up_to(fixed, fixed), locked: true, ..control("variations", "variations") });
    } else if let Some(most) = count("max_output_images").filter(|_| !converts()) {
        out.push(Control { options: up_to(1.0, most), ..control("variations", "variations") });
    }
    out.push(Control { int: true, ..control("seed", "Seed") });
    out
}

/// `row` is the one of the model. A job can have fewer settings.
fn clip_settings<'c>(node: &Node, row: &Value) -> Vec<Control<'c>> {
    let options = model_opts(node);
    let job = job_row(&node.ty, row, &options);
    let settings = video_settings(node, Some(&job), &options);
    let makes_clip = matches!(node.ty.as_str(), "tvideo" | "ivideo");
    let parameter = |key: &str| parameters(&job).get(key).filter(|listed| !matches!(listed, Value::Null | Value::Bool(false)));
    let listed = |key: &str| parameter(key).map(|listed| choices_of(listed, None)).unwrap_or_default();
    let mut out = Vec::new();
    let mut add = |port: &str, label: &str, key: &str, takes: Control<'c>| {
        out.push(Control { port: port.to_owned(), label: label.to_owned(), saved: sent(&settings, key), ..takes });
    };
    let of = |options: Vec<Choice>| Control { options: Some(options), ..Control::default() };

    // A resolution that says it is for LoRAs does nothing without one.
    let is_for_lora = node.ty != "vedit" && parameter("resolution").is_some_and(|listed| has_word(&value_text(&listed["label"]), &["lora"]));
    let resolutions = listed("resolution");
    if !resolutions.is_empty() && !(is_for_lora && !has_lora(node)) {
        add("resolution", "resolution", "resolution", of(resolutions));
    }
    if let Some(key) = ["aspect_ratio", "orientation", "resolution_ratio"].into_iter().find(|key| parameter(key).is_some()) {
        let shapes = listed(key);
        if !shapes.is_empty() {
            add("aspect", "aspect", key, of(shapes));
        } else if makes_clip {
            add("aspect", "aspect", key, Control { options: choices(CLIP_SHAPES), ..Control::default() });
        }
    }
    let sizes = listed("size");
    if !sizes.is_empty() {
        add("size", "size", "size", of(sizes));
    }
    let key = if parameter("duration").is_some() { "duration" } else { "seconds" };
    if let Some(length) = parameter(key) {
        let (listed, values) = (choices_of(length, settings.sent("size").or(options.get("size"))), range_values(length));
        let takes = match range_of(length) {
            _ if !listed.is_empty() => of(listed),
            _ if !values.is_empty() => Control { options: seconds(values), ..Control::default() },
            Some((min, max)) => Control { min: Some(min), max: Some(max), ..Control::default() },
            None => Control { options: seconds(CLIP_LENGTHS), ..Control::default() },
        };
        add("duration", "duration", key, Control { time: true, ..takes });
    }
    if let Some(rule) = sample_rule(node, Some(&job)).filter(|rule| rule.max - rule.min <= MOST_SAMPLES) {
        add(rule.key, "samples", "", Control { options: up_to(rule.min, rule.max), ..Control::default() });
    }
    let key = if parameter("fps").is_some() { "fps" } else { "frames_per_second" };
    let rates = listed(key);
    if !rates.is_empty() {
        add("fps", "fps", key, of(rates));
    }
    out
}

/// `rows` are the sound models of the catalog.
fn sound_settings<'c>(node: &Node, row: &'c Value, rows: &'c [Value]) -> Vec<Control<'c>> {
    let supported = &row["supported_parameters"];
    let one_word = |text: &str| !text.contains(js_space);
    let mut out = Vec::new();
    if node.ty == "transcribe" {
        let languages = words(&supported["supported_languages"]).unwrap_or_default();
        let is_open = languages.is_empty();
        let listed = std::iter::once("auto").chain(languages.into_iter().filter(|language| *language != "auto"));
        out.push(Control { options: choices(listed), also: Some(Box::new(move |word| is_open && one_word(word))), ..control("language", "language") });
        return out;
    }
    let mut add = |port: &str, label: &str, takes: Control<'c>| out.push(Control { port: port.to_owned(), label: label.to_owned(), ..takes });
    let between = |min: &Value, max: &Value| Control { min: number(min), max: number(max), ..Control::default() };
    let has_length = !supported["min_duration"].is_null() && !supported["max_duration"].is_null();
    let length = || Control { time: true, ..between(&supported["min_duration"], &supported["max_duration"]) };
    let limits = |key: &str| Some(&supported[key]).filter(|listed| !matches!(listed, Value::Null | Value::Bool(false))).map(|listed| between(&listed["min"], &listed["max"]));
    let formats = listed_formats(supported, node.ty == "tts").map(|listed| listed.values);
    let has_formats = formats.is_some();
    let types = Control { options: choices(formats.unwrap_or_else(|| SOUND_TYPES.to_vec())), ..Control::default() };
    match node.ty.as_str() {
        "music" => {
            if has_length {
                add("duration", "Duration (sec)", length());
            }
            if let Some((rule, default)) = sample_rule(node, Some(row)).and_then(|rule| rule.default.map(|default| (rule, default))) {
                let most = if rule.max.is_finite() { rule.max } else { default };
                if most - rule.min <= MOST_SAMPLES {
                    add(rule.key, "Samples", Control { options: up_to(rule.min, most), ..Control::default() });
                }
            }
            add("seed", "Seed", Control { int: true, ..Control::default() });
            add("response_format", "Format", types);
            if !makes_sound_effects(&format!("{} {}", model_of(node), row["name"].as_str().unwrap_or_default())) {
                add("instrumental", "Instrumental (no vocals)", Control { is_switch: true, ..Control::default() });
            }
        }
        "tts" => {
            if let Some(voices) = words(&supported["voices"]) {
                // A voice that no model lists can be one of your own. Its id has no spaces.
                let is_listed = |voice: &str| rows.iter().any(|row| row["supported_parameters"]["voices"].as_array().is_some_and(|voices| voices.iter().any(|known| known == voice)));
                add("voice", "Voice", Control { options: choices(voices), also: Some(Box::new(move |voice| one_word(voice) && !is_listed(voice))), ..Control::default() });
            }
            if let Some(mut languages) = words(&supported["language"]["values"]) {
                let default = match &supported["language"]["default"] {
                    Value::Null => languages.iter().find(|language| language.eq_ignore_ascii_case("auto")).map(|auto| (*auto).to_owned()).unwrap_or_default(),
                    stated => value_text(stated),
                };
                if !languages.contains(&default.as_str()) {
                    languages.insert(0, &default);
                }
                let named = |language: &str| (language.to_owned(), if language.is_empty() { "Auto" } else { language }.to_owned());
                add("language", "Language", Control { options: Some(languages.into_iter().map(named).collect()), ..Control::default() });
            }
            let (min, max) = speed_range(supported).unwrap_or((0.25, 2.0));
            add("speed", "Speed", Control { min: Some(min), max: Some(max), ..Control::default() });
            add("response_format", "Format", types);
        }
        _ => {
            if has_length && number(&row["pricing"]["per_second"]).is_some_and(|price| price > 0.0) {
                add("duration", "Duration (sec)", length());
            }
            if has_formats {
                add("response_format", "Format", types);
            }
            let modes = track_modes(Some(supported));
            if !modes.is_empty() {
                add("music_mode", "What to do with the track", Control { options: choices(modes), ..Control::default() });
            }
            if let Some(strength) = limits("strength") {
                add("strength", "Strength", strength);
            }
            if let Some(from) = limits("repainting_start") {
                add("repainting_start", "Repaint or extend from (sec)", Control { time: true, ..from });
            }
            if let Some(to) = limits("repainting_end") {
                add("repainting_end", "Repaint or extend to (sec)", Control { time: true, ..to });
            }
        }
    }
    out
}
