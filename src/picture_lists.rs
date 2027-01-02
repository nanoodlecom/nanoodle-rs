//! All the pictures of a step at once: a wire from its output `images` brings
//! them as a list. Which inputs take the whole list. Every other input takes
//! the first picture.

use crate::model3d_request::{in_any_order, row_of};
use crate::model_rules::{lookup, IMG_INPUT_ROLES};
use crate::nodes::model_of;
use crate::spec::port_number;
use crate::Node;
use serde_json::Value;

/// Does this input take a whole list? Not where each place has a meaning of
/// its own: a picture too many would push the next one into the wrong place.
/// `node` has its fields as they run.
pub(crate) fn takes_list(node: &Node, port: &str, catalog: Option<&Value>) -> bool {
    let is_one_of = |families: &[&str]| families.iter().any(|family| port_number(port, family).is_some());
    // The extra inputs of a video step that go out as one list. A keyframe is
    // a single picture with its time.
    if is_one_of(&["ref", "refvideo", "refaudio", "middle"]) {
        return true;
    }
    match node.ty.as_str() {
        "endpoint" => true,
        "model3d" => is_one_of(&["image"]) && in_any_order(row_of(catalog, &model_of(node))),
        "edit" => is_one_of(&["image"]) && lookup(IMG_INPUT_ROLES, &model_of(node)).is_none(),
        "composite" | "game" | "draw2d" | "build3d" | "trainnet" | "animated" => is_one_of(&["image"]),
        "llm" | "decide" => is_one_of(&["img"]),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picture_sets::count_pictures;
    use crate::spec::node_type_names;
    use serde_json::{json, Map};

    fn catalog() -> Value {
        let views = |id: &str, text: &str| json!({ "id": id, "supported_parameters": { "parameters": { "images": { "type": "array", "minItems": 2, "maxItems": 3, "description": text } } } });
        json!({ "model3d": [views("loose", "Pictures of one object."), views("sides", "Ordered views: front, left, back."), { "id": "single" }] })
    }

    fn takes(ty: &str, model: &str, port: &str) -> bool {
        let node = Node { id: "n".into(), ty: ty.into(), fields: Map::from_iter([("model".into(), model.into())]), name: None, unknown: false };
        takes_list(&node, port, Some(&catalog()))
    }

    #[test]
    fn the_inputs_of_every_step_type_that_take_a_whole_list() {
        let table: Value = serde_json::from_str(include_str!("../conformance/nodes.json")).unwrap();
        let names = |ty: &str, key: &str| table["nodes"][ty][key].as_array().unwrap().iter().map(|name| name.as_str().unwrap()).collect::<Vec<_>>();
        let taking: Vec<String> = node_type_names().into_iter().filter_map(|ty| {
            let families = names(ty, "inputPortFamilies").into_iter().map(|family| family[1..].replace("\\d*$", "2"));
            let ports: Vec<String> = names(ty, "inputPorts").into_iter().map(str::to_owned).chain(families).filter(|port| takes(ty, "single", port)).collect();
            (!ports.is_empty()).then(|| format!("{ty}: {}", ports.join(" ")))
        }).collect();
        assert_eq!(taking, [
            "animated: image2", "build3d: image2", "composite: image2", "decide: img2", "draw2d: image2", "edit: image2", "endpoint: audio image text video", "game: image2",
            "ivideo: middle2 ref2 refaudio2 refvideo2", "llm: img2", "trainnet: image2", "tvideo: ref2 refaudio2 refvideo2", "vedit: ref2 refaudio2 refvideo2",
        ]);
    }

    #[test]
    fn a_3d_model_takes_a_list_where_its_pictures_have_no_fixed_sides() {
        let of = |model, port| takes("model3d", model, port);
        assert_eq!([of("loose", "image"), of("loose", "image3"), of("loose", "reference")], [true, true, false]);
        assert_eq!([of("sides", "image"), of("single", "image")], [false, false]);
        // The step then refuses the list, and pays for no result that lacks a
        // picture.
        assert!(of("unknown", "image"));
    }

    #[test]
    fn a_list_that_nobody_can_count_is_one_picture_for_sure_and_can_be_more() {
        assert_eq!(count_pictures(2, &[("image", 3)]), (4, 4));
        assert_eq!(count_pictures(1, &[("image", 0)]), (1, 2));
    }
}
