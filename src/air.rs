//! Models named by an AIR: civitai:MODEL@VERSION, runware:id@rev or
//! persona:MODEL@VERSION.

use crate::model_rules::{AIR_NO_NEGATIVE, AIR_PREFIXES, CUSTOM_AIR_MODEL};
use crate::nodes::{model_of, trimmed};
use crate::values::has_prefix;
use crate::{ErrorCode, NanoodleError, Node, Result};
use serde_json::{json, Map, Value};

fn is_number_pair(text: &str) -> bool {
    let is_number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    text.split_once('@').is_some_and(|(model, version)| is_number(model) && is_number(version))
}

/// The digits right after `mark`, ignoring the case of the text.
fn digits_after(low: &str, mark: &str) -> Option<String> {
    let digits: String = low.split_once(mark)?.1.chars().take_while(char::is_ascii_digit).collect();
    Some(digits).filter(|digits| !digits.is_empty())
}

/// The AIR in what an author pastes: an AIR, a bare MODEL@VERSION, or a
/// CivitAI page link. None when there is none in it.
fn normalize(pasted: &str) -> Option<String> {
    if is_number_pair(pasted) {
        return Some(format!("civitai:{pasted}"));
    }
    if let Some(prefix) = AIR_PREFIXES.into_iter().find(|prefix| has_prefix(pasted, prefix)) {
        let id = &pasted[prefix.len()..];
        let part = |part: &str| !part.is_empty() && !part.contains('@') && !part.contains(char::is_whitespace);
        let valid = match prefix {
            "runware:" => id.split_once('@').is_some_and(|(name, revision)| part(name) && part(revision)),
            _ => is_number_pair(id),
        };
        return valid.then(|| format!("{prefix}{id}"));
    }
    let low = pasted.to_ascii_lowercase();
    let version = digits_after(&low, "?modelversionid=").or_else(|| digits_after(&low, "&modelversionid="))?;
    Some(format!("civitai:{}@{version}", digits_after(&low, "civitai.com/models/")?))
}

/// Is the model named by an AIR, on the step or in the catalog?
pub(crate) fn is_air_model(model: &str) -> bool {
    model == CUSTOM_AIR_MODEL || AIR_PREFIXES.iter().any(|prefix| has_prefix(model, prefix))
}

/// The request keys of an image step whose model is an AIR: none for any
/// other model. Refuses an unusable AIR.
pub(crate) fn air_params(node: &Node) -> Result<Map<String, Value>> {
    let refused = |why: &str| Err(NanoodleError::with_code(ErrorCode::InvalidSetting, why));
    let mut out = Map::new();
    let mut air = model_of(node);
    if !is_air_model(&air) {
        return Ok(out);
    }
    if air == CUSTOM_AIR_MODEL {
        let pasted = trimmed(node, "customCivitaiAir");
        if pasted.is_empty() {
            return refused("select a CivitAI model — pick a preset or paste an AIR (civitai:/runware:/persona:…)");
        }
        match normalize(&pasted) {
            Some(id) => air = id,
            None => return refused("AIR must look like civitai:MODEL@VERSION, runware:id@rev, or persona:MODEL@VERSION"),
        }
        out.insert("customCivitaiAir".into(), json!(air));
    }
    let low = air.to_ascii_lowercase();
    let ignores = low.strip_prefix("runware:").and_then(|id| id.split_once('@')).is_some_and(|(family, _)| AIR_NO_NEGATIVE.contains(&family));
    let negative = trimmed(node, "negativePrompt");
    if !negative.is_empty() && !ignores {
        // Only this spelling: the API silently drops negativePrompt.
        out.insert("negative_prompt".into(), json!(negative));
    }
    Ok(out)
}
