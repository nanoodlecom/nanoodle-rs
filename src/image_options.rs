//! The settings of its own that an image model declares, and those of
//! `modelOpts` that fit another model.

use crate::model_rules::undeclared_image_options;
use crate::unset::js_number;
use crate::values::value_text;
use serde_json::{Map, Value};

/// One setting that a model declares in its `supported_parameters`.
#[derive(Default)]
pub(crate) struct Declared {
    pub values: Option<Vec<String>>,
    pub range: Option<(f64, f64)>,
    /// The range holds whole numbers only.
    pub int: bool,
    /// On or off.
    pub is_switch: bool,
    pub default: Option<Value>,
    /// The editor does not offer it. Each of its values comes with inputs and
    /// prices of its own.
    pub hidden: bool,
    /// The other choice that it needs: its name ("size" is the step's own)
    /// and the values that will do.
    pub only: Option<(String, Vec<Value>)>,
}

/// Not a setting of `modelOpts`: what the step has a field for, and limits.
fn is_no_option(name: &str) -> bool {
    const NAMES: [&str; 10] = [
        "resolutions", "aspect_ratio", "image_size", "seed", "loras", "markup", "negative_prompt", "num_inference_steps", "guidance_scale",
        "enable_prompt_expansion",
    ];
    const STARTS: [&str; 9] = ["max_", "min_", "fixed_", "target_", "exact_", "quote_", "input_", "optional_", "prompt_"];
    const ENDS: [&str; 3] = ["_algorithms", "_dimensions", "_constraints"];
    NAMES.contains(&name) || STARTS.iter().any(|start| name.starts_with(start)) || ENDS.iter().any(|end| name.ends_with(end))
}

fn texts(list: Option<&Value>) -> Vec<String> {
    list.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).filter(|text| !text.is_empty()).map(str::to_owned).collect()
}

fn filled<'v>(entry: &'v Value, key: &str) -> Option<&'v Value> {
    entry.get(key).filter(|value| !value.is_null())
}

fn range(entry: &Value) -> Option<Declared> {
    let end = |short, long| filled(entry, short).or(filled(entry, long)).and_then(Value::as_f64);
    let range = end("min", "minimum").zip(end("max", "maximum")).filter(|(min, max)| max > min)?;
    Some(Declared { range: Some(range), int: entry["type"] == "integer", default: filled(entry, "default").cloned(), ..Declared::default() })
}

/// The settings that the image model of a catalog row has, by name: those that
/// the row declares, and those that the catalog leaves out.
pub(crate) fn row_options(row: &Value) -> Vec<(String, Declared)> {
    let mut parameters = undeclared_image_options(row["id"].as_str().unwrap_or_default());
    parameters.extend(row["supported_parameters"].as_object().cloned().unwrap_or_default());
    declared_options(&parameters)
}

fn declared_options(parameters: &Map<String, Value>) -> Vec<(String, Declared)> {
    let listed = || parameters.iter().filter(|(_, entry)| entry.is_object() || entry.is_array());
    let mut out: Vec<(String, Declared)> = Vec::new();
    for (name, entry) in listed().filter(|(name, _)| !is_no_option(name)) {
        let default = filled(entry, "default").cloned();
        let values = [Some(entry), entry.get("values"), entry.get("options")].into_iter().map(texts).find(|list| !list.is_empty());
        let declared = match values {
            Some(mut values) => {
                // Without a default there is one more choice: a blank leaves
                // it to the model.
                if values.len() > 1 && default.is_none() {
                    values.insert(0, String::new());
                }
                let hidden = !matches!(entry["settings"], Value::Null | Value::Bool(false));
                Declared { values: Some(values), default, hidden, ..Declared::default() }
            }
            None if matches!(entry["type"].as_str(), Some("boolean" | "string")) => {
                Declared { default, is_switch: entry["type"] == "boolean", ..Declared::default() }
            }
            None => match range(entry) {
                Some(declared) => declared,
                None => continue,
            },
        };
        out.push((name.clone(), declared));
    }
    let sizes = texts(parameters.get("resolutions"));
    let choice_with = |out: &[(String, Declared)], value: &str| {
        if sizes.iter().any(|size| size == value) {
            return Some("size".to_owned());
        }
        out.iter().find(|(_, declared)| declared.values.as_ref().is_some_and(|values| values.iter().any(|listed| listed == value))).map(|(name, _)| name.clone())
    };
    for (name, entry) in listed().filter(|(_, entry)| entry.is_object()) {
        let place = out.iter().position(|(known, _)| known == name);
        let Some(place) = place else {
            // One value of a choice can have settings of its own: "gif" holds
            // those of that output_format.
            let Some(owner) = choice_with(&out, name) else { continue };
            for (key, entry) in entry.as_object().into_iter().flatten() {
                let Some(declared) = range(entry) else { continue };
                let declared = Declared { only: Some((owner.clone(), vec![Value::from(name.as_str())])), ..declared };
                match out.iter_mut().find(|(known, _)| known == key) {
                    Some(known) => known.1 = declared,
                    None => out.push((key.clone(), declared)),
                }
            }
            continue;
        };
        let only = match ["applies_to", "formats"].iter().filter_map(|key| filled(entry, key)).find(|value| **value != "") {
            Some(Value::Array(values)) => values.clone(),
            Some(value) => vec![value.clone()],
            None => continue,
        };
        if let Some(on) = only.first().and_then(Value::as_str).and_then(|first| choice_with(&out, first)) {
            out[place].1.only = Some((on, only));
        }
    }
    out
}

/// JavaScript's Number(value).
fn as_number(value: &Value) -> f64 {
    match value {
        Value::Null => 0.0,
        Value::Bool(yes) => f64::from(u8::from(*yes)),
        value => js_number(&value_text(value)),
    }
}

/// The settings saved for one model, cut to what the model of this `row` has:
/// its names, its values, and what the other choices allow.
pub(crate) fn fit_options(options: Option<&Value>, row: &Value, size: Option<&Value>) -> Map<String, Value> {
    let declared = row_options(row);
    let find = |name: &str| declared.iter().find(|(known, _)| known == name).map(|(_, declared)| declared);
    let mut out: Map<String, Value> = options.and_then(Value::as_object).into_iter().flatten().filter(|(name, value)| {
        find(name).is_some_and(|declared| match (&declared.values, declared.range) {
            (Some(values), _) => values.contains(&value_text(value)),
            (None, Some((min, max))) => (min..=max).contains(&as_number(value)),
            (None, None) => true,
        })
    }).map(|(name, value)| (name.clone(), value.clone())).collect();
    for name in out.keys().cloned().collect::<Vec<_>>() {
        let Some((on, values)) = find(&name).and_then(|declared| declared.only.as_ref()) else { continue };
        let now = if on == "size" { size } else { out.get(on).or_else(|| find(on)?.default.as_ref()) };
        if !now.is_some_and(|now| values.iter().any(|value| value_text(value) == value_text(now))) {
            out.shift_remove(&name);
        }
    }
    out
}
