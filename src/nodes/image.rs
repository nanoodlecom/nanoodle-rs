//! Image generation and editing.

use crate::errors::{NodeError, NodeResult};
use crate::unset::is_unset;
use crate::*;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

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

/// fields.modelOpts passthrough + numeric seed (JS imgExtra, minus the
/// custom-civitai AIR handling — deferred, noted in RUST-BRIEF slice notes).
pub(crate) fn img_extra(node: &Node) -> Map<String, Value> {
    let mut e = Map::new();
    if let Some(Value::Object(mo)) = node.fields.get("modelOpts") {
        for (k, v) in mo {
            if image_option(k) {
                e.insert(k.clone(), v.clone());
            }
        }
    }
    if let Some(s) = node.fields.get("seed") {
        match s {
            Value::Number(n) => {
                e.insert("seed".into(), json!(n));
            }
            Value::String(s) if !s.trim().is_empty() => {
                if let Ok(n) = s.trim().parse::<f64>() {
                    e.insert("seed".into(), json!(n));
                }
            }
            _ => {}
        }
    }
    e
}

/// The size an image request sends: the node's, as written, else 1024x1024
/// when it is blank, zero or not text or a number (is_unset).
pub(crate) fn image_size(node: &Node) -> Value {
    match node.fields.get("size") {
        Some(size) if !is_unset(Some(size)) => size.clone(),
        _ => json!("1024x1024"),
    }
}

pub(crate) fn gen_image(
    ctx: &Ctx,
    model: &str,
    prompt: Option<&str>,
    size: Value,
    image_data_url: Option<Value>,
    mask_data_url: Option<&str>,
    extra: Map<String, Value>,
    n: i64,
) -> NodeResult<(Vec<String>, Option<f64>)> {
    let (urls, _layers, cost) =
        gen_image_full(ctx, model, prompt, size, image_data_url, mask_data_url, extra, n)?;
    Ok((urls, cost))
}

pub(crate) fn gen_image_full(
    ctx: &Ctx,
    model: &str,
    prompt: Option<&str>,
    size: Value,
    image_data_url: Option<Value>,
    mask_data_url: Option<&str>,
    extra: Map<String, Value>,
    n: i64,
) -> NodeResult<(Vec<String>, Option<Vec<Value>>, Option<f64>)> {
    let mut body = Map::new();
    body.insert("model".into(), json!(model));
    // A blank or zero size (is_unset: " ", "0") is no size: the default goes out.
    body.insert("size".into(), if is_unset(Some(&size)) { json!("1024x1024") } else { size });
    body.insert("n".into(), json!(n));
    body.insert("response_format".into(), json!("b64_json"));
    if let Some(p) = prompt {
        if !p.is_empty() {
            body.insert("prompt".into(), json!(p));
        }
    }
    if let Some(u) = image_data_url {
        body.insert("imageDataUrl".into(), u);
    }
    if let Some(m) = mask_data_url {
        body.insert("maskDataUrl".into(), json!(m));
    }
    for (k, v) in extra {
        body.insert(k, v);
    }
    let (j, cost) = ctx.post_billed_json("/v1/images/generations", &Value::Object(body))?;
    let mut urls = Vec::new();
    let mut layers: Vec<Value> = Vec::new();
    if let Some(data) = j.get("data").and_then(|d| d.as_array()) {
        for d in data {
            let url = if let Some(b) = d.get("b64_json").and_then(|v| v.as_str()) {
                Some(format!("data:{};base64,{}", local_media::b64_image_mime(b), b))
            } else {
                d.get("url").and_then(|v| v.as_str()).map(|u| u.to_string())
            };
            if let Some(u) = url {
                urls.push(u);
                layers.push(d.get("layer").cloned().unwrap_or(Value::Null));
            }
        }
    }
    if urls.is_empty() {
        return Err(NodeError { message: "no image in response".into(), cost });
    }
    let layers = if layers.iter().any(|l| !l.is_null()) { Some(layers) } else { None };
    Ok((urls, layers, cost))
}

/// The layers-aware entry point (gen_image_full): also returns the per-item
/// `layer` metadata aligned by index with the urls (layer-decomposition
/// models return {z_index, name, description, bounding_box} per item), or
/// None when no item carries any.
pub(crate) fn gen_image_items(
    ctx: &Ctx,
    model: &str,
    prompt: Option<&str>,
    size: Value,
    image_data_url: Option<Value>,
    mask_data_url: Option<&str>,
    extra: Map<String, Value>,
    n: i64,
) -> NodeResult<(Vec<String>, Option<Vec<Value>>, Option<f64>)> {
    gen_image_full(ctx, model, prompt, size, image_data_url, mask_data_url, extra, n)
}

/// edit reference ports: image, image2, image3, … in that order (EDIT_IMG_RE).
pub(crate) fn collect_edit_ports(inputs: &HashMap<String, Value>) -> Vec<String> {
    let mut ports: Vec<(u32, &String)> = Vec::new();
    for (k, v) in inputs.iter() {
        let ord = if k == "image" {
            Some(1)
        } else if let Some(rest) = k.strip_prefix("image") {
            if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
                rest.parse::<u32>().ok()
            } else {
                None
            }
        } else {
            None
        };
        if let (Some(o), Value::String(s)) = (ord, v) {
            if !s.is_empty() {
                ports.push((o, s));
            }
        }
    }
    ports.sort_by_key(|(o, _)| *o);
    ports.into_iter().map(|(_, s)| s.clone()).collect()
}

pub(crate) fn run_image(
    node: &Node,
    inputs: &HashMap<String, Value>,
    ctx: &Ctx,
) -> NodeResult<NodeOutcome> {
    let prompt = prompt_of(node, inputs)
        .ok_or_else(|| NanoodleError("no prompt".into()))?;
    let want: i64 = node
        .field_str("variations")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(1)
        .max(1);
    let (urls, cost) = gen_image(
        ctx,
        &mdl(node)?,
        Some(&prompt),
        image_size(node),
        None,
        None,
        img_extra(node),
        want,
    )?;
    let sel = node
        .field_str("sel")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0)
        .min(urls.len() - 1);
    let mut out = Map::new();
    out.insert("image".into(), json!(urls[sel]));
    out.insert("images".into(), json!(urls));
    Ok(NodeOutcome::Done(out, cost))
}

pub(crate) fn run_edit(
    node: &Node,
    inputs: &HashMap<String, Value>,
    ctx: &Ctx,
) -> NodeResult<NodeOutcome> {
    let imgs = collect_edit_ports(inputs);
    if imgs.is_empty() {
        return Err(NanoodleError("no image input".into()).into());
    }
    let prompt = prompt_of(node, inputs).unwrap_or_default();
    let model = mdl(node)?;
    let extra = img_extra(node);
    let convert = model == "ideogram/vector"
        && extra.get("vector_operation").and_then(Value::as_str) == Some("convert");
    if prompt.is_empty() && !convert && !model.to_ascii_lowercase().contains("upscal") {
        return Err(NanoodleError("no edit instruction".into()).into());
    }
    let src = if imgs.len() > 1 {
        json!(imgs)
    } else {
        json!(imgs[0])
    };
    let (urls, layers, cost) = gen_image_items(
        ctx,
        &model,
        Some(&prompt),
        image_size(node),
        Some(src),
        None,
        extra,
        1,
    )?;
    Ok(NodeOutcome::Done(multi_image_out(urls, layers), cost))
}

/// edit/inpaint surface EVERY returned image: `image` = the first (the
/// standing single-output contract), `images` = all of them in response
/// order, and `layers` = the per-item layer metadata aligned by index when
/// any item carries it.
pub(crate) fn multi_image_out(urls: Vec<String>, layers: Option<Vec<Value>>) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("image".into(), json!(urls[0]));
    out.insert("images".into(), json!(urls));
    if let Some(l) = layers {
        out.insert("layers".into(), Value::Array(l));
    }
    out
}
