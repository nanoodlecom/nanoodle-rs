//! The checks made before a local animation or transition runs.
//! They mirror the editor's motion modules in page-assets. Settled settings
//! can be checked without Chromium, even before an earlier step is paid for.
//! The page checks the sheet against its actual picture when it draws.

use crate::motion_plan::{animation, longer_than, parse_json, transition, EFFECTS};
use crate::requirements::Given;
use crate::unset::{js_number, js_trim};
use crate::values::{compact_json, js_string, number, truthy};
use crate::{ErrorCode, NanoodleError, Node, Result};
use serde_json::Value;

fn invalid(message: &str) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::InvalidSetting, message)
}

fn missing(message: &str) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::MissingInput, message)
}

/// Can preflight check a director's JSON as the value of this control?
/// A plan that is still to come might override a control. When the plan
/// is known, the usual film checks already honor its overrides.
pub(crate) fn checks_scalar(node: &Node, pending: &[&str], field: &str) -> bool {
    let plan_known = !pending.contains(&"plan");
    match (node.ty.as_str(), field) {
        ("animate2d", "path" | "size" | "travel")
        | (
            "transitionimage",
            "scatter" | "detail" | "direction" | "duration" | "playback" | "hold" | "seed",
        ) => plan_known,
        ("animate2d", "density" | "cycles" | "seed") => {
            // A pending effect can turn particles off, as can a plan
            // when the choice is blank or "From plan".
            let uses_plan = node.fields.get("effect").and_then(Value::as_str).map(js_trim)
                .is_none_or(|name| name.is_empty() || name.eq_ignore_ascii_case("plan"));
            !pending.contains(&"effect") && (plan_known || !uses_plan)
        }
        (
            _,
            "duration" | "aspect" | "color" | "backdrop" | "density" | "cycles" | "seed" | "mode"
            | "fit" | "morphFit",
        ) => true,
        _ => false,
    }
}

pub(crate) fn image_effect(node: &Node) -> Result<&'static str> {
    match node.fields.get("effect") {
        None | Some(Value::Null) => Ok("particlemorph"),
        Some(value) => match value.as_str() {
            Some("" | "particlemorph") => Ok("particlemorph"),
            Some("inktransition") => Ok("inktransition"),
            _ => Err(invalid("Choose Particle morph or Ink transition.")),
        },
    }
}

/// A plan or an effect that an earlier step still has to write could bring
/// particles. Only an explicit "none" always overrides a plan.
pub(crate) fn check(node: &Node, given: &Given) -> Result<()> {
    if node.ty == "transitionimage" {
        if given.pending.contains(&"effect") {
            // Until a wire decides, it is enough that either effect can render.
            return check_transition(node, given, "particlemorph")
                .or_else(|_| check_transition(node, given, "inktransition"));
        }
        return check_transition(node, given, image_effect(node)?);
    }
    let known = |name: &str| !given.pending.contains(&name);
    let field = |name: &str| node.fields.get(name).filter(|value| known(name) && !value.is_null());
    let alone = node.ty == "particles";
    let planned = if alone || directed(given) {
        true
    } else {
        let plan = animation(field("plan"), &node.fields, given.pending)?;
        !known("plan") || plan["effect"] != "none"
    };

    if !known("effect") || particles(field("effect"), alone, planned)? {
        if field("density").is_some_and(|v| !matches!(v.as_str(), Some("" | "light" | "medium" | "dense"))) {
            return Err(invalid("Choose light, medium or dense for the particles."));
        }
        if !whole(field("seed"), 0, 9999) {
            return Err(invalid("Set the pattern seed to a whole number from 0 to 9999."));
        }
        if !whole(field("cycles"), 1, 4) {
            return Err(invalid("Choose 1 to 4 whole particle loops."));
        }
    }
    check_aspect(field("aspect"))?;
    // The editor reads duration with Number(), including true as one, but
    // keeps the default for the empty string.
    let seconds = match field("duration") {
        None => 5.0,
        Some(v) if *v == "" => 5.0,
        Some(Value::Bool(v)) => f64::from(u8::from(*v)),
        Some(v) => js_number(&js_string(v)),
    };
    if !(1.0..=30.0).contains(&seconds) {
        return Err(invalid("Set the animation length from 1 to 30 seconds."));
    }
    if truthy(field("backdrop")).is_some_and(|v| !matches!(v.as_str(), Some("auto" | "sea" | "solid"))) {
        return Err(invalid("Choose Auto, Sea or Solid for the background."));
    }
    check_color(field("color"))?;
    if alone {
        return Ok(());
    }

    let drawn = |port: &str| given.sources.iter().find_map(|&(to, id, from, ty)| {
        (to == "image" && matches!(ty, "draw2d" | "spellforge") && from == port)
            .then_some((id, if ty == "spellforge" { "Spell Forge" } else { "Draw 2D" }))
    });
    if let Some((still, title)) = drawn("image") {
        if given.sources.iter().any(|&(to, id, _, _)| to == "layout" && id == still) {
            return Err(missing(&format!("Connect the sprite sheet output of {title} to the cutout or sheet input.")));
        }
    }
    if !known("layout") || layout(field("layout"), field("clip"))? {
        if !given.ports.contains(&("image", true)) {
            return Err(missing("Connect a sprite sheet with its layout."));
        }
    } else if let Some((_, title)) = drawn("sheet") {
        return Err(missing(&format!("Connect the layout output from {title} as well as the sprite sheet.")));
    }
    Ok(())
}

fn check_aspect(aspect: Option<&Value>) -> Result<()> {
    if truthy(aspect).is_some_and(|v| !matches!(v.as_str(), Some("16:9" | "9:16" | "1:1"))) {
        return Err(invalid("Choose a landscape, portrait or square frame."));
    }
    Ok(())
}

fn check_color(color: Option<&Value>) -> Result<()> {
    if let Some(color) = truthy(color) {
        let text = js_string(color);
        if !text.strip_prefix('#').is_some_and(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit())) {
            return Err(invalid("Choose a six-digit background color."));
        }
    }
    Ok(())
}

/// A director supplies every motion setting. A Text, Choice or other
/// source may only replace some of them, so check the others now.
fn directed(given: &Given) -> bool {
    let mut plans = given.sources.iter().filter(|source| source.0 == "plan").peekable();
    given.pending.contains(&"plan") && plans.peek().is_some() && plans.all(|source| source.3 == "motiondirector")
}

fn check_transition(node: &Node, given: &Given, effect: &str) -> Result<()> {
    let settled;
    let fields = if given.pending.is_empty() {
        &node.fields
    } else {
        settled = node.fields.iter().filter(|(key, _)| !given.pending.contains(&key.as_str()))
            .map(|(key, value)| (key.clone(), value.clone())).collect();
        &settled
    };
    if !directed(given) {
        transition(effect, fields.get("plan"), fields)?;
    }
    check_aspect(fields.get("aspect"))?;
    check_color(fields.get("color"))?;
    if effect == "inktransition" {
        if truthy(fields.get("fit")).is_some_and(|v| !matches!(v.as_str(), Some("cover" | "contain"))) {
            return Err(invalid("Choose Fill frame or Fit picture."));
        }
        return Ok(());
    }

    let end = given.ports.contains(&("image2", true));
    if !given.pending.contains(&"mode") {
        let mode = truthy(fields.get("mode"));
        if mode.is_none_or(|v| *v == "morph") {
            if end
                && truthy(fields.get("morphFit"))
                    .is_some_and(|v| !matches!(v.as_str(), Some("auto" | "original")))
            {
                return Err(invalid("Choose Auto-fit both or Original."));
            }
            if !end && fields.get("word").is_some_and(|v| !v.is_null() && !v.as_str().is_some_and(valid_word)) {
                return Err(invalid("Use one line of up to 64 characters for the end word."));
            }
        } else if !matches!(mode.and_then(Value::as_str), Some("scatter" | "gather")) {
            return Err(invalid("Choose Morph, Scatter or Gather."));
        } else if end {
            return Err(invalid("Only Morph uses an end image. Choose Morph or disconnect that picture."));
        }
    }
    if truthy(fields.get("backdrop")).is_some_and(|v| !matches!(v.as_str(), Some("night" | "solid"))) {
        return Err(invalid("Choose Night sky or Solid."));
    }
    Ok(())
}

/// The card limits the stored word in UTF-16 units and the visible line
/// in Unicode code points. It trims before looking for a line break.
fn valid_word(word: &str) -> bool {
    if longer_than(word, 256) { return false; }
    let line = js_trim(word);
    line.chars().count() <= 64 && !line.contains(['\r', '\n'])
}

/// An effect can be named by its key or by the words on the card.
fn particles(effect: Option<&Value>, alone: bool, planned: bool) -> Result<bool> {
    let labels = ["fireflies", "silk current", "star trails", "aurora lake", "cherry blossoms", "spiral galaxy", "neon rain"];
    let wrong = || invalid("Choose fireflies, current, stars, aurora, petals, galaxy or rain for the particles.");
    let Some(value) = effect else { return Ok(alone || planned) };
    match js_trim(value.as_str().ok_or_else(wrong)?).to_lowercase().as_str() {
        "" => Ok(alone || planned),
        "plan" if !alone => Ok(planned),
        "none" if !alone => Ok(false),
        key if EFFECTS.contains(&key) || labels.contains(&key) => Ok(true),
        _ => Err(wrong()),
    }
}

/// A seed or number of loops may be entered as text. Blank spaces by
/// themselves do not count as an empty field.
fn whole(value: Option<&Value>, min: u32, max: u32) -> bool {
    value.is_none_or(|v| *v == "" || number(v).is_some_and(|n| n.fract() == 0.0 && (f64::from(min)..=f64::from(max)).contains(&n)))
}

/// Layout numbers, unlike a scene's settings, must be actual numbers.
fn integer(value: &Value, min: u32, max: u32) -> Option<u32> {
    let n = value.as_f64()?;
    (n.fract() == 0.0 && (f64::from(min)..=f64::from(max)).contains(&n)).then_some(n as u32)
}

/// Is there a layout? Check every clip, even when the step uses just one.
fn layout(value: Option<&Value>, name: Option<&Value>) -> Result<bool> {
    let raw = match value {
        Some(v) if v.is_object() => compact_json(v),
        Some(v) => js_string(v),
        None => String::new(),
    };
    let name = name.map(js_string).unwrap_or_default();
    let clip = js_trim(&name);
    let raw = js_trim(&raw);
    if raw.is_empty() {
        return if clip.is_empty() { Ok(false) } else { Err(missing("Connect the Draw 2D layout to choose a clip.")) };
    }
    let sheet = parse_json(raw, "The sprite layout")?;
    let bad_layout = || invalid("Use the layout output from Draw 2D with its sprite sheet.");
    let cell = sheet["cell"].as_array().filter(|a| a.len() == 2).ok_or_else(bad_layout)?;
    let w = integer(&cell[0], 1, 8192).ok_or_else(bad_layout)?;
    let h = integer(&cell[1], 1, 8192).ok_or_else(bad_layout)?;
    let clips = sheet["clips"].as_object().filter(|rows| (1..=16).contains(&rows.len())).ok_or_else(bad_layout)?;
    for item in clips.values() {
        let bad_clip = || invalid("Check the row, frames, seconds and loop values in the sprite layout.");
        let row = integer(&item["row"], 0, 15).ok_or_else(bad_clip)?;
        let frames = integer(&item["frames"], 1, 32).ok_or_else(bad_clip)?;
        if !item["seconds"].as_f64().is_some_and(|s| s >= 0.05) || item.get("loop").is_some_and(|v| !v.is_boolean()) {
            return Err(bad_clip());
        }
        if w * frames > 8192 || h * (row + 1) > 8192 {
            return Err(invalid("The layout doesn’t fit the picture. Connect the sprite sheet and layout from the same Draw 2D step."));
        }
    }
    if !clip.is_empty() && !clips.contains_key(clip) {
        return Err(invalid("Clip not found. Use a clip name from the layout or leave it blank for the first row."));
    }
    Ok(true)
}
