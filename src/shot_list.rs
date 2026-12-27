//! A list of shots for a video, as JSON text on the input `multi_prompt`. Some
//! models take it in place of the prompt. Then shots that say how long they
//! are make a clip as long as all of them together.

use crate::unset::{js_number, js_parse_float, js_trim};
use crate::values::{number_text, to_fixed, value_text};
use crate::video::parameters;
use crate::video_jobs::option_values;
use crate::wording::{is_word, says};
use crate::{json_text, ErrorCode, NanoodleError, Result};
use serde_json::Value;

/// The list in a JSON text. An LLM may fence its answer. None when there is
/// no list or nothing in it.
pub(crate) fn json_list(text: &str) -> Option<Vec<Value>> {
    let text = js_trim(text);
    let text = text.strip_prefix("```").map_or(text, |text| text.trim_start_matches(is_word));
    match json_text::parse(js_trim(text.strip_suffix("```").unwrap_or(text))).ok()? {
        Value::Array(list) if !list.is_empty() => Some(list),
        _ => None,
    }
}

/// "Use either prompt or multi_prompt": the list goes out in place of the
/// prompt.
pub(crate) fn is_instead_of_prompt(row: &Value, key: &str) -> bool {
    says(&parameters(row)[key]["description"].as_str().unwrap_or_default().to_ascii_lowercase(), "either prompt or")
}

/// The seconds of the clip that these shots set, as the model lists them.
/// None where the length of the step counts.
pub(crate) fn shots_secs(row: &Value, list: &[Value]) -> Option<String> {
    if !is_instead_of_prompt(row, "multi_prompt") || option_values(row, "duration").is_empty() {
        return None;
    }
    // None when one shot does not say.
    let seconds: Option<f64> = list.iter().map(|shot| js_parse_float(&value_text(shot.get("duration")?))).sum();
    seconds.filter(|seconds| *seconds > 0.0).map(|seconds| number_text(to_fixed(seconds, 3).parse().unwrap_or(seconds)))
}

/// Does the model make a clip of this length?
pub(crate) fn makes_clip(row: &Value, seconds: &str) -> bool {
    option_values(row, "duration").iter().any(|length| length == seconds)
}

/// Fails when the model makes no clip as long as these shots.
pub(crate) fn check_shots(row: &Value, list: &[Value]) -> Result<()> {
    let Some(seconds) = shots_secs(row, list).filter(|seconds| !makes_clip(row, seconds)) else { return Ok(()) };
    let all = option_values(row, "duration");
    let is_next = |pair: &[String]| js_number(&pair[0]) + 1.0 == js_number(&pair[1]);
    let lengths = if all.len() > 2 && all.windows(2).all(is_next) { format!("{}–{}", all[0], all[all.len() - 1]) } else { all.join(", ") };
    Err(NanoodleError::with_code(
        ErrorCode::InvalidInput, format!("The shots add up to {seconds} s. This model makes clips of {lengths} s. Change their durations."),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn shots_set_the_length_of_the_clip() {
        let row = |lengths: &[&str], words: &str| json!({ "supported_parameters": { "parameters": {
            "multi_prompt": { "description": words }, "duration": { "options": lengths.iter().map(|length| json!({ "value": length })).collect::<Vec<_>>() },
        } } });
        const INSTEAD: &str = "Use Either prompt or multi_prompt.";
        let shots = json_list("```json\n[{\"duration\":\"2.5s\"},{\"duration\":0.1},{\"duration\":2.4}]\n```").unwrap();
        assert_eq!(shots_secs(&row(&["5"], INSTEAD), &shots).as_deref(), Some("5"));
        assert_eq!(shots_secs(&row(&["5"], "A list."), &shots), None);
        assert_eq!(shots_secs(&row(&[], INSTEAD), &shots), None);
        assert_eq!(shots_secs(&row(&["5"], INSTEAD), &[json!({ "duration": 5 }), json!("walk")]), None);
        assert_eq!(shots_secs(&row(&["5"], INSTEAD), &[json!({ "duration": "2.0625" }), json!({ "duration": 3 })]).as_deref(), Some("5.063"));
        assert!(check_shots(&row(&["4", "5"], INSTEAD), &shots).is_ok());
        for (lengths, named) in [(&["6", "8"][..], "6, 8"), (&["6", "7"], "6, 7"), (&["6", "7", "8"], "6–8"), (&["auto", "6", "7"], "auto, 6, 7")] {
            let error = check_shots(&row(lengths, INSTEAD), &shots).unwrap_err();
            assert_eq!(error.message, format!("The shots add up to 5 s. This model makes clips of {named} s. Change their durations."));
        }
        for text in ["", "[]", "{}", "walk", "```"] {
            assert_eq!(json_list(text), None, "{text}");
        }
    }

    #[test]
    fn a_list_is_read_at_once_however_many_blanks_a_model_writes() {
        for text in ["```json\n[1]\n```", "```[1]```", " \n```\u{a0}[1]\u{a0}``` "] {
            assert_eq!(json_list(text), Some(vec![json!(1)]), "{text}");
        }
        let since = std::time::Instant::now();
        for text in [format!("[1{}x", " ".repeat(200_000)), format!("```{}x", "\n".repeat(200_000))] {
            assert_eq!(json_list(&text), None);
        }
        assert!(since.elapsed().as_secs() < 2);
    }
}
