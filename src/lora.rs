//! LoRA style adapters for image and video models. The provider pulls the
//! file itself from HuggingFace or any direct .safetensors link. Links it
//! cannot open are refused with guidance before the paid call.

use crate::model_rules::{image_model_takes_lora, lookup, LORA_FAMILIES, LORA_SLOTS};
use crate::model_settings::supported;
use crate::nodes::model_of;
use crate::unset::js_trim;
use crate::values::{has_prefix, is_hosted, json_number, number, value_text};
use crate::{cat_item, ErrorCode, NanoodleError, Node, Result};
use serde_json::{json, Map, Value};

fn normalize_url(url: &str) -> Result<String> {
    let refused = |why: &str| Err(NanoodleError::with_code(ErrorCode::InvalidSetting, why));
    let low = url.to_ascii_lowercase();
    if ["civitai.com", "civitai.red", "civit.ai"].iter().any(|host| low.contains(host)) {
        return refused("CivitAI links can't be fetched directly — download the .safetensors and re-host it (e.g. on HuggingFace), then paste that URL.");
    }
    if low.contains("huggingface.co/") {
        let direct = url.replacen("/blob/", "/resolve/", 1);
        let file = direct.split_once("/resolve/").and_then(|(_, path)| path.split('?').next()).unwrap_or_default().to_ascii_lowercase();
        return if file.strip_suffix(".safetensors").is_some_and(|name| !name.is_empty()) {
            Ok(direct)
        } else {
            refused("Link the .safetensors file on HuggingFace: open it and use Copy download link (…/resolve/main/your-lora.safetensors).")
        };
    }
    let is_name = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    if url.split_once('/').is_some_and(|(owner, name)| is_name(owner) && is_name(name)) {
        return refused("That looks like a HuggingFace repo id — open the .safetensors file and copy its download link (…/resolve/main/your-lora.safetensors).");
    }
    if !is_hosted(url) || !(has_prefix(url, "https://") || has_prefix(url, "http://")) {
        return refused("LoRA must be a direct https URL to a .safetensors file (HuggingFace or any host).");
    }
    Ok(url.to_owned())
}

fn family(id: &str) -> Option<&'static str> {
    LORA_FAMILIES.iter().find(|(words, _)| words.iter().all(|word| id.contains(word)))?.1
}

/// The adapters a step names, without blank rows. A strength that is no
/// number is 1.
fn adapters(node: &Node) -> Vec<(String, f64)> {
    let read = |url: Option<&Value>, strength: Option<&Value>| {
        (js_trim(&url.map(value_text).unwrap_or_default()).to_owned(), strength.and_then(number).unwrap_or(1.0))
    };
    let rows = match node.fields.get("loras") {
        Some(Value::Array(rows)) => rows.iter().map(|row| read(row.get("url"), row.get("strength"))).collect(),
        // Older graphs have one adapter in two fields.
        _ => vec![read(node.fields.get("loraUrl"), node.fields.get("loraStrength"))],
    };
    rows.into_iter().filter(|(url, _)| !url.is_empty()).collect()
}

/// Does the step name an adapter?
pub(crate) fn has_lora(node: &Node) -> bool {
    !adapters(node).is_empty()
}

/// Do the step's LoRAs go out? The catalog row of a video model lists them.
/// The rows of image models never do, so there the id decides.
fn takes_lora(node: &Node, id: &str, catalog: Option<&Value>) -> bool {
    match node.ty.as_str() {
        "image" | "edit" | "inpaint" => image_model_takes_lora(&id.to_ascii_lowercase()),
        "tvideo" | "ivideo" | "vedit" => {
            let row = catalog.and_then(|catalog| cat_item(catalog, "video", id));
            let listed = supported(row).map(|supported| supported.get("parameters").filter(|listed| !listed.is_null()).unwrap_or(supported));
            listed.is_none_or(|listed| listed.as_object().is_some_and(|listed| listed.keys().any(|key| has_prefix(key, "lora_url"))))
        }
        _ => false,
    }
}

/// The LoRA keys of a step's request: none when it names none or its model
/// takes none.
pub(crate) fn lora_params(node: &Node, catalog: Option<&Value>) -> Result<Map<String, Value>> {
    let model = model_of(node);
    let Some(family) = family(&model.to_ascii_lowercase()).filter(|_| takes_lora(node, &model, catalog)) else { return Ok(Map::new()) };
    let slots = lookup(LORA_SLOTS, family);
    let adapters = adapters(node).into_iter().take(slots.unwrap_or(1))
        .map(|(url, scale)| Ok((json!(normalize_url(&url)?), json_number(scale)))).collect::<Result<Vec<_>>>()?;
    let keys = |place: usize| match (slots, family) {
        (Some(_), _) => (format!("lora_url_{place}"), format!("lora_scale_{place}")),
        (None, "pimage") => ("lora_weights".into(), "lora_scale".into()),
        (None, _) => ("lora_url".into(), "lora_strength".into()),
    };
    Ok(adapters.into_iter().zip(1..).flat_map(|((url, scale), place)| {
        let (url_key, scale_key) = keys(place);
        [(url_key, url), (scale_key, scale)]
    }).collect())
}
