//! The data shared by Animate 2D and Motion director. A manually supplied
//! plan can omit settings. An edit must keep them all, in any order. The
//! text given to the model and to the next step always uses the order below.

use crate::json_text;
use crate::step::empty_result;
use crate::unset::js_trim;
use crate::values::pretty_json;
use crate::{ErrorCode, NanoodleError, Result};
use serde_json::{json, Value};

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

/// The editor counts UTF-16 units. A stored half-pair is one such unit.
pub(crate) fn too_long(text: &str) -> bool {
    if text.len() <= 16_384 {
        return false;
    }
    let mut units = 0;
    text.chars().any(|c| {
        units += if json_text::half(c).is_some() { 1 } else { c.len_utf16() };
        units > 16_384
    })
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

pub(crate) fn read(value: Option<&Value>) -> Result<Value> {
    let parsed;
    let input = match value {
        None | Some(Value::Null) => return Ok(defaults()),
        Some(Value::String(text)) => {
            let raw = js_trim(text);
            if raw.is_empty() {
                return Ok(defaults());
            }
            let path = raw.to_ascii_lowercase();
            parsed = if PATHS.contains(&path.as_str()) { json!({ "path": path }) } else { parse_json(raw, "The motion plan")? };
            &parsed
        }
        Some(value @ Value::Object(_)) => value,
        _ => return Err(invalid("Use a motion plan or a path name.")),
    };

    let mut plan = defaults();
    let unknown = || invalid("Use a motion plan with path, x, y, size, travel, tilt, cycles, trail, effect or points.");
    for (key, value) in input.as_object().ok_or_else(unknown)? {
        *plan.get_mut(key).ok_or_else(unknown)? = value.clone();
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

/// An edit is already billed when it is checked. Any problem with the
/// model's answer is an empty result, even a bad setting in a valid diff.
pub(crate) fn changed(before: &str, candidate: &str) -> Result<String> {
    let value = json_text::parse(candidate).map_err(|_| empty_result("Motion director returned invalid JSON. Try a smaller change."))?;
    let original = defaults();
    let keys = original.as_object().unwrap().keys();
    if keys.clone().any(|key| value.get(key).is_none()) {
        return Err(empty_result("Motion director removed a setting. Try a smaller change."));
    }
    let plan = read(Some(&value)).map_err(|error| empty_result(error.message))?;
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
    fn manual_defaults_and_repeated_keys_cannot_hide_a_bad_edit() {
        let before = pretty_json(&defaults());
        for (candidate, diagnostic) in [
            (before.replace("  \"x\": 50,\n", ""), "removed a setting"),
            (before.replace("\"x\": 50", "\"x\": 50,\"\\u0078\": 70"), "repeated a setting"),
            (before.replace("\"x\": 50", "\"x\": 50.0"), "did not change"),
            (before.replace("\"x\": 50", "\"x\": \"2\""), "Set x to a number"),
            (before.replace("\"x\": 50", "\"x\":  "), "invalid JSON"),
        ] {
            let error = changed(&before, &candidate).unwrap_err();
            assert_eq!(error.code, Some(ErrorCode::EmptyResult));
            assert!(error.message.contains(diagnostic), "{}", error.message);
        }
    }
}
