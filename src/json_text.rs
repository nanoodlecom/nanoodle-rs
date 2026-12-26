//! Reads JSON as JavaScript reads it, where serde_json is stricter: deep
//! nesting, numbers too large for a number, and half of a surrogate pair.
//!
//! Text cut in the middle of an emoji leaves half of a "\ud83c\udf55" pair.
//! JavaScript keeps it and sends it on as an escape. A Rust string cannot
//! hold it, so inside this crate a private character stands for it, one for
//! each of the 2048 halves. [`crate::values::json_bytes`] writes the escape
//! again. Text that leaves the crate in any other way goes through
//! [`readable`], which shows U+FFFD.

use serde_json::Value;
use std::borrow::Cow;

/// The last 2048 private characters of Unicode, U+10F800 to U+10FFFF.
const FIRST: u32 = 0x10_F800;

/// The character that stands for this half.
pub(crate) fn stand_in(half: u16) -> char {
    char::from_u32(FIRST + u32::from(half) - 0xD800).expect("a private character for each half")
}

/// The half that this character stands for.
pub(crate) fn half(c: char) -> Option<u16> {
    (u32::from(c) >= FIRST).then(|| (u32::from(c) - FIRST) as u16 + 0xD800)
}

/// May there be a stand-in in this text? A quick look, also at a large file.
pub(crate) fn has_halves(text: &str) -> bool {
    // The first byte of every character from U+100000 on.
    text.as_bytes().contains(&0xF4) && text.chars().any(|c| half(c).is_some())
}

/// The text with U+FFFD for each half.
pub(crate) fn readable(text: &str) -> Cow<'_, str> {
    if has_halves(text) { text.chars().map(|c| if half(c).is_some() { '\u{fffd}' } else { c }).collect::<String>().into() } else { text.into() }
}

/// [`has_halves`], for all text in a value.
pub(crate) fn value_has_halves(value: &Value) -> bool {
    match value {
        Value::String(text) => has_halves(text),
        Value::Array(items) => items.iter().any(value_has_halves),
        Value::Object(entries) => entries.values().any(value_has_halves),
        _ => false,
    }
}

/// [`readable`], for all text in a value.
pub(crate) fn make_readable(value: &mut Value) {
    match value {
        Value::String(text) => {
            if let Cow::Owned(changed) = readable(text) {
                *text = changed;
            }
        }
        Value::Array(items) => items.iter_mut().for_each(make_readable),
        Value::Object(entries) => entries.values_mut().for_each(make_readable),
        _ => {}
    }
}

pub(crate) fn parse(text: &str) -> serde_json::Result<Value> {
    parse_nested(text).or_else(|error| match repair(text) {
        Cow::Owned(text) => parse_nested(&text),
        Cow::Borrowed(_) => Err(error),
    })
}

/// serde_json stops at 128 levels to protect the stack. JavaScript has no
/// such limit, so go on to a depth that is still safe on a small thread.
fn parse_nested(text: &str) -> serde_json::Result<Value> {
    const MAX_DEPTH: usize = 512;
    serde_json::from_str(text).or_else(|error| {
        if !error.to_string().starts_with("recursion limit") || nesting(text) > MAX_DEPTH {
            return Err(error);
        }
        let mut deserializer = serde_json::Deserializer::from_str(text);
        deserializer.disable_recursion_limit();
        let value = serde::Deserialize::deserialize(&mut deserializer)?;
        deserializer.end()?;
        Ok(value)
    })
}

/// How many brackets are open at once, at most.
fn nesting(text: &str) -> usize {
    let (mut depth, mut deepest, mut in_string, mut escaped) = (0_usize, 0, false, false);
    for byte in text.bytes() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' if in_string => escaped = true,
            b'"' => in_string = !in_string,
            b'[' | b'{' if !in_string => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            b']' | b'}' if !in_string => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}

/// The text with a stand-in for each half of a pair, and null for each number
/// that JavaScript reads as Infinity. Borrowed when there is neither.
fn repair(text: &str) -> Cow<'_, str> {
    let bytes = text.as_bytes();
    let unit = |at: usize| (bytes.get(at..at + 2) == Some(b"\\u"))
        .then(|| u16::from_str_radix(text.get(at + 2..at + 6)?, 16).ok()).flatten();
    let mut out = String::new();
    let (mut copied, mut at, mut in_string) = (0, 0, false);
    while at < bytes.len() {
        match bytes[at] {
            b'"' => {
                in_string = !in_string;
                at += 1;
            }
            b'\\' if in_string => match unit(at) {
                Some(0xD800..=0xDBFF) if matches!(unit(at + 6), Some(0xDC00..=0xDFFF)) => at += 12,
                Some(lone @ 0xD800..=0xDFFF) => {
                    out.push_str(&text[copied..at]);
                    out.push(stand_in(lone));
                    at += 6;
                    copied = at;
                }
                // Skip the escaped character too: "\\ud83c" is a backslash and plain letters.
                _ => at += 2,
            },
            b'-' | b'0'..=b'9' if !in_string => {
                let length = bytes[at..].iter().take_while(|b| matches!(b, b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E')).count();
                if text[at..at + length].parse::<f64>().is_ok_and(f64::is_infinite) {
                    out.push_str(&text[copied..at]);
                    out.push_str("null");
                    copied = at + length;
                }
                at += length;
            }
            _ => at += 1,
        }
    }
    if copied == 0 {
        return Cow::Borrowed(text);
    }
    out.push_str(&text[copied..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::values::compact_json;
    use serde_json::json;

    #[test]
    fn half_a_pair_goes_out_as_it_came_in() {
        for (text, sent, shown) in [
            (r#""a \ud83d b""#, r#""a \ud83d b""#, "a \u{fffd} b"),
            (r#""\uDC00\uD800""#, r#""\udc00\ud800""#, "\u{fffd}\u{fffd}"),
            (r#""\ud83c\udf55 \ud83c""#, "\"🍕 \\ud83c\"", "🍕 \u{fffd}"),
        ] {
            let mut value = parse(text).unwrap();
            assert_eq!(compact_json(&value), sent, "{text}");
            assert!(value_has_halves(&value));
            make_readable(&mut value);
            assert_eq!(value, shown, "{text}");
        }
        assert_eq!(parse(r#""\\ud83d""#).unwrap(), "\\ud83d");
        assert!(!value_has_halves(&json!(["🍕", { "a": "é" }])));
    }

    #[test]
    fn a_number_too_large_is_no_number_and_other_mistakes_stay() {
        assert_eq!(parse(r#"{"a":1e999,"b":[-1e999,1e3],"c":"1e999"}"#).unwrap(), json!({ "a": null, "b": [null, 1000.0], "c": "1e999" }));
        for broken in ["", "{", "[1e999", "<p>1e999</p>", "\"\\ud83d", "[1 2]"] {
            assert!(parse(broken).is_err(), "{broken}");
        }
    }
}
