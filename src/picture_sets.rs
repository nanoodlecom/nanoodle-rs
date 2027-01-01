//! Picture sets: an Image, Edit or Inpaint step can make several pictures at
//! once. `image` is the chosen one, `images` all of them, and picture1 to
//! picture99 one each, by their place in the answer. How many there will be is
//! known before the run in most cases, so that a wire from a picture that
//! nobody makes stops it before anything is paid.

use crate::model_lists::ModelClients;
use crate::nodes::model_of;
use crate::planned_settings::Settled;
use crate::setting_ports::option_key;
use crate::values::{number, whole_number};
use crate::video::model_opts;
use crate::{cat_item, ErrorCode, Link, NanoodleError, Node, Result};
use serde_json::{Map, Value};

/// Which picture of the set this output is, or None for another output.
pub(crate) fn picture_number(ty: &str, port: &str) -> Option<usize> {
    let digits = port.strip_prefix("picture").filter(|digits| makes_pictures(ty) && !digits.starts_with('0') && digits.len() <= 2)?;
    digits.bytes().all(|b| b.is_ascii_digit()).then(|| digits.parse().ok())?
}

fn makes_pictures(ty: &str) -> bool {
    matches!(ty, "image" | "edit" | "inpaint")
}

fn variations(node: &Node) -> i64 {
    whole_number(node.fields.get("variations"), 1).max(1)
}

/// What a catalog row says about how many pictures there are.
fn stated(row: &Value, key: &str) -> Option<i64> {
    row["supported_parameters"].get(key).and_then(number).map(|count| count as i64)
}

fn fixed_count(row: &Value) -> Option<i64> {
    stated(row, "fixed_image_count").filter(|fixed| *fixed > 1)
}

/// How many pictures a step asks its model for, which is what it pays for.
/// Some models always make the same number, and a conversion always makes one.
/// Without a catalog row nothing says what the model takes, so the step asks
/// for what is set.
pub(crate) fn pictures_asked(node: &Node, row: Option<&Value>) -> i64 {
    let Some(row) = row else { return variations(node) };
    if let Some(fixed) = fixed_count(row) {
        return fixed;
    }
    if model_opts(node).get("vector_operation").is_some_and(|operation| operation == "convert") {
        return 1;
    }
    variations(node).min(stated(row, "max_output_images").map_or(1, |most| most.max(1)))
}

/// The same number before the run, or None when only the run can tell: for a
/// model that the catalog does not have, one that splits a picture into layers
/// or makes a set of its own size, and while a wire still has to bring what
/// decides it.
fn pictures_planned(step: &Settled, catalog: Option<&Value>) -> Option<usize> {
    let Settled { node, later } = step;
    // The options of a model that decide how many pictures it makes.
    let decides = |port: &str| matches!(option_key(port), Some("vector_operation" | "nano_banana_3_mode"));
    if later.iter().any(|port| matches!(*port, "model" | "modelOpts") || decides(port)) {
        return None;
    }
    let model = model_of(node);
    let row = cat_item(catalog?, "image", &model)?;
    let id = model.to_ascii_lowercase();
    if id.contains("layer") || model_opts(node).get("nano_banana_3_mode").is_some_and(|mode| mode == "layer-decomposition") {
        return None;
    }
    let asked = pictures_asked(node, Some(row));
    if fixed_count(row).is_none() && (later.contains(&"variations") || asked == 1 && id.contains("sequential")) {
        return None;
    }
    usize::try_from(asked).ok()
}

/// Does it matter for the run how many pictures this step makes? Then its
/// model is looked up before the first payment.
pub(crate) fn counts_pictures<'l>(node: &Node, mut wires: impl Iterator<Item = &'l Link>) -> bool {
    makes_pictures(&node.ty) && (variations(node) > 1 || wires.any(|link| picture_number(&node.ty, &link.from_port).is_some_and(|number| number > 1)))
}

/// How many pictures the list `images` will bring: 1, or 0 when it can be
/// more. An edit can bring more than it was asked for.
pub(crate) fn planned_list(step: &Settled, catalog: Option<&Value>) -> usize {
    usize::from(list_asked_for(step, catalog) == 1)
}

/// The number that an Image step asks for, or 0. A model that takes no list is
/// not worth a set of pictures.
pub(crate) fn list_asked_for(step: &Settled, catalog: Option<&Value>) -> usize {
    if step.node.ty == "image" { pictures_planned(step, catalog).unwrap_or_default() } else { 0 }
}

/// How many pictures these ports bring at least when some of them bring a
/// list, and how many are likely: a list that nobody has counted yet, with 0,
/// can be enough for two.
pub(crate) fn count_pictures(ports: usize, lists: &[(&str, usize)]) -> (usize, usize) {
    let least = ports + lists.iter().map(|(_, count)| count.saturating_sub(1)).sum::<usize>();
    (least, if lists.iter().any(|(_, count)| *count == 0) { least.max(2) } else { least })
}

/// Fails for a wire that is sure to stay empty. `wires` are those into one
/// step, each with its source.
pub(crate) fn check_pictures_planned<'s>(wires: impl Iterator<Item = (&'s Link, &'s Settled<'s>)>, clients: &ModelClients) -> Result<()> {
    for (link, source) in wires {
        let Some(number) = picture_number(&source.node.ty, &link.from_port).filter(|number| *number > 1) else { continue };
        if let Some(planned) = pictures_planned(source, clients.catalog(&source.node)).filter(|planned| number > *planned) {
            return Err(NanoodleError::with_code(ErrorCode::MissingInput, format!(
                "There will be no picture {number}: {} is set to make {planned}. Change that or remove the wire.", source.node.display_name()
            )));
        }
    }
    Ok(())
}

/// Where the output of a finished step stands in what it made: a port, and
/// for one picture of a set its place in the list there. A picture that could
/// not be collected is no longer in `images`, and the ones after it keep their
/// number: `is_lost` says which those are.
pub(crate) fn place_of<'p>(ty: &str, out: &Map<String, Value>, port: &'p str, is_lost: impl Fn(usize) -> bool) -> (&'p str, Option<usize>) {
    match picture_number(ty, port) {
        // Nothing has this name, so a lost picture is not found.
        Some(number) if is_lost(number) => (port, None),
        Some(number) if out.get("images").is_some_and(Value::is_array) => {
            ("images", Some(number - 1 - (1..number).filter(|earlier| is_lost(*earlier)).count()))
        }
        Some(1) => ("image", None),
        _ => (port, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_lost_picture_leaves_its_number_empty() {
        let out = json!({ "image": "a", "images": ["a", "c"] });
        let out = out.as_object().unwrap();
        let at = |port| place_of("edit", out, port, |number| number == 2);
        assert_eq!([at("picture1"), at("picture2"), at("picture3")], [("images", Some(0)), ("picture2", None), ("images", Some(1))]);
        assert_eq!([at("image"), at("images")], [("image", None), ("images", None)]);
        assert_eq!(place_of("music", out, "picture1", |_| false), ("picture1", None));
    }

    #[test]
    fn a_picture_has_a_number_from_1_to_99() {
        for (port, number) in [("picture1", Some(1)), ("picture99", Some(99)), ("picture", None), ("picture0", None), ("picture01", None), ("picture100", None), ("picture+1", None)] {
            assert_eq!(picture_number("image", port), number, "{port}");
        }
        assert_eq!(picture_number("tvideo", "picture1"), None);
    }
}
