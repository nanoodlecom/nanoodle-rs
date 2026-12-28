//! A wire can name another model than the one whose settings are saved in the
//! step. What was saved for that one and means nothing to the new one is left
//! out for the run. The rest is fitted as always (`model_settings.rs`). A
//! model that the catalog does not list keeps everything.

use crate::image_options::{fit_options, row_options};
use crate::model_lists::list_of;
use crate::model_rules::ignores_temperature;
use crate::model_settings::{choices_of, from_list, reasons, refused_effort, shape_field};
use crate::nodes::model_of;
use crate::preflight::Changes;
use crate::source_shape::is_automatic;
use crate::unset::is_unset;
use crate::values::value_text;
use crate::video::{model_opts, parameters};
use crate::video_jobs::{default_of, is_other_talk, is_set, is_shown, name_sound_switch};
use crate::video_reference::VideoModel;
use crate::{cat_item, Node};
use serde_json::{Map, Value};

/// What to change in `node`, which has the model of the wire, and what to say
/// about it. `saved` is the step before any wire replaced a field, and `wired`
/// are the ports that a wire brought something to.
pub(crate) fn fit(catalog: Option<&Value>, saved: &Node, node: &Node, wired: &[&str]) -> (Changes, Option<String>) {
    let kind = list_of(&node.ty);
    let row_of = |node: &Node| cat_item(catalog?, kind?, &model_of(node));
    let mut changes = Changes::new();
    let Some(row) = row_of(node).filter(|_| model_of(node) != model_of(saved)) else { return (changes, None) };
    if node.ty == "llm" {
        // An effort that the model does not list is left to the model.
        let refused = refused_effort(node, row);
        if refused.is_some() {
            changes.insert("reasoningEffort".into(), None);
        }
        if !reasons(Some(row)) {
            changes.insert("showThinking".into(), None);
        }
        if ignores_temperature(&model_of(node)) {
            changes.insert("temperature".into(), None);
        }
        return (changes, refused);
    }
    if matches!(kind, Some("video" | "model3d")) && !wired.contains(&"modelOpts") {
        let model = (kind == Some("video")).then(|| VideoModel::new(&node.ty, catalog, row["id"].as_str().unwrap_or_default()));
        let mut options = model_opts(node);
        if model.is_some() {
            name_sound_switch(row, &mut options);
        }
        changes.insert("modelOpts".into(), Some(for_row(&options, row, model.as_ref()).into()));
    }
    if kind != Some("image") {
        return (changes, None);
    }
    // The settings in modelOpts were chosen for the saved model, and so was
    // the shape. An older graph keeps its shape among the settings. To a few
    // models that is a setting of its own.
    let options = node.fields.get("modelOpts");
    let old_shape = options.and_then(|options| options.get("aspect_ratio")).filter(|shape| !is_unset(Some(shape)));
    let is_own = || row_of(saved).is_some_and(|row| row_options(row).iter().any(|(name, _)| name == "aspect_ratio"));
    if let Some(shape) = old_shape.filter(|_| is_unset(node.fields.get("aspect")) && !is_own()) {
        changes.insert("aspect".into(), Some(shape.clone()));
    }
    if !wired.contains(&"modelOpts") {
        changes.insert("modelOpts".into(), Some(fit_options(options, row, node.fields.get("size")).into()));
    }
    // A shape that is left to the saved model is a wish: the next model may
    // name it differently.
    let chosen = row_of(saved).map(|row| shape_field(node, row));
    let is_left_open = chosen.and_then(|field| node.fields.get(field)?.as_str()).is_some_and(is_automatic);
    if node.ty != "image" && node.fields.get("matchSource") != Some(&Value::Bool(false)) && is_left_open {
        changes.insert("matchSource".into(), Some(true.into()));
    }
    (changes, None)
}

/// The options that the model of this row describes too, each with one of its
/// values. One that needs another choice goes with that choice. A job that a
/// video step cannot do is no value, but one that another step does stays, and
/// stops the run.
fn for_row(options: &Map<String, Value>, row: &Value, clips: Option<&VideoModel>) -> Map<String, Value> {
    let mut fitted = Map::new();
    for (key, value) in options.iter().filter(|(_, value)| is_set(value)) {
        let Some(listed) = parameters(row).get(key).filter(|listed| listed.is_object() || listed.is_array()) else { continue };
        if clips.is_some() && is_other_talk(row, key, value) {
            continue;
        }
        let ty = listed["type"].as_str().unwrap_or_default();
        let choices = || choices_of(listed, None).into_iter().map(|(value, _)| value);
        // Several of a list, such as the file types of a 3D model.
        let several = match ty {
            "multiselect" => Some(choices().map(Value::from).collect()),
            "array" => listed["items"]["enum"].as_array().cloned(),
            _ => None,
        };
        if let Some(several) = several {
            let kept: Vec<Value> = value.as_array().into_iter().flatten().filter(|value| several.contains(value)).cloned().collect();
            if !kept.is_empty() {
                fitted.insert(key.clone(), kept.into());
            }
            continue;
        }
        let all: Vec<String> = Some(()).filter(|()| matches!(ty, "select" | "string" | "text")).into_iter().flat_map(|()| choices()).collect();
        let values: Vec<String> = all.iter().filter(|value| clips.is_none_or(|clips| clips.can_do(key, value))).cloned().collect();
        if all.is_empty() || values.contains(&value_text(value)) || clips.is_some_and(|clips| clips.has_lost_mode(key, value)) {
            fitted.insert(key.clone(), value.clone());
        } else if values.len() > 1 {
            let default = default_of(row, key).map_or_else(|| values[0].clone(), value_text);
            fitted.insert(key.clone(), from_list(value, &values, Some(&default)));
        } // One value alone is no choice, so it is left to the model.
    }
    // Each is taken away at once, so that one that needed it goes too.
    for key in fitted.keys().cloned().collect::<Vec<_>>() {
        if !is_shown(row, &fitted, &key) {
            fitted.shift_remove(&key);
        }
    }
    fitted
}
