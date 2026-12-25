//! The settings of a Music, Speech or Remix step as request keys, as
//! `model_settings.rs` does it for the other paid steps.

use crate::model_rules::{
    lookup_start, makes_sound_effects, orders_songs, takes_audio_language, AUDIO_FORMAT_MODELS,
};
use crate::model_settings::{clamp, is_same, samples_of, supported, Settings};
use crate::nodes::model_of;
use crate::step::Step;
use crate::unset::is_unset;
use crate::values::{is_blank, is_true, is_word, json_number, number, value_text};
use crate::{ErrorCode, NanoodleError, Node, Result};
use serde_json::{Map, Value};

/// The request fields an author wrote by hand.
pub(crate) fn extra_json(node: &Node) -> Result<Map<String, Value>> {
    let refused = |why| NanoodleError::with_code(ErrorCode::InvalidSetting, format!("advanced params: {why}"));
    let parsed = match node.fields.get("extraJson") {
        field if is_blank(field) => return Ok(Map::new()),
        Some(Value::String(text)) => crate::json_text::parse(text).map_err(|_| refused("invalid JSON in extraJson"))?,
        field => field.cloned().unwrap_or_default(),
    };
    match parsed {
        Value::Object(extra) => Ok(extra),
        _ => Err(refused("extraJson must be a JSON object")),
    }
}

/// What a step sends: its own settings, and `extraJson` over them. A row
/// without supported_parameters says nothing.
pub(crate) fn audio_params(node: &Node, step: &Step) -> Result<Map<String, Value>> {
    let row = step.cat_item("audio", &model_of(node));
    let extra = extra_json(node)?;
    let mut sound = Sound { node, row, supported: supported(row), extra: &extra, out: Settings::new(node) };
    sound.read();
    let mut params = sound.out.send(step);
    params.extend(extra);
    if node.ty != "tts" {
        // After extraJson, which could order, and pay for, several songs.
        params.retain(|key, _| !orders_songs(key));
    }
    Ok(params)
}

/// A setting whose values are listed.
struct Listed<'a> {
    key: &'a str,
    values: Vec<&'a str>,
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
    fn read(&mut self) {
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
                if let Some(speed) = self.number("speed").filter(|speed| *speed != 1.0) {
                    self.out.put("speed", json_number(speed));
                }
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
            }
        }
    }

    /// A field that holds a text, number or yes/no value and is not blank.
    fn filled(&self, field: &str) -> Option<&'a Value> {
        self.node.fields.get(field).filter(|value| !is_blank(Some(value)) && !value.is_object() && !value.is_array())
    }

    fn number(&self, field: &str) -> Option<f64> {
        self.node.fields.get(field).and_then(number)
    }

    fn text(&mut self, key: &str) {
        if let Some(text) = self.filled(key) {
            self.out.put(key, text.clone());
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
        let upload = &supported["upload_audio_format"];
        let options = upload["options"].as_array().into_iter().flatten();
        let values: Vec<&str> = options.filter_map(|option| option.get("value").unwrap_or(option).as_str()).filter(|value| !value.is_empty()).collect();
        if let Some(first) = values.first() {
            let default = upload["default"].as_str().filter(|default| values.contains(default)).unwrap_or(first);
            return Some(Listed { key: "upload_audio_format", default: Some(default), values });
        }
        // Yue2 ignores the usual response_format, so a chosen wav came back
        // as mp3.
        let values = words(&supported["output_format"])?;
        Some(Listed { key: "output_format", values, default: supported["output_format"]["default"].as_str().or(Some("mp3")) })
    }

    fn format(&mut self) {
        let Some(format) = self.filled("response_format") else { return };
        match self.formats() {
            Some(formats) => self.listed("response_format", format, formats, *format == "mp3"),
            None if *format != "mp3" => self.out.put("response_format", format.clone()),
            None => {}
        }
    }

    fn language(&mut self) {
        let Some(language) = self.filled("language") else { return };
        let is_auto = is_word(&value_text(language), "auto");
        if let Some(supported) = self.supported {
            let Some(values) = words(&supported["language"]) else { return };
            self.listed("language", language, Listed { key: "language", values, default: supported["language"]["default"].as_str() }, is_auto);
        } else if takes_audio_language(&model_of(self.node)) && !is_auto {
            self.out.put("language", language.clone());
        } else if !is_auto && !self.extra.contains_key("language") {
            self.out.left_out("language");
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

/// The values of a catalog entry, when it lists nothing but text.
fn words(entry: &Value) -> Option<Vec<&str>> {
    entry["values"].as_array()?.iter().map(Value::as_str).collect::<Option<Vec<_>>>().filter(|words| !words.is_empty())
}
