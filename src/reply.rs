//! What an answer holds that several models or servers write in different
//! ways.

use crate::unset::js_trim;
use serde_json::Value;

/// The text of a chat answer, or None when it has none. Some send it as a
/// list of texts, or of parts with a text.
pub(crate) fn reply_text(content: &Value) -> Option<String> {
    match content {
        Value::String(text) => Some(text.clone()),
        Value::Array(parts) => Some(parts.iter().filter_map(|part| part.as_str().or_else(|| part["text"].as_str())).collect()),
        _ => None,
    }
}

/// The first of these places in an answer that can be a link: a text that is
/// not blank. A number or an object is no result that could be opened.
pub(crate) fn first_link<'v>(answer: &'v Value, places: &[&str]) -> Option<&'v str> {
    places.iter().filter_map(|place| answer.pointer(place)?.as_str()).find(|link| !js_trim(link).is_empty())
}
