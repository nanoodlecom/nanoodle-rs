//! The 3D model step: what a model is asked with. The views, the reference
//! picture and the settings go out under the names that its catalog row lists.
//! The checks before a run ask the same questions. What comes back is read in
//! `model3d_result.rs`.

use crate::inputs::Inputs;
use crate::media::Sizes;
use crate::model3d_result::{nothing_usable, outputs, Finished, Returns};
use crate::model_rules::{lookup, FBX_QUADS, MESH_MODE_MODELS, ONE_MESH_FORMAT};
use crate::nodes::pictures::{inline_length, send_pictures, text_length, Named};
use crate::nodes::{model_of, prompt_of, NodeOutcome};
use crate::result_files::ResultFiles;
use crate::spec::port_number;
use crate::step::Step;
use crate::unset::{js_space, js_trim};
use crate::values::{has_prefix, quoted_start, truthy, value_text};
use crate::video::{model_opts, note, parameters, run_job, VideoJob};
use crate::{cat_item, ErrorCode, Link, NanoodleError, Node, Result};
use serde_json::{json, Map, Value};
use std::borrow::Cow;

/// The model a 3D step uses. A blank field means the default, as in the
/// editor.
pub(crate) fn model3d_model(node: &Node) -> String {
    Some(model_of(node)).filter(|model| !model.is_empty()).unwrap_or_else(|| "tripo3d/v2.5".into())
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
        "tripo3d/v2.5" => (true, false, Some(false)),
        "wavespeed-ai/hunyuan-3d-v3.1-rapid" => (true, true, Some(false)),
        "hyper3d/rigging" => (true, false, Some(true)),
        "hyper3d/lowpoly" => (true, true, Some(true)),
        "tripo3d/segment" => (false, false, Some(true)),
        _ => (true, true, None),
    }
}

fn row_of<'c>(catalog: Option<&'c Value>, model: &str) -> Option<&'c Value> {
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

/// Which picture goes where. The numbers are those of the image ports.
#[derive(Default)]
pub(crate) struct Plan {
    /// The single picture.
    image: Option<usize>,
    /// The ones in the list `key`, each with its side when the model asks for
    /// it.
    views: Vec<(usize, Option<String>)>,
    key: &'static str,
    /// The name of the reference picture.
    reference: Option<&'static str>,
    /// Pictures that stay here because nothing is known about the model.
    left: usize,
}

/// What a step has for its model.
pub(crate) struct Wired {
    /// The numbers of the image ports that bring a picture, in order.
    pub pictures: Vec<usize>,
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
    if !takes_image && wired.pictures.iter().any(|port| *port > 1) {
        return Err(unsupported("this 3D model takes no pictures — remove the image wires, or pick a model that does"));
    }
    if wired.mesh && takes_mesh == Some(false) {
        return Err(unsupported("Choose a model that accepts a 3D file."));
    }
    let ports: &[usize] = if takes_image { &wired.pictures } else { &[] };
    let views = Views::of(row);
    let mut plan = Plan { image: ports.first().copied(), ..Plan::default() };
    if wired.reference {
        plan.reference = ["texture_image", "texture_image_url", "style_image", "ref_image"].into_iter().find(|key| parameter(row, key).is_some());
        if plan.reference.is_none() {
            return Err(unsupported(if row.is_some() {
                "this 3D model takes no reference picture — remove that wire, or pick a model that does"
            } else {
                "without a model catalog nanoodle cannot tell how this 3D model takes a reference picture — give one, or remove that wire"
            }));
        }
    }
    let sides = views.as_ref().and_then(|views| views.sides.as_deref());
    if ports.first().is_some_and(|first| *first != 1) {
        if let Some(sides) = sides {
            return Err(missing(format!("connect the {} to the image port too — the other views cannot be sent without it", view(&sides[0]))));
        }
        if row.is_none() {
            return Err(missing("connect the first view to the image port before adding other views"));
        }
    }
    let count = ports.len();
    if count < 2 {
        return Ok(plan);
    }
    if row.is_none() {
        plan.left = count - 1;
        return Ok(plan);
    }
    if wired.mesh && views.as_ref().is_none_or(|views| views.key != "multiview_image_urls") {
        return Err(unsupported("this model takes a 3D file or several pictures, not both — remove one of them"));
    }
    let Some(Views { key, min, max, named, .. }) = views else {
        return Err(unsupported(format!("this 3D model takes one picture, and {count} are wired — remove the others, or pick a model that takes several")));
    };
    if (if named { ports[count - 1] } else { count }) > max {
        return Err(unsupported(format!("this 3D model takes at most {max} pictures — remove the others, or pick a model that takes more")));
    }
    if plan.reference == Some("texture_image_url") && parameter(row, "texture_image_urls").is_some() {
        plan.reference = Some("texture_image_urls");
    }
    plan.key = key;
    if named {
        plan.views = ports[1..].iter().map(|port| (*port, sides.map(|sides| sides[port - 1].clone()))).collect();
        return Ok(plan);
    }
    if let Some((_, gap)) = sides.unwrap_or_default().iter().enumerate().find(|(index, _)| *index < count && !ports.contains(&(index + 1))) {
        return Err(missing(format!("connect the {} too — this model takes the views in a fixed order", view(gap))));
    }
    if count < min {
        return Err(missing(format!("this 3D model needs at least {min} pictures, or a single one")));
    }
    plan.image = None;
    plan.views = ports.iter().map(|port| (*port, None)).collect();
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

/// The settings of a request: without what the views replace, and with the
/// pictures in their places.
fn place_pictures(settings: &Map<String, Value>, plan: &Plan, url_of: impl Fn(usize) -> Value, reference: Value) -> Map<String, Value> {
    let mut placed = settings.clone();
    if !plan.views.is_empty() {
        for key in ["images", "image_urls", "imageDataUrl", "image_url"] {
            placed.shift_remove(key);
        }
        let views = plan.views.iter().map(|(port, side)| match side {
            Some(side) => {
                placed.shift_remove(&format!("view_{side}"));
                json!({ "view": side, "image_url": url_of(*port) })
            }
            None => url_of(*port),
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
        "build3d" if port == "mesh" => Some(&["GLB"]),
        _ => None,
    }
}

/// A step that opens the 3D file of this one: its name, and the kinds that it
/// reads.
type Reader = (String, &'static [&'static str]);

fn mesh_readers(leads_to: &[(&Link, &Node)]) -> Vec<Reader> {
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
fn unopened_mesh(settings: &Map<String, Value>, model: &str, readers: &[Reader]) -> Option<String> {
    let made = only_format(settings, model)?;
    let (name, _) = readers.iter().find(|(_, reads)| !reads.contains(&made))?;
    Some(if made == "FBX" {
        format!("Quads make this an FBX file, which {name} can’t open. Turn quads off.")
    } else {
        format!("This model makes a {made} file, which {name} can’t open. Pick another model.")
    })
}

/// A setting that goes out with another value.
struct Changed {
    key: String,
    value: Value,
    was: Value,
    /// The kind of file that the next step opens.
    opens: &'static str,
}

/// The setting to change so that the model is exported as GLB, or as glTF
/// where it has no GLB and one of the next steps reads that. None when it is
/// already, or cannot be.
fn glb_setting(settings: &Map<String, Value>, row: Option<&Value>, model: &str, readers: &[Reader]) -> Option<Changed> {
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

// ------------------------------------------------------------------ the step

/// The wired 3D file as this model takes it. Meshy refuses a `data:` URL that
/// names a 3D type.
fn mesh_for<'m>(model: &str, mesh: &'m str) -> Cow<'m, str> {
    match mesh.split_once(',').filter(|_| model.starts_with("meshy/") && has_prefix(mesh, "data:")) {
        Some((head, data)) => {
            let base64 = if head.to_ascii_lowercase().ends_with(";base64") { ";base64" } else { "" };
            format!("data:application/octet-stream{base64},{data}").into()
        }
        None => mesh.into(),
    }
}

pub(crate) fn run_model3d(node: &Node, inputs: &Inputs, step: &Step, files: &ResultFiles) -> Result<NodeOutcome> {
    let catalog = step.catalog.as_ref();
    let model = model3d_model(node);
    let (takes_image, takes_text, _) = model3d_input_mods(catalog, &model);
    let prompt = prompt_of(node);
    let mesh = inputs.text("model").map(|mesh| mesh_for(&model, mesh));
    if !takes_text && !prompt.is_empty() {
        note(step, "This model takes an image only — the prompt stays, but this run ignores it.");
    }
    if !takes_image && inputs.text("image").is_some() {
        step.dropped("This model takes a 3D file only — the image wire stays, but this run ignores it.");
    }
    // A blank wire counts as no picture.
    let stored = node.field_str("image").filter(|_| !inputs.contains_key("image"));
    let mut wired: Vec<(usize, &str)> = inputs.filled().into_iter().filter_map(|(port, url)| Some((port_number(port, "image")? as usize, url)))
        .chain(stored.as_deref().map(|url| (1, url))).filter(|(_, url)| !js_trim(url).is_empty()).collect();
    wired.sort_by_key(|(port, _)| *port);
    let reference = inputs.text("reference");
    let plan = plan_pictures(catalog, &model, &Wired {
        pictures: wired.iter().map(|(port, _)| *port).collect(), mesh: mesh.is_some(), reference: reference.is_some(),
    })?;
    if plan.left > 0 {
        step.dropped(format!("{} view image(s) left out — without a model catalog nanoodle cannot tell how this model takes them", plan.left));
    }
    let mut settings = model_opts(node);
    if let Some(mesh) = &mesh {
        settings.insert("model_url".into(), json!(mesh)); // the wire wins over a static modelOpts copy
        if MESH_MODE_MODELS.contains(&&*model) {
            settings.insert("input_mode".into(), json!("mesh"));
        }
    }
    let readers = mesh_readers(&step.leads_to);
    if let Some(message) = unopened_mesh(&settings, &model, &readers) {
        step.warn(ErrorCode::FileNotOpened, message);
    }
    if let Some(Changed { key, value, was, opens }) = glb_setting(&settings, row_of(catalog, &model), &model, &readers) {
        if settings.insert(key.clone(), value).is_some_and(|chosen| !chosen.is_null()) && !was.is_array() {
            let was = quoted_start(&value_text(&was));
            step.warn(ErrorCode::SettingDropped, format!("{key} {was} was not sent, because the next step opens only {opens}. Remove its wire to get {was}."));
        }
    }
    check_json_settings(&settings, &plan, catalog, &model)?;

    // The wired pictures go out in this order: the single one or the views,
    // then the reference.
    let sent: Vec<usize> = plan.image.into_iter().chain(plan.views.iter().map(|(port, _)| *port)).collect();
    let what = if plan.views.is_empty() { "source image" } else { "view image" };
    let url_of = |port: &usize| wired.iter().find(|(wired, _)| wired == port).map(|(_, url)| *url);
    let pictures: Vec<Named> = sent.iter().map(|port| (url_of(port), what)).chain(reference.map(|url| (Some(url), "reference image"))).collect();
    let returns = Returns::of(row_of(catalog, &model));
    let finished = send_pictures(step, node, &pictures, Sizes { model: mesh.as_deref().map_or(0, inline_length), text: text_length(&prompt), ..Sizes::default() }, |images| {
        let image = |port: usize| json!(images[sent.iter().position(|sent| *sent == port).expect("a planned picture")]);
        run_job(step, VideoJob {
            model: model.clone(),
            prompt: if takes_text { prompt.clone() } else { String::new() },
            extra: place_pictures(&settings, &plan, image, json!(images.get(sent.len()))),
            wires: plan.image.map(|port| ("imageDataUrl", image(port))).into_iter().collect(),
            is3d: true,
            ..VideoJob::default()
        }, |answer| Finished::read(answer, &model, &returns).ok_or_else(nothing_usable))
    }, |_| None)?;
    let out = outputs(finished.with_kinds(files, &returns)?, &returns);
    if out.keys().all(|port| port == "assets") {
        step.warn(ErrorCode::OutputMissing, "the job returned no 3D model. The assets output lists what it did return".into());
    }
    Ok(NodeOutcome::Done(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(views: Value, ports: &[usize]) -> std::result::Result<Plan, String> {
        let catalog = json!({ "model3d": [{ "id": "m", "supported_parameters": { "parameters": { "images": views } } }] });
        plan_pictures(Some(&catalog), "m", &Wired { pictures: ports.to_vec(), mesh: false, reference: false }).map_err(|error| error.message)
    }

    #[test]
    fn a_model_gets_as_many_views_as_it_takes() {
        let four = json!({ "type": "array", "minItems": 2, "maxItems": 4 });
        let sent = plan(four.clone(), &[1, 2, 4]).unwrap();
        assert_eq!((sent.image, sent.key), (None, "images"));
        assert_eq!(sent.views.iter().map(|(port, _)| *port).collect::<Vec<_>>(), [1, 2, 4]);
        let sent = plan(four.clone(), &[1]).unwrap();
        assert_eq!((sent.image, sent.views.len()), (Some(1), 0));
        for (views, ports, why) in [
            (four, &[1, 2, 3, 4, 5][..], "at most 4 pictures"), (json!({ "type": "array", "minItems": 3 }), &[1, 2], "at least 3 pictures"),
            (json!({ "type": "string" }), &[1, 2, 3], "takes one picture, and 3 are wired"),
        ] {
            let error = plan(views, ports).err().unwrap();
            assert!(error.contains(why), "{error}");
        }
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
