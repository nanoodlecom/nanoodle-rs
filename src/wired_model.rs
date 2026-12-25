//! A wire can name another model than the one whose settings are saved in the
//! step. What was saved for that one and means nothing to the new one is left
//! out for the run. The rest is fitted as always (`model_settings.rs`). A
//! model that the catalog does not list keeps everything.

use crate::image_options::fit_options;
use crate::model_settings::{reasons, refused_effort, shape_field};
use crate::nodes::model_of;
use crate::preflight::Changes;
use crate::source_shape::is_automatic;
use crate::unset::is_unset;
use crate::{Ctx, Node};
use serde_json::Value;

/// The catalog list with the models of a step type.
fn list_of(ty: &str) -> Option<&'static str> {
    match ty {
        "llm" => Some("chat"),
        "image" | "edit" | "inpaint" => Some("image"),
        _ => None,
    }
}

/// What to change in `node`, which has the model of the wire, and what to say
/// about it. `saved` is the step before any wire replaced a field, and `wired`
/// are the ports that a wire brought something to.
pub(crate) fn fit(ctx: &Ctx, saved: &Node, node: &Node, wired: &[&str]) -> (Changes, Option<String>) {
    let row_of = |node: &Node| ctx.cat_item(list_of(&node.ty)?, &model_of(node));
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
        return (changes, refused);
    }
    // The settings in modelOpts were chosen for the saved model, and so was
    // the shape. An older graph keeps its shape among the settings.
    let options = node.fields.get("modelOpts");
    let old_shape = options.and_then(|options| options.get("aspect_ratio")).filter(|shape| !is_unset(Some(shape)));
    if let Some(shape) = old_shape.filter(|_| is_unset(node.fields.get("aspect"))) {
        changes.insert("aspect".into(), Some(shape.clone()));
    }
    if !wired.contains(&"modelOpts") {
        changes.insert("modelOpts".into(), Some(fit_options(options, row.get("supported_parameters"), node.fields.get("size")).into()));
    }
    // A shape that is left to the saved model is a wish: the next model may
    // name it differently. One that came by wire was chosen for the next one.
    let next = shape_field(node, row);
    let chosen = if wired.contains(&next) { Some(next) } else { row_of(saved).map(|row| shape_field(node, row)) };
    let is_left_open = chosen.and_then(|field| node.fields.get(field)?.as_str()).is_some_and(is_automatic);
    if node.ty != "image" && node.fields.get("matchSource") != Some(&Value::Bool(false)) && is_left_open {
        changes.insert("matchSource".into(), Some(true.into()));
    }
    (changes, None)
}
