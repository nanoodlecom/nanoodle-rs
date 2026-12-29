//! Check the input to the local generators and Art Director before any
//! model is paid. JSON keys, ranges and options come from the shared node
//! table. The sealed makers page also checks the result of a Patchling edit.

use crate::motion_director::inline_file;
use crate::motion_plan::{longer_than, too_long};
use crate::requirements::Given;
use crate::spec::{node_spec, FieldSpec, Kind};
use crate::unset::js_trim;
use crate::values::number;
use crate::{json_text, ErrorCode, Link, NanoodleError, Node, Result};
use serde_json::{Map, Value};

const WRONG_PLAN: &str = "Use a JSON design plan for the selected asset.";
const WRONG_PARENT: &str = "Connect the DNA output of a Creature Breeder to each parent, or leave it blank.";

pub(crate) fn is_local(ty: &str) -> bool {
    matches!(ty, "creaturebreeder" | "spellforge" | "livingworlds")
}

pub(crate) fn is_step(ty: &str) -> bool {
    ty == "artdirector" || is_local(ty)
}

fn invalid(message: impl Into<String>) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::InvalidSetting, message)
}

pub(crate) fn mismatched_plan() -> NanoodleError {
    invalid("Connect the design plan to a matching asset or Art Director target.")
}

pub(crate) fn is_target(node: &Node, field: &str) -> bool {
    node.ty == "artdirector" && field == "target"
}

pub(crate) fn read_target(value: &Value) -> Result<&'static str> {
    value.as_str().and_then(|text| node_spec("artdirector")?.reading("target")?.word(text))
        .ok_or_else(|| invalid("Choose Creature Breeder, Spell Forge or Living Worlds."))
}

/// A plan can be wired to another director, including one whose target
/// was chosen by a command-line override.
fn target(node: &Node) -> Result<&str> {
    if node.ty == "artdirector" {
        node.fields.get("target").map_or(Ok("creaturebreeder"), read_target)
    } else {
        Ok(&node.ty)
    }
}

pub(crate) fn check_sources<'a>(node: &Node, sources: impl Iterator<Item = (&'a Link, &'a Node)>) -> Result<()> {
    let expected = target(node)?;
    // Report the first bad setting in editor order even when the links
    // were saved in another order. The design brief comes last.
    let settings = &node.spec().expect("registered design step").settings;
    let mut sources: Vec<_> = sources.filter(|(_, source)| is_step(&source.ty) || source.ty == "motiondirector").collect();
    sources.sort_by_key(|(link, _)| settings.iter().position(|s| s.field == link.to_port).unwrap_or(settings.len()));
    for (link, source) in sources {
        if source.ty == "motiondirector" {
            if link.to_port == "plan" { return Err(mismatched_plan()); }
            continue;
        }
        let parent = matches!(link.to_port.as_str(), "parentA" | "parentB");
        let problem = match (link.from_port.as_str(), link.to_port.as_str()) {
            (_, "runIf" | "timeoutMs") => continue,
            ("dna", _) if parent => continue,
            ("plan", "plan") if target(source)? == expected => continue,
            ("plan", "plan") => return Err(mismatched_plan()),
            ("plan", _) => "Connect the design plan to the plan input.",
            ("dna", _) => WRONG_PARENT,
            _ if parent => WRONG_PARENT,
            (_, "plan") => "Connect a design plan to this input.",
            _ => continue,
        };
        return Err(NanoodleError::with_code(ErrorCode::InvalidInput, problem));
    }
    Ok(())
}

fn read_plan(value: Option<&Value>) -> Result<Map<String, Value>> {
    let Some(raw) = value.filter(|value| !value.is_null()) else { return Ok(Map::new()) };
    let text = raw.as_str().filter(|text| !too_long(text)).ok_or_else(|| invalid(WRONG_PLAN))?;
    if js_trim(text).is_empty() { return Ok(Map::new()); }
    let Value::Object(plan) = json_text::parse(text).map_err(|_| invalid(WRONG_PLAN))? else { return Err(invalid(WRONG_PLAN)) };
    // Valid keys and scalar values contain no colons. This catches repeated
    // fields, even if one spelling was escaped.
    if text.matches(':').count() != plan.len() { return Err(invalid(WRONG_PLAN)); }
    Ok(plan)
}

fn is_color(text: &str) -> bool {
    text.strip_prefix('#').is_some_and(|digits| digits.len() == 6 && digits.bytes().all(|c| c.is_ascii_hexdigit()))
}

/// Parents contain just the eight fields from the creature generator.
/// The learned trait vector has a fixed width and integer representation.
fn is_parent(text: &str, families: &[&str]) -> bool {
    // As in a plan, each colon must introduce a distinct field.
    if longer_than(text, 2048) || text.matches(':').count() != 8 { return false; }
    let Ok(dna) = json_text::parse(text) else { return false };
    dna["kind"] == "creature" && dna["v"].as_f64() == Some(1.0)
        && dna.as_object().is_some_and(|fields| fields.len() == 8)
        && ["family", "crown", "ears", "tail"].iter().all(|key| dna[key].as_str().is_some_and(|name| families.contains(&name)))
        && dna["color"].as_str().is_some_and(is_color)
        && dna["traits"].as_array().is_some_and(|traits| traits.len() == 24 && traits.iter().all(|value|
            value.as_f64().is_some_and(|n| n.fract() == 0.0 && n.abs() <= 10_000.0)))
}

/// A number in a saved control may be written as text. A number in
/// the JSON plan must already be numeric.
fn check_field(field: &FieldSpec, value: &Value, from_plan: bool) -> Result<()> {
    let text = value.as_str().map(|s| if from_plan { s } else { js_trim(s) });
    match field.kind {
        Kind::Number => {
            let whole = field.field != "duration";
            let min = field.min.unwrap_or(f64::NEG_INFINITY);
            let max = field.max.unwrap_or(f64::INFINITY);
            let n = if from_plan { value.as_f64() } else { number(value) };
            if !n.is_some_and(|n| (min..=max).contains(&n) && (!whole || n.fract() == 0.0)) {
                let kind = if whole { "a whole number" } else { "a number" };
                return Err(invalid(format!("Set {} to {kind} from {min} to {max}.", field.field)));
            }
        }
        Kind::Select if !text.is_some_and(|name| field.options.contains(&name)) => {
            return Err(invalid(format!("Choose {} from {}.", field.field, field.options.join(", "))));
        }
        _ if field.field == "color" && text != Some("") && !text.is_some_and(is_color) => {
            return Err(invalid("Use an accent color such as #48c4ab or leave it blank."));
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn contains_asset(text: &str) -> bool {
    inline_file(text) || text.to_ascii_lowercase().split(r#""kind""#).skip(1).any(|after| {
        js_trim(after).strip_prefix(':').is_some_and(|value| js_trim(value).starts_with(r#""creature""#))
    })
}

pub(crate) fn check(node: &Node, given: &Given) -> Result<()> {
    let known = |key: &str| !given.pending.contains(&key);
    // Only null and blank text take a control's default. Even an empty
    // array is a malformed choice and must fail before a paid step.
    let control = |key: &str| node.fields.get(key).filter(|value|
        known(key) && !value.is_null() && value.as_str().is_none_or(|s| !js_trim(s).is_empty()));
    let editing = node.ty == "artdirector";
    let spec = node_spec(target(node)?).expect("registered design target");
    if editing {
        for (key, code, message) in [
            ("prompt", ErrorCode::MissingInput, "Describe the design change for Art Director."),
            ("model", ErrorCode::NoModel, "Choose a chat model for Art Director."),
        ] {
            if known(key) && node.fields.get(key).and_then(Value::as_str).is_none_or(|s| js_trim(s).is_empty()) {
                return Err(NanoodleError::with_code(code, message));
            }
        }
        if ["prompt", "model"].iter().any(|key| known(key) && node.fields.get(*key).and_then(Value::as_str).is_some_and(contains_asset)) {
            return Err(NanoodleError::with_code(ErrorCode::InvalidInput,
                "Art Director takes a text brief and a design plan. Connect artwork and DNA to the asset."));
        }
    }
    if node.ty == "creaturebreeder" {
        let family = spec.settings.iter().find(|field| field.field == "family").expect("creature families");
        for key in ["parentA", "parentB"] {
            if let Some(parent) = control(key) {
                if !parent.as_str().is_some_and(|s| is_parent(s, &family.options)) { return Err(invalid(WRONG_PARENT)); }
            }
        }
    }
    let plan = read_plan(node.fields.get("plan").filter(|_| known("plan")))?;
    let settings = spec.settings.iter().filter(|field| !matches!(field.field, "parentA" | "parentB" | "plan"));
    if plan.keys().any(|key| !settings.clone().any(|item| item.field == key)) {
        return Err(invalid(WRONG_PLAN));
    }
    let mut writers = given.sources.iter().filter(|source| source.0 == "plan").peekable();
    let complete = !known("plan") && writers.peek().is_some() && writers.all(|source| source.2 == "plan" && is_step(source.3));
    for field in settings {
        if let Some(value) = plan.get(field.field) {
            check_field(field, value, true)?;
        } else if !editing && !complete {
            if let Some(value) = control(field.field) {
                check_field(field, value, false)?;
            }
        }
    }
    Ok(())
}
