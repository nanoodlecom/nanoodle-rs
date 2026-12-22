//! `--input` and `--set` values: plain text, `@path` for a file, and
//! `@@text` for text that starts with `@`.

use super::load::unreadable;
use nanoodle::{media_from_file, ErrorCode, Kind, NanoodleError, Result, Workflow};
use serde_json::Value;

/// Names with the values to run with.
pub type Values = Vec<(String, Value)>;

pub fn read_inputs(workflow: &Workflow, pairs: &[(String, String)]) -> Result<Values> {
    read(pairs, "--input", ErrorCode::InvalidInput, |name| workflow.find_input(name).map(|input| (input.node_id, input.kind)))
}

pub fn read_settings(workflow: &Workflow, pairs: &[(String, String)]) -> Result<Values> {
    read(pairs, "--set", ErrorCode::InvalidSetting, |name| workflow.find_setting(name).map(|setting| (setting.node_id, setting.kind)))
}

/// What a file holds follows from what it is for, not from its name.
fn read(pairs: &[(String, String)], flag: &str, not_text: ErrorCode, find: impl Fn(&str) -> Result<(String, Kind)>) -> Result<Values> {
    pairs.iter().map(|(name, value)| {
        let value = match value.strip_prefix('@') {
            None => Value::from(value.as_str()),
            Some(text) if text.starts_with('@') => text.into(),
            Some(path) => {
                let (node, kind) = find(name)?;
                if kind.is_media() {
                    media_from_file(path).map_err(|e| NanoodleError { message: format!("{flag} {name:?}: {}", e.message), ..e })?.into()
                } else {
                    let bytes = std::fs::read(path).map_err(|e| unreadable(&format!("{flag} {name:?} from"), path, &e))?;
                    let text = String::from_utf8(bytes).map_err(|_| NanoodleError {
                        message: format!("{flag} {name:?}: {path} is not UTF-8 text (node {node})"),
                        code: Some(not_text),
                        node_id: Some(node),
                        url: None,
                    })?;
                    text.into()
                }
            }
        };
        Ok((name.clone(), value))
    }).collect()
}
