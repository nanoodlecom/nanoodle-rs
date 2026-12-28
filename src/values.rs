//! How a stored, wired or supplied value is read and spelled. The rules are
//! JavaScript's, because the editor that writes the graphs uses them.

use crate::json_text;
use crate::unset::{js_number, js_space, js_trim};
use serde_json::ser::{CompactFormatter, Formatter, PrettyFormatter};
use serde_json::{Map, Value};
use std::io;
use url::Url;

/// A value as the text a prompt or a text output holds: numbers and booleans
/// in JavaScript spelling, null as nothing, a list or object as compact JSON.
pub fn value_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Number(n) => n.as_f64().map_or_else(|| n.to_string(), number_text),
        other => compact_json(other),
    }
}

/// JavaScript's String(value) for a value that is there. In a list, null is
/// nothing.
pub(crate) fn js_string(v: &Value) -> String {
    match v {
        Value::Array(items) => items.iter().map(js_string).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".into(),
        other => value_text(other),
    }
}

/// JavaScript's String(number): the shortest digits that read back as the
/// same number, without an exponent between 1e-6 and 1e21.
pub(crate) fn number_text(x: f64) -> String {
    if x == 0.0 {
        return "0".into();
    }
    if !x.is_finite() {
        return if x.is_nan() { "NaN" } else if x > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    // A diff must quote exactly the line the editor supplied. Rust's
    // Display rounds a tie upwards. serde_json and JavaScript choose the
    // even last digit, but use different thresholds for exponent notation.
    let mut shortest = serde_json::Number::from_f64(x).expect("finite number").to_string();
    let Some((mantissa, exponent)) = shortest.split_once('e') else {
        if shortest.ends_with(".0") {
            shortest.truncate(shortest.len() - 2);
        }
        return shortest;
    };
    let exponent: i32 = exponent.parse().expect("JSON has a whole exponent");
    if !(-6..21).contains(&exponent) {
        return format!("{mantissa}e{exponent:+}");
    }
    let sign = if x < 0.0 { "-" } else { "" };
    let mut digits = mantissa.trim_start_matches('-').replace('.', "");
    if exponent < 0 {
        return format!("{sign}0.{}{digits}", "0".repeat((-1 - exponent) as usize));
    }
    let point = exponent as usize + 1;
    if point < digits.len() {
        digits.insert(point, '.');
    } else {
        digits.extend(std::iter::repeat_n('0', point - digits.len()));
    }
    format!("{sign}{digits}")
}

/// Writes numbers and half of a surrogate pair as JSON.stringify does: 5.0
/// is 5, and a stand-in is the escape it stands for.
struct JsFormat<F>(F);

macro_rules! delegate {
    ($($name:ident($($arg:ident: $ty:ty),*);)*) => {
        $(fn $name<W: ?Sized + io::Write>(&mut self, w: &mut W, $($arg: $ty),*) -> io::Result<()> {
            self.0.$name(w, $($arg),*)
        })*
    };
}

impl<F: Formatter> Formatter for JsFormat<F> {
    fn write_f64<W: ?Sized + io::Write>(&mut self, w: &mut W, value: f64) -> io::Result<()> {
        w.write_all(number_text(value).as_bytes())
    }

    fn write_string_fragment<W: ?Sized + io::Write>(&mut self, w: &mut W, fragment: &str) -> io::Result<()> {
        if !json_text::has_halves(fragment) {
            return w.write_all(fragment.as_bytes());
        }
        fragment.chars().try_for_each(|c| match json_text::half(c) {
            Some(half) => write!(w, "\\u{half:04x}"),
            None => write!(w, "{c}"),
        })
    }

    delegate! {
        begin_array(); end_array(); begin_array_value(first: bool); end_array_value();
        begin_object(); end_object(); begin_object_key(first: bool); end_object_key();
        begin_object_value(); end_object_value();
    }
}

fn write_json<F: Formatter>(v: &Value, format: F) -> Vec<u8> {
    let mut out = Vec::with_capacity(128);
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, JsFormat(format));
    serde::Serialize::serialize(v, &mut serializer).expect("writing JSON to memory");
    out
}

/// The bytes of a JSON request body.
pub(crate) fn json_bytes(v: &Value) -> Vec<u8> {
    write_json(v, CompactFormatter)
}

pub(crate) fn compact_json(v: &Value) -> String {
    String::from_utf8(json_bytes(v)).expect("JSON is UTF-8")
}

/// JSON with an escape for all that is not ASCII, half of a surrogate pair
/// included. It is code of the same value in JavaScript.
pub(crate) fn ascii_json(v: &Value) -> String {
    let json = compact_json(v);
    if json.is_ascii() {
        return json;
    }
    let mut out = String::with_capacity(json.len() * 2);
    for c in json.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            c.encode_utf16(&mut [0; 2]).iter().for_each(|unit| out.push_str(&format!("\\u{unit:04x}")));
        }
    }
    out
}

/// JSON.stringify(v, null, 2).
pub(crate) fn pretty_json(v: &Value) -> String {
    String::from_utf8(write_json(v, PrettyFormatter::new())).expect("JSON is UTF-8")
}

/// A number in JavaScript syntax, trimmed and finite. Blank text is not zero.
pub(crate) fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64().filter(|x| x.is_finite()),
        Value::String(s) => text_number(s),
        _ => None,
    }
}

pub(crate) fn text_number(text: &str) -> Option<f64> {
    Some(text).filter(|text| !js_trim(text).is_empty()).map(js_number).filter(|x| x.is_finite())
}

/// A color as `#rrggbb`. The `#` may be missing, so 336699 may have been
/// saved as a number.
pub(crate) fn hex_color(v: &Value) -> Option<String> {
    let text = value_text(v);
    let text = js_trim(&text);
    let digits = text.strip_prefix('#').unwrap_or(text);
    (digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("#{}", digits.to_ascii_lowercase()))
}

/// How a field's value is read.
#[derive(Clone, Copy)]
pub(crate) enum Reading<'s> {
    Text,
    Number,
    Color,
    YesNo,
    /// One of a fixed list.
    OneOf(&'s [&'static str]),
}

impl Reading<'_> {
    /// The word of a yes/no value or a fixed list, in the spelling that the
    /// steps compare. None when the text is none of them.
    pub fn word(self, text: &str) -> Option<&'static str> {
        match self {
            Reading::YesNo => yes_no_word(text),
            Reading::OneOf(options) => options.iter().copied().find(|option| is_word(text, option)),
            _ => None,
        }
    }
}

type Read = fn(&Value) -> Option<Value>;

/// How a value that not every text can be is read, and what messages call it.
pub(crate) fn reader(reading: Reading) -> Option<(Read, &'static str)> {
    match reading {
        Reading::Number => Some((|value| number(value).map(json_number), "a number")),
        Reading::Color => Some((|value| hex_color(value).map(Value::from), "a color such as #efe6d2")),
        _ => None,
    }
}

/// The fields that hold an object or a list. By wire they arrive as JSON
/// text.
pub(crate) fn json_reader(field: &str) -> Option<(Read, &'static str)> {
    match field {
        "modelOpts" => Some((|value| json_text::parse(value.as_str()?).ok().filter(Value::is_object), "a JSON object")),
        "loras" => Some((|value| json_text::parse(value.as_str()?).ok().filter(Value::is_array), "a JSON list")),
        _ => None,
    }
}

/// Is the text this word? Case and spaces around it do not count.
pub(crate) fn is_word(text: &str, word: &str) -> bool {
    js_trim(text).to_lowercase() == word.to_lowercase()
}

/// Is one of these words in the text, in any case?
pub(crate) fn has_word(text: &str, words: &[&str]) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').any(|part| words.iter().any(|word| word.eq_ignore_ascii_case(part)))
}

pub(crate) fn yes_no_word(text: &str) -> Option<&'static str> {
    match js_trim(text).to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some("true"),
        "false" | "0" | "no" | "off" => Some("false"),
        _ => None,
    }
}

/// None when the value says neither yes nor no.
pub(crate) fn yes_no(value: &Value) -> Option<bool> {
    yes_no_word(&value_text(value)).map(|word| word == "true")
}

/// The first characters of a text. JavaScript counts an emoji as two, and can
/// leave half of one.
pub(crate) fn start_of(text: &str, most: usize) -> String {
    char::decode_utf16(text.encode_utf16().take(most)).map(|c| c.unwrap_or_else(|half| json_text::stand_in(half.unpaired_surrogate()))).collect()
}

/// The first 60 characters of a text, in quotes, for a message.
pub(crate) fn quoted_start(text: &str) -> String {
    compact_json(&start_of(text, 60).into())
}

/// A stored count, or `fallback` when it is not a number.
pub(crate) fn whole_number(v: Option<&Value>, fallback: i64) -> i64 {
    v.and_then(number).map_or(fallback, |x| x.trunc() as i64)
}

/// The number with this many decimals, as JavaScript's toFixed() writes it. It
/// rounds one in the middle up, where `{:.2}` goes to the even side.
pub(crate) fn to_fixed(x: f64, decimals: usize) -> String {
    let is_middle = x * f64::powi(2.0, decimals as i32 + 1) % 2.0 == 1.0;
    format!("{:.decimals$}", if is_middle { x.next_up() } else { x })
}

/// A number as JSON holds it, whole numbers without a fraction.
pub(crate) fn json_number(x: f64) -> Value {
    if x.fract() == 0.0 && x.abs() < 9.0e15 { Value::from(x as i64) } else { Value::from(x) }
}

/// A flag the graph stores as true or "true".
pub(crate) fn is_true(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(s)) => s == "true",
        _ => false,
    }
}

/// What JavaScript's `value || other` takes: nothing for a value that is
/// missing, null, false, zero or empty text. A list or an object is something.
pub(crate) fn truthy(v: Option<&Value>) -> Option<&Value> {
    v.filter(|v| !v.is_null() && **v != false && **v != "" && v.as_f64() != Some(0.0))
}

/// Nothing there: missing, null, an empty list or blank text.
pub(crate) fn is_blank(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => true,
        Some(Value::Array(list)) => list.is_empty(),
        Some(Value::String(s)) => js_trim(s).is_empty(),
        Some(_) => false,
    }
}

/// The text with one space for each run of white space.
pub(crate) fn one_line(text: &str) -> String {
    text.split(js_space).filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ")
}

/// "an array" or "an object" for a value that has no single text, else None.
pub(crate) fn not_scalar(v: &Value) -> Option<&'static str> {
    match v {
        Value::Array(_) => Some("an array"),
        Value::Object(_) => Some("an object"),
        _ => None,
    }
}

/// Does the text start with `prefix`, ignoring ASCII case? Looks at no more
/// than the prefix, so it is safe to ask of a large data: URL.
pub(crate) fn has_prefix(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len()).is_some_and(|start| start.eq_ignore_ascii_case(prefix))
}

pub(crate) fn is_hosted(url: &str) -> bool {
    has_prefix(url, "http:") || has_prefix(url, "https:")
}

/// Can this address be opened? "http://" only starts like one.
pub(crate) fn is_link(url: &str) -> bool {
    is_hosted(url) && Url::parse(url).is_ok()
}

/// The lines of a list field such as Choice's options, trimmed, blanks dropped.
pub(crate) fn lines(text: &str) -> Vec<String> {
    text.split('\n').map(js_trim).filter(|s| !s.is_empty()).map(str::to_owned).collect()
}

/// A JSON object with one entry.
pub(crate) fn object(key: &str, value: impl Into<Value>) -> Map<String, Value> {
    Map::from_iter([(key.to_owned(), value.into())])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers_are_spelled_as_javascript_spells_them() {
        for (value, text) in [
            (json!(0), "0"), (json!(-0.0), "0"), (json!(1.0), "1"), (json!(-3.5), "-3.5"), (json!(0.1), "0.1"),
            (json!(80.0 + 1.0 / 32768.0), "80.00003051757812"), (json!(-80.0 - 1.0 / 32768.0), "-80.00003051757812"),
            (json!(-1.2345e-6), "-0.0000012345"), (json!(-1.2345e17), "-123450000000000000"),
            (json!(1e20), "100000000000000000000"), (json!(1e21), "1e+21"), (json!(1.5e300), "1.5e+300"),
            (json!(1e-6), "0.000001"), (json!(1.5e-7), "1.5e-7"), (json!(9_007_199_254_740_993_u64), "9007199254740992"),
            (json!(true), "true"), (json!(null), ""), (json!({"b": 5.0, "a": [1.5]}), r#"{"b":5,"a":[1.5]}"#),
        ] {
            assert_eq!(value_text(&value), text, "{value}");
        }
        assert_eq!(pretty_json(&json!({"b": [2.0]})), "{\n  \"b\": [\n    2\n  ]\n}");
    }

    #[test]
    fn json_in_ascii_is_the_same_value() {
        let half = crate::json_text::stand_in(0xD83D);
        let value = json!({ "a\u{2028}": ["plain", "é🐝", half.to_string()] });
        assert_eq!(ascii_json(&value), r#"{"a\u2028":["plain","\u00e9\ud83d\udc1d","\ud83d"]}"#);
        assert_eq!(crate::json_text::parse(&ascii_json(&value)).ok(), Some(value));
    }

    #[test]
    fn colors_are_six_hexadecimal_digits() {
        for (value, want) in [
            (json!("#efe6d2"), Some("#efe6d2")), (json!(" #Ff00fF\u{feff}"), Some("#ff00ff")), (json!("00FF00"), Some("#00ff00")),
            (json!(336699), Some("#336699")), (json!(33669), None), (json!("#fff"), None), (json!("##12345"), None), (json!("red"), None),
            (json!("# 12345"), None), (json!(""), None), (json!(null), None), (json!(["#efe6d2"]), None),
        ] {
            assert_eq!(hex_color(&value).as_deref(), want, "{value}");
        }
    }

    #[test]
    fn numbers_are_read_with_javascript_syntax_and_must_be_finite() {
        for (value, want) in [
            (json!(" 5 "), Some(5.0)), (json!("0x10"), Some(16.0)), (json!("1e3"), Some(1000.0)), (json!(2.5), Some(2.5)),
            (json!(""), None), (json!("  "), None), (json!("5s"), None), (json!("inf"), None), (json!("Infinity"), None),
            (json!(true), None), (json!([5]), None), (json!(null), None),
        ] {
            assert_eq!(number(&value), want, "{value}");
        }
    }

    #[test]
    fn a_message_shows_sixty_characters_as_javascript_counts_them() {
        assert_eq!(quoted_start("a \"b\"\n"), r#""a \"b\"\n""#);
        let nines = "9".repeat(58);
        assert_eq!(quoted_start(&format!("{nines}\u{1F355}b")), format!("\"{nines}\u{1F355}\""));
        // The 60th is half of the emoji.
        assert_eq!(quoted_start(&format!("{nines}a\u{1F355}")), format!(r#""{nines}a\ud83c""#));
    }
}
