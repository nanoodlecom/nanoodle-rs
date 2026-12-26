//! The extra inputs of a video step.
//!
//! A video model can take more than the picture or clip its step always
//! sends: an end frame, reference pictures, clips and sounds, a sound for the
//! lips, a second voice, named people. Its catalog row says which ones and
//! under what name, and often which job it does with them. The same rules
//! decide what a run sends and what it refuses before anything is paid for.
//!
//! nanoodle-js has them in `src/video-reference.mjs`.

use crate::local_media::least_sound;
use crate::media::{Sizes, MEDIA_INLINE_MAX};
use crate::spec::{node_spec, port_number};
use crate::unset::js_trim;
use crate::values::{compact_json, is_hosted, number, truthy, value_text};
use crate::video::{parameters, video_input_mods};
use crate::wording::{follows, is_word, joint_limit, most_files, most_images, named_modes, says, starts_word};
use crate::{cat_item, json_text, ErrorCode, Kind, NanoodleError, Result};
use serde_json::{Map, Value};
use std::borrow::Cow;

/// The names under which rows list their references, by the word a port
/// starts with.
const REFERENCES: [(&str, &[&str]); 3] = [
    ("ref", &["reference_images", "reference_image_urls", "referenceImages"]),
    ("refvideo", &["reference_videos", "reference_video_urls", "referenceVideos"]),
    ("refaudio", &["reference_audios", "reference_audio_urls", "reference_audio", "referenceAudios"]),
];
/// Settings that take a list as JSON text: shots, saved elements, pictures at
/// set moments.
pub(crate) const JSON_PORTS: [&str; 3] = ["multi_prompt", "element_list", "keyframes"];
const PEOPLE_PORTS: [&str; 4] = ["presenter_image", "presenter_audio", "guest_image", "guest_audio"];

/// Ports whose value a step sends itself, whatever the model. The others come
/// and go with it.
fn own_ports(ty: &str) -> &'static [&'static str] {
    match ty {
        "ivideo" => &["image"],
        "vedit" => &["video", "image", "keyframe", "background"],
        "lipsync" => &["image", "audio"],
        _ => &[],
    }
}

/// Models that take an end frame although their row does not say so.
const END_FRAME_MODELS: [&str; 7] = [
    "minimax-h3", "minimax/h3-max", "minimax/h3-max-turbo", "alibaba/wan-3.0-prime", "alibaba/wan-3.0/image-to-video",
    "google/gemini-omni-flash/v1.1", "google/gemini-omni-flash/v1.2",
];

/// The word of a port for one of several references. None for any other port.
fn reference_word(port: &str) -> Option<&'static str> {
    REFERENCES.iter().map(|(word, _)| *word).find(|word| port_number(port, word).is_some())
}

fn port_word(port: &str) -> &str {
    reference_word(port).unwrap_or(port)
}

/// What an extra port takes: a picture, clip, sound or text.
fn port_kind(port: &str) -> Kind {
    match port_word(port) {
        word if JSON_PORTS.contains(&word) => Kind::Text,
        "refvideo" => Kind::Video,
        word if word.contains("audio") => Kind::Audio,
        _ => Kind::Image,
    }
}

/// The port in words, as the editor shows it.
pub(crate) fn port_name(port: &str) -> String {
    let word = port_word(port);
    let name = match word {
        "endframe" => "end frame",
        "refvideo" => "ref video",
        "refaudio" => "ref audio",
        "audio2" => "right voice",
        "multi_prompt" => "shots (JSON)",
        "element_list" => "elements (JSON)",
        "keyframes" => "keyframes (JSON)",
        "presenter_image" => "presenter",
        "presenter_audio" => "presenter’s voice",
        "guest_image" => "guest",
        "guest_audio" => "guest’s voice",
        word => word,
    };
    match &port[word.len()..] {
        "" => name.to_owned(),
        slot => format!("{name} {slot}"),
    }
}

/// The request's own field for a sound: a link or the file itself.
pub(crate) fn sound_key(sound: &str) -> &'static str {
    if is_hosted(sound) { "audioUrl" } else { "audioDataUrl" }
}

pub(crate) fn is_set(value: &Value) -> bool {
    !value.is_null() && *value != ""
}

/// The first of these values that is not null.
fn first_given<'v>(values: impl IntoIterator<Item = &'v Value>) -> Option<&'v Value> {
    values.into_iter().find(|value| !value.is_null())
}

/// An input that a model takes on a step.
struct Taken {
    /// The port. For references it has no number.
    port: &'static str,
    /// Its name in the request. None is the request's own field for a sound.
    key: Option<&'static str>,
    /// How many files go out.
    most: usize,
    is_required: bool,
}

impl Taken {
    fn one(port: &'static str) -> Self {
        Taken { port, key: Some(port), most: 1, is_required: false }
    }
}

/// The setting that picks the job.
pub(crate) struct Job {
    pub key: &'static str,
    value: String,
    default: String,
}

/// An extra wire as the request carries it.
#[derive(Clone)]
pub(crate) struct Wire<'a> {
    pub port: &'a str,
    pub key: &'static str,
    pub kind: Kind,
    pub is_list: bool,
    pub value: Cow<'a, str>,
}

/// A video model as a step of one type uses it.
pub(crate) struct VideoModel<'c> {
    ty: &'c str,
    id: &'c str,
    /// Without a row the model gets every wire under its usual name, because
    /// the wires were made for it on purpose.
    row: Option<&'c Value>,
    /// The kinds of input that the row states.
    mods: Vec<&'c str>,
}

impl<'c> VideoModel<'c> {
    pub fn new(ty: &'c str, catalog: Option<&'c Value>, id: &'c str) -> Self {
        let row = catalog.and_then(|catalog| cat_item(catalog, "video", id));
        VideoModel { ty, id, row, mods: video_input_mods(catalog, id).unwrap_or_default() }
    }

    fn parameters(&self) -> impl Iterator<Item = (&'c str, &'c Value)> {
        self.row.and_then(|row| parameters(row).as_object()).into_iter().flatten().map(|(key, parameter)| (key.as_str(), parameter))
    }

    pub fn parameter(&self, key: &str) -> Option<&'c Value> {
        parameters(self.row?).get(key)
    }

    /// The first of these names that the row lists.
    fn listed(&self, names: &[&'static str]) -> Option<&'static str> {
        names.iter().copied().find(|name| self.parameter(name).is_some())
    }

    /// The part of the row under this JSON pointer.
    pub fn stated(&self, pointer: &str) -> &'c Value {
        self.row.and_then(|row| row.pointer(pointer)).unwrap_or(&Value::Null)
    }

    fn can(&self, ability: &str) -> bool {
        self.stated("/capabilities").get(ability).is_some_and(|able| !matches!(able, Value::Null | Value::Bool(false)))
    }

    pub fn default(&self, key: &str) -> Option<&'c Value> {
        first_given([&self.stated("/supported_parameters/defaults")[key], &self.parameter(key).unwrap_or(&Value::Null)["default"]])
    }

    /// The description of a parameter, in lowercase.
    fn text(&self, key: &str) -> String {
        self.parameter(key).and_then(|parameter| parameter["description"].as_str()).unwrap_or_default().to_ascii_lowercase()
    }

    fn description(&self) -> String {
        self.stated("/description").as_str().unwrap_or_default().to_ascii_lowercase()
    }

    fn values(&self, key: &str) -> Vec<String> {
        let options = self.parameter(key).and_then(|parameter| parameter["options"].as_array()).into_iter().flatten();
        options.map(|option| &option["value"]).filter(|value| is_set(value)).map(value_text).collect()
    }

    /// Is `name` another name for this parameter?
    fn is_alias(&self, key: &str, name: &str) -> bool {
        key == name || self.parameter(key).and_then(|parameter| parameter["aliases"].as_array()).is_some_and(|names| names.iter().any(|alias| alias == name))
    }

    /// The parameter and those that have it as another name.
    fn same_as<'s>(&'s self, key: &'s str) -> impl Iterator<Item = (&'c str, &'c Value)> + 's {
        self.parameters().filter(move |(other, _)| self.is_alias(other, key))
    }

    /// What a setting is now: the saved value, else the catalog's default,
    /// else the first option of a list. None when the row does not tell.
    fn value_now(&self, options: &Map<String, Value>, key: &str) -> Option<String> {
        let parameter = self.parameter(key).unwrap_or(&Value::Null);
        let ty = parameter["type"].as_str().unwrap_or_default();
        let first = || Some(&parameter["options"][0]["value"]).filter(|value| matches!(ty, "select" | "string" | "text") && !value.is_null());
        let value = options.get(key).filter(|value| is_set(value)).or_else(|| self.default(key)).or_else(first);
        value.map(value_text).or_else(|| matches!(ty, "switch" | "boolean").then(|| "false".into()))
    }

    /// Does a parameter apply with these options? `showWhen` names other
    /// settings and the values they may have.
    pub fn is_shown(&self, options: &Map<String, Value>, key: &str) -> bool {
        let conditions = self.parameter(key).and_then(|parameter| parameter["showWhen"].as_object());
        conditions.into_iter().flatten().all(|(key, allowed)| {
            let allowed = allowed.as_array().map_or(std::slice::from_ref(allowed), Vec::as_slice);
            self.value_now(options, key).is_none_or(|now| allowed.iter().any(|value| value_text(value) == now))
        })
    }

    /// Can this step do this job?
    fn can_do(&self, job: &str) -> bool {
        let edits = self.ty == "vedit";
        match job {
            // No step has a port for the look picture of the last one.
            "two" | "multi" | "talking-avatar" | "lipsync" | "layout-to-render" => false,
            "edit" | "video-edit" | "extend" | "video-extend" | "motion-control" | "hdr" => edits,
            "image" => !edits,
            "text-to-video" => self.ty == "tvideo",
            "image-to-video" => self.ty == "ivideo",
            // The clip is what such a job refers to, unless the row keeps its
            // clip and its references apart.
            "reference" | "reference-to-video" if edits => {
                let clips = self.listed(REFERENCES[1].1).filter(|_| self.parameter("videoUrl").is_some());
                clips.is_none_or(|clips| self.is_alias(clips, "videoUrl"))
            }
            "reference" | "reference-to-video" => self.takes_references(),
            _ => true,
        }
    }

    /// The job for these options. A default that the step cannot do gives way
    /// to the job that a saved task names, else to the first that it can do.
    /// `with_references`: something is wired that needs a job of its own.
    pub fn job(&self, options: &Map<String, Value>, with_references: bool) -> Option<Job> {
        let picks_job = |value: &String| value.ends_with("-to-video") || matches!(value.as_str(), "reference" | "edit" | "extend");
        let key = ["generation_mode", "mode"].into_iter().find(|key| self.ty != "lipsync" && self.values(key).iter().any(picks_job))?;
        let mut possible = self.values(key);
        possible.retain(|job| self.can_do(job));
        let default = self.default(key).map(value_text).unwrap_or_default();
        let saved = options.get(key).map(value_text).unwrap_or_default();
        let task = options.get("task").and_then(Value::as_str).unwrap_or_default();
        let mut value = if possible.contains(&saved) {
            saved
        } else if possible.contains(&default) || possible.is_empty() {
            default.clone()
        } else {
            let fits = |job: &&String| match task {
                "generate" => !job.ends_with("edit") && !job.ends_with("extend"),
                task => job.ends_with(task),
            };
            // Without such a job the task goes out alone.
            possible.iter().find(fits).unwrap_or(&default).clone()
        };
        if with_references && self.ty != "vedit" && !value.starts_with("auto") && !value.starts_with("reference") {
            value = possible.into_iter().find(|job| job.starts_with("reference")).unwrap_or(value);
        }
        Some(Job { key, value, default })
    }

    /// Does this step take the model's references? Image→Video only where the
    /// row says what becomes of the start picture then, or where no other
    /// step lists the model.
    fn takes_references(&self) -> bool {
        let names: Vec<&str> = REFERENCES.iter().filter_map(|(_, names)| self.listed(names)).collect();
        // A mode called "reference" hints at pictures too, but a row that
        // names its media would list them.
        let is_hinted = || self.has_reference_mode() && !self.parameters().any(|(key, _)| is_media_link(key));
        if names.is_empty() && !self.prices_references() && !is_hinted() {
            return false;
        }
        let mentions_start = |key: &str| {
            let text = self.text(key);
            follows(&text, &["first", "start"], &["reference", "references", "count", "counts"], true)
                || follows(&text, &["includ"], &["first", "start"], false)
                || text.contains("combined with reference")
        };
        match self.ty {
            "tvideo" | "vedit" => true,
            "ivideo" => {
                let from_text = self.can("text_to_video") && !(self.mods.contains(&"video") && !self.mods.contains(&"image"));
                !from_text && !names.is_empty() || ["imageUrl", "image_url", "start_image"].into_iter().chain(names).any(mentions_start)
            }
            _ => false,
        }
    }

    fn has_reference_mode(&self) -> bool {
        self.values("mode").iter().any(|mode| mode.to_ascii_lowercase().strip_prefix("reference").is_some_and(|rest| !rest.starts_with(is_word)))
    }

    /// Does the price list charge for reference pictures? Some models name
    /// them nowhere else. A model that ignores them would still charge for
    /// them, so without any sign nothing is sent.
    fn prices_references(&self) -> bool {
        ["included_reference_images", "extra_reference_image", "per_second_by_mode/reference_to_video",
            "per_second_by_mode_and_resolution/reference_to_video"].iter().any(|price| !self.stated(&format!("/pricing/{price}")).is_null())
    }

    /// How many files the row allows for a list: a number of its own, or one
    /// in the text.
    fn stated_limit(&self, key: &str) -> Option<usize> {
        let own = |parameter: &Value| {
            // The max of a text counts characters.
            let max = if is_text(parameter) { &Value::Null } else { &parameter["max"] };
            first_given([&parameter["maxItems"], &parameter["max_items"], max]).and_then(number).map(|max| max as usize)
        };
        let whole = || most_images(&self.description()).filter(|_| self.listed(REFERENCES[0].1) == Some(key));
        self.same_as(key).filter_map(|(_, parameter)| own(parameter)).find(|max| *max > 0)
            .or_else(|| self.same_as(key).find_map(|(name, _)| most_files(&self.text(name)).filter(|most| *most > 0)))
            .or_else(whole).filter(|max| *max > 0)
    }

    /// The most reference pictures of a model whose row gives no number: what
    /// its family takes, or the number its price includes.
    fn usual_limit(&self) -> usize {
        let id = self.id.to_ascii_lowercase();
        if id.contains("seedance") || id.contains("minimax-h3") {
            return 9;
        }
        if id.contains("gemini-omni-flash/v1.2") {
            return 6;
        }
        if id.contains("luma") || id.contains("ray") {
            return 4;
        }
        number(self.stated("/pricing/included_reference_images")).filter(|included| *included >= 1.0).map_or(4, |included| included as usize)
    }

    /// The extra inputs that this model takes with these options.
    fn takes(&self, options: &Map<String, Value>) -> Vec<Taken> {
        if self.row.is_none() {
            let named = |port, key, most| Taken { key: Some(key), most, ..Taken::one(port) };
            let mut taken = vec![
                named("endframe", "last_image", 1), named("ref", "reference_images", self.usual_limit()), named("refvideo", "reference_videos", 3),
                named("refaudio", "reference_audios", 3), Taken { key: None, ..Taken::one("audio") }, named("audio2", "right_audio", 1),
            ];
            taken.extend(JSON_PORTS.into_iter().chain(PEOPLE_PORTS).map(Taken::one));
            return taken;
        }
        let mut taken = Vec::new();
        let edits = self.ty == "vedit";
        let has_port = |port: &str| node_spec(self.ty).is_some_and(|spec| spec.is_input_port(port));
        let job = self.job(options, false);
        let is_shown = |key: &str| self.is_shown(options, key);
        // "Reference/edit mode", "in image or extend mode": an input for some jobs only.
        let fits_job = |key: &str| {
            let text = self.text(key);
            let Some((job, modes)) = job.as_ref().filter(|job| !job.value.is_empty() && job.value != "auto").zip(named_modes(&text)) else { return true };
            let name = job.value.strip_prefix("video-").unwrap_or(&job.value);
            modes.contains(name.strip_suffix("-to-video").unwrap_or(name)) || modes.contains("reference") && !edits && self.can_do("reference-to-video")
        };

        // One picture the clip ends on. An editor takes it when it lengthens
        // clips; a model that also starts from a picture has to say so.
        let end = self.listed(&["last_image", "end_image", "lastImageUrl"]);
        let has_end = match self.ty {
            "ivideo" => end.is_some() || self.can("start_end_frames") || END_FRAME_MODELS.iter().any(|model| self.id.eq_ignore_ascii_case(model)),
            "vedit" => end.is_some_and(|key| {
                let extends = || starts_word(&self.text(key), "extend") && job.as_ref().is_some_and(|job| job.value.contains("extend"));
                !self.mods.contains(&"text") || !self.mods.contains(&"image") || extends()
            }),
            _ => false,
        };
        if has_end && end.is_none_or(|key| is_shown(key) && fits_job(key)) {
            let key = end.filter(|key| *key != "lastImageUrl" || !self.is_alias(key, "last_image")).unwrap_or("last_image");
            taken.push(Taken { key: Some(key), ..Taken::one("endframe") });
        }

        let references = if self.takes_references() { &REFERENCES[..] } else { &[] };
        for (word, names) in references.iter().copied() {
            let unlisted = || (word == "ref" && (self.prices_references() || self.has_reference_mode())).then_some(names[0]);
            let Some(key) = self.listed(names).or_else(unlisted).filter(|key| is_shown(key) && fits_job(key)) else { continue };
            // Video edit sends its clip as videoUrl. Where that is another
            // name for the list, a second clip would replace the first.
            if edits && word == "refvideo" && self.same_as(key).any(|(name, _)| self.is_alias(name, "videoUrl")) {
                continue;
            }
            let most = self.stated_limit(key).unwrap_or_else(|| if word == "ref" { self.usual_limit() } else { 3 });
            let text = self.text(key);
            // The start picture can be one of them, and so can the end frame.
            let used = match (self.ty, word) {
                ("ivideo", "ref") if self.same_as(key).any(|(name, _)| joint_limit(&self.text(name))) => {
                    1 + usize::from(taken.iter().any(|input| input.port == "endframe"))
                }
                ("ivideo", "ref") => usize::from(follows(&text, &["includ"], &["first", "start"], false) || follows(&text, &["start"], &["count"], false)),
                ("vedit", "refvideo") => usize::from(text.contains("alongside source")),
                _ => 0,
            };
            taken.push(Taken { key: Some(key), most: most.saturating_sub(used), ..Taken::one(word) });
        }

        // Not a list that has to replace the prompt: these steps always send one.
        let takes_list = |key: &str| self.parameter(key).is_some_and(is_text) && is_shown(key) && !says(&self.text(key), "either prompt or");
        taken.extend(JSON_PORTS.into_iter().filter(|key| has_port(key) && takes_list(key)).map(Taken::one));
        taken.extend(PEOPLE_PORTS.into_iter().filter(|key| has_port(key) && self.parameter(key).is_some()).map(Taken::one));
        if edits && !taken.iter().any(|input| input.port == "refaudio") {
            let own = self.listed(&["audio", "audioUrl", "audio_url"]);
            let is_for_lips = || !self.mods.contains(&"image") && (
                self.mods.contains(&"audio") && !self.description().contains("audio reference")
                || self.stated("/pricing/unit").as_str().is_some_and(|unit| unit.contains("input_audio"))
            );
            if own.map_or_else(is_for_lips, is_shown) {
                let is_required = match own {
                    Some(key) => self.parameter(key).is_some_and(|parameter| parameter["required"] == true),
                    None => !self.mods.contains(&"text"),
                };
                taken.push(Taken { key: own.filter(|key| !self.is_alias(key, "audioUrl")), is_required, ..Taken::one("audio") });
            }
        }
        if self.ty == "lipsync" && ["left_audio", "right_audio"].iter().all(|key| self.parameter(key).is_some_and(|parameter| !parameter.is_null())) && is_shown("right_audio") {
            let people = ["people", "generation_mode"].into_iter().find(|key| self.values(key).iter().any(|value| value == "single"));
            if people.is_none_or(|key| self.value_now(options, key).is_some_and(|now| now != "single")) {
                taken.push(Taken { key: Some("right_audio"), is_required: true, ..Taken::one("audio2") });
            }
        }
        taken
    }

    /// Can the inputs of the step depend on this option? It picks the job or
    /// the number of people, or a `showWhen` names it.
    pub fn decides_inputs(&self, key: &str) -> bool {
        matches!(key, "mode" | "generation_mode" | "people") || self.parameters().any(|(_, parameter)| parameter["showWhen"].get(key).is_some())
    }

    /// The provider refuses such a model without the token of a price quote.
    /// A saved one that has a token still goes out.
    pub fn check_quote(&self, options: &Map<String, Value>) -> Result<()> {
        let is_asked = self.parameter("quote_token").is_some_and(|token| !matches!(token["required"], Value::Null | Value::Bool(false)));
        let token = truthy(options.get("quote_token")).map(value_text).unwrap_or_default();
        if is_asked && js_trim(&token).is_empty() {
            return Err(NanoodleError::with_code(
                ErrorCode::InvalidSetting, "This model needs a price quote, which nanoodle can’t ask for yet. Pick another model.",
            ));
        }
        Ok(())
    }

    /// The model options to send. They name the job when the catalog's default
    /// is one that this step cannot do, or when references need another one.
    /// Otherwise they are the saved ones. `wired` are the ports that bring
    /// something.
    pub fn options_for<'p>(&self, saved: Map<String, Value>, wired: impl Iterator<Item = &'p str>) -> Map<String, Value> {
        let with_job = |with_references| {
            let mut options = saved.clone();
            if let Some(Job { key, value, default }) = self.job(&saved, with_references) {
                if saved.get(key).filter(|saved| !saved.is_null()).map_or(default, value_text) != value {
                    options.insert(key.into(), value.into());
                }
            }
            options
        };
        // A reference that the model does not take even for that job is not
        // sent, so it asks for none.
        let options = with_job(true);
        let taken = self.takes(&options);
        let mut references = wired.filter_map(reference_word);
        if references.any(|word| taken.iter().any(|input| input.port == word)) { options } else { with_job(false) }
    }

    /// Fails when the step cannot run with these wires: an input the model
    /// cannot do without is missing, two rule each other out, or a value that
    /// is known already cannot be sent. Asked before anything is paid for.
    /// `wired` are the ports that bring something, and what they bring, where
    /// that is known.
    pub fn check(&self, saved: Map<String, Value>, wired: &[(&str, Option<&str>)]) -> Result<()> {
        let is_wired = |port: &str| wired.iter().any(|(wired, _)| *wired == port);
        if self.row.is_some() {
            let taken = self.takes(&saved);
            if let Some(input) = taken.iter().find(|input| input.is_required && !is_wired(input.port) && !is_saved(input.port, &saved)) {
                return Err(NanoodleError::with_code(
                    ErrorCode::MissingInput, format!("This model needs “{}”. Connect it or pick another model.", port_name(input.port)),
                ));
            }
            let has_end = is_wired("endframe") && taken.iter().any(|input| input.port == "endframe");
            let has_references = || wired.iter().filter_map(|(port, _)| reference_word(port)).any(|word| taken.iter().any(|input| input.port == word));
            if has_end && has_references() && !self.text("end_image").contains("combined with reference") {
                return Err(NanoodleError::with_code(
                    ErrorCode::UnsupportedModelInput, "This model takes an end frame or references, not both. Remove one of them.",
                ));
            }
        }
        // A file that is not known yet takes its place in a list, as a link.
        // A text that is not known yet is read later.
        let values: Vec<(&str, &str)> = wired.iter().filter_map(|(port, value)| match value.filter(|value| !value.is_empty()) {
            None if port_kind(port) == Kind::Text => None,
            value => Some((*port, value.unwrap_or("https:"))),
        }).collect();
        let options = self.options_for(saved, wired.iter().map(|(port, _)| *port));
        let sent = self.wires(&options, &values, &|_| {})?;
        let mut sizes = Sizes::default();
        for wire in sent.iter().filter(|wire| wire.kind != Kind::Image) {
            if wire.kind == Kind::Audio && self.ty != "lipsync" {
                sizes.audio += least_sound(&wire.value, None).round() as usize; // of its smallest copy
            } else {
                sizes.add_as(wire.kind, &wire.value);
            }
        }
        if let Some((_, clip)) = values.iter().find(|(port, _)| self.ty == "vedit" && *port == "video") {
            sizes.add_as(Kind::Video, clip);
        }
        if sizes.total() > MEDIA_INLINE_MAX {
            return Err(sizes.too_large());
        }
        Ok(())
    }

    /// The extra wires that a request carries, in port order. `options` are
    /// those of [`Self::options_for`], `wired` what the ports bring, and `note` is told
    /// what is left out.
    pub fn wires<'a>(&self, options: &Map<String, Value>, wired: &[(&'a str, &'a str)], note: &dyn Fn(String)) -> Result<Vec<Wire<'a>>> {
        let mut extra: Vec<_> = wired.iter().copied().filter(|(port, _)| !own_ports(self.ty).contains(port)).collect();
        extra.sort_by_key(|(port, _)| port_number(port, port.trim_end_matches(|c: char| c.is_ascii_digit())));
        let mut taken = self.takes(options);
        // Two people: the avatar's own sound is the left voice.
        if self.ty == "lipsync" && !extra.is_empty() && taken.iter().any(|input| input.port == "audio2") {
            taken.retain(|input| input.port != "audio");
            taken.push(Taken { key: Some("left_audio"), ..Taken::one("audio") });
            extra.splice(..0, wired.iter().copied().filter(|(port, _)| *port == "audio"));
        }
        let mut sent = Vec::new();
        let (mut files, mut unused): (Vec<(&Taken, usize)>, Vec<&str>) = Default::default();
        for (port, value) in extra {
            let Some(input) = taken.iter().find(|input| input.port == port_word(port)) else {
                if !unused.contains(&port_word(port)) {
                    unused.push(port_word(port));
                }
                continue;
            };
            let value = self.fitted(port, input, value)?;
            let place = files.iter().position(|(other, _)| other.port == input.port).unwrap_or_else(|| {
                files.push((input, 0));
                files.len() - 1
            });
            files[place].1 += 1;
            if files[place].1 <= input.most {
                let key = input.key.unwrap_or_else(|| sound_key(&value));
                sent.push(Wire { port, key, kind: port_kind(port), is_list: reference_word(port).is_some(), value });
            }
        }
        for (Taken { port, most, .. }, count) in files.into_iter().filter(|(input, count)| *count > input.most) {
            let files = if *port == "ref" { "image(s)" } else { "file(s)" };
            note(format!("dropped {} reference {files} over this model's limit of {most}", count - most));
        }
        for word in unused {
            note(match word {
                "endframe" => "end frame ignored — this model can't morph".into(),
                "ref" => "reference image(s) ignored — this model doesn't support them".into(),
                word => format!("wired {} ignored — this model doesn't take one", port_kind(word).as_str()),
            });
        }
        Ok(sent)
    }

    /// A wired value as the request carries it, or why the model cannot take
    /// it.
    fn fitted<'a>(&self, port: &str, input: &Taken, value: &'a str) -> Result<Cow<'a, str>> {
        let parameter = input.key.and_then(|key| self.parameter(key)).unwrap_or(&Value::Null);
        let invalid = |message| Err(NanoodleError::with_code(ErrorCode::InvalidInput, message));
        let part = |name: &str| parameter[name].as_str().unwrap_or_default();
        match port_kind(port) {
            Kind::Text => match json_list(value) {
                Some(list) => return Ok(list.into()),
                None => {
                    let example = match (part("placeholder"), port) {
                        ("", "keyframes") => r#"[{"image_url":"https://…","frame_index":0}]"#,
                        ("", _) => r#"[{"prompt":"Shot 1"},{"prompt":"Shot 2"}]"#,
                        (example, _) => example,
                    };
                    return invalid(format!("“{}” needs a JSON list, such as {example}. Fix the text and run again.", port_name(port)));
                }
            },
            Kind::Image => {}
            _ => {
                let text = format!("{} {}", part("label"), part("description")).to_ascii_lowercase();
                let takes_links = says(&text, "https") || says(&text, "public");
                let takes_files = ["data url", "data-url", "data uri", "data-uri"].iter().any(|words| text.contains(words));
                if takes_links && !takes_files && !is_hosted(value) {
                    let name = if self.ty == "lipsync" && port == "audio" { "left voice".to_owned() } else { port_name(port) };
                    return invalid(format!(
                        "“{name}” only takes a file with a public web link. Connect one made by another step, or pick another model."
                    ));
                }
            }
        }
        Ok(value.into())
    }
}

/// Is this parameter the address of a picture, clip or sound: `imageUrl`,
/// `video_data_url`?
fn is_media_link(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    ["image", "video", "audio"].iter().filter_map(|kind| key.strip_prefix(kind))
        .any(|rest| matches!(rest, "url" | "_url" | "dataurl" | "_dataurl" | "data_url" | "_data_url"))
}

/// Does this parameter take text?
fn is_text(parameter: &Value) -> bool {
    matches!(parameter["type"].as_str(), Some("text" | "string"))
}

/// Does a saved setting bring what this port is for? Without its wire it goes
/// out as it is.
fn is_saved(port: &str, saved: &Map<String, Value>) -> bool {
    let has = |key: &&str| saved.get(*key).is_some_and(is_set);
    match port {
        "audio2" => ["left_audio", "right_audio"].iter().all(has),
        "audio" => ["audio", "audioUrl", "audio_url", "audioDataUrl"].iter().any(has),
        _ => false,
    }
}

/// The list as the model takes it, which is JSON text. An LLM may fence its
/// answer. None when there is no list or nothing in it.
fn json_list(text: &str) -> Option<String> {
    let text = js_trim(text);
    let text = text.strip_prefix("```").map_or(text, |text| text.trim_start_matches(is_word));
    let list = json_text::parse(js_trim(text.strip_suffix("```").unwrap_or(text))).ok()?;
    list.as_array().is_some_and(|list| !list.is_empty()).then(|| compact_json(&list))
}
