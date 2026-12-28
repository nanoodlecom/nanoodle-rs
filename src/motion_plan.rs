//! The plans shared by Motion director and the animation steps. A manually supplied
//! plan can omit settings. An edit must keep them all, in any order. The
//! text given to the model and to the next step always uses the order below.

use crate::json_text;
use crate::step::empty_result;
use crate::unset::{js_number, js_trim};
use crate::values::{json_number, pretty_json};
use crate::{ErrorCode, NanoodleError, Result};
use serde_json::{json, Map, Value};

pub(crate) const EFFECTS: &[&str] = &["fireflies", "current", "stars", "aurora", "petals", "galaxy", "rain"];
const PATHS: &[&str] = &["drift", "orbit", "figure8", "bounce", "still", "custom"];

fn defaults() -> Value {
    json!({
        "path": "drift", "x": 50, "y": 50, "size": 42, "travel": 18, "tilt": 0,
        "cycles": 1, "trail": 0, "effect": "none", "points": []
    })
}

fn invalid(message: impl Into<String>) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::InvalidSetting, message)
}

pub(crate) fn invalid_target() -> NanoodleError {
    invalid("Choose Animate 2D, Particle morph or Ink transition.")
}

/// The editor counts UTF-16 units. A stored half-pair is one such unit.
pub(crate) fn longer_than(text: &str, limit: usize) -> bool {
    if text.len() <= limit {
        return false;
    }
    let mut units = 0;
    text.chars().any(|c| {
        units += if json_text::half(c).is_some() { 1 } else { c.len_utf16() };
        units > limit
    })
}

pub(crate) fn too_long(text: &str) -> bool {
    longer_than(text, 16_384)
}

/// Plan and sprite layout text can come from a model in one Markdown fence.
pub(crate) fn parse_json(raw: &str, what: &str) -> Result<Value> {
    if too_long(raw) {
        return Err(invalid(format!("{what} is too long. Keep it under 16 KB.")));
    }
    let body = match raw.strip_prefix("```").and_then(|rest| rest.strip_suffix("```")) {
        Some(rest) if rest.get(..4).is_some_and(|tag| tag.eq_ignore_ascii_case("json")) => &rest[4..],
        Some(rest) => rest,
        None => raw,
    };
    json_text::parse(body).map_err(|_| invalid(format!("{what} needs valid JSON.")))
}

/// A director edits a stand-alone plan, without a film's controls.
pub(crate) fn read(value: Option<&Value>) -> Result<Value> {
    animation(value, &Map::new(), &[])
}

/// Controls can store a number as text. Plan values must already be numbers.
fn numeric_control(value: &Value) -> Value {
    match value {
        Value::String(text) if !js_trim(text).is_empty() => json_number(js_number(text)),
        _ => value.clone(),
    }
}

/// A partial Animate 2D plan replaces only the controls it names. Particle
/// loops and the effect switch belong to the backdrop, never the path.
pub(crate) fn animation(value: Option<&Value>, fields: &Map<String, Value>, pending: &[&str]) -> Result<Value> {
    let parsed;
    let input = match value {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if js_trim(text).is_empty() => None,
        Some(Value::String(text)) => {
            let raw = js_trim(text);
            let path = raw.to_ascii_lowercase();
            parsed = if PATHS.contains(&path.as_str()) { json!({ "path": path }) } else { parse_json(raw, "The motion plan")? };
            Some(&parsed)
        }
        Some(value @ Value::Object(_)) => Some(value),
        _ => return Err(invalid("Use a motion plan or a path name.")),
    };

    let mut plan = defaults();
    if let Some(input) = input {
        let unknown = || invalid("Use a motion plan with path, x, y, size, travel, tilt, cycles, trail, effect or points.");
        for (key, value) in input.as_object().ok_or_else(unknown)? {
            *plan.get_mut(key).ok_or_else(unknown)? = value.clone();
        }
    }
    for key in ["path", "size", "travel"] {
        if input.is_some_and(|input| input.get(key).is_some()) {
            continue;
        }
        if pending.contains(&key) {
            // A generated path can still be custom. Check the points now
            // and check the actual path again when the wire delivers it.
            if key == "path" && plan["points"].as_array().is_some_and(|points| !points.is_empty()) {
                plan[key] = "custom".into();
            }
            continue;
        }
        let Some(value) = fields.get(key).filter(|v| !v.is_null() && *v != "") else { continue };
        plan[key] = match (key, value) {
            ("path", Value::String(text)) if js_trim(text).is_empty() => continue,
            ("path", Value::String(text)) => js_trim(text).to_ascii_lowercase().into(),
            ("path", value) => value.clone(),
            _ => numeric_control(value),
        };
    }
    if !plan["path"].as_str().is_some_and(|s| PATHS.contains(&s)) {
        return Err(invalid("Choose drift, orbit, figure8, bounce, still or custom."));
    }
    if plan["effect"] != "none" && !plan["effect"].as_str().is_some_and(|s| EFFECTS.contains(&s)) {
        return Err(invalid("Set the motion plan effect to none, fireflies, current, stars, aurora, petals, galaxy or rain."));
    }
    for (name, min, max, whole) in [
        ("x", 0, 100, false), ("y", 0, 100, false), ("size", 1, 100, false), ("travel", 0, 45, false),
        ("tilt", -360, 360, false), ("cycles", 1, 6, true), ("trail", 0, 8, true),
    ] {
        if !plan[name].as_f64().is_some_and(|n| (min as f64..=max as f64).contains(&n) && (!whole || n.fract() == 0.0)) {
            let kind = if whole { "whole number" } else { "number" };
            return Err(invalid(format!("Set {name} to a {kind} from {min} to {max}.")));
        }
    }
    let custom = plan["path"] == "custom";
    let points = plan["points"].as_array().filter(|p| custom || p.is_empty())
        .ok_or_else(|| invalid("Only a custom path takes a list of points."))?;
    if custom && !valid_points(points) {
        return Err(invalid("Use 2 to 16 [time %, x %, y %] points. Start at 0 and increase time to less than 100. The last part returns to the start."));
    }
    Ok(plan)
}

fn valid_points(points: &[Value]) -> bool {
    let mut previous = None;
    (2..=16).contains(&points.len()) && points.iter().all(|point| {
        let Some([t, x, y]) = point.as_array().map(Vec::as_slice) else { return false };
        let Some(time) = t.as_f64() else { return false };
        let valid_time = time < 100.0 && previous.map_or(time == 0.0, |last| time > last);
        previous = Some(time);
        valid_time && [x, y].iter().all(|v| v.as_f64().is_some_and(|n| (0.0..=100.0).contains(&n)))
    })
}

/// A transition can be supplied as a partial plan on top of the card's
/// controls. Only controls accept strings for numbers. An explicit plan
/// value always wins, even when the underlying control is unreadable.
pub(crate) fn transition(ty: &str, value: Option<&Value>, fields: &Map<String, Value>) -> Result<Value> {
    let (mut plan, keys) = match ty {
        "particlemorph" => (
            json!({ "scatter": 83, "duration": 8, "playback": "loop", "hold": 10, "seed": 1 }),
            "Use scatter, duration, playback, hold or seed for Particle morph.",
        ),
        "inktransition" => (
            json!({ "detail": 74, "direction": "right", "duration": 8, "playback": "loop", "hold": 6, "seed": 42 }),
            "Use detail, direction, duration, playback, hold or seed for Ink transition.",
        ),
        _ => return Err(invalid_target()),
    };
    let parsed;
    let input = match value {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if js_trim(text).is_empty() => None,
        Some(Value::String(text)) => {
            parsed = parse_json(js_trim(text), "The motion plan")?;
            Some(&parsed)
        }
        Some(value) => Some(value),
    };
    if input.is_some_and(|v| v.as_object().is_none_or(|map| map.keys().any(|key| plan.get(key).is_none()))) {
        return Err(invalid(keys));
    }
    for (key, setting) in plan.as_object_mut().unwrap() {
        if let Some(value) = input.and_then(|v| v.get(key)) {
            *setting = value.clone();
        } else if let Some(value) = fields.get(key).filter(|v| !v.is_null() && *v != "") {
            *setting = if setting.is_number() { numeric_control(value) } else { value.clone() };
        }
    }

    let within = |field: &str, min, max| plan[field].as_f64().is_some_and(|number| (min..=max).contains(&number));
    if !within("duration", 1.0, 30.0) {
        return Err(invalid("Set the animation length from 1 to 30 seconds."));
    }
    if !matches!(plan["playback"].as_str(), Some("loop" | "once")) {
        return Err(invalid("Choose one way or a return loop."));
    }
    if !within("hold", 0.0, 40.0) {
        return Err(invalid("Set the hold at each end from 0 to 40 percent."));
    }
    if !within("seed", 0.0, 9999.0) || !plan["seed"].as_f64().is_some_and(|n| n.fract() == 0.0) {
        return Err(invalid("Set the pattern seed to a whole number from 0 to 9999."));
    }
    if ty == "particlemorph" {
        if !within("scatter", 0.0, 150.0) {
            return Err(invalid("Set scatter from 0 to 150 percent."));
        }
    } else {
        if !within("detail", 0.0, 150.0) {
            return Err(invalid("Set edge detail from 0 to 150 percent."));
        }
        if !matches!(plan["direction"].as_str(), Some("right" | "left" | "up" | "down" | "center")) {
            return Err(invalid("Choose an ink direction or spread from the center."));
        }
    }
    Ok(plan)
}

pub(crate) fn director(target: &str, value: Option<&Value>) -> Result<Value> {
    match target {
        "animate2d" => read(value),
        _ => transition(target, value, &Map::new()),
    }
}

/// An edit is already billed when it is checked. Any problem with the
/// model's answer is an empty result, even a bad setting in a valid diff.
pub(crate) fn changed(target: &str, before: &str, candidate: &str) -> Result<String> {
    let value = json_text::parse(candidate).map_err(|_| empty_result("Motion director returned invalid JSON. Try a smaller change."))?;
    let original = director(target, None)?;
    let keys = original.as_object().unwrap().keys();
    if keys.clone().any(|key| value.get(key).is_none()) {
        return Err(empty_result("Motion director removed a setting. Try a smaller change."));
    }
    let plan = director(target, Some(&value)).map_err(|error| empty_result(error.message))?;
    // Validation excludes colons from every value. This catches repeated
    // keys even when their spellings differ by a JSON escape.
    if candidate.matches(':').count() != keys.len() {
        return Err(empty_result("Motion director repeated a setting. Try a smaller change."));
    }
    let after = pretty_json(&plan);
    if after == before {
        return Err(empty_result("The motion plan did not change. Ask for a specific change."));
    }
    Ok(after)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_plans_get_the_same_order_regardless_of_the_input() {
        let path = read(Some(&json!(" \u{feff}OrBiT\n"))).unwrap();
        let fenced = "```JSON\n{\"x\":5e1,\"path\":\"orbit\"}\n```";
        assert_eq!(pretty_json(&read(Some(&json!(fenced))).unwrap()), pretty_json(&path));
        let custom = read(Some(&json!({"points": [[0, 30, 20], [60, 1e-7, 33.5]], "path": "custom"}))).unwrap();
        assert!(pretty_json(&custom).starts_with("{\n  \"path\": \"custom\",\n  \"x\": 50,\n  \"y\": 50,"));
        assert!(pretty_json(&custom).ends_with("      1e-7,\n      33.5\n    ]\n  ]\n}"));
    }

    #[test]
    fn plan_and_reply_limits_count_utf16_units_before_removing_fences() {
        let long = "😀".repeat(8192);
        assert!(!too_long(&long));
        assert!(too_long(&(long + "a")));
        let half = json_text::stand_in(0xd800);
        assert!(!too_long(&half.to_string().repeat(16_384)));
        let body = format!("```json{{{}}}```", " ".repeat(16_372));
        assert_eq!(parse_json(&body, "Plan").unwrap(), json!({}));
        assert!(parse_json(&body.replace('{', "{ "), "Plan").unwrap_err().message.contains("too long"));
    }

    #[test]
    fn a_custom_path_requires_distinct_times_and_numeric_coordinates() {
        for points in [
            json!([[0, 50, 50]]), json!([[1, 0, 0], [99, 50, 50]]), json!([[0, 0, 0], [100, 50, 50]]),
            json!([[0, 0, 0], [10, 50, 50], [10, 90, 90]]), json!([[0, 0, 0], [80, 50, "50"]]),
        ] {
            let err = read(Some(&json!({ "path": "custom", "points": points }))).unwrap_err();
            assert_eq!(err.code, Some(ErrorCode::InvalidSetting));
            assert!(err.message.starts_with("Use 2 to 16"));
        }
    }

    #[test]
    fn a_partial_animation_keeps_the_other_controls_and_plain_plan_types() {
        let fields = json!({"path": " OrBiT ", "size": "39", "travel": "12.5", "cycles": "4", "effect": "rain"});
        let resolve = |value: &Value| animation(Some(value), fields.as_object().unwrap(), &[]).unwrap();
        let mut expected = read(Some(&json!("orbit"))).unwrap();
        expected["size"] = 65.into();
        expected["travel"] = 12.5.into();
        for raw in [json!({"size": 65}), json!(r#"{"size":65}"#), json!("```json\n{\"size\":65}\n```")] {
            assert_eq!(resolve(&raw), expected);
        }
        expected["size"] = 39.into();
        assert_eq!(resolve(&json!("  ")), expected);
        expected["path"] = "bounce".into();
        assert_eq!(resolve(&json!(" Bounce ")), expected);
        assert_eq!(resolve(&json!({"travel": 0}))["travel"], 0);
        assert_eq!(resolve(&json!({"path": "custom", "points": [[0,20,70],[50,40,90]]}))["path"], "custom");
    }

    #[test]
    fn only_controls_that_the_plan_uses_have_to_work() {
        let fields = json!({"path":"wrong", "size":0, "travel":" "});
        let fields = fields.as_object().unwrap();
        let complete = json!({"path":"still", "size":70, "travel":5});
        assert!(animation(Some(&complete), fields, &[]).is_ok());
        assert!(animation(Some(&json!({"size":"65"})), &Map::new(), &[]).is_err());
        for bad in [json!({"size":0}), json!({"travel":" "}), json!({"size":true}), json!({"travel":46}),
                    json!({"size":101}), json!({"path":"climb"}), json!({"path":["orbit"]})] {
            assert!(animation(None, bad.as_object().unwrap(), &[]).is_err(), "{bad}");
        }
        let raw = json!({"points":[[0,20,70],[50,40,90]]});
        let pending = ["path", "size", "travel"];
        assert!(animation(Some(&raw), fields, &pending).is_ok());
        assert!(animation(Some(&json!({"points":[[0,20,70]]})), fields, &pending).is_err());
        assert!(animation(Some(&json!({"path":"orbit", "points":raw["points"]})), fields, &pending).is_err());
    }

    #[test]
    fn a_partial_transition_plan_overrides_only_the_named_controls() {
        let fields = json!({
            "detail": "stale", "duration": " 1.25 ", "playback": "once", "seed": "0x10",
            "direction": "left", "hold": "", "color": "#111111"
        });
        let partial = json!({"detail": 150, "direction": "center"});
        let plan = transition("inktransition", Some(&partial), fields.as_object().unwrap()).unwrap();
        assert_eq!(pretty_json(&plan), "{\n  \"detail\": 150,\n  \"direction\": \"center\",\n  \"duration\": 1.25,\n  \"playback\": \"once\",\n  \"hold\": 6,\n  \"seed\": 16\n}");
        assert!(transition("inktransition", None, fields.as_object().unwrap()).is_err());
        let blank = json!({"scatter": " "});
        assert!(transition("particlemorph", None, blank.as_object().unwrap()).is_err());
    }

    #[test]
    fn transition_plans_reject_cross_target_fields_and_require_numeric_values() {
        let valid = json!({"hold": 40, "seed": 9999, "duration": 30, "scatter": 0});
        assert!(director("particlemorph", Some(&valid)).is_ok());
        assert!(director("inktransition", Some(&valid)).is_err());
        for bad in [
            json!({"word": "END"}), json!({"seed": 1.25}), json!({"hold": 40.1}),
            json!({"duration": "8"}), json!({"playback": "repeat"}), json!({"scatter": 151}),
            json!("null"), json!("orbit"), json!([]),
        ] {
            assert_eq!(director("particlemorph", Some(&bad)).unwrap_err().code, Some(ErrorCode::InvalidSetting));
        }
    }

    #[test]
    fn an_edit_must_keep_exactly_the_settings_of_its_transition() {
        for target in ["particlemorph", "inktransition"] {
            let before = pretty_json(&director(target, None).unwrap());
            let edited = before.replace("\"duration\": 8", "\"duration\": 5");
            assert_eq!(changed(target, &before, &edited).unwrap(), edited);
            for bad in [
                edited.replace("  \"duration\": 5,\n", ""),
                edited.replace("\"duration\": 5", "\"duration\": 5, \"duration\": 6"),
                edited.replace("\"duration\": 5", "\"duration\": 0"),
            ] {
                assert_eq!(changed(target, &before, &bad).unwrap_err().code, Some(ErrorCode::EmptyResult));
            }
        }
    }

    #[test]
    fn manual_defaults_and_repeated_keys_cannot_hide_a_bad_edit() {
        let before = pretty_json(&defaults());
        for (candidate, diagnostic) in [
            (before.replace("  \"x\": 50,\n", ""), "removed a setting"),
            (before.replace("\"x\": 50", "\"x\": 50,\"\\u0078\": 70"), "repeated a setting"),
            (before.replace("\"x\": 50", "\"x\": 50.0"), "did not change"),
            (before.replace("\"x\": 50", "\"x\": \"2\""), "Set x to a number"),
            (before.replace("\"x\": 50", "\"x\":  "), "invalid JSON"),
        ] {
            let error = changed("animate2d", &before, &candidate).unwrap_err();
            assert_eq!(error.code, Some(ErrorCode::EmptyResult));
            assert!(error.message.contains(diagnostic), "{}", error.message);
        }
    }
}
