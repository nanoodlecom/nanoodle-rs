//! Wires that arrived but have nothing to say to the field they are wired to,
//! so the value typed there stays:
//!
//! - one from the text of an optional Text or Document input that was left
//!   empty
//! - one from the yes or no of a Decide or Compare that had no text to pass
//!   on, only its answer. It says whether the step runs. Where nothing is
//!   typed, the answer goes in, but not into a setting of the model: "yes" is
//!   no length.
//!
//! A data input has nothing typed below it, so it takes what comes. Two are
//! different: the prompt of a custom endpoint is also its text input, and a
//! Decide or Compare does not judge the answer of another one.

use crate::branches::answers_yes_no;
use crate::endpoint::takes_prompt;
use crate::engine::Source;
use crate::graph::is_field_wire;
use crate::inputs::Inputs;
use crate::setting_ports::is_setting_port;
use crate::values::is_blank;
use crate::{Link, Node};
use serde_json::Value;
use std::collections::HashMap;

/// Is this what an optional Text or Document input gives as text when it was
/// left empty?
pub(crate) fn is_quiet_text(source: &Node, port: &str, text: Option<&Value>) -> bool {
    port == "text" && matches!(source.ty.as_str(), "text" | "dupload") && source.optional() && is_blank(text)
}

/// Take the quiet wires out of those that brought `node` something.
pub(crate) fn leave_out(node: &Node, supplied: &mut Vec<(&Link, &Source)>) {
    let route = || Inputs::from(supplied.iter().filter(|(link, _)| matches!(link.to_port.as_str(), "url" | "mode"))
        .map(|(link, source)| (link.to_port.clone(), source.out[link.from_port.as_str()].clone())).collect::<HashMap<_, _>>());
    let text_is_prompt = node.ty == "endpoint" && supplied.iter().any(|(link, _)| link.to_port == "text") && takes_prompt(node, &route());
    supplied.retain(|(link, source)| {
        let field = match link.to_port.as_str() {
            "text" if text_is_prompt => Some("prompt"),
            port => is_field_wire(node, link, source.node).then_some(port),
        };
        if is_quiet_text(source.node, &link.from_port, source.out.get("text")) {
            return field.is_none();
        }
        let is_bare = answers_yes_no(source.node) && source.out["decision"]["bare"] == true && source.branch() == Some(&link.from_port);
        if !is_bare {
            return true;
        }
        if matches!(node.ty.as_str(), "decide" | "compare") && link.to_port == "text" || is_setting_port(&node.ty, &link.to_port) {
            return false;
        }
        field.and_then(|field| node.fields.get(field)).is_none_or(|typed| !typed.is_string() || is_blank(Some(typed)))
    });
}
