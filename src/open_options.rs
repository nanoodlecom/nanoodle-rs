//! Options of a model whose text an earlier step still has to write, on wires
//! into `modelOpts.<key>` or `modelOpts`. What a step needs can depend on them. A step
//! is refused only when it would fail with the saved value and with every
//! choice there is. Its real texts are checked when its turn comes.

use crate::nodes::model_of;
use crate::setting_kit::SettingKit;
use crate::setting_ports::option_key;
use crate::video::{model_opts, parameters};
use crate::video_jobs::{option_values, JOB_KEYS};
use crate::wired_settings::{fill_wired_settings, option_choices};
use crate::{Node, Result};
use serde_json::{Map, Value};

/// More combinations than this are left to the turn of the step.
const MOST_TRIES: usize = 500;

/// Do `check` for the model options of a step, with each set of them that it
/// can still get. Fails with the first failure when all of them fail. `node`
/// has its fields as far as they are known, and `pending` are the ports whose
/// text is still to come.
pub(crate) fn check_each_option(
    node: &Node, pending: &[&str], catalog: Option<&Value>, check: impl Fn(&Map<String, Value>) -> Result<()>,
) -> Result<()> {
    let first = check(&model_opts(node));
    let Err(first) = first else { return Ok(()) };
    let mut ports = pending.iter().copied().filter(|port| option_key(port).is_some()).peekable();
    let Some(kit) = ports.peek().and_then(|_| SettingKit::new(&node.ty, &model_of(node), catalog)) else { return Err(first) };
    let mut tries: Vec<Vec<(String, String)>> = vec![Vec::new()];
    for port in ports {
        let choices = option_choices(port, &kit);
        tries = tries.into_iter().flat_map(|texts| {
            let with = |text: &String| texts.iter().cloned().chain([(port.to_owned(), text.clone())]).collect();
            let more: Vec<_> = choices.iter().map(with).collect();
            std::iter::once(texts).chain(more)
        }).collect();
        if tries.len() > MOST_TRIES {
            return Ok(());
        }
    }
    let is_fine = |texts: &Vec<(String, String)>| {
        let mut node = node.clone();
        fill_wired_settings(&mut node, texts, Some(&kit)).and_then(|()| check(&model_opts(&node))).is_ok()
    };
    if tries[1..].iter().any(is_fine) { Ok(()) } else { Err(first) }
}

/// A video step may get its entire options object from a wire. Only the job
/// and the settings that show or hide ports matter for the preflight check.
pub(crate) fn check_each_job(row: &Value, check: impl Fn(&Map<String, Value>) -> Result<()>) -> Result<()> {
    let params = parameters(row);
    let mut keys: Vec<&str> = JOB_KEYS.into_iter().chain(["people", "task"]).collect();
    for parameter in params.as_object().into_iter().flat_map(Map::values) {
        if let Some(when) = parameter["showWhen"].as_object() {
            for key in when.keys() {
                if !keys.contains(&key.as_str()) {
                    keys.push(key);
                }
            }
        }
    }
    let mut tries = vec![Map::new()];
    for key in keys {
        let values: Vec<Value> = if matches!(params[key]["type"].as_str(), Some("switch" | "boolean")) {
            vec![true.into(), false.into()]
        } else {
            option_values(row, key).into_iter().map(Value::from).collect()
        };
        if values.len() >= MOST_TRIES / tries.len() {
            return Ok(());
        }
        for index in 0..tries.len() {
            for value in &values {
                let mut options = tries[index].clone();
                options.insert(key.into(), value.clone());
                tries.push(options);
            }
        }
    }
    let Err(first) = check(&tries[0]) else { return Ok(()) };
    if tries[1..].iter().any(|options| check(options).is_ok()) { Ok(()) } else { Err(first) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NanoodleError;
    use serde_json::json;
    use std::cell::Cell;

    #[test]
    fn a_pending_job_can_change_which_ports_are_available() {
        let row = json!({"supported_parameters":{"parameters":{
            "mode":{"options":[{"value":"clip"},{"value":"talking-avatar"}]},
            "with_audio":{"type":"boolean"}, "audio":{"showWhen":{"with_audio":true}}
        }}});
        assert!(check_each_job(&row, |options| {
            if options.get("mode") == Some(&json!("talking-avatar")) && options.get("with_audio") == Some(&json!(true)) {
                Ok(())
            } else {
                Err(NanoodleError::new("no sound"))
            }
        }).is_ok());
        let error = check_each_job(&row, |options| Err(NanoodleError::new(json!(options).to_string()))).unwrap_err();
        assert_eq!(error.message, "{}");
    }

    #[test]
    fn too_many_jobs_are_left_to_runtime() {
        let row = json!({"supported_parameters":{"mode":{"options":vec![json!({"value":"clip"}); MOST_TRIES]}}});
        assert!(check_each_job(&row, |_| panic!("too many combinations")).is_ok());
    }

    #[test]
    fn up_to_500_sets_of_open_options_are_tried() {
        let menu = json!({ "type": "select", "options": [{ "value": "1" }, { "value": "2" }, { "value": "3" }, { "value": "4" }] });
        let catalog = json!({ "video": [{ "id": "m1", "supported_parameters": { "parameters": { "a": menu, "b": menu, "c": menu, "d": menu } } }] });
        let Value::Object(fields) = json!({ "model": "m1", "modelOpts": { "a": "4" } }) else { unreachable!() };
        let node = Node { id: "n".into(), ty: "tvideo".into(), name: None, fields: fields, unknown: false };
        let tried = |keys: &[&str], works: fn(&Map<String, Value>) -> bool| {
            let (count, ports) = (Cell::new(0), keys.iter().map(|key| format!("modelOpts.{key}")).collect::<Vec<_>>());
            let ports: Vec<&str> = ports.iter().map(String::as_str).collect();
            let done = check_each_option(&node, &ports, Some(&catalog), |options| {
                count.set(count.get() + 1);
                if works(options) { Ok(()) } else { Err(NanoodleError::new(json!(options).to_string())) }
            });
            (count.get(), done.err().map(|error| error.message))
        };
        let saved = Some(r#"{"a":"4"}"#.to_owned());
        let never = |_: &Map<String, Value>| false;
        assert_eq!(tried(&[], never), (1, saved.clone()));
        // The saved value first, and its problem is the one that is told.
        assert_eq!(tried(&["a"], never), (5, saved.clone()));
        assert_eq!(tried(&["a", "b", "c"], never), (125, saved));
        // 625 are left to the turn of the step.
        assert_eq!(tried(&["a", "b", "c", "d"], never).1, None);
        assert_eq!(tried(&["a", "b"], |options| options["a"] == "2" && options.get("b").is_some_and(|b| b == "3")).1, None);
    }
}
