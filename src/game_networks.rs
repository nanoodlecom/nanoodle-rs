//! Local recipes for Game. The shared maker page owns the trained networks.

pub(crate) mod trained;

use crate::nodes::trimmed;
use crate::spec::Kind;
use crate::values::number;
use crate::unset::js_trim;
use crate::{ErrorCode, NanoodleError, Node, Result};
use serde_json::{json, Value};

/// Game input and the only step allowed to supply it.
pub(crate) const NETWORKS: [(&str, &str); 4] = [
    ("collision", "collisionnet"),
    ("effects", "effectsnet"),
    ("steering", "steeringnet"),
    ("voice", "voicenet"),
];

pub(crate) fn step_for(port: &str) -> Option<&'static str> {
    NETWORKS.into_iter().find(|(name, _)| *name == port).map(|(_, ty)| ty)
}

/// Is this an input for a network that Train Network made: `trained`,
/// `trained2`, …
pub(crate) fn is_trained(port: &str) -> bool {
    crate::spec::port_number(port, "trained").is_some()
}

/// Does this port carry a network, as text? `network` changes a trained one.
pub(crate) fn is_network_port(port: &str) -> bool {
    port == "network" || step_for(port).is_some() || is_trained(port)
}

pub(crate) fn is_step(ty: &str) -> bool {
    NETWORKS.iter().any(|(_, kind)| *kind == ty)
}

/// Validate every known setting. A field still waiting for its wire is
/// checked once the step runs, even if it has a stored value.
pub(crate) fn recipe(node: &Node, pending: &[&str]) -> Result<Value> {
    let spec = node.spec().expect("registered Game network");
    let (port, _) = NETWORKS.into_iter().find(|(_, ty)| *ty == node.ty).expect("Game input");
    if port == "voice" { return voice_settings(node, |key| !pending.contains(&key)); }
    let mut recipe = json!({"version": 1, "kind": port});
    let invalid = |why: String| NanoodleError::with_code(ErrorCode::InvalidInput, format!("{}: {why}", spec.title));
    for field in &spec.settings {
        if pending.contains(&field.field) { continue; }
        let value = node.fields.get(field.field)
            .filter(|v| !v.is_null() && v.as_str().is_none_or(|s| !js_trim(s).is_empty()))
            .or(field.default).expect("Game network setting has a default");
        let text = value.as_str().map(js_trim);
        let result = if field.kind == Kind::Select {
            let Some(style) = text.filter(|style| field.options.contains(style)) else {
                let (last, rest) = field.options.split_last().expect("Game network styles");
                return Err(invalid(format!("choose {} or {last}", rest.join(", "))));
            };
            Value::from(style)
        } else {
            // Integer strings contain ASCII decimal digits only.
            let max = field.max.expect("Game network setting has a maximum");
            let number = match text {
                Some(s) if s.bytes().all(|c| c.is_ascii_digit()) => s.parse::<u16>().ok().map(f64::from),
                _ => value.as_f64(),
            };
            let Some(n) = number.filter(|n| (0.0..=max).contains(n) && n.fract() == 0.0) else {
                return Err(invalid(format!("{} must be a whole number from 0 to {max}", field.field)));
            };
            Value::from(n as u16)
        };
        recipe[field.field] = result;
    }
    Ok(recipe)
}

/// A small, closed descriptor. Only the local player sees the weights.
fn voice_settings(node: &Node, known: impl Fn(&str) -> bool) -> Result<Value> {
    let pick = |field: &str, default: &str| {
        let v = trimmed(node, field);
        if known(field) && !v.is_empty() { v } else { default.to_owned() }
    };
    let speaker = pick("speaker", "bright");
    let delivery = pick("delivery", "natural");
    for field in ["speaker", "delivery", "pace", "pronunciations", "cast"] {
        if known(field) && node.fields.get(field).is_some_and(|v| !v.is_null() && !v.is_number() && !v.is_string()) {
            return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, format!("Check the Voice Network {field}.")));
        }
    }
    let pace = number(&Value::String(pick("pace", "100"))).unwrap_or(f64::NAN);
    let bad = |message| NanoodleError::with_code(ErrorCode::InvalidSetting, message);
    let profile = |s: &str| matches!(s, "bright" | "warm" | "clear" | "deep");
    if !profile(&speaker) {
        return Err(bad("Choose Bright, Warm, Clear or Deep in Voice Network."));
    }
    if !matches!(delivery.as_str(), "natural" | "upbeat" | "gentle") {
        return Err(bad("Choose Natural, Upbeat or Gentle in Voice Network."));
    }
    if pace.fract() != 0.0 || !(75.0..=125.0).contains(&pace) {
        return Err(bad("Set Voice Network pace to a whole number from 75 to 125."));
    }
    let mut voice = serde_json::json!({
        "version": 1, "kind": "voice", "speaker": speaker, "delivery": delivery, "pace": pace as u8,
    });
    let mut names = std::collections::HashSet::new();
    let mut lines = Vec::new();
    let word = |s: &str| (1..=24).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphabetic());
    for raw in pick("pronunciations", "").split(['\r', '\n']) {
        let line = js_trim(raw);
        if line.is_empty() { continue; }
        let (left, right) = line.split_once('=').unwrap_or((line, ""));
        let name = js_trim(left).to_ascii_lowercase();
        let words: Vec<_> = js_trim(right).split([' ', '\t']).filter(|s| !s.is_empty()).collect();
        if !word(&name) || !(1..=4).contains(&words.len()) || !words.iter().all(|s| word(s)) {
            return Err(bad("Write one pronunciation per line, like Nyx = nicks. Use one to four words with English letters only."));
        }
        if names.len() >= 8 || !names.insert(name.clone()) {
            return Err(bad("Use up to eight different names in Pronunciations."));
        }
        lines.push(format!("{name} = {}", words.join(" ")));
    }
    if !lines.is_empty() { voice["pronunciations"] = Value::String(lines.join("\n")); }
    let mut people = std::collections::HashSet::new();
    let mut cast = Vec::new();
    for raw in pick("cast", "").split(['\r', '\n']) {
        let line = js_trim(raw);
        if line.is_empty() { continue; }
        let (left, right) = line.split_once('=').unwrap_or((line, ""));
        let name = js_trim(left).to_ascii_lowercase();
        let role = js_trim(right).to_ascii_lowercase();
        if name.len() > 24 || !name.starts_with(|c: char| c.is_ascii_alphabetic())
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || !profile(&role) {
            return Err(bad("Write one character per line, like Pip = bright. Choose Bright, Warm, Clear or Deep."));
        }
        if people.len() == 4 || !people.insert(name.clone()) {
            return Err(bad("Use up to four different names in Cast."));
        }
        cast.push(format!("{name} = {role}"));
    }
    if !cast.is_empty() { voice["cast"] = Value::String(cast.join("\n")); }
    Ok(voice)
}
