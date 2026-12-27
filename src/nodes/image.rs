//! Image generation and editing.

use crate::air::air_params;
use crate::client::takes_no_prompt;
use crate::inputs::Inputs;
use crate::local_media::{mask_to_source, picture_size, turned_mask};
use crate::lora::lora_params;
use crate::media::{b64_image_mime, Sizes};
use crate::model_settings::image_settings;
use crate::nodes::pictures::{inline_length, model_pictures, send_pictures, text_length, Named};
use crate::nodes::{model_of, prompt_of, NodeOutcome};
use crate::own_mask::own_mask;
use crate::picture_sets::pictures_asked;
use crate::reply::first_link;
use crate::step::{empty_result, Step};
use crate::values::{json_number, number, value_text, whole_number};
use crate::{stop, Node, Result};
use serde_json::{json, Map, Value};
use std::time::Duration;

// The graph owns the route, credential, source pixels and number of images.
// Keep model-specific controls such as vector_operation without allowing
// modelOpts to replace those fields. Matches both other headless runners.
pub(crate) fn image_option(key: &str) -> bool {
    let name = key.replace(['-', '_'], "").to_ascii_lowercase();
    !matches!(name.as_str(),
        "model" | "prompt" | "size" | "n" | "responseformat" | "image" | "images" |
        "imageurl" | "imagedataurl" | "mask" | "maskurl" | "maskdataurl" | "key" |
        "apikey" | "xapikey" | "token" | "accesstoken" | "authorization" | "auth" |
        "headers" | "url" | "endpoint" | "baseurl" | "method" | "body" | "credentials" |
        "proxy" | "runid" | "requestid" | "isapirequest" | "paymentsource" | "paymentid" |
        "tojson" | "proto" | "prototype" | "constructor")
}

/// How long the link to a picture may take to show its shape.
const LOOKING: Duration = Duration::from_secs(10);

/// The model's own controls, LoRAs, the seed when it is a number, what models
/// named by an AIR take, and the step's own settings over them.
/// `source` is the first picture of an edit, which can decide the shape.
fn image_params(node: &Node, step: &Step, source: Option<&str>) -> Result<Map<String, Value>> {
    let stored = node.fields.get("modelOpts").and_then(Value::as_object);
    let mut extra: Map<String, Value> = stored.into_iter().flatten().filter(|(key, _)| image_option(key))
        .map(|(key, value)| (key.clone(), value.clone())).collect();
    extra.extend(lora_params(node, step.catalog.as_ref())?);
    if let Some(seed) = node.fields.get("seed").and_then(number) {
        extra.insert("seed".into(), json_number(seed));
    }
    extra.extend(air_params(node)?);
    let size_of_source = || {
        let _looking = stop::enter(stop::current().at_most(LOOKING));
        picture_size(source?).ok().flatten()
    };
    let own = image_settings(node, step.cat_item("image", &model_of(node)), &extra, size_of_source);
    stop::current().check()?;
    extra.extend(own.send(step));
    Ok(extra)
}

/// How many pictures the catalog says the model takes: one when its row is
/// silent. None without a row.
fn picture_limit(node: &Node, step: &Step) -> Option<usize> {
    let item = step.cat_item("image", &model_of(node))?;
    let limit = item.get("supported_parameters").and_then(|supported| supported.get("max_input_images")).and_then(number);
    Some(limit.filter(|limit| *limit >= 1.0).map_or(1, |limit| limit as usize))
}

/// The parts of an image request that differ between steps.
#[derive(Default)]
pub(crate) struct Picture {
    /// Left out when blank.
    pub prompt: String,
    /// One picture, or a list of references.
    pub source: Option<Value>,
    pub mask: Option<String>,
    /// The other keys of the request, from [`image_params`].
    pub params: Map<String, Value>,
}

/// Does this text begin as base64 does? Anything else holds no picture.
fn is_base64(text: &str) -> bool {
    let mut start = text.bytes().filter(|byte| !byte.is_ascii_whitespace()).take(4);
    let is_digit = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'-' | b'_');
    start.next().is_some_and(is_digit) && start.next().is_some_and(is_digit)
}

/// Ask for pictures. Returns `image`, the one that the step has selected, and
/// `images`. An edit has `layers` too when the model describes them: one entry
/// for each picture.
fn generate(node: &Node, step: &Step, picture: Picture) -> Result<NodeOutcome> {
    let model = model_of(node);
    let count = pictures_asked(node, step.cat_item("image", &model));
    let mut body = json!({ "model": model, "n": count, "response_format": "b64_json" });
    let mut put = |key: &str, value: Option<Value>| {
        if let Some(value) = value {
            body[key] = value;
        }
    };
    put("prompt", Some(picture.prompt).filter(|prompt| !prompt.is_empty()).map(Value::from));
    put("imageDataUrl", picture.source);
    let own_mask = own_mask(&model);
    let mask = picture.mask.map(Value::from);
    put("maskDataUrl", mask.clone().filter(|_| own_mask.is_none()));
    for (key, value) in picture.params {
        put(&key, Some(value));
    }
    if let Some(((own, mask), body)) = own_mask.zip(mask).zip(body.as_object_mut()) {
        own.name(body, mask);
    }
    let answer = step.post_json("/v1/images/generations", &body)?;
    drop(body);
    let (mut urls, mut layers) = (Vec::new(), Vec::new());
    for item in answer["data"].as_array().into_iter().flatten() {
        let inline = item["b64_json"].as_str().filter(|b64| is_base64(b64));
        if let Some(url) = inline.map(|b64| format!("data:{};base64,{b64}", b64_image_mime(b64))).or_else(|| first_link(item, &["/url"]).map(str::to_owned)) {
            urls.push(url);
            layers.push(item["layer"].clone());
        }
    }
    let Some(last) = urls.len().checked_sub(1) else {
        return Err(empty_result("no image in response"));
    };
    let selected = usize::try_from(whole_number(node.fields.get("sel"), 0)).unwrap_or(0);
    // An edit can bring fewer pictures than last time.
    let selected = if node.ty == "image" || selected <= last { selected.min(last) } else { 0 };
    let mut out = Map::from_iter([("image".to_owned(), json!(urls[selected])), ("images".to_owned(), json!(urls))]);
    if node.ty != "image" && layers.iter().any(|layer| !layer.is_null()) {
        out.insert("layers".into(), Value::Array(layers));
    }
    Ok(NodeOutcome::Done(out))
}

pub(crate) fn run_image(node: &Node, step: &Step) -> Result<NodeOutcome> {
    let params = image_params(node, step, None)?;
    generate(node, step, Picture { prompt: prompt_of(node), params, ..Picture::default() })
}

/// What to ask for in an edit. Some models take only pictures.
fn edit_prompt(node: &Node, step: &Step) -> String {
    if takes_no_prompt(step.catalog.as_ref(), &model_of(node)) { String::new() } else { prompt_of(node) }
}

pub(crate) fn run_edit(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let mut images = inputs.numbered("image");
    // A saved graph can carry more sources than a model chosen later takes.
    if let Some(limit) = picture_limit(node, step).filter(|limit| images.len() > *limit) {
        step.dropped(format!("dropped {} image(s) over this model's limit of {limit}", images.len() - limit));
        images.truncate(limit);
    }
    let params = image_params(node, step, images.first().copied())?;
    let prompt = edit_prompt(node, step);
    let pictures: Vec<Named> = images.into_iter().map(|url| (Some(url), "source image")).collect();
    send_pictures(step, node, &pictures, Sizes { text: text_length(&prompt), ..Sizes::default() }, |images| {
        let source = if let [image] = &images[..] { json!(image) } else { json!(images) };
        generate(node, step, Picture { prompt: prompt.clone(), source: Some(source), params: params.clone(), ..Picture::default() })
    }, |_| None)
}

pub(crate) fn run_inpaint(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    // A wire wins over the field, also when it carries nothing.
    let picture = |port: &str| match inputs.get(port) {
        Some(wired) => value_text(wired),
        None => node.field_str(port).unwrap_or_default(),
    };
    let (original, painted) = (picture("image"), picture("mask"));
    const WHAT: &str = "source image";
    let source = model_pictures(step, node, &[(Some(&original), WHAT)])?.remove(0).unwrap_or_default();
    let params = image_params(node, step, Some(&original))?;
    let prompt = edit_prompt(node, step);
    let is_black = own_mask(&model_of(node)).is_some_and(|own| own.is_black);
    let mask_for = |picture: &str| {
        let mask = mask_to_source(&painted, picture)?;
        if is_black { turned_mask(&mask) } else { Ok(mask) }
    };
    let mask = mask_for(&source)?;
    let paint = |image: &str, mask: String| {
        generate(node, step, Picture { prompt: prompt.clone(), source: Some(image.into()), mask: Some(mask), params: params.clone() })
    };
    if source == original {
        return paint(&source, mask);
    }
    // A copy that was drawn for the model can take more room than the file it
    // was drawn from: a small AVIF is a large PNG.
    let drawn = picture_size(&source)?;
    send_pictures(step, node, &[(Some(&source), WHAT)], Sizes { image: inline_length(&mask), text: text_length(&prompt), ..Sizes::default() }, |images| {
        let image = images[0].as_deref().unwrap_or_default();
        let fits = image == source || picture_size(image)? == drawn;
        paint(image, if fits { mask.clone() } else { mask_for(image)? })
    }, |_| None)
}
