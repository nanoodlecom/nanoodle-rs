//! Split text: takes fields out of a JSON answer, or lines out of a list. The
//! rules are in SPEC-engine, "Split text".

use crate::unset::{js_space, js_trim};
use crate::values::{js_string, value_text};
use crate::{json_text, ErrorCode, NanoodleError, Result};
use serde_json::{Map, Value};

/// What a step takes when its file does not say, and how many things at most.
const NAMES: &str = "title\nprompt";
const MOST_NAMES: usize = 8;
/// An answer never holds JSON as deep as this.
const DEEPEST: usize = 100;
/// Brackets of a text that may be the start of JSON.
const MAX_TRIES: usize = 100;

/// What the step takes, which is also what its outputs are called.
pub(crate) fn split_names(fields: &Map<String, Value>) -> Vec<String> {
    let stored = fields.get("names").filter(|names| !names.is_null()).map(js_string);
    let mut names: Vec<String> = Vec::new();
    for line in stored.as_deref().unwrap_or(NAMES).split('\n') {
        let name = js_trim(&json_text::readable(line).replace(['"', '\\'], "")).to_owned();
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
        if names.len() == MOST_NAMES {
            break;
        }
    }
    names
}

fn stop(message: impl Into<String>) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::InvalidInput, message)
}

/// Refuse a step that has nothing to take.
pub(crate) fn check_names(fields: &Map<String, Value>) -> Result<()> {
    if split_names(fields).is_empty() {
        return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, "Type at least one name."));
    }
    Ok(())
}

fn is_whole(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit())
}

/// Is the row a fence, three or more backticks and perhaps a word?
fn is_fence(row: &str) -> bool {
    let row = row.trim_start_matches(js_space);
    let after = row.trim_start_matches('`');
    row.len() - after.len() >= 3 && !after.contains(['`', '{', '['])
}

/// The row without the bullet or number that it starts with, if it has one.
fn unmarked(row: &str) -> Option<&str> {
    let row = row.trim_start_matches(js_space);
    let digits = row.bytes().take_while(u8::is_ascii_digit).count();
    let after = if digits == 0 { row.strip_prefix(['-', '*', '•']) } else { row[digits..].strip_prefix(['.', ')']).filter(|_| digits <= 3) }?;
    let rest = after.trim_start_matches(js_space);
    (rest.len() < after.len()).then_some(rest)
}

fn is_filled(row: &&str) -> bool {
    !js_trim(row).is_empty() && !is_fence(row)
}

/// The row without the three or more backticks at its end, if it has them.
fn before_closing(row: &str) -> Option<&str> {
    let row = row.trim_end_matches(js_space);
    let before = row.trim_end_matches('`');
    (row.len() - before.len() >= 3).then_some(before)
}

/// The rows that hold the answer, when that is not all of them: those between
/// the fences.
fn fenced_rows<'t>(all: &[&'t str]) -> Option<Vec<&'t str>> {
    let fence = all.iter().position(|row| is_fence(row))?;
    if all[..fence].iter().any(|row| unmarked(row).is_some()) {
        return None;
    }
    let mut inside = Vec::new();
    for row in &all[fence + 1..] {
        let last = before_closing(row);
        inside.push(last.unwrap_or(row));
        if last.is_some() {
            break;
        }
    }
    inside.iter().any(is_filled).then_some(inside)
}

/// Where the bracket that the text starts with is closed. Brackets in strings
/// do not count.
fn json_end(text: &str) -> Option<usize> {
    let (mut depth, mut quoted, mut escaped) = (0_usize, false, false);
    for (at, byte) in text.bytes().enumerate() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' if quoted => escaped = true,
            b'"' => quoted = !quoted,
            b'{' | b'[' if !quoted => depth += 1,
            b'}' | b']' if !quoted => {
                depth -= 1;
                if depth == 0 {
                    return Some(at + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// Does the text start as JSON does? After its brackets comes a quote, a
/// comment or the key of an object.
fn starts_json(text: &str) -> bool {
    /// The text after a run of such characters, if it is no longer than that.
    fn skip(text: &str, most: usize, run: impl Fn(char) -> bool) -> Option<&str> {
        let rest = text.trim_start_matches(&run);
        (text.chars().take(most + 1).take_while(|&c| run(c)).count() <= most).then_some(rest)
    }
    let is_quoted = |text: &str| text.starts_with(['"', '\'']) || text.starts_with("//") || text.starts_with("/*");
    let Some(rest) = skip(text, 99, |c| c == '[' || js_space(c)) else { return false };
    if is_quoted(rest) {
        return true;
    }
    let Some(rest) = rest.strip_prefix('{').and_then(|rest| skip(rest, 99, js_space)) else { return false };
    let key = |rest| skip(rest, 99, |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '$' | '-')).filter(|after: &&str| after.len() < str::len(rest));
    is_quoted(rest) || key(rest).and_then(|rest| skip(rest, 9, js_space)).is_some_and(|rest| rest.starts_with(':'))
}

fn is_nested(value: &Value) -> bool {
    value.is_array() || value.is_object()
}

fn is_deep(value: &Value, levels: usize) -> bool {
    match value {
        Value::Array(items) => levels == 0 || items.iter().any(|item| is_deep(item, levels - 1)),
        Value::Object(items) => levels == 0 || items.values().any(|item| is_deep(item, levels - 1)),
        _ => false,
    }
}

fn holds_data(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(|item| is_nested(item) || item.is_string()),
        other => other.as_object().is_some_and(|items| !items.is_empty()),
    }
}

/// With the keys of every object in the order of JavaScript: whole numbers
/// come first.
fn whole_keys_first(value: Value) -> Value {
    let place = |key: &str| key.parse::<u32>().ok().filter(|number| *number < u32::MAX && number.to_string() == key).unwrap_or(u32::MAX);
    match value {
        Value::Array(items) => items.into_iter().map(whole_keys_first).collect(),
        Value::Object(items) => {
            let mut items: Vec<(String, Value)> = items.into_iter().map(|(key, item)| (key, whole_keys_first(item))).collect();
            items.sort_by_key(|(key, _)| place(key));
            items.into_iter().collect()
        }
        other => other,
    }
}

/// The object or list that a text is, or that it is one which is too deep.
fn parsed(text: &str) -> Option<std::result::Result<Value, TooDeep>> {
    match json_text::parse(text) {
        Ok(value) if !is_nested(&value) => None,
        Ok(value) if is_deep(&value, DEEPEST) => Some(Err(TooDeep)),
        Ok(value) => Some(Ok(whole_keys_first(value))),
        // The parser also stops at a depth that another accepts. This look at the text has no such limit.
        Err(_) => serde_json::from_str::<serde::de::IgnoredAny>(text).is_ok().then_some(Err(TooDeep)),
    }
}

struct TooDeep;

/// JSON that was found in a text.
struct Found {
    /// None when it is broken.
    value: Option<Value>,
    /// There is nothing else in the text.
    whole: bool,
    /// It starts a line.
    own_line: bool,
}

/// The first JSON in a text.
fn find_json(text: &str) -> Option<Found> {
    if let Some(all) = parsed(text) {
        let value = all.ok();
        return Some(Found { whole: value.is_some(), value, own_line: true });
    }
    for (at, _) in text.match_indices(['{', '[']).take(MAX_TRIES) {
        let line = text[..at].rfind('\n').map_or(0, |end| end + 1);
        let own_line = js_trim(&text[line..at]).is_empty();
        let rest = &text[at..];
        let found = |value| Some(Found { value, whole: false, own_line });
        match json_end(rest).and_then(|end| parsed(&rest[..end])) {
            Some(Ok(value)) if holds_data(&value) => return found(Some(value)),
            Some(Ok(_)) => {}
            Some(Err(TooDeep)) => return found(None),
            None if starts_json(rest) => return found(None),
            None => {}
        }
    }
    None
}

/// The names of what a JSON answer holds, one more than a message shows.
fn json_paths(value: &Value, at: &str, out: &mut Vec<String>) {
    let mut look = |key: String, first: usize, item: &Value| {
        if out.len() > 12 {
            return;
        }
        if is_nested(item) {
            json_paths(item, &format!("{at}{key}."), out);
        } else if !item.is_null() {
            out.push(if first > 0 { first.to_string() } else { format!("{at}{key}") });
        }
    };
    match value {
        Value::Array(items) => items.iter().enumerate().for_each(|(i, item)| look(i.to_string(), if at.is_empty() { i + 1 } else { 0 }, item)),
        other => other.as_object().into_iter().flatten().for_each(|(key, item)| look(key.clone(), 0, item)),
    }
}

fn own<'v>(value: &'v Value, key: &str) -> Option<&'v Value> {
    match value {
        Value::Array(items) => key.parse().ok().filter(|index: &usize| index.to_string() == key).and_then(|index| items.get(index)),
        other => other.as_object()?.get(key),
    }
    .filter(|value| !value.is_null())
}

/// What the text has under this name. A number counts the items of a list, or
/// the lines when there is none.
fn find(json: Option<&Found>, lines: &[&str], name: &str) -> Result<String> {
    let held = json.and_then(|json| json.value.as_ref());
    if is_whole(name) {
        let at = |count: usize| name.parse::<usize>().ok().and_then(|n| n.checked_sub(1)).filter(|&index| index < count);
        let (count, item) = match held {
            Some(Value::Array(items)) => (items.len(), at(items.len()).map(|index| &items[index]).filter(|item| !item.is_null()).map(value_text)),
            Some(value) if json.is_some_and(|json| json.whole) || own(value, name).is_some() => return field(value, name),
            _ => (lines.len(), at(lines.len()).map(|index| lines[index].to_owned())),
        };
        return item.ok_or_else(|| stop(format!("There is no line {name} in this list of {count}.")));
    }
    match held {
        Some(value) => field(value, name),
        None => Err(stop(format!("This text has no JSON in it, so there is no “{name}”. Set the LLM’s output format to JSON, or type line numbers."))),
    }
}

fn field(value: &Value, name: &str) -> Result<String> {
    let found = own(value, name).or_else(|| name.split('.').try_fold(value, own));
    found.map(value_text).ok_or_else(|| {
        let mut has = Vec::new();
        json_paths(value, "", &mut has);
        let more = if has.len() > 12 { " …" } else { "" };
        has.truncate(12);
        let has = if has.is_empty() { "{}".to_owned() } else { has.join(", ") + more };
        stop(format!("There is no “{name}” in this text. It has: {has}"))
    })
}

/// The outputs of the step by name. Fails when the text does not hold one,
/// unless the step gives an empty text for it.
pub(crate) fn split_text(fields: &Map<String, Value>, text: &str) -> Result<Vec<(String, String)>> {
    check_names(fields)?;
    let leaves_empty = fields.get("missing").is_some_and(|missing| missing == "empty");
    let all: Vec<&str> = text.split('\n').collect();
    let last = all.len() - 1;
    let all: Vec<&str> = all.into_iter().enumerate().map(|(i, row)| if i < last { row.strip_suffix('\r').unwrap_or(row) } else { row }).collect();
    if !leaves_empty && !all.iter().any(is_filled) {
        return Err(NanoodleError::with_code(ErrorCode::MissingInput, "There is no text to split."));
    }
    let fenced = fenced_rows(&all);
    let rows = fenced.as_ref().unwrap_or(&all);
    let filled: Vec<&str> = rows.iter().copied().filter(is_filled).collect();
    let marked: Vec<&str> = filled.iter().filter_map(|row| unmarked(row)).collect();
    let is_list = marked.len() > 1;
    let lines: Vec<&str> = if is_list { marked } else { filled.iter().map(|row| unmarked(row).unwrap_or(row)).collect() }.into_iter().map(js_trim).collect();
    let near = find_json(js_trim(&rows.join("\n")));
    let far = if near.is_none() && fenced.is_some() { find_json(&all.join("\n")) } else { None };
    // A list that quotes some JSON in its items is still a list.
    let in_item = is_list && near.as_ref().is_some_and(|near| !near.whole && !near.own_line && near.value.as_ref().is_none_or(Value::is_array));
    split_names(fields).into_iter().map(|name| {
        let from = if !is_whole(&name) { near.as_ref().or(far.as_ref()) } else if in_item { None } else { near.as_ref() };
        if from.is_some_and(|from| from.value.is_none()) {
            return Err(stop("The JSON in this text is cut off or broken. Run the step it comes from again, or ask for a shorter answer."));
        }
        match find(from, &lines, &name) {
            Ok(text) => Ok((name, text)),
            Err(_) if leaves_empty => Ok((name, String::new())),
            Err(error) => Err(error),
        }
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cpu_time;
    use serde_json::json;

    fn split(names: &str, missing: &str, text: &str) -> Result<Vec<(String, String)>> {
        split_text(json!({ "names": names, "missing": missing }).as_object().unwrap(), text)
    }

    /// Only `inspect` shows them, for a run refuses such a graph.
    #[test]
    fn names_that_are_no_text_read_as_in_the_other_executors() {
        for (stored, names) in [(json!(["title", null, "b"]), vec!["title,,b"]), (json!([]), vec![]), (json!({ "a": 1 }), vec!["[object Object]"]), (json!(5), vec!["5"])] {
            assert_eq!(split_names(json!({ "names": stored }).as_object().unwrap()), names);
        }
    }

    #[test]
    fn text_of_a_model_may_be_anything_and_is_read_in_a_moment() {
        const LONG: usize = 100_000;
        let many = |part: &str| part.repeat(LONG);
        let texts = [
            many("`"), format!("```\n{}x", many("`")), format!("```{}`", many(" ")), format!("{}x", many(" ")), many("- \n"), many("\r"),
            many("["), many("[") + &many("]"), format!("{}1{}", many("{\"a\":"), many("}")), format!("{{\"a\":{}", many("[")), many("\""), many("\\"),
            "[x ".repeat(100) + &many("\" "), format!("[ {}x", many(" ")), format!("{{{}:", many("a")), format!("{{\"a\":\"{}", many("\\")),
            format!("[{}null]", many("null,")), many("[\""), many("1"), format!("[{}]", many("1")), format!("[\"a\",1{}e{0}]", many("0")),
        ];
        let since = cpu_time::seconds();
        for text in &texts {
            for (names, missing) in [("title\n1", "empty"), ("title\n1", "stop"), ("a.b", "empty"), ("a.b", "stop")] {
                if let Err(error) = split(names, missing, text) {
                    assert!(error.code.is_some() && error.message.len() < 1000, "{names} {missing} {:?}", &text[..20]);
                }
            }
        }
        // A search that starts over at every character takes minutes.
        assert!(cpu_time::seconds() - since < 60.0);
    }

    #[test]
    fn a_name_of_the_languages_own_objects_reaches_nothing() {
        for name in ["__proto__", "constructor", "length", "a.length", "a.0.length", "0.length"] {
            assert_eq!(split(name, "stop", r#"{"a":["x"]}"#).unwrap_err().code, Some(ErrorCode::InvalidInput), "{name}");
            assert_eq!(split(name, "empty", r#"{"a":["x"]}"#).unwrap(), [(name.to_owned(), String::new())]);
        }
    }
}
