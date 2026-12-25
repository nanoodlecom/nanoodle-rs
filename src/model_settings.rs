//! Settings of paid steps that only some models take. The catalog row of the
//! chosen model says whether it takes one, and with which values.

use crate::client::{cat_item, chat_model_can};
use crate::unset::js_trim;
use crate::values::{number, value_text};
use crate::Node;
use serde_json::{json, Value};

/// A chosen value that gave way to one the model offers.
#[derive(Debug, PartialEq)]
pub(crate) struct NotSent {
    field: &'static str,
    value: String,
    used: String,
}

impl NotSent {
    /// The warning about it.
    pub fn message(&self, model: &str) -> String {
        let start: String = self.value.chars().take(60).collect();
        format!("{} {} is not offered by {model}, so {} is used. Change or clear the setting.", self.field, json!(start), json!(self.used))
    }
}

/// The same text, or the same number ("3.0" is 3)?
fn is_same(value: &str, other: &str) -> bool {
    let number = |text: &str| number(&text.into());
    value == other || number(value).is_some_and(|value| number(other) == Some(value))
}

/// The reasoning effort that an LLM step asks for. A blank one is left to the
/// provider.
pub(crate) fn chat_settings(node: &Node, model: &str, catalog: Option<&Value>) -> (Option<String>, Option<NotSent>) {
    let value = node.field_str("reasoningEffort").map(|value| js_trim(&value).to_owned())
        .filter(|value| !value.is_empty() && value != "default" && chat_model_can(catalog, model, "reasoning"));
    let Some(value) = value else { return (None, None) };
    let listed = catalog.and_then(|catalog| cat_item(catalog, "chat", model)?.get("reasoning_efforts")?.as_array());
    let efforts: Vec<String> = listed.into_iter().flatten().map(value_text).collect();
    let offered = efforts.iter().find(|effort| is_same(&value, effort))
        .or_else(|| efforts.iter().find(|effort| *effort == "medium")).or(efforts.first());
    match offered {
        Some(used) if *used != value => (Some(used.clone()), Some(NotSent { field: "reasoningEffort", value, used: used.clone() })),
        _ => (Some(value), None),
    }
}
