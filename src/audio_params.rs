//! The settings of a Music, Speech or Remix step as request keys, as
//! `model_settings.rs` does it for the other paid steps.

use crate::inputs::Inputs;
use crate::media::MEDIA_INLINE_MAX;
use crate::model_rules::{
    lookup_start, makes_sound_effects, orders_songs, takes_audio_language, AUDIO_FORMAT_MODELS, AUDIO_URL_MODELS, FILLED_IN_LANGUAGES,
};
use crate::model_settings::{clamp, is_same, samples_of, supported, Settings};
use crate::music_files::put_music_files;
use crate::nodes::model_of;
use crate::step::Step;
use crate::unset::{is_unset, js_trim};
use crate::values::{is_blank, is_hosted, is_true, is_word, js_string, json_number, number, number_text, truthy, value_text};
use crate::{ErrorCode, NanoodleError, Node, Result};
use serde_json::{Map, Value};

/// The request fields an author wrote by hand.
pub(crate) fn extra_json(node: &Node) -> Result<Map<String, Value>> {
    let refused = |why| NanoodleError::with_code(ErrorCode::InvalidSetting, format!("advanced params: {why}"));
    let Some(saved) = truthy(node.fields.get("extraJson")).filter(|saved| !js_trim(&js_string(saved)).is_empty()) else {
        return Ok(Map::new());
    };
    let parsed = match saved {
        Value::String(text) => crate::json_text::parse(text).map_err(|_| refused("invalid JSON in extraJson"))?,
        other => other.clone(),
    };
    match parsed {
        Value::Object(extra) => Ok(extra),
        _ => Err(refused("extraJson must be a JSON object")),
    }
}

fn settings(node: &Node, row: Option<&Value>, extra: &Map<String, Value>) -> (Settings, Option<String>) {
    let mut sound = Sound { node, row, supported: supported(row), extra, out: Settings::new(node) };
    let mode = (node.ty == "remix").then(|| sound.track_mode());
    sound.read(mode.as_deref());
    (sound.out, mode)
}

/// The catalog can change the name of the track or format, or supply a
/// setting the step would otherwise leave out. Validation handles bad JSON.
pub(crate) fn needs_audio_row(node: &Node) -> bool {
    if !matches!(node.ty.as_str(), "tts" | "music" | "remix") {
        return false;
    }
    if node.ty == "remix" && !opens_track(&model_of(node), None) {
        return true;
    }
    let Ok(extra) = extra_json(node) else { return false };
    let (out, _) = settings(node, None, &extra);
    out.needs_row() || (out.sent("response_format").is_some() && !extra.contains_key("response_format"))
        || node.ty == "tts" && needs_speech_row(node, &extra)
}

/// These models can default to wav or limit the speed or instructions.
/// Check again at run time when an earlier step wrote those settings.
pub(crate) fn needs_speech_row(node: &Node, extra: &Map<String, Value>) -> bool {
    if !matches!(model_of(node).as_str(), "qwen-audio-4-tts" | "qwen-audio-3.1-tts-plus" | "qwen-audio-3.1-tts-flash"
        | "heygen/heygen-voice" | "heygen/heygen-voice/turbo") {
        return false;
    }
    let nonempty = |value: &Value| value.as_str().is_some_and(|text| !text.is_empty());
    let instructions = extra.get("instructions").or_else(|| node.fields.get("instructions").filter(|value| is_filled(value)));
    node.fields.get("response_format").is_some_and(|format| format == "mp3") && !extra.contains_key("response_format")
        || node.fields.get("speed").and_then(number).is_some_and(|speed| speed != 1.0) && !extra.contains_key("speed")
        || instructions.is_some_and(nonempty) || extra.get("instruction").is_some_and(nonempty)
}

/// Only a complete, positive range overrides the usual Speech wire limits.
pub(crate) fn speed_range(supported: &Value) -> Option<(f64, f64)> {
    let speed = &supported["speed"];
    let (min, max) = (number(&speed["min"])?, number(&speed["max"])?);
    (0.0 < min && min < max).then_some((min, max))
}

/// Catalog limits can be written as text. Only positive integers in
/// JavaScript's safe range describe a count of characters or bytes.
pub(crate) fn speech_limit(value: &Value) -> Option<usize> {
    const MAX_SAFE_INTEGER: f64 = ((1_u64 << 53) - 1) as f64;
    let n = number(value)?;
    ((1.0..=MAX_SAFE_INTEGER).contains(&n) && n.fract() == 0.0).then_some(n as usize)
}

/// Check the text that will go out after advanced settings. The model can
/// also name an alias for this instruction in advanced settings.
pub(crate) fn check_instructions(row: Option<&Value>, saved: Option<&Value>, extra: &Map<String, Value>) -> Result<()> {
    let Some(rule) = supported(row).map(|listed| &listed["instructions"]) else { return Ok(()) };
    let Some(max) = speech_limit(&rule["max_length"]) else { return Ok(()) };
    let instruction = extra.get("instructions").or_else(|| saved.filter(|value| is_filled(value)));
    let alias = extra.get("instruction").filter(|_| rule["alias"] == "instruction");
    for text in [instruction, alias].into_iter().flatten().filter_map(Value::as_str) {
        if text.chars().count() > max {
            let unit = if max == 1 { "character" } else { "characters" };
            return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, format!(
                "Voice instructions can be at most {max} {unit}. Shorten them or choose another model."
            )));
        }
    }
    Ok(())
}

/// Use the same row for Speech settings and splitting, including when it
/// was only found after a wire delivered its text.
pub(crate) fn speech_params(node: &Node, step: &Step, row: Option<&Value>, extra: Map<String, Value>) -> Result<Map<String, Value>> {
    check_instructions(row, node.fields.get("instructions"), &extra)?;
    let mut params = settings(node, row, &extra).0.send(step);
    params.extend(extra);
    Ok(params)
}

/// What Music and Remix send: their own settings, and `extraJson` over them.
pub(crate) fn audio_params(node: &Node, inputs: &Inputs, step: &Step) -> Result<Map<String, Value>> {
    let row = step.cat_item("audio", &model_of(node));
    let extra = extra_json(node)?;
    let (mut out, mode) = settings(node, row, &extra);
    let mut params = out.take_keys();
    params.extend(extra);
    // After extraJson, which could order, and pay for, several songs.
    params.retain(|key, _| !orders_songs(key));
    if let Some(mode) = mode {
        if is_blank(params.get("music_mode")) && !mode.is_empty() {
            params.insert("music_mode".into(), mode.as_str().into());
        }
        if mode == COVER {
            params.retain(|key, _| !REPAINT_KEYS.contains(&key.as_str()));
        }
    }
    if let Some(row) = row.filter(|_| node.ty == "music") {
        put_music_files(node, inputs, row, &mut params, &mut out);
    }
    out.send(step);
    Ok(params)
}

/// It takes the whole track, and so no part to paint over.
const COVER: &str = "cover";
const REPAINT_KEYS: [&str; 2] = ["repainting_start", "repainting_end"];

/// What a remix model can do with a track. "text" is not among it: that
/// writes a new song from the prompt.
pub(crate) fn track_modes(supported: Option<&Value>) -> Vec<&str> {
    let listed = supported.and_then(|supported| supported["music_mode"].as_array());
    listed.into_iter().flatten().filter_map(Value::as_str).filter(|mode| *mode != "text").collect()
}

/// Does the model open the track itself, so that only a link will do?
pub(crate) fn opens_track(model: &str, row: Option<&Value>) -> bool {
    supported(row).is_some_and(|supported| truthy(supported.get("audio_url")).is_some())
        || AUDIO_URL_MODELS.iter().any(|listed| model.eq_ignore_ascii_case(listed))
}

/// The link to a track in extraJson. It wins over the wire.
pub(crate) fn track_link(node: &Node) -> Result<Option<Value>> {
    Ok(extra_json(node)?.shift_remove("audio_url").filter(is_filled))
}

/// The source track of a Remix step, under the name that its model reads:
/// `audio_url` for a link, else mostly `audio`.
pub(crate) fn remix_track(node: &Node, source: &str, row: Option<&Value>) -> Result<(&'static str, Value)> {
    if opens_track(&model_of(node), row) {
        return Ok(("audio_url", track_link(node)?.unwrap_or_else(|| source.into())));
    }
    if !is_hosted(source) && source.len() > MEDIA_INLINE_MAX {
        return Err(NanoodleError::with_code(
            ErrorCode::BodyTooLarge, "source audio is too large to inline (~4 MB send limit) — cut it with a Trim audio step",
        ));
    }
    Ok(("audio", source.into()))
}

/// Is this a text, number or yes/no value that is not blank?
pub(crate) fn is_filled(value: &Value) -> bool {
    !is_blank(Some(value)) && !value.is_object() && !value.is_array()
}

/// A setting whose values are listed.
pub(crate) struct Listed<'a> {
    key: &'a str,
    pub values: Vec<&'a str>,
    /// What the model does without the key.
    default: Option<&'a str>,
}

struct Sound<'a> {
    node: &'a Node,
    row: Option<&'a Value>,
    supported: Option<&'a Value>,
    /// Needs no warning about a key that it sets itself.
    extra: &'a Map<String, Value>,
    out: Settings,
}

impl<'a> Sound<'a> {
    /// `mode` is what a Remix step does with its track.
    fn read(&mut self, mode: Option<&str>) {
        let supported = self.supported;
        let lists = |key: &str| supported.is_none_or(|supported| supported.get(key).is_some_and(|value| !value.is_null()));
        let has_range = lists("min_duration") && lists("max_duration");
        match self.node.ty.as_str() {
            "music" => {
                let name = self.row.and_then(|row| row["name"].as_str()).unwrap_or_default();
                if !makes_sound_effects(&format!("{} {name}", model_of(self.node))) {
                    self.text("lyrics");
                    if is_true(self.node.fields.get("instrumental")) {
                        self.out.put("instrumental", true);
                    }
                }
                if has_range {
                    self.duration();
                }
                self.samples();
                self.text("negative_prompt");
                if let Some(seed) = self.number("seed") {
                    self.out.put("seed", json_number(seed));
                }
                self.format();
            }
            "tts" => {
                if supported.is_none_or(|supported| supported["voices"].as_array().is_some_and(|voices| !voices.is_empty())) {
                    self.text("voice");
                }
                self.language();
                self.speed();
                self.text("instructions");
                self.format();
            }
            _ => {
                self.text("lyrics");
                let by_second = || self.row.and_then(|row| row.pointer("/pricing/per_second")).and_then(number).is_some_and(|price| price > 0.0);
                if has_range && (supported.is_none() || by_second()) {
                    self.duration();
                }
                // A cover model whose row lists no formats must not get a
                // leftover one.
                if supported.is_none() || self.formats().is_some() {
                    self.format();
                }
                self.track_work(mode.unwrap_or_default());
            }
        }
    }

    /// A field that holds a text, number or yes/no value and is not blank.
    fn filled(&self, field: &str) -> Option<&'a Value> {
        self.node.fields.get(field).filter(|value| is_filled(value))
    }

    fn number(&self, field: &str) -> Option<f64> {
        self.node.fields.get(field).and_then(number)
    }

    fn text(&mut self, key: &str) {
        if let Some(text) = self.filled(key) {
            self.out.put(key, text.clone());
        }
    }

    fn speed(&mut self) {
        let Some(asked) = self.number("speed") else { return };
        let range = self.supported.and_then(speed_range);
        let speed = range.map_or(asked, |limits| clamp(asked, limits));
        let default = range.and_then(|(min, max)| number(&self.supported?["speed"]["default"]).filter(|n| (min..=max).contains(n)));
        if speed != asked && !self.extra.contains_key("speed") {
            self.out.replaced("speed", &json_number(asked), Some(&number_text(speed)));
        }
        if speed != default.unwrap_or(1.0) {
            self.out.put("speed", json_number(speed));
        }
    }

    /// One outside the model's range goes out as the nearest end of it.
    fn duration(&mut self) {
        // A zero, false or listed length (is_unset) is no length.
        let Some(asked) = self.number("duration").filter(|_| !is_unset(self.node.fields.get("duration"))) else { return };
        let end = |key: &str| self.supported.and_then(|supported| supported.get(key)).and_then(number);
        let held = clamp(asked, (end("min_duration").unwrap_or(f64::NEG_INFINITY), end("max_duration").unwrap_or(f64::INFINITY)));
        if held != asked && !self.extra.contains_key("duration") {
            self.out.replaced("duration", &json_number(asked), Some(&value_text(&json_number(held))));
        }
        self.out.put("duration", json_number(held));
    }

    /// What goes out as `music_mode`, empty for nothing. A model with modes
    /// must be told what to do with the track, or it could write a new song.
    fn track_mode(&self) -> String {
        let modes = track_modes(self.supported);
        if let Some(mode) = self.extra.get("music_mode").filter(|mode| is_filled(mode)) {
            return value_text(mode);
        }
        let own = self.filled("music_mode").map(value_text).filter(|mode| !self.extra.contains_key("music_mode") && modes.contains(&js_trim(mode)));
        own.as_deref().map(js_trim).or(modes.first().copied()).unwrap_or_default().to_owned()
    }

    fn track_work(&mut self, used_mode: &str) {
        let modes = track_modes(self.supported);
        if let Some(chosen) = self.filled("music_mode").filter(|_| !self.extra.contains_key("music_mode")) {
            let text = value_text(chosen);
            let mode = js_trim(&text);
            match modes.first() {
                _ if modes.contains(&mode) => {} // `audio_params` adds it.
                Some(first) => self.out.replaced("music_mode", &mode.into(), Some(first)),
                None if self.supported.is_none() => self.out.left_out("music_mode", &mode.into()),
                None => {}
            }
        }
        for key in ["strength", REPAINT_KEYS[0], REPAINT_KEYS[1]] {
            let limits = self.supported.map(|supported| &supported[key]);
            let is_reported = !self.extra.contains_key(key) && !(used_mode == COVER && REPAINT_KEYS.contains(&key));
            let Some(asked) = self.number(key).filter(|_| limits.is_none_or(|limits| limits.is_object())) else { continue };
            let Some(limits) = limits else {
                if is_reported {
                    self.out.left_out(key, &json_number(asked));
                }
                continue;
            };
            let end = |name: &str| limits.get(name).and_then(number);
            let held = clamp(asked, (end("min").unwrap_or(f64::NEG_INFINITY), end("max").unwrap_or(f64::INFINITY)));
            if held != asked && is_reported {
                self.out.replaced(key, &json_number(asked), Some(&value_text(&json_number(held))));
            }
            self.out.put(key, json_number(held));
        }
    }

    fn samples(&mut self) {
        let samples = samples_of(self.node, self.row);
        if let Some(count) = samples.count.filter(|count| Some(*count) != samples.default) {
            self.out.put(&samples.key, json_number(count));
        }
        if !self.extra.contains_key(&samples.key) {
            samples.note(&mut self.out);
        }
    }

    /// The file types that are known, and the request key they go out under.
    fn formats(&self) -> Option<Listed<'a>> {
        let Some(supported) = self.supported else {
            let own = lookup_start(AUDIO_FORMAT_MODELS, &model_of(self.node))?;
            return Some(Listed { key: own.key, values: own.values.to_vec(), default: Some(own.default) });
        };
        listed_formats(supported, self.node.ty == "tts")
    }

    fn format(&mut self) {
        let Some(format) = self.filled("response_format") else { return };
        match self.formats() {
            Some(formats) => self.listed("response_format", format, formats, *format == "mp3"),
            None if *format != "mp3" => self.out.put("response_format", format.clone()),
            None => {}
        }
    }

    /// Until December 2026 the editor filled in the first language of the list
    /// where the row names no default, or says that the model detects the
    /// language by itself: "ar" for HeyGen. Nobody chose that one, and an
    /// English text must not be read as Arabic. So it goes out only when it
    /// was picked: the editor saves a picked language as `languagePicked` too,
    /// and a wire or a setting counts (`preflight::choose`).
    fn language(&mut self) {
        let field = |name: &str| self.node.fields.get(name);
        let Some(chosen) = field("language").filter(|language| language.is_string()) else { return };
        let text = value_text(chosen);
        let language = js_trim(&text);
        let listed = self.supported.map_or(&Value::Null, |supported| &supported["language"]);
        let (values, default) = (words(&listed["values"]), listed["default"].as_str());
        if language.is_empty() || self.supported.is_some() && values.is_none() || default == Some(language) {
            return;
        }
        let model = model_of(self.node);
        let filled_in = match &values {
            Some(values) => Some(values[0]).filter(|_| listed["default"].is_null() || listed["autodetect_when_omitted"] == true),
            None => lookup_start(FILLED_IN_LANGUAGES, &model),
        };
        let picked = filled_in != Some(language) || field("languagePicked").is_some_and(|picked| js_trim(&value_text(picked)) == language);
        let is_auto = is_word(language, "auto");
        let is_reported = !self.extra.contains_key("language");
        match values {
            _ if is_auto && (values.is_none() || !picked) => {}
            _ if !picked => {
                if is_reported {
                    self.out.filled_in("language", &language.into());
                }
            }
            Some(values) => self.listed("language", chosen, Listed { key: "language", values, default }, is_auto),
            None if takes_audio_language(&model) => self.out.put("language", language),
            None if is_reported => self.out.left_out("language", &language.into()),
            None => {}
        }
    }

    /// One of a list. What the model does without the key is not sent, and a
    /// value that is not in the list is left out.
    fn listed(&mut self, field: &str, chosen: &Value, listed: Listed, is_default: bool) {
        let text = value_text(chosen);
        match listed.values.iter().find(|value| is_same(&text, value)) {
            Some(value) if Some(*value) != listed.default => self.out.put(listed.key, *value),
            None if !is_default && !self.extra.contains_key(listed.key) => self.out.replaced(field, chosen, listed.default.filter(|default| !default.is_empty())),
            _ => {}
        }
    }
}

/// The file types a catalog row lists, and the request key they go out under.
pub(crate) fn listed_formats(supported: &Value, speech: bool) -> Option<Listed<'_>> {
    let upload = &supported["upload_audio_format"];
    let options = upload["options"].as_array().into_iter().flatten();
    let values: Vec<&str> = options.filter_map(|option| option.get("value").unwrap_or(option).as_str()).filter(|value| !value.is_empty()).collect();
    if let Some(first) = values.first() {
        let default = upload["default"].as_str().filter(|default| values.contains(default)).unwrap_or(first);
        return Some(Listed { key: "upload_audio_format", default: Some(default), values });
    }
    // Yue2 ignores the usual response_format, so a chosen wav came back as
    // mp3.
    if let Some(values) = words(&supported["output_format"]["values"]) {
        return Some(Listed { key: "output_format", values, default: supported["output_format"]["default"].as_str().or(Some("mp3")) });
    }
    if !speech {
        return None;
    }
    let response = &supported["response_format"];
    let values = words(&response["values"]).filter(|words| words.iter().all(|word| !js_trim(word).is_empty()))?;
    let default = response["default"].as_str().filter(|value| values.contains(value));
    Some(Listed { key: "response_format", values, default })
}

/// The texts of a list in the catalog, when it holds nothing else.
pub(crate) fn words(list: &Value) -> Option<Vec<&str>> {
    list.as_array()?.iter().map(Value::as_str).collect::<Option<Vec<_>>>().filter(|words| !words.is_empty())
}
