//! What a 3D model is asked with: the views, the reference picture and the
//! settings, under the names that its catalog row lists. The checks before a
//! run and the step share this.

use crate::link_only::{takes_links_only, Address};
use crate::mesh_file::written;
use crate::model_lists::no_entry;
use crate::model_rules::{lookup, FBX_QUADS, MESH_KINDS, MESH_MODE_MODELS, ONE_MESH_FORMAT};
use crate::nodes::model_of;
use crate::spec::port_number;
use crate::unset::{js_space, js_trim};
use crate::values::{has_prefix, js_string, truthy, value_text};
use crate::video::parameters;
use crate::video_jobs::{default_of, is_one_of, is_set};
use crate::video_reference::is_link_only;
use crate::{cat_item, ErrorCode, Link, NanoodleError, Node, Result};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// The model of a 3D step that names none.
pub(crate) const MODEL3D_DEFAULT: &str = "tripo3d/v2.5";

/// The model a 3D step uses. A blank field means the default, as in the
/// editor.
pub(crate) fn model3d_model(node: &Node) -> String {
    Some(model_of(node)).filter(|model| !model.is_empty()).unwrap_or_else(|| MODEL3D_DEFAULT.into())
}

/// What a 3D model reads: a picture, text, or a mesh to work on. Without a
/// catalog, the models that take no text or that need a mesh are known by
/// name. None for the mesh means that nobody knows: a wired one goes out, but
/// none is asked for.
pub(crate) fn model3d_input_mods(catalog: Option<&Value>, model: &str) -> (bool, bool, Option<bool>) {
    if let Some(item) = row_of(catalog, model) {
        let listed = ["/modalities", "/architecture/input_modalities"].iter().find_map(|place| item.pointer(place)?.as_array());
        let has = |kind: &str| listed.is_some_and(|listed| listed.iter().any(|entry| entry == kind));
        let kinds = (has("image"), has("text"), has("3d"));
        if kinds != (false, false, false) {
            return (kinds.0, kinds.1, Some(kinds.2));
        }
    }
    match model {
        MODEL3D_DEFAULT => (true, false, Some(false)),
        "wavespeed-ai/hunyuan-3d-v3.1-rapid" => (true, true, Some(false)),
        "hyper3d/rigging" => (true, false, Some(true)),
        "hyper3d/lowpoly" => (true, true, Some(true)),
        "tripo3d/segment" => (false, false, Some(true)),
        _ => (true, true, None),
    }
}

pub(crate) fn row_of<'c>(catalog: Option<&'c Value>, model: &str) -> Option<&'c Value> {
    cat_item(catalog?, "model3d", model)
}

fn parameter<'c>(row: Option<&'c Value>, key: &str) -> Option<&'c Value> {
    parameters(row?).get(key).filter(|listed| !listed.is_null())
}

fn unsupported(message: impl Into<String>) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::UnsupportedModelInput, message)
}

fn missing(message: impl Into<String>) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::MissingInput, message)
}

// ------------------------------------------------------------------ pictures

/// How a model takes several pictures.
struct Views {
    key: &'static str,
    min: usize,
    max: usize,
    /// Each picture goes out with its side.
    named: bool,
    /// What the ports show, in order, when the model names it: `image` is the
    /// first, `imageN` the Nth.
    sides: Option<Vec<String>>,
}

impl Views {
    /// None when the model takes one picture.
    fn of(row: Option<&Value>) -> Option<Self> {
        let key = ["images", "image_urls", "view_images", "multiview_image_urls"].into_iter()
            .find(|key| parameter(row, key).is_some_and(|listed| listed["type"] == "array"))?;
        let listed = parameter(row, key)?;
        let count = |name: &str| listed[name].as_f64().filter(|count| count.fract() == 0.0).map(|count| count.max(0.0) as usize);
        Some(match listed["items"]["properties"]["view"]["enum"].as_array() {
            Some(views) => {
                let sides: Vec<String> = std::iter::once("front".to_owned()).chain(views.iter().map(value_text)).collect();
                Views { key, min: 1, max: sides.len(), named: true, sides: Some(sides) }
            }
            None => Views {
                key, min: count("minItems").unwrap_or(1), max: count("maxItems").unwrap_or(4), named: false,
                sides: sides_in(&value_text(&listed["description"]).to_lowercase()),
            },
        })
    }
}

/// The order of the sides in a description, such as "front, back, left".
fn sides_in(description: &str) -> Option<Vec<String>> {
    description.match_indices("front").filter(|(at, _)| !description[..*at].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_')).find_map(|(at, _)| {
        let mut sides = vec!["front".to_owned()];
        let mut rest = &description[at + "front".len()..];
        while let Some((side, after)) = ["back", "left", "right", "top", "bottom"].iter()
            .find_map(|side| Some((side, rest.strip_prefix(", ")?.strip_prefix(side)?)))
        {
            sides.push(side.to_string());
            rest = after;
        }
        (sides.len() > 1).then_some(sides)
    })
}

/// Do all pictures of a list go to this model, one after the other? Without
/// its row nobody knows, and `plan_pictures` refuses them.
pub(crate) fn in_any_order(row: Option<&Value>) -> bool {
    row.is_none() || Views::of(row).is_some_and(|views| views.sides.is_none())
}

/// Can only the row of its model say how to send what this wire brings to a
/// 3D step? A single picture at `image` has one name everywhere.
pub(crate) fn needs_model3d_row(link: &Link) -> bool {
    link.to_port == "reference" || port_number(&link.to_port, "image").is_some_and(|number| number > 1 || link.from_port == "images")
}

/// A wired picture: the number of its port, and its place in the list there.
type Picture = (usize, usize);

/// Which picture goes where.
#[derive(Default)]
pub(crate) struct Plan {
    /// The single picture.
    pub image: Option<Picture>,
    /// The ones in the list `key`, each with its side when the model asks for
    /// it.
    pub views: Vec<(Picture, Option<String>)>,
    key: &'static str,
    /// The name of the reference picture.
    reference: Option<&'static str>,
    /// The pictures of lists that are too many.
    pub left: usize,
}

/// What a step has for its model.
pub(crate) struct Wired {
    /// How many pictures come at each image port, by its number, and 0 when
    /// only the run can tell.
    pub counts: BTreeMap<usize, usize>,
    pub mesh: bool,
    pub reference: bool,
}

/// Fails when the model cannot take the pictures as they are wired: it would
/// be paid for a result that lacks one.
pub(crate) fn plan_pictures(catalog: Option<&Value>, model: &str, wired: &Wired) -> Result<Plan> {
    let row = row_of(catalog, model);
    let (takes_image, _, takes_mesh) = model3d_input_mods(catalog, model);
    // The website leaves out the picture at `image` for such a model and says
    // so. It refuses the others, and so do we.
    if !takes_image && wired.counts.keys().any(|port| *port > 1) {
        return Err(unsupported("this 3D model takes no pictures — remove the image wires, or pick a model that does"));
    }
    if wired.mesh && takes_mesh == Some(false) {
        return Err(unsupported("Choose a model that accepts a 3D file."));
    }
    let ports: Vec<usize> = wired.counts.keys().copied().filter(|_| takes_image).collect();
    if row.is_none() && (wired.reference || ports.iter().any(|port| *port > 1 || wired.counts[port] != 1)) {
        return Err(no_entry("3D", catalog.map(|catalog| &catalog["model3d"]), model));
    }
    let views = Views::of(row);
    let mut plan = Plan { image: ports.first().map(|port| (*port, 0)), ..Plan::default() };
    if wired.reference {
        plan.reference = ["texture_image", "texture_image_url", "style_image", "ref_image"].into_iter().find(|key| parameter(row, key).is_some());
        if plan.reference.is_none() {
            return Err(unsupported("this 3D model takes no reference picture — remove that wire, or pick a model that does"));
        }
    }
    let sides = views.as_ref().and_then(|views| views.sides.as_deref());
    if let Some(sides) = sides.filter(|_| ports.first().is_some_and(|first| *first != 1)) {
        return Err(missing(format!("connect the {} to the image port too — the other views cannot be sent without it", view(&sides[0]))));
    }
    // Of a list, only the first picture goes to a port that stands for one
    // side, or for the only picture.
    let takes_lists = in_any_order(row);
    let pictures: Vec<Picture> = ports.iter().flat_map(|port| (0..if takes_lists { wired.counts[port].max(1) } else { 1 }).map(|nth| (*port, nth))).collect();
    if pictures.len() < 2 {
        return Ok(plan);
    }
    if wired.mesh && views.as_ref().is_none_or(|views| views.key != "multiview_image_urls") {
        return Err(unsupported("this model takes a 3D file or several pictures, not both — remove one of them"));
    }
    let Some(Views { key, min, max, named, .. }) = views else {
        return Err(unsupported(format!("this 3D model takes one picture, and {} are wired — remove the others, or pick a model that takes several", ports.len())));
    };
    if (if named { ports[ports.len() - 1] } else { ports.len() }) > max {
        return Err(unsupported(format!("this 3D model takes at most {max} pictures — remove the others, or pick a model that takes more")));
    }
    if plan.reference == Some("texture_image_url") && parameter(row, "texture_image_urls").is_some() {
        plan.reference = Some("texture_image_urls");
    }
    plan.key = key;
    if named {
        plan.views = pictures[1..].iter().map(|(port, nth)| ((*port, *nth), sides.map(|sides| sides[port - 1].clone()))).collect();
        return Ok(plan);
    }
    if let Some((_, gap)) = sides.unwrap_or_default().iter().enumerate().find(|(index, _)| *index < ports.len() && !ports.contains(&(index + 1))) {
        return Err(missing(format!("connect the {} too — this model takes the views in a fixed order", view(gap))));
    }
    if pictures.len() < min && wired.counts.values().all(|count| *count > 0) {
        return Err(missing(format!("this 3D model needs at least {min} pictures, or a single one")));
    }
    plan.image = None;
    plan.left = pictures.len().saturating_sub(max);
    plan.views = pictures.into_iter().take(max).map(|picture| (picture, None)).collect();
    Ok(plan)
}

fn view(side: &str) -> String {
    format!("{} view", side.replace('_', " "))
}

/// When a model was wired in, the ports still show the sides of the one that
/// was chosen in the step. Where both name their sides, each picture moves to
/// the port that has its side on the model that runs. Gives the new name of a
/// port, and None when all of them stay.
pub(crate) fn view_mover(chosen: &Node, runs: &Node, catalog: Option<&Value>) -> Option<impl Fn(&str) -> Result<String>> {
    let sides = |node: &Node| Views::of(row_of(catalog, &model_of(node)))?.sides;
    let (from, to, model) = (sides(chosen)?, sides(runs)?, model_of(runs));
    (from != to).then_some(move |port: &str| {
        let Some(side) = port_number(port, "image").and_then(|number| from.get(number.max(1) as usize - 1)) else { return Ok(port.to_owned()) };
        match to.iter().position(|other| other == side) {
            Some(0) => Ok("image".into()),
            Some(place) => Ok(format!("image{}", place + 1)),
            None => Err(unsupported(format!("the model {model} takes no {} — remove that wire, or name another model", view(side)))),
        }
    })
}

// ------------------------------------------------------------------ settings

/// What a step has set, without the settings that only count beside another
/// one that is set differently. Its card does not show those, and the model may
/// refuse them. `idle` hears of each that is left out, with what it needs. A
/// 3D file decides the mode of the models that have one for it.
pub(crate) fn settings_in_use(
    options: Map<String, Value>, catalog: Option<&Value>, model: &str, has_mesh: bool, mut idle: impl FnMut(&str, &[(String, Value)]),
) -> Map<String, Value> {
    let mut settings = options.clone();
    if has_mesh && MESH_MODE_MODELS.contains(&model) {
        settings.insert("input_mode".into(), "mesh".into());
    }
    let Some(row) = row_of(catalog, model) else { return settings };
    for (key, value) in &options {
        let listed = &parameters(row)[key];
        let mut beside: Map<String, Value> = listed["requires"].as_str().map(|other| (other.to_owned(), true.into())).into_iter().collect();
        beside.extend(listed["showWhen"].as_object().cloned().unwrap_or_default());
        if beside.iter().all(|(key, allowed)| is_one_of(row, &settings, key, allowed)) {
            continue;
        }
        settings.shift_remove(key);
        if is_set(value) && js_string(value) != default_of(row, key).map(js_string).unwrap_or_default() {
            idle(key, &beside.into_iter().collect::<Vec<_>>());
        }
    }
    settings
}

/// The settings of a request: without what the views replace, and with the
/// pictures in their places.
pub(crate) fn place_pictures(settings: &Map<String, Value>, plan: &Plan, url_of: impl Fn(Picture) -> Value, reference: Value) -> Map<String, Value> {
    let mut placed = settings.clone();
    if !plan.views.is_empty() {
        for key in ["images", "image_urls", "imageDataUrl", "image_url"] {
            placed.shift_remove(key);
        }
        let views = plan.views.iter().map(|(picture, side)| match side {
            Some(side) => {
                placed.shift_remove(&format!("view_{side}"));
                json!({ "view": side, "image_url": url_of(*picture) })
            }
            None => url_of(*picture),
        }).collect();
        placed.insert(plan.key.into(), views);
    }
    if let Some(key) = plan.reference {
        placed.insert(key.into(), if key == "texture_image_urls" { json!([reference]) } else { reference });
    }
    placed
}

/// A setting that must be a list or an object and is still text has a mistake
/// in its JSON.
pub(crate) fn check_json_settings(settings: &Map<String, Value>, plan: &Plan, catalog: Option<&Value>, model: &str) -> Result<()> {
    let row = row_of(catalog, model);
    for (key, _) in place_pictures(settings, plan, |_| Value::Null, Value::Null).iter().filter(|(_, value)| value.is_string()) {
        let Some(listed) = parameter(row, key).filter(|listed| listed["type"] == "array" || listed["type"] == "object") else { continue };
        let label = listed["label"].as_str().filter(|label| !label.is_empty()).unwrap_or(key);
        return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, format!("there is a mistake in the JSON of \"{label}\"")));
    }
    Ok(())
}

/// Meshy N1 paints from a picture. `has_picture`: one is wired.
pub(crate) fn check_paint_model(settings: &Map<String, Value>, has_picture: bool, catalog: Option<&Value>, model: &str) -> Result<()> {
    let paints = settings.get("texture_model").is_some_and(|painter| painter == "meshy-n1")
        && settings.get("should_texture").is_none_or(|paints| value_text(paints) != "false") && parameter(row_of(catalog, model), "texture_model").is_some();
    if paints && !has_picture {
        return Err(missing("Meshy N1 paints from a picture. Connect one, or pick another texture model."));
    }
    Ok(())
}

// ------------------------------------------------------------ who opens it

/// Does this wire bring a link to a 3D file as text to the `model` port of a
/// 3D step, and not the name of a model? `text` gives what it brings, where
/// that is known.
pub(crate) fn is_mesh_link(node: &Node, link: &Link, text: impl FnOnce() -> Option<String>) -> bool {
    node.ty == "model3d" && link.to_port == "model" && text().is_some_and(|text| {
        let link = js_trim(&text);
        has_prefix(link, "https://") && link.len() > "https://".len() && !link.contains(js_space)
    })
}

/// The kinds of 3D file that a step opens here on this port. None when it opens
/// none.
fn reads(ty: &str, port: &str) -> Option<&'static [&'static str]> {
    match ty {
        "render3d" if port == "model" => Some(&["GLB", "GLTF"]),
        "slice-3d" if port == "model" => Some(&["GLB", "GLTF", "PLY"]),
        "game" if port_number(port, "mesh").is_some() => Some(&["GLB"]),
        "skeleton" | "localskeleton" | "moveset" | "build3d" | "animated" | "facerig" | "lipsync3d" if port == "mesh" => Some(&["GLB"]),
        _ => None,
    }
}

/// Refuse a 3D file that this step or its model cannot open. A paid step would
/// send it for nothing. `ports` are those with a wire, `meshes` tells the kinds
/// of file that the wires into a port bring, "" where nobody knows, and `link`
/// what comes at the port `model`.
pub(crate) fn check_meshes<'p>(
    node: &Node, mut ports: impl Iterator<Item = &'p str>, meshes: impl Fn(&str) -> Vec<&'static str>, link: Option<Address>, catalog: Option<&Value>,
) -> Result<()> {
    let model = model_of(node);
    let is_model = node.ty == "model3d";
    if is_model && link == Some(Address::File) && parameter(row_of(catalog, &model), "model_url").is_some_and(is_link_only) {
        return Err(takes_links_only("model"));
    }
    let reads = |port: &str| if is_model { MESH_KINDS.iter().find(|(is_it, _)| port == "model" && is_it(&model)).map(|(_, kinds)| *kinds) } else { reads(&node.ty, port) };
    let wrong = ports.find_map(|port| {
        let kinds = reads(port)?;
        Some((meshes(port).into_iter().find(|held| !held.is_empty() && !kinds.contains(&&*held.to_uppercase()))?, kinds))
    });
    let Some((held, kinds)) = wrong else { return Ok(()) };
    let kinds: Vec<String> = kinds.iter().map(|kind| written(&kind.to_lowercase())).collect();
    Err(NanoodleError::with_code(if is_model { ErrorCode::UnsupportedModelInput } else { ErrorCode::MediaFailed }, format!(
        "This 3D file is {}, and {} takes {}. Save it as GLB, or convert it with a 3D model step first.", written(held), node.display_name(), kinds.join(", ")
    )))
}

/// A step that opens the 3D file of this one: its name, and the kinds that it
/// reads.
pub(crate) type Reader = (String, &'static [&'static str]);

pub(crate) fn mesh_readers(leads_to: &[(&Link, &Node)]) -> Vec<Reader> {
    leads_to.iter().filter(|(link, _)| link.from_port == "model")
        .filter_map(|(link, node)| Some((node.display_name(), reads(&node.ty, &link.to_port)?))).collect()
}

/// The only kind of file that a model makes. Tripo makes its quad meshes as
/// FBX.
fn only_format(settings: &Map<String, Value>, model: &str) -> Option<&'static str> {
    let is_quad = truthy(settings.get("quad")).is_some_and(|quad| quad != "false");
    if is_quad && FBX_QUADS.contains(&model) { Some("FBX") } else { lookup(ONE_MESH_FORMAT, model) }
}

/// What to say when the next step cannot open what this model makes. The file
/// is still good to save, so the run goes on.
pub(crate) fn unopened_mesh(settings: &Map<String, Value>, model: &str, readers: &[Reader]) -> Option<String> {
    let made = only_format(settings, model)?;
    let (name, _) = readers.iter().find(|(_, reads)| !reads.contains(&made))?;
    Some(if made == "FBX" {
        format!("Quads make this an FBX file, which {name} can’t open. Turn quads off.")
    } else {
        format!("This model makes a {made} file, which {name} can’t open. Pick another model.")
    })
}

/// A setting that goes out with another value.
pub(crate) struct Changed {
    pub key: String,
    pub value: Value,
    pub was: Value,
    /// The kind of file that the next step opens.
    pub opens: &'static str,
}

/// The setting to change so that the model is exported as GLB, or as glTF
/// where it has no GLB and one of the next steps reads that. None when it is
/// already, or cannot be.
pub(crate) fn glb_setting(settings: &Map<String, Value>, row: Option<&Value>, model: &str, readers: &[Reader]) -> Option<Changed> {
    if readers.is_empty() || only_format(settings, model).is_some() {
        return None;
    }
    let row = row?;
    let value_of = |option: &Value| option.get("value").filter(|value| !value.is_null()).unwrap_or(option).clone();
    let is_kind = |option: &Value, kind: &str| value_text(&value_of(option)).eq_ignore_ascii_case(kind);
    for (key, listed) in parameters(row).as_object()? {
        let is_format = key == "format" || key.ends_with("_format") || key == "target_formats";
        let Some(options) = listed["options"].as_array().filter(|_| is_format) else { continue };
        let found = ["GLB", "GLTF"].into_iter().filter(|kind| readers.iter().any(|(_, reads)| reads.contains(kind)))
            .find_map(|kind| Some((kind, value_of(options.iter().find(|option| is_kind(option, kind))?))));
        let Some((opens, value)) = found else { continue };
        let was = [settings.get(key), row["supported_parameters"]["defaults"].get(key), listed.get("default")].into_iter().flatten().find(|was| !was.is_null());
        let changed = |value: Value, was: &Value| Some(Changed { key: key.clone(), value, was: was.clone(), opens });
        match was {
            Some(was @ Value::Array(chosen)) if listed["type"] == "multiselect" => {
                if !chosen.is_empty() && !chosen.iter().any(|option| is_kind(option, opens)) {
                    return changed(chosen.iter().cloned().chain([value]).collect(), was);
                }
            }
            Some(was) if listed["type"] != "multiselect" && *was != "" && !is_kind(was, opens) => return changed(value, was),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(views: Value, ports: &[usize]) -> std::result::Result<Plan, String> {
        let catalog = json!({ "model3d": [{ "id": "m", "supported_parameters": { "parameters": { "images": views } } }] });
        let counts = ports.iter().map(|port| (*port, 1)).collect();
        plan_pictures(Some(&catalog), "m", &Wired { counts, mesh: false, reference: false }).map_err(|error| error.message)
    }

    #[test]
    fn a_model_gets_as_many_views_as_it_takes() {
        let four = json!({ "type": "array", "minItems": 2, "maxItems": 4 });
        let sent = plan(four.clone(), &[1, 2, 4]).unwrap();
        assert_eq!((sent.image, sent.key), (None, "images"));
        assert_eq!(sent.views.iter().map(|((port, _), _)| *port).collect::<Vec<_>>(), [1, 2, 4]);
        let sent = plan(four.clone(), &[1]).unwrap();
        assert_eq!((sent.image, sent.views.len()), (Some((1, 0)), 0));
        for (views, ports, why) in [
            (four, &[1, 2, 3, 4, 5][..], "at most 4 pictures"), (json!({ "type": "array", "minItems": 3 }), &[1, 2], "at least 3 pictures"),
            (json!({ "type": "string" }), &[1, 2, 3], "takes one picture, and 3 are wired"),
        ] {
            let error = plan(views, ports).err().unwrap();
            assert!(error.contains(why), "{error}");
        }
    }

    #[test]
    fn the_pictures_of_the_lists_go_out_one_after_the_other() {
        let loose = json!({ "type": "array", "minItems": 2, "maxItems": 3 });
        let sides = json!({ "type": "array", "minItems": 2, "maxItems": 3, "description": "Ordered views: front, left, back." });
        let sent = |views: &Value, counts: &[(usize, usize)]| {
            let catalog = json!({ "model3d": [{ "id": "m", "supported_parameters": { "parameters": { "images": views } } }] });
            let wired = Wired { counts: counts.iter().copied().collect(), mesh: false, reference: false };
            let plan = plan_pictures(Some(&catalog), "m", &wired).unwrap();
            (plan.image, plan.views.into_iter().map(|(picture, _)| picture).collect::<Vec<_>>(), plan.left)
        };
        assert_eq!(sent(&loose, &[(1, 2), (2, 1)]), (None, vec![(1, 0), (1, 1), (2, 0)], 0));
        assert_eq!(sent(&loose, &[(4, 2), (1, 2)]), (None, vec![(1, 0), (1, 1), (4, 0)], 1));
        assert_eq!(sent(&sides, &[(1, 5), (2, 1)]), (None, vec![(1, 0), (2, 0)], 0));
        assert_eq!(sent(&json!({ "type": "string" }), &[(1, 5)]), (Some((1, 0)), vec![], 0));
        // One that nobody has counted can bring the third picture that this
        // model needs.
        let three = json!({ "type": "array", "minItems": 3 });
        assert_eq!(sent(&three, &[(1, 0), (2, 1)]).1.len(), 2);
        assert_eq!(sent(&three, &[(1, 0)]).0, Some((1, 0)));
    }

    #[test]
    fn the_file_that_a_next_step_opens_is_asked_for() {
        const RENDER: &[&str] = &["GLB", "GLTF"];
        const GAME: &[&str] = &["GLB"];
        let setting = |formats: &Value, readers: &[&'static [&'static str]], settings: Value, model: &str| {
            let row = json!({ "id": model, "supported_parameters": { "parameters": { "target_formats": formats } } });
            let readers: Vec<Reader> = readers.iter().map(|reads| ("Next".to_owned(), *reads)).collect();
            glb_setting(settings.as_object().unwrap(), Some(&row), model, &readers).map(|changed| changed.value)
        };
        let choice = |options: &[&str]| {
            let listed: Vec<Value> = options.iter().map(|value| json!({ "value": value })).collect();
            json!({ "type": "select", "options": listed, "default": options[0] })
        };
        let (all, no_glb) = (choice(&["FBX", "glb", "GLTF"]), choice(&["FBX", "GLTF"]));
        assert_eq!(setting(&all, &[RENDER], json!({}), "m1"), Some(json!("glb")));
        assert_eq!(setting(&no_glb, &[RENDER], json!({}), "m1"), Some(json!("GLTF")));
        assert_eq!(setting(&no_glb, &[GAME], json!({}), "m1"), None);
        assert_eq!(setting(&no_glb, &[GAME, RENDER], json!({}), "m1"), Some(json!("GLTF")));
        assert_eq!(setting(&all, &[], json!({}), "m1"), None);
        let many = json!({ "type": "multiselect", "options": [{ "value": "fbx" }, { "value": "gltf" }], "default": ["fbx"] });
        assert_eq!(setting(&many, &[RENDER], json!({}), "m1"), Some(json!(["fbx", "gltf"])));
        // A quad mesh is an FBX whatever is asked for.
        assert_eq!(setting(&no_glb, &[RENDER], json!({ "quad": true }), "tripo3d/p2"), None);
        assert_eq!(setting(&no_glb, &[RENDER], json!({ "quad": "false" }), "tripo3d/p2"), Some(json!("GLTF")));
    }

    #[test]
    fn the_order_of_the_sides_is_read_from_a_description() {
        let sides = |text: &str| sides_in(text).map(|sides| sides.join(" "));
        assert_eq!(sides("in this order: front, left, back, right.").as_deref(), Some("front left back right"));
        assert_eq!(sides("the front view, or front, back").as_deref(), Some("front back"));
        for text in ["the front, then the back", "storefront, back", "front", ""] {
            assert_eq!(sides(text), None, "{text}");
        }
    }
}
