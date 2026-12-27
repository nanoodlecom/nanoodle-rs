//! The settings of its own that an image model has, and those of `modelOpts`
//! that fit another model.

use crate::more_image_settings::more_options;
use crate::own_mask::own_mask;
use crate::values::{json_number, number, value_text};
use serde_json::{Map, Value};

/// The steps that a setting is for.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum Scope {
    #[default]
    Any,
    /// Only a step that gets a picture.
    WithPicture,
    /// Only one that gets none.
    WithoutPicture,
}

/// One setting of an image model.
#[derive(Clone, Default)]
pub(crate) struct Declared {
    /// What the editor calls it.
    pub label: String,
    /// The table has it and not the catalog (`more_image_settings.rs`).
    pub more: bool,
    pub scope: Scope,
    /// It does not go with the mask of an Inpaint step.
    pub no_mask: bool,
    pub values: Option<Vec<String>>,
    /// The values are numbers.
    pub numeric: bool,
    pub range: Option<(f64, f64)>,
    /// The range holds whole numbers only.
    pub int: bool,
    /// On or off.
    pub is_switch: bool,
    pub default: Option<Value>,
    /// The editor does not offer it. Each of its values comes with inputs and
    /// prices of its own.
    pub hidden: bool,
    /// The other choices that it needs: the name of each ("size" is the
    /// step's own) and the values that will do.
    pub only: Vec<(String, Vec<Value>)>,
}

impl Declared {
    /// Can a step of this type use the setting?
    pub fn suits_step(&self, ty: &str) -> bool {
        let suits = match self.scope {
            Scope::Any => true,
            Scope::WithPicture => ty != "image",
            Scope::WithoutPicture => ty == "image",
        };
        suits && !(self.no_mask && ty == "inpaint")
    }

    /// The value as this setting takes it. None when it does not.
    fn value_for(&self, value: &Value) -> Option<Value> {
        if let Some(values) = &self.values {
            let listed = values.iter().find(|listed| **listed == value_text(value))?;
            return if self.numeric { number(&listed.as_str().into()).map(json_number) } else { Some(listed.as_str().into()) };
        }
        let Some((min, max)) = self.range else { return Some(value.clone()) };
        number(value).filter(|x| (min..=max).contains(x) && (!self.int || x.fract() == 0.0)).map(json_number)
    }
}

/// `max_images` is "Max images".
pub(crate) fn label_of(key: &str) -> String {
    let mut letters = key.chars();
    letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).map(|c| if c == '_' { ' ' } else { c }).collect()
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
/// the row declares, and those that the catalog leaves out. A plain number in
/// the row is a limit and no setting.
pub(crate) fn row_options(row: &Value) -> Vec<(String, Declared)> {
    let model = row["id"].as_str().unwrap_or_default();
    let declared = row["supported_parameters"].as_object().cloned().unwrap_or_default();
    let mut out = declared_options(&declared);
    for (name, option) in more_options(model) {
        let is_declared = declared.get(name).is_some_and(|entry| *entry == true || entry.is_object() || entry.is_array());
        if !is_declared && out.iter().all(|(known, _)| known != name) {
            out.push((name.to_owned(), option));
        }
    }
    for without in own_mask(model).map_or(&[][..], |mask| mask.without) {
        out.iter_mut().filter(|(name, _)| name == without).for_each(|(_, option)| option.no_mask = true);
    }
    out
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
        out.push((name.clone(), Declared { label: label_of(name), ..declared }));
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
                let declared = Declared { label: label_of(key), only: vec![(owner.clone(), vec![Value::from(name.as_str())])], ..declared };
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
            out[place].1.only = vec![(on, only)];
        }
    }
    out
}

/// The settings saved for one model, cut to what the model of this `row` has:
/// its names, its values in its own type, and what the other choices allow.
pub(crate) fn fit_options(options: Option<&Value>, row: &Value, size: Option<&Value>) -> Map<String, Value> {
    let declared = row_options(row);
    let find = |name: &str| declared.iter().find(|(known, _)| known == name).map(|(_, declared)| declared);
    let saved = options.and_then(Value::as_object).into_iter().flatten();
    let mut out: Map<String, Value> = saved.filter_map(|(name, value)| Some((name.clone(), find(name)?.value_for(value)?))).collect();
    for name in out.keys().cloned().collect::<Vec<_>>() {
        let fits = find(&name).into_iter().flat_map(|declared| &declared.only).all(|(on, values)| {
            let now = if on == "size" { size } else { out.get(on).or_else(|| find(on)?.default.as_ref()) };
            now.is_some_and(|now| values.iter().any(|value| value_text(value) == value_text(now)))
        });
        if !fits {
            out.shift_remove(&name);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_step_uses_the_settings_for_its_kind() {
        let suits = |model: &str, key: &str| {
            let (_, declared) = row_options(&json!({ "id": model })).into_iter().find(|(name, _)| name == key).unwrap();
            ["image", "edit", "inpaint"].map(|ty| declared.suits_step(ty))
        };
        assert_eq!(suits("ideogram/v4.6", "edit_precision"), [false, true, true]);
        assert_eq!(suits("ideogram/v4.6", "quality"), [true; 3]);
        assert_eq!(suits("luma/agent/uni-1/v1", "enable_web_search"), [true, false, false]);
    }

    #[test]
    fn a_saved_value_goes_to_another_model_in_its_own_type() {
        let whole = Declared { range: Some((1.0, 4.0)), int: true, ..Declared::default() };
        let listed = Declared { values: Some(vec!["2".into()]), ..Declared::default() };
        for (value, fitted) in [(json!(2.5), None), (json!("3"), Some(json!(3))), (json!(5), None), (json!(""), None)] {
            assert_eq!(whole.value_for(&value), fitted, "{value}");
        }
        assert_eq!(Declared { int: false, ..whole }.value_for(&json!(2.5)), Some(json!(2.5)));
        assert_eq!(listed.value_for(&json!(2)), Some(json!("2")));
        assert_eq!(Declared { numeric: true, ..listed }.value_for(&json!("2")), Some(json!(2)));
        assert_eq!(Declared { is_switch: true, ..Declared::default() }.value_for(&json!(true)), Some(json!(true)));
    }
}
