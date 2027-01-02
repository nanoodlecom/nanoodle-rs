//! The extra inputs of a video step.
//!
//! A video model can take more than the picture or clip its step always
//! sends: an end frame, reference pictures, clips and sounds, a sound for the
//! lips, a second voice, named people. Its catalog row says which ones and
//! under what name, and often which job it does with them. The same rules
//! decide what a run sends and what it refuses before anything is paid for.
//!
//! nanoodle-js has them in `src/video-reference.mjs`.

mod magixx;
mod pixverse;

pub(crate) use pixverse::PIXVERSE_V7;

use crate::link_only::{check_background, takes_links_only, Address};
use crate::local_media::least_sound;
use crate::media::{Sizes, MEDIA_INLINE_MAX};
use crate::model_needs::{check_port_cap, PortCap};
use crate::requirements::model_name;
use crate::shot_list::{check_shots, is_instead_of_prompt, json_list, makes_clip, shots_secs};
use crate::spec::{node_spec, port_number};
use crate::unset::{js_parse_float, js_trim};
use crate::values::{compact_json, is_hosted, js_string, number, object, truthy, value_text};
use crate::video::{input_mods, parameters};
use crate::video_jobs::{
    default_of, is_alias, is_layout_job, is_other_talk, is_set, is_shown, is_sound_job, magixx_extends, name_sound_switch,
    option_values, talk_key, value_now, video_id, JOB_KEYS, MAGIXX,
};
use crate::wording::{enabled_name, follows, is_word, joint_limit, most_files, most_images, named_modes, says, shared_limit, starts_word};
use crate::{cat_item, ErrorCode, Kind, NanoodleError, Node, Result};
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
/// Ports with the name of their setting.
const PLAIN_PORTS: [&str; 5] = ["presenter_image", "presenter_audio", "guest_image", "guest_audio", "background_music"];
/// The names under which a saved picture can stand in for a wired character.
const SAVED_PICTURES: [&str; 5] = ["image", "images", "imageUrl", "image_url", "imageDataUrl"];

/// Ports whose value a step sends itself, whatever the model. The others come
/// and go with it.
fn own_ports(ty: &str) -> &'static [&'static str] {
    match ty {
        "ivideo" => &["image"],
        "vedit" => &["video", "image", "background"],
        "lipsync" => &["image", "audio"],
        _ => &[],
    }
}

/// Models that take an end frame although their row does not say so.
const END_FRAME_MODELS: [&str; 7] = [
    "minimax-h3", "minimax/h3-max", "minimax/h3-max-turbo", "alibaba/wan-3.0-prime", "alibaba/wan-3.0/image-to-video",
    "google/gemini-omni-flash/v1.1", "google/gemini-omni-flash/v1.2",
];

/// Some rows mention reference pictures only in their prices.
pub(crate) fn prices_references(row: &Value) -> bool {
    let pricing = &row["pricing"];
    !pricing["included_reference_images"].is_null() || !pricing["extra_reference_image"].is_null()
        || !pricing["per_second_by_mode"]["reference_to_video"].is_null()
        || !pricing["per_second_by_mode_and_resolution"]["reference_to_video"].is_null()
}

/// The word of a port for one of several references. None for any other port.
fn reference_word(port: &str) -> Option<&'static str> {
    REFERENCES.iter().map(|(word, _)| *word).find(|word| port_number(port, word).is_some())
}

/// The word of a port whose files go out as one list, with others of its
/// kind.
fn list_word(port: &str) -> Option<&'static str> {
    reference_word(port).or_else(|| ["keyframe", "middle"].into_iter().find(|word| port_number(port, word).is_some()))
}

fn port_word(port: &str) -> &str {
    list_word(port).unwrap_or(port)
}

/// What an extra port takes: a picture, clip, sound or text.
fn port_kind(port: &str) -> Kind {
    match port_word(port) {
        word if JSON_PORTS.contains(&word) => Kind::Text,
        "refvideo" => Kind::Video,
        word if word.contains("audio") || word.contains("music") => Kind::Audio,
        _ => Kind::Image,
    }
}

/// The port in words, as the editor shows it.
pub(crate) fn port_name(port: &str) -> String {
    let word = port_word(port);
    let name = match word {
        "image" => "character",
        "endframe" => "end frame",
        "refvideo" => "ref video",
        "refaudio" => "ref audio",
        "audio2" => "right voice",
        "middle" => "middle picture",
        "look" => "look picture",
        "background_music" => "background music",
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

/// The second of the clip that a keyframe belongs to. The first starts at 0
/// unless the step says otherwise. None where no time was given.
fn keyframe_time(fields: &Map<String, Value>, port: &str) -> Option<f64> {
    let place = port_number(port, "keyframe").filter(|place| *place > 1);
    let field = place.map_or_else(|| "keyframeTime".to_owned(), |place| format!("keyframeTime{place}"));
    let given = fields.get(&field).map(js_string).and_then(|text| js_parse_float(&text)).filter(|seconds| *seconds >= 0.0);
    given.or_else(|| place.is_none().then_some(0.0))
}

/// The first of these values that is not null.
fn first_given<'v>(values: impl IntoIterator<Item = &'v Value>) -> Option<&'v Value> {
    values.into_iter().find(|value| !value.is_null())
}

/// An input that a model takes on a step.
struct Taken {
    /// The port. For a list it has no number.
    port: &'static str,
    /// Its name in the request. None is the request's own field for a sound.
    key: Option<&'static str>,
    /// How many files go out.
    most: usize,
    is_required: bool,
    /// It takes the place of the prompt.
    is_instead: bool,
}

impl Taken {
    fn one(port: &'static str) -> Self {
        Taken { port, key: Some(port), most: 1, is_required: false, is_instead: false }
    }
}

/// Is this a mode that starts from a sound, a clip or a look picture?
fn is_other_start(mode: &str) -> bool {
    matches!(mode.strip_prefix("video-").unwrap_or(mode), "edit" | "extend")
        || matches!(mode, "talking-avatar" | "lipsync" | "motion-control" | "hdr" | "layout-to-render")
}

/// A saved mode that needs an input a step has no port for: its name in the
/// menu, and the title of the step that can do it, if there is one.
struct LostMode {
    name: String,
    step: Option<&'static str>,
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
    /// The second of the clip that it belongs to.
    pub time: Option<f64>,
    /// The switch without which the model does not hear this sound.
    pub enables: Option<String>,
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
        let id = video_id(id);
        let row = catalog.and_then(|catalog| cat_item(catalog, "video", id));
        VideoModel { ty, id, row, mods: row.map(input_mods).unwrap_or_default() }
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

    fn row(&self) -> &'c Value {
        self.row.unwrap_or(&Value::Null)
    }

    /// The description of a parameter, in lowercase.
    fn text(&self, key: &str) -> String {
        self.parameter(key).and_then(|parameter| parameter["description"].as_str()).unwrap_or_default().to_ascii_lowercase()
    }

    fn description(&self) -> String {
        self.stated("/description").as_str().unwrap_or_default().to_ascii_lowercase()
    }

    fn values(&self, key: &str) -> Vec<String> {
        option_values(self.row(), key)
    }

    fn is_alias(&self, key: &str, name: &str) -> bool {
        is_alias(self.row(), key, name)
    }

    /// The parameter and those that have it as another name.
    fn same_as<'s>(&'s self, key: &'s str) -> impl Iterator<Item = (&'c str, &'c Value)> + 's {
        self.parameters().filter(move |(other, _)| self.is_alias(other, key))
    }

    /// Can this step feed this value of a setting that picks the job, or the
    /// number of people?
    pub fn can_do(&self, key: &str, job: &str) -> bool {
        self.can_do_on(self.ty, key, job)
    }

    fn can_do_on(&self, ty: &str, key: &str, job: &str) -> bool {
        let edits = ty == "vedit";
        if ty == "lipsync" && talk_key(self.row()) == Some(key) {
            return job == "talking-avatar";
        }
        if key == "task" {
            return edits || !matches!(job, "edit" | "extend");
        }
        if !JOB_KEYS.contains(&key) && key != "people" {
            return true;
        }
        match job {
            // New lips for the clip, from a sound.
            "lipsync" if edits => self.listed(&["video"]).and(self.listed(&["audio"])).is_some(),
            "two" | "multi" | "talking-avatar" | "lipsync" => ty == "lipsync",
            "edit" | "video-edit" | "extend" | "video-extend" | "motion-control" | "hdr" => edits,
            "image" => !edits,
            // Only Video edit has a port for the look picture.
            "layout-to-render" => edits && self.listed(&["reference_image_url"]).is_some(),
            "text-to-video" => ty != "ivideo" && !edits,
            "image-to-video" => ty == "ivideo",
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

    /// The saved mode when it needs an input that this step has no port for.
    /// It stays as it is and stops the run: the model would make a plain clip
    /// instead. Other modes give way to the one that the step does.
    fn lost_mode(&self, options: &Map<String, Value>) -> Option<LostMode> {
        JOB_KEYS.into_iter().find_map(|key| {
            let saved = options.get(key).map(js_string).filter(|saved| is_other_start(saved) && !self.can_do(key, saved))?;
            let menu = self.parameter(key)?["options"].as_array()?;
            let option = menu.iter().find(|option| option.get("value").is_some_and(|value| value_text(value) == saved))?;
            let step = match saved.as_str() {
                "talking-avatar" => Some("lipsync"),
                job => Some("vedit").filter(|step| self.mods.contains(&"video") && self.can_do_on(step, key, job)),
            };
            Some(LostMode { step: step.and_then(node_spec).map(|spec| spec.title), name: truthy(option.get("label")).map_or(saved, value_text) })
        })
    }

    /// Is this a mode that another step does?
    pub fn has_lost_mode(&self, key: &str, value: &Value) -> bool {
        self.lost_mode(&object(key, value.clone())).is_some()
    }

    /// The job for these options. A default that the step cannot do gives way
    /// to the job that a saved task names, else to the first that it can do.
    /// `with_references`: something is wired that needs a job of its own.
    pub fn job(&self, options: &Map<String, Value>, with_references: bool) -> Option<Job> {
        let picks_job = |value: &String| value.ends_with("-to-video") || matches!(value.as_str(), "reference" | "edit" | "extend");
        let key = match self.ty {
            "lipsync" => talk_key(self.row()),
            _ => JOB_KEYS.into_iter().find(|key| self.values(key).iter().any(picks_job)),
        }?;
        let mut possible = self.values(key);
        possible.retain(|job| self.can_do(key, job));
        let default = default_of(self.row(), key).map(value_text).unwrap_or_default();
        let saved = options.get(key).map(js_string).unwrap_or_default();
        if !saved.is_empty() && self.lost_mode(options).is_some() {
            return Some(Job { key, value: saved, default });
        }
        let task = truthy(options.get("task")).map(js_string).unwrap_or_default();
        let mut value = if possible.contains(&saved) {
            saved
        } else if possible.contains(&default) || possible.is_empty() {
            default.clone()
        } else {
            let fits = |job: &&String| match task.as_str() {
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
        if names.is_empty() && !prices_references(self.row()) && !is_hinted() {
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
            "ivideo" if self.id == MAGIXX => true,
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
                named("refaudio", "reference_audios", 3), named("keyframe", "keyframes", usize::MAX), named("middle", "keyframes", 8),
                Taken { key: None, ..Taken::one("audio") }, named("audio2", "right_audio", 1),
            ];
            taken.extend(JSON_PORTS.into_iter().chain(PLAIN_PORTS).map(Taken::one));
            return taken;
        }
        let mut taken = Vec::new();
        let edits = self.ty == "vedit";
        let has_port = |port: &str| node_spec(self.ty).is_some_and(|spec| spec.is_input_port(port));
        let job = self.job(options, false);
        let is_shown = |key: &str| is_shown(self.row(), options, key);
        // "Reference/edit mode", "in image or extend mode": an input for some jobs only.
        let fits_job = |key: &str| {
            let text = self.text(key);
            let Some((job, modes)) = job.as_ref().filter(|job| !job.value.is_empty() && job.value != "auto").zip(named_modes(&text)) else { return true };
            let name = job.value.strip_prefix("video-").unwrap_or(&job.value);
            modes.contains(name.strip_suffix("-to-video").unwrap_or(name)) || modes.contains("reference") && !edits && self.can_do(job.key, "reference-to-video")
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
            if self.id == MAGIXX && edits && (word == "refvideo" || word == "refaudio" && !magixx_extends(options)) {
                continue;
            }
            let unlisted = || (word == "ref" && (prices_references(self.row()) || self.has_reference_mode())).then_some(names[0]);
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
                ("ivideo", "ref") if self.id == MAGIXX => 1, // first frame becomes @image_1
                ("ivideo", "ref") if self.same_as(key).any(|(name, _)| joint_limit(&self.text(name))) => {
                    1 + usize::from(taken.iter().any(|input| input.port == "endframe"))
                }
                ("ivideo", "ref") => usize::from(follows(&text, &["includ"], &["first", "start"], false) || follows(&text, &["start"], &["count"], false)),
                ("vedit", "refvideo") => usize::from(text.contains("alongside source")),
                _ => 0,
            };
            let is_required = self.is_required(key);
            taken.push(Taken { key: Some(key), most: most.saturating_sub(used), is_required, ..Taken::one(word) });
        }

        // Pictures for moments of the clip on Video edit, or in order between
        // the first and the last one.
        if self.parameter("keyframes").is_some_and(|list| list["type"] == "array") && is_shown("keyframes") {
            let (text, most) = (self.text("keyframes"), self.stated_limit("keyframes").unwrap_or(1));
            match (self.ty, says(&text, "middle")) {
                ("vedit", false) => {
                    // LTX-2.5 Upscale works with them in one mode only. The
                    // one that could always be wired there stays.
                    let is_for_layouts = says(&text, "layout to render");
                    let renders = options.get("mode").filter(|mode| !mode.is_null()).or_else(|| default_of(self.row(), "mode")).is_some_and(|mode| mode == "layout-to-render");
                    let most = if is_for_layouts && !renders { 1 } else { most };
                    taken.push(Taken { key: Some("keyframes"), most, is_required: self.is_required("keyframes"), ..Taken::one("keyframe") });
                }
                ("ivideo", true) if fits_job("keyframes") => {
                    let ends = 1 + usize::from(taken.iter().any(|input| input.port == "endframe"));
                    let shared = shared_limit(&text).map_or(usize::MAX, |shared| shared.saturating_sub(ends));
                    taken.push(Taken { key: Some("keyframes"), most: most.min(shared), ..Taken::one("middle") });
                }
                _ => {}
            }
        }
        let takes_list = |key: &str| self.parameter(key).is_some_and(is_text) && is_shown(key);
        let lists = JSON_PORTS.into_iter().filter(|key| has_port(key) && takes_list(key));
        taken.extend(lists.map(|key| Taken { is_instead: is_instead_of_prompt(self.row(), key), ..Taken::one(key) }));
        if edits && truthy(self.parameter("reference_image_url")).is_some() && is_layout_job(options) {
            taken.push(Taken { key: Some("reference_image_url"), is_required: true, ..Taken::one("look") });
        }
        taken.extend(PLAIN_PORTS.into_iter().filter(|key| has_port(key) && self.parameter(key).is_some()).map(Taken::one));
        if edits && !taken.iter().any(|input| input.port == "refaudio") {
            let own = self.listed(&["audio", "audioUrl", "audio_url"]);
            let is_for_lips = || !self.mods.contains(&"image") && (
                self.mods.contains(&"audio") && !self.description().contains("audio reference")
                || self.stated("/pricing/unit").as_str().is_some_and(|unit| unit.contains("input_audio"))
            );
            if own.map_or_else(is_for_lips, is_shown) {
                let is_required = match own {
                    Some(key) => self.is_required(key) || is_sound_job(options, self.row),
                    None => !self.mods.contains(&"text"),
                };
                taken.push(Taken { key: own.filter(|key| !self.is_alias(key, "audioUrl")), is_required, ..Taken::one("audio") });
            }
        }
        if self.ty == "lipsync" && ["left_audio", "right_audio"].iter().all(|key| self.parameter(key).is_some_and(|parameter| !parameter.is_null())) && is_shown("right_audio") {
            let people = ["people", "generation_mode"].into_iter().find(|key| self.values(key).iter().any(|value| value == "single"));
            if people.is_none_or(|key| value_now(self.row(), options, key).is_some_and(|now| now != "single")) {
                taken.push(Taken { key: Some("right_audio"), is_required: true, ..Taken::one("audio2") });
            }
        }
        taken
    }

    fn is_required(&self, key: &str) -> bool {
        self.parameter(key).is_some_and(|parameter| truthy(parameter.get("required")).is_some())
    }

    /// Does Video edit take a picture of whoever takes over the clip? Models do
    /// that read a picture and a clip but no text.
    fn takes_character(&self) -> bool {
        self.mods.contains(&"image") && self.mods.contains(&"video") && !self.mods.contains(&"text")
    }

    /// They cannot do without it, except when they change an object, or take
    /// their references as they come.
    fn needs_character(&self, options: &Map<String, Value>) -> bool {
        self.takes_character() && !self.id.to_ascii_lowercase().contains("reference-to-video") && options.get("swap_type").is_none_or(|kind| kind != "object")
            && !SAVED_PICTURES.iter().any(|key| truthy(options.get(*key)).is_some())
    }

    /// Fails for a wire into a port that this model does not have, or past the
    /// number that it takes. `wired` are the ports that bring something.
    pub fn check_ports(&self, options: &Map<String, Value>, wired: &[&str]) -> Result<()> {
        let Some(row) = self.row else { return Ok(()) };
        let edits = self.ty == "vedit";
        let taken = self.takes(options);
        let mut words: Vec<&str> = Vec::new();
        for word in wired.iter().filter(|port| if edits { **port != "video" } else { !own_ports(self.ty).contains(port) }).map(|port| port_word(port)) {
            if !words.contains(&word) {
                words.push(word);
            }
        }
        for word in words {
            let cap = match word {
                "image" if edits => usize::from(self.takes_character()),
                "background" if edits => usize::from(truthy(self.parameter("background_image")).is_some()),
                _ => taken.iter().find(|input| input.port == word).map_or(0, |input| input.most),
            };
            let mut ports: Vec<&str> = wired.iter().copied().filter(|port| port_word(port) == word).collect();
            ports.sort_by_key(|port| port_number(port, word));
            let names: Vec<String> = ports.into_iter().map(port_name).collect();
            check_port_cap(&names, PortCap { cap, model: &model_name(row), kind: port_kind(word) })?;
        }
        Ok(())
    }

    /// Fails when a file comes where the provider opens a link itself. `link`
    /// tells what a port brings.
    pub fn check_links(&self, options: &Map<String, Value>, wired: &[&str], link: &dyn Fn(&str) -> Option<Address>) -> Result<()> {
        if self.id == MAGIXX {
            return magixx::check_links(wired, link);
        }
        if self.ty == "vedit" && wired.contains(&"background") {
            check_background(options, link("background"))?;
        }
        let taken = self.takes(options);
        // Two people: the avatar's own sound is the left voice.
        let has_two = self.ty == "lipsync" && taken.iter().any(|input| input.port == "audio2");
        let opens_links = |port: &str| {
            let key = if has_two && port == "audio" { Some("left_audio") } else { taken.iter().find(|input| input.port == port_word(port)).and_then(|input| input.key) };
            port_kind(port) != Kind::Image && key.and_then(|key| self.parameter(key)).is_some_and(is_link_only)
        };
        match wired.iter().find(|port| opens_links(port) && link(port) == Some(Address::File)) {
            Some(&"audio") if self.ty == "lipsync" => Err(takes_links_only("left voice")),
            Some(port) => Err(takes_links_only(&port_name(port))),
            None => Ok(()),
        }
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
    /// is one that this step cannot do, or when references need another one. A
    /// task that was saved on Video edit is left out on the other steps, which
    /// make a new clip, and so is a saved picture where a wire brings the
    /// character. Otherwise they are the saved ones. `wired` are the ports that
    /// bring something.
    pub fn options_for(&self, mut saved: Map<String, Value>, wired: &[&str]) -> Map<String, Value> {
        // A nested model override must never switch a job to or from
        // MAGIXX after its inputs have been checked.
        if self.id == MAGIXX || saved.get("model").and_then(Value::as_str).is_some_and(|id| video_id(js_trim(id)) == MAGIXX) {
            saved.shift_remove("model");
        }
        if let Some(row) = self.row {
            name_sound_switch(row, &mut saved);
        }
        if self.pixverse_fal(&saved) {
            return self.fal_options(saved, wired);
        }
        if let Some(row) = self.row {
            if self.id == MAGIXX {
                return self.magixx_options(saved, wired);
            }
            saved.retain(|key, value| match key.as_str() {
                "task" => truthy(Some(value)).is_none_or(|task| self.can_do("task", &js_string(task))),
                "mode" | "generation_mode" => !is_other_talk(row, key, value),
                key => !(self.ty == "vedit" && SAVED_PICTURES.contains(&key) && self.takes_character() && wired.contains(&"image")),
            });
        }
        let with_job = |with_references| {
            let mut options = saved.clone();
            if let Some(Job { key, value, default }) = self.job(&saved, with_references) {
                if saved.get(key).filter(|saved| !saved.is_null()).map_or(default, js_string) != value {
                    options.insert(key.into(), value.into());
                }
            }
            options
        };
        // A reference that the model does not take even for that job is not
        // sent, so it asks for none.
        let options = with_job(true);
        let taken = self.takes(&options);
        let mut references = wired.iter().filter_map(|port| reference_word(port));
        if references.any(|word| taken.iter().any(|input| input.port == word)) { options } else { with_job(false) }
    }

    /// What this step cannot do with these options and wires.
    fn problem(&self, node: &Node, saved: &Map<String, Value>, wired: &[&str], has_prompt: bool) -> Option<(ErrorCode, String)> {
        if let Some(LostMode { name, step }) = self.lost_mode(saved) {
            let elsewhere = step.map_or_else(|| "Pick".to_owned(), |step| format!("Use the {step} step, or pick"));
            return Some((ErrorCode::InvalidSetting, format!("This step can’t do “{name}”. {elsewhere} another mode or model.")));
        }
        let taken = self.takes(saved);
        let takes = |word: &str| taken.iter().any(|input| input.port == word);
        let of = |word: &'_ str| wired.iter().copied().filter(|port| port_word(port) == word).collect::<Vec<_>>();
        let missing = taken.iter().find(|input| input.is_required && of(input.port).is_empty() && !is_saved(input, saved))
            .map(|input| if REFERENCES.iter().any(|(word, _)| *word == input.port) { format!("{}1", input.port) } else { input.port.to_owned() })
            .or_else(|| (self.ty == "vedit" && self.needs_character(saved) && !wired.contains(&"image")).then(|| "image".into()));
        if let Some(port) = missing {
            return Some((ErrorCode::MissingInput, format!("This model needs “{}”. Connect it or pick another model.", port_name(&port))));
        }
        if self.ty == "vedit" && is_layout_job(saved) && !has_prompt {
            return Some((ErrorCode::MissingInput, "This mode needs a prompt. Describe the result you want.".into()));
        }
        let mut frames = if takes("keyframe") { of("keyframe") } else { Vec::new() };
        frames.sort_by_key(|port| port_number(port, "keyframe"));
        let times: Vec<Option<f64>> = frames.iter().map(|port| keyframe_time(&node.fields, port)).collect();
        if let Some(place) = times.iter().position(Option::is_none) {
            return Some((ErrorCode::InvalidSetting, format!("“{}” has no time. Type the second of the clip it belongs to.", port_name(frames[place]))));
        }
        let first_with = |time: &Option<f64>| times.iter().position(|other| other == time);
        if let Some((first, again)) = times.iter().enumerate().find_map(|(place, time)| Some((first_with(time).filter(|first| *first < place)?, place))) {
            return Some((ErrorCode::InvalidSetting, format!(
                "“{}” and “{}” have the same time. Give each its own.", port_name(frames[again]), port_name(frames[first])
            )));
        }
        let reference = wired.iter().find(|port| reference_word(port).is_some_and(takes))?;
        if let Some(middle) = of("middle").first().filter(|_| takes("middle")) {
            // References ask for another job.
            return Some((ErrorCode::UnsupportedModelInput, format!(
                "This model doesn’t take “{}” and “{}” together. Remove one of them.", port_name(middle), port_name(reference)
            )));
        }
        let has_end = takes("endframe") && wired.contains(&"endframe") && !self.text("end_image").contains("combined with reference");
        has_end.then(|| (ErrorCode::UnsupportedModelInput, "This model takes an end frame or references, not both. Remove one of them.".into()))
    }

    /// Fails when the step cannot run with these wires: the saved mode is not
    /// for this step, an input the model cannot do without is missing, two rule
    /// each other out, or a value that is known already cannot be sent. Asked
    /// before anything is paid for.
    /// `wired` are the ports that bring something, and what they bring, where
    /// that is known.
    pub fn check(&self, node: &Node, saved: Map<String, Value>, wired: &[(&str, Option<&str>)], has_prompt: bool) -> Result<()> {
        let ports: Vec<&str> = wired.iter().map(|(port, _)| *port).collect();
        if let Some((code, message)) = self.row.filter(|_| self.id != MAGIXX).and_then(|_| self.problem(node, &saved, &ports, has_prompt)) {
            return Err(NanoodleError::with_code(code, message));
        }
        let options = self.options_for(saved, &ports);
        if self.id == MAGIXX {
            self.check_magixx(&options, &ports, has_prompt)?;
            self.check_reference_files(wired.iter().filter_map(|(port, value)| Some((*port, (*value)?))))?;
        }
        // A file that is not known yet takes its place in a list, as a link.
        // A text that is not known yet is read later.
        let values: Vec<(&str, &str)> = wired.iter().filter_map(|(port, value)| match value.filter(|value| !value.is_empty()) {
            None if port_kind(port) == Kind::Text => None,
            value => Some((*port, value.unwrap_or("https:"))),
        }).collect();
        // References can ask for a job that lacks another input.
        self.check_ports(&options, &ports)?;
        let sent = self.wires(node, &options, &values, &|_| {})?;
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

    /// The extra wires that a request carries, one for each file, in port
    /// order. `options` are those of [`Self::options_for`], `wired` what the
    /// ports bring, and `note` is told what is left out.
    pub fn wires<'a>(&self, node: &Node, options: &Map<String, Value>, wired: &[(&'a str, &'a str)], note: &dyn Fn(String)) -> Result<Vec<Wire<'a>>> {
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
        let mut files: Vec<(&Taken, usize)> = Vec::new();
        for (port, value) in extra {
            let kind = port_kind(port);
            let Some(input) = taken.iter().find(|input| input.port == port_word(port)) else {
                note(format!("wired {} ignored — this model doesn't take one", kind.as_str()));
                continue;
            };
            let value = if kind == Kind::Text { self.list_text(port, value)?.into() } else { Cow::Borrowed(value) };
            let place = files.iter().position(|(other, _)| other.port == input.port).unwrap_or_else(|| {
                files.push((input, 0));
                files.len() - 1
            });
            files[place].1 += 1;
            if files[place].1 <= input.most {
                let key = input.key.unwrap_or_else(|| sound_key(&value));
                let enables = input.key.filter(|_| kind == Kind::Audio).and_then(|key| self.switch_for(key));
                let time = (input.port == "keyframe").then(|| keyframe_time(&node.fields, port).unwrap_or(0.0));
                sent.push(Wire { port, key, kind, is_list: list_word(port).is_some(), value, time, enables });
            }
        }
        for (Taken { port, most, .. }, count) in files.into_iter().filter(|(input, count)| *count > input.most) {
            let files = if *port == "ref" { "image(s)" } else { "file(s)" };
            note(format!("dropped {} reference {files} over this model's limit of {most}", count - most));
        }
        Ok(sent)
    }

    /// The switch in "Enable generate_audio": a sound under this name counts
    /// only with that one on.
    fn switch_for(&self, key: &str) -> Option<String> {
        let name = enabled_name(self.parameter(key)?["description"].as_str()?)?;
        truthy(self.parameter(name)).map(|_| name.to_owned())
    }

    /// The JSON list on this port as the request carries it, or an error that
    /// shows what to write.
    fn list_text(&self, port: &str, value: &str) -> Result<String> {
        let list = json_list(value).ok_or_else(|| {
            let placeholder = self.parameter(port).and_then(|parameter| parameter["placeholder"].as_str()).unwrap_or_default();
            let example = match (placeholder, port) {
                ("", "keyframes") => r#"[{"image_url":"https://…","frame_index":0}]"#,
                ("", _) => r#"[{"prompt":"Shot 1"},{"prompt":"Shot 2"}]"#,
                (example, _) => example,
            };
            NanoodleError::with_code(
                ErrorCode::InvalidInput, format!("“{}” needs a JSON list, such as {example}. Fix the text and run again.", port_name(port)),
            )
        })?;
        if port == "multi_prompt" {
            check_shots(self.row(), &list)?;
        }
        Ok(compact_json(&list.into()))
    }

    /// Does a list of shots go out in place of the prompt?
    pub fn takes_shots_as_prompt(&self, options: &Map<String, Value>) -> bool {
        self.row.is_some() && self.takes(options).iter().any(|input| input.port == "multi_prompt" && input.is_instead)
    }

    /// The step with the length that such shots add up to.
    pub fn with_shot_secs<'n>(&self, node: &'n Node, options: &Map<String, Value>, shots: Option<&str>) -> Cow<'n, Node> {
        let list = shots.filter(|_| self.takes_shots_as_prompt(options)).and_then(json_list);
        match list.and_then(|list| shots_secs(self.row(), &list)).filter(|seconds| makes_clip(self.row(), seconds)) {
            Some(seconds) => {
                let mut node = node.clone();
                node.fields.insert("duration".into(), seconds.into());
                Cow::Owned(node)
            }
            None => Cow::Borrowed(node),
        }
    }
}

/// Is this parameter the address of a picture, clip or sound: `imageUrl`,
/// `video_data_url`?
/// The provider opens some sounds, clips and 3D files itself. Their entry asks
/// for a public link, and mentions no data in the request.
pub(crate) fn is_link_only(parameter: &Value) -> bool {
    let part = |name: &str| parameter[name].as_str().unwrap_or_default();
    let text = format!("{} {}", part("label"), part("description")).to_ascii_lowercase();
    let takes_files = ["data url", "data-url", "data uri", "data-uri"].iter().any(|words| text.contains(words));
    (says(&text, "https") || says(&text, "public")) && !takes_files
}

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
fn is_saved(input: &Taken, saved: &Map<String, Value>) -> bool {
    let has = |key: &&str| saved.get(*key).is_some_and(is_set);
    match input.port {
        "audio2" => ["left_audio", "right_audio"].iter().all(has),
        "audio" => ["audio", "audioUrl", "audio_url", "audioDataUrl"].iter().any(has),
        _ => input.key.iter().any(has),
    }
}
