//! Image generation and editing.

use crate::air::air_params;
use crate::inputs::Inputs;
use crate::lora::lora_params;
use crate::media::b64_image_mime;
use crate::model_rules::{lookup, ASPECT_RATIO_MODELS};
use crate::nodes::pictures::{send_pictures, Named};
use crate::nodes::{model_of, prompt_of, NodeOutcome};
use crate::step::{empty_result, Step};
use crate::unset::is_unset;
use crate::values::{is_blank, json_number, number, value_text, whole_number};
use crate::{local_media, Node, Result};
use serde_json::{json, Map, Value};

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

/// Does the catalog say that this model takes a shape as aspect_ratio beside
/// its size? Its row then lists two or more ratios, and they are not just its
/// sizes over again: there `size` carries the shape already (FIBO Edit 1.5). A
/// blank entry stands for "not set".
fn lists_aspect_ratio(node: &Node, step: &Step) -> bool {
    let supported = step.cat_item("image", &model_of(node)).and_then(|item| item.get("supported_parameters"));
    let list = |key: &str| supported.and_then(|supported| supported.get(key)?.as_array());
    let ratios: Vec<&Value> = list("aspect_ratio").into_iter().flatten().filter(|ratio| ratio.as_str().is_some_and(|ratio| !ratio.is_empty())).collect();
    ratios.len() > 1 && !list("resolutions").is_some_and(|sizes| ratios.iter().all(|ratio| sizes.contains(ratio)))
}

/// The model's own controls, LoRAs, the seed when it is a number, and what
/// models named by an AIR or shaped by a ratio take. A ratio in the controls
/// wins over the step's.
fn img_extra(node: &Node, step: &Step) -> Result<Map<String, Value>> {
    let stored = node.fields.get("modelOpts").and_then(Value::as_object);
    let mut extra: Map<String, Value> = stored.into_iter().flatten().filter(|(key, _)| image_option(key))
        .map(|(key, value)| (key.clone(), value.clone())).collect();
    extra.extend(lora_params(node)?);
    if let Some(seed) = node.fields.get("seed").and_then(number) {
        extra.insert("seed".into(), json_number(seed));
    }
    extra.extend(air_params(node)?);
    let standard = lookup(ASPECT_RATIO_MODELS, &model_of(node));
    if is_blank(extra.get("aspect_ratio")) && (standard.is_some() || lists_aspect_ratio(node, step)) {
        let chosen = node.fields.get("aspect").filter(|aspect| !is_unset(Some(aspect))).map(value_text);
        if let Some(shape) = chosen.or_else(|| standard.map(str::to_owned)) {
            extra.insert("aspect_ratio".into(), shape.into());
        }
    }
    Ok(extra)
}

/// How many pictures the catalog says the model takes or makes: one when its
/// row is silent. None without a row.
fn picture_limit(node: &Node, step: &Step, parameter: &str) -> Option<usize> {
    let item = step.cat_item("image", &model_of(node))?;
    let limit = item.get("supported_parameters").and_then(|supported| supported.get(parameter)).and_then(number);
    Some(limit.filter(|limit| *limit >= 1.0).map_or(1, |limit| limit as usize))
}

/// The size an image request sends: the node's, as written, else 1024x1024
/// when it is blank, zero or not text or a number (is_unset).
pub(crate) fn image_size(node: &Node) -> Value {
    match node.fields.get("size") {
        Some(size) if !is_unset(Some(size)) => size.clone(),
        _ => json!("1024x1024"),
    }
}

/// The parts of an image request that differ between steps.
#[derive(Default)]
pub(crate) struct Picture {
    /// Left out when blank.
    pub prompt: String,
    /// One picture, or a list of references.
    pub source: Option<Value>,
    pub mask: Option<String>,
    pub count: i64,
}

/// Does this text begin as base64 does? Anything else holds no picture.
fn is_base64(text: &str) -> bool {
    let mut start = text.bytes().filter(|byte| !byte.is_ascii_whitespace()).take(4);
    let is_digit = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'-' | b'_');
    start.next().is_some_and(is_digit) && start.next().is_some_and(is_digit)
}

/// Ask for pictures. Returns `image` (the one at `selected`), `images`, and
/// `layers` when the model describes them: one entry for each picture.
pub(crate) fn generate(node: &Node, step: &Step, picture: Picture, selected: i64) -> Result<NodeOutcome> {
    let mut body = json!({ "model": model_of(node), "size": image_size(node), "n": picture.count, "response_format": "b64_json" });
    let mut put = |key: &str, value: Option<Value>| {
        if let Some(value) = value {
            body[key] = value;
        }
    };
    put("prompt", Some(picture.prompt).filter(|prompt| !prompt.is_empty()).map(Value::from));
    put("imageDataUrl", picture.source);
    put("maskDataUrl", picture.mask.map(Value::from));
    for (key, value) in img_extra(node, step)? {
        put(&key, Some(value));
    }
    let answer = step.post_json("/v1/images/generations", &body)?;
    drop(body);
    let (mut urls, mut layers) = (Vec::new(), Vec::new());
    let text = |value: &'_ Value| value.as_str().filter(|text| !text.is_empty()).map(str::to_owned);
    for item in answer["data"].as_array().into_iter().flatten() {
        let inline = item["b64_json"].as_str().filter(|b64| is_base64(b64));
        if let Some(url) = inline.map(|b64| format!("data:{};base64,{b64}", b64_image_mime(b64))).or_else(|| text(&item["url"])) {
            urls.push(url);
            layers.push(item["layer"].clone());
        }
    }
    if urls.is_empty() {
        urls.extend(text(&answer["url"]).or_else(|| text(&answer["image_url"])));
    }
    let Some(last) = urls.len().checked_sub(1) else {
        return Err(empty_result("no image in response"));
    };
    let selected = usize::try_from(selected).unwrap_or(0).min(last);
    let mut out = Map::from_iter([("image".to_owned(), json!(urls[selected])), ("images".to_owned(), json!(urls))]);
    if layers.iter().any(|layer| !layer.is_null()) {
        out.insert("layers".into(), Value::Array(layers));
    }
    Ok(NodeOutcome::Done(out))
}

pub(crate) fn run_image(node: &Node, step: &Step) -> Result<NodeOutcome> {
    let wanted = whole_number(node.fields.get("variations"), 1).max(1);
    // More than the model returns would only be paid for.
    let count = picture_limit(node, step, "max_output_images").map_or(wanted, |limit| wanted.min(limit as i64));
    let selected = whole_number(node.fields.get("sel"), 0);
    generate(node, step, Picture { prompt: prompt_of(node), count, ..Picture::default() }, selected)
}

pub(crate) fn run_edit(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let mut images = inputs.numbered("image");
    // A saved graph can carry more sources than a model chosen later takes.
    if let Some(limit) = picture_limit(node, step, "max_input_images").filter(|limit| images.len() > *limit) {
        step.dropped(format!("dropped {} image(s) over this model's limit of {limit}", images.len() - limit));
        images.truncate(limit);
    }
    let pictures: Vec<Named> = images.into_iter().map(|url| (Some(url), "source image")).collect();
    send_pictures(step, &pictures, 0, |images| {
        let source = if let [image] = &images[..] { json!(image) } else { json!(images) };
        generate(node, step, Picture { prompt: prompt_of(node), source: Some(source), count: 1, ..Picture::default() }, 0)
    }, |_| None)
}

pub(crate) fn run_inpaint(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    // A wire wins over the field, also when it carries nothing.
    let picture = |port: &str| match inputs.get(port) {
        Some(wired) => value_text(wired),
        None => node.field_str(port).unwrap_or_default(),
    };
    let source = picture("image");
    let mask = local_media::mask_to_source(&picture("mask"), &source)?;
    generate(node, step, Picture { prompt: prompt_of(node), source: Some(source.into()), mask: Some(mask), count: 1 }, 0)
}
