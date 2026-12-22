//! Image generation and editing.

use crate::inputs::Inputs;
use crate::media::b64_image_mime;
use crate::nodes::{model_of, prompt_of, NodeOutcome};
use crate::step::Step;
use crate::unset::is_unset;
use crate::values::{json_number, number, value_text, whole_number};
use crate::{local_media, NanoodleError, Node, Result};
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

/// The model's own controls, and the seed when it is a number.
pub(crate) fn img_extra(node: &Node) -> Map<String, Value> {
    let stored = node.fields.get("modelOpts").and_then(Value::as_object);
    let mut extra: Map<String, Value> = stored.into_iter().flatten().filter(|(key, _)| image_option(key))
        .map(|(key, value)| (key.clone(), value.clone())).collect();
    if let Some(seed) = node.fields.get("seed").and_then(number) {
        extra.insert("seed".into(), json_number(seed));
    }
    extra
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
    for (key, value) in img_extra(node) {
        put(&key, Some(value));
    }
    let answer = step.post_json("/v1/images/generations", &body)?;
    drop(body);
    let (mut urls, mut layers) = (Vec::new(), Vec::new());
    let text = |value: &'_ Value| value.as_str().filter(|text| !text.is_empty()).map(str::to_owned);
    for item in answer["data"].as_array().into_iter().flatten() {
        let inline = item["b64_json"].as_str().filter(|b64| !b64.is_empty());
        if let Some(url) = inline.map(|b64| format!("data:{};base64,{b64}", b64_image_mime(b64))).or_else(|| text(&item["url"])) {
            urls.push(url);
            layers.push(item["layer"].clone());
        }
    }
    if urls.is_empty() {
        urls.extend(text(&answer["url"]).or_else(|| text(&answer["image_url"])));
    }
    let Some(last) = urls.len().checked_sub(1) else {
        return Err(NanoodleError::new("no image in response"));
    };
    let selected = usize::try_from(selected).unwrap_or(0).min(last);
    let mut out = Map::from_iter([("image".to_owned(), json!(urls[selected])), ("images".to_owned(), json!(urls))]);
    if layers.iter().any(|layer| !layer.is_null()) {
        out.insert("layers".into(), Value::Array(layers));
    }
    Ok(NodeOutcome::Done(out))
}

pub(crate) fn run_image(node: &Node, step: &Step) -> Result<NodeOutcome> {
    let count = whole_number(node.fields.get("variations"), 1).max(1);
    let selected = whole_number(node.fields.get("sel"), 0);
    generate(node, step, Picture { prompt: prompt_of(node), count, ..Picture::default() }, selected)
}

pub(crate) fn run_edit(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let images = inputs.numbered("image");
    let source = if let [image] = images[..] { json!(image) } else { json!(images) };
    generate(node, step, Picture { prompt: prompt_of(node), source: Some(source), count: 1, ..Picture::default() }, 0)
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
