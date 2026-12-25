//! Wires that arrived but have nothing to say to the field they are wired to,
//! so the value typed there stays:
//!
//! - one from an optional Text step that was left empty
//! - one from the yes or no of a Decide that had no text to pass on, only its
//!   answer. It says whether the step runs. Where nothing is typed, the
//!   answer goes in.
//!
//! A data input has nothing typed below it, so it takes what comes. Two are
//! different: the prompt of a custom endpoint is also its text input, and a
//! Decide does not judge the answer of another one.

use crate::endpoint::takes_prompt;
use crate::engine::Source;
use crate::graph::is_field_wire;
use crate::inputs::Inputs;
use crate::values::is_blank;
use crate::{Link, Node};
use std::collections::HashMap;

/// Take the quiet wires out of those that brought `node` something.
pub(crate) fn leave_out(node: &Node, supplied: &mut Vec<(&Link, &Source)>) {
    let route = || Inputs::from(supplied.iter().filter(|(link, _)| matches!(link.to_port.as_str(), "url" | "mode"))
        .map(|(link, source)| (link.to_port.clone(), source.out[link.from_port.as_str()].clone())).collect::<HashMap<_, _>>());
    let text_is_prompt = node.ty == "endpoint" && supplied.iter().any(|(link, _)| link.to_port == "text") && takes_prompt(node, &route());
    supplied.retain(|(link, source)| {
        let field = match link.to_port.as_str() {
            "text" if text_is_prompt => Some("prompt"),
            port => is_field_wire(node, link).then_some(port),
        };
        if source.node.ty == "text" && source.node.optional() && is_blank(source.out.get("text")) {
            return field.is_none();
        }
        let is_answer = source.node.ty == "decide" && source.out["decision"]["bare"] == true && source.branch() == Some(&link.from_port);
        if !is_answer {
            return true;
        }
        if node.ty == "decide" && link.to_port == "text" {
            return false;
        }
        field.and_then(|field| node.fields.get(field)).is_none_or(|typed| !typed.is_string() || is_blank(Some(typed)))
    });
}
