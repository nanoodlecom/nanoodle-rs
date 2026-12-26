//! Steps that only pass on, join, split or compare texts and stored values.

use crate::compare::compare;
use crate::documents::document_text;
use crate::inputs::Inputs;
use crate::io::choice_options;
use crate::nodes::NodeOutcome;
use crate::public_link::input_media;
use crate::requirements::mesh_source;
use crate::split_text::split_text;
use crate::step::Step;
use crate::texture_recipe::texture_recipe;
use crate::unset::js_trim;
use crate::values::{object, value_text};
use crate::{Node, Result};

pub(crate) fn run(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    // A saved file can have spaces around it.
    let file = |saved: String| if js_trim(&saved).len() < saved.len() { js_trim(&saved).to_owned() } else { saved };
    let (port, value) = match node.ty.as_str() {
        "upload" => ("image", match node.fields.get("image").and_then(texture_recipe) {
            Some(recipe) => step.drawings.picture(recipe)?,
            None => file(input_media(node, "image")?),
        }),
        "aupload" => ("audio", file(input_media(node, "audio")?)),
        "vupload" => ("video", file(input_media(node, "video")?)),
        "mupload" => ("model", file(mesh_source(node.fields.get("model"), node.fields.get("url"))?)),
        "dupload" => {
            let document = file(node.field_str("document").unwrap_or_default());
            // A PDF has no text.
            let text = document_text(&document);
            let mut out = object("document", document);
            out.extend(text.map(|text| ("text".to_owned(), text.into())));
            return Ok(NodeOutcome::Done(out));
        }
        "split" => {
            let parts = split_text(&node.fields, inputs.text("text").unwrap_or_default())?;
            return Ok(NodeOutcome::Done(parts.into_iter().map(|(name, text)| (name, text.into())).collect()));
        }
        "compare" => return Ok(NodeOutcome::Done(compare(node, inputs.text("text").unwrap_or_default())?)),
        "choice" => ("text", chosen_option(node)),
        "join" => {
            // Written in a one-line field, so a line break arrives as "\n".
            let separator = node.field_str("sep").unwrap_or_else(|| " ".into()).replace("\\n", "\n");
            let parts: Vec<String> = ["a", "b"].iter().filter_map(|port| inputs.get(port)).map(value_text)
                .filter(|part| !part.is_empty()).collect();
            ("text", parts.join(&separator))
        }
        _ => ("text", node.field_str("text").unwrap_or_default()),
    };
    Ok(NodeOutcome::Done(object(port, value)))
}

/// The option a Choice step passes on.
pub(crate) fn chosen_option(node: &Node) -> String {
    let options = choice_options(node.fields.get("options"));
    let selected = node.field_str("selected").filter(|selected| options.contains(selected));
    selected.or_else(|| options.into_iter().next()).unwrap_or_default()
}
