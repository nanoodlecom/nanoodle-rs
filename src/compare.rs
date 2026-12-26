//! Compare: yes or no without a model. Is the number in a text high enough,
//! or is a word in it? The rules are in SPEC-engine, "Compare".

use crate::unset::js_trim;
use crate::values::{number_text, object, one_line};
use crate::wired_settings::{number_in, short_text, without, MARKS};
use crate::{ErrorCode, NanoodleError, Node, Result};
use serde_json::{json, Map, Value};

#[derive(Clone, Copy, PartialEq)]
enum Way {
    AtLeast,
    AtMost,
    Equals,
    Contains,
}

fn way_of(node: &Node) -> Way {
    match node.fields.get("op").and_then(Value::as_str) {
        Some("at most") => Way::AtMost,
        Some("equals") => Way::Equals,
        Some("contains") => Way::Contains,
        _ => Way::AtLeast,
    }
}

impl Way {
    fn needs_numbers(self) -> bool {
        matches!(self, Way::AtLeast | Way::AtMost)
    }
}

/// Read as a setting reads one, but 85% counts as 85.
fn number_of(text: &str) -> Option<f64> {
    number_in(&text.replace('%', ""), false)
}

/// In lowercase, with one space for each run of white space. The text has none
/// at its ends.
fn flat(text: &str) -> String {
    one_line(&text.to_lowercase())
}

/// "**Yes.**" is the word yes.
fn bare(text: &str) -> String {
    let flat = flat(text);
    let word = without(&format!("{MARKS} "), &flat);
    if word.is_empty() { flat } else { word.to_owned() }
}

/// Is all of the text one number, perhaps with a percent sign?
/// `^[-−–]?[\d.,]+ ?%?$`
fn is_number_alone(text: &str) -> bool {
    let text = text.strip_prefix(['-', '−', '–']).unwrap_or(text);
    let digits = text.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | ','));
    let rest = digits.strip_prefix(' ').unwrap_or(digits);
    digits.len() < text.len() && matches!(rest, "" | "%")
}

fn stop(code: ErrorCode, message: impl Into<String>) -> NanoodleError {
    NanoodleError::with_code(code, message)
}

fn value_of(node: &Node) -> String {
    js_trim(&node.field_str("value").unwrap_or_default()).to_owned()
}

/// Fails when the value of a Compare fits no text.
pub(crate) fn check_value(node: &Node) -> Result<()> {
    let value = value_of(node);
    if value.is_empty() {
        return Err(stop(ErrorCode::InvalidSetting, "Type what to compare with."));
    }
    if way_of(node).needs_numbers() && number_of(&value).is_none() {
        return Err(stop(ErrorCode::InvalidSetting, format!("“{}” is not one number. Type one number to compare with.", short_text(&value))));
    }
    Ok(())
}

/// The result of a Compare whose value was checked: the text on the side of
/// the answer, or the answer itself when the text is blank.
pub(crate) fn compare(node: &Node, input: &str) -> Result<Map<String, Value>> {
    let (way, value, text) = (way_of(node), value_of(node), js_trim(input));
    let by_number = way.needs_numbers() || way == Way::Equals && is_number_alone(&value);
    let got = if by_number { number_of(text) } else { None };
    if got.is_none() && way.needs_numbers() {
        return Err(if text.is_empty() {
            stop(ErrorCode::MissingInput, "There is no text to compare.")
        } else {
            stop(ErrorCode::InvalidInput, format!(
                "“{}” is not one number, so it can’t be compared. Have the step before answer with a number only.", short_text(text)
            ))
        });
    }
    let limit = got.and_then(|_| number_of(&value));
    let is_yes = match way {
        Way::AtLeast => got >= limit,
        Way::AtMost => got <= limit,
        Way::Contains => flat(text).contains(&flat(&value)),
        Way::Equals => got.is_some() && got == limit || bare(text) == bare(&value),
    };
    let branch = if is_yes { "yes" } else { "no" };
    let mut out = object(branch, if text.is_empty() { branch } else { text });
    let saw = got.map_or_else(|| short_text(text), number_text);
    out.insert("decision".into(), json!({ "branch": branch, "bare": text.is_empty(), "saw": saw }));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cpu_time;

    fn decision(op: Value, value: &str, text: &str) -> Result<Value> {
        let mut fields = object("op", op);
        fields.insert("value".into(), value.into());
        let node = Node { id: "n".into(), ty: "compare".into(), name: None, fields: fields, unknown: false };
        check_value(&node)?;
        Ok(compare(&node, text)?["decision"].clone())
    }

    #[test]
    fn the_text_of_a_model_may_be_anything_and_is_compared_in_a_moment() {
        let many = |part: &str| part.repeat(100_000);
        let texts = [
            format!("a{}a", many("*")), many("\"'"), format!("a{}a", many(" ")), many("1,"), many("1."), many("1 "), format!("{}5", many("%")),
            format!("5{}", many("0")), format!("{}5", many(".")), many("- "), many("😀"), format!("a{}b", many(".,;!")),
        ];
        let since = cpu_time::seconds();
        for text in &texts {
            for (op, value) in [("at least", "7"), ("at most", "7"), ("equals", "7"), ("equals", "yes"), ("contains", "7"), ("contains", "yes")] {
                match decision(op.into(), value, text) {
                    Ok(decision) => assert!(decision["branch"].is_string() && decision["saw"].as_str().unwrap().chars().count() <= 61),
                    Err(error) => assert!(error.code == Some(ErrorCode::InvalidInput) && error.message.chars().count() < 200, "{error}"),
                }
            }
        }
        // A search that starts over at every character takes minutes.
        assert!(cpu_time::seconds() - since < 60.0);
    }

    #[test]
    fn a_way_that_does_not_exist_is_at_least() {
        for op in [json!("constructor"), json!(""), Value::Null, json!({}), json!(["at most"])] {
            assert_eq!(decision(op.clone(), "7", "8").unwrap()["branch"], "yes", "{op}");
        }
    }
}
