//! Whether a node setting counts as left empty. The runner asks this one
//! question for video duration, aspect and resolution, image size, Music and
//! Remix length, and the LLM token cap, so each of these is treated the same
//! way in every node type that sends it, and the same way as in the
//! JavaScript engine, whose cost estimate uses the same rule.
//!
//! A length, size, resolution, aspect or token cap is empty when it is
//! missing, null, false, blank, or zero: 0, -0, "0", " 0 ", "00", "0.0".
//! No request asks for a zero-second clip or a zero size. The runner used to
//! drop some of these (the number 0) and send others (the string "0"), and the
//! provider then billed its own default length while an estimate priced the
//! shortest one. Any other value ("5", "5s", "auto", "720p") is a setting and
//! goes out as given.
//!
//! Only text or a number can be a setting. Anything else (a list such as [0]
//! or ["5"], an object, true) is empty too: the run leaves it out rather than
//! send something whose meaning is up to the provider.

use serde_json::Value;

pub(crate) fn is_unset(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Number(n)) => n.as_f64().is_none_or(|x| !x.is_finite() || x == 0.0),
        Some(Value::String(s)) => {
            let t = js_trim(s);
            t.is_empty() || js_number(t) == 0.0
        }
        _ => true,
    }
}

/// The characters JavaScript's trim() and Number() skip around text: Unicode
/// spaces, line breaks and the byte-order mark. Rust's trim() differs on two:
/// it keeps U+FEFF and removes U+0085, so " 0" with either must not use it.
pub(crate) fn js_space(c: char) -> bool {
    matches!(c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
        | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(js_space)
}

/// The number JavaScript's Number() reads from text, NaN when it reads none.
/// Blank text is 0. Hex, octal and binary integers ("0x1e") count, as does
/// "Infinity"; Rust's own parser would also take "inf" and "nan", which
/// JavaScript does not, so the decimal form is checked before it is parsed.
pub(crate) fn js_number(s: &str) -> f64 {
    let t = js_trim(s);
    if t.is_empty() {
        return 0.0;
    }
    let radix = match t.get(..2) {
        Some("0x" | "0X") => 16,
        Some("0o" | "0O") => 8,
        Some("0b" | "0B") => 2,
        _ => 10,
    };
    if radix != 10 {
        let digits = &t[2..];
        if digits.is_empty() {
            return f64::NAN;
        }
        return radix_integer(digits, radix).unwrap_or(f64::NAN);
    }
    let unsigned = t.strip_prefix(['+', '-']).unwrap_or(t);
    if unsigned == "Infinity" {
        return if t.starts_with('-') { f64::NEG_INFINITY } else { f64::INFINITY };
    }
    if !js_decimal(unsigned) {
        return f64::NAN;
    }
    t.parse().unwrap_or(f64::NAN)
}

/// The number that the text starts with, as JavaScript's parseFloat() reads
/// it: "5s" is 5. None when that is no finite number.
pub(crate) fn js_parse_float(text: &str) -> Option<f64> {
    let text = js_trim(text);
    let count = |from: usize| text.bytes().skip(from).take_while(u8::is_ascii_digit).count();
    let sign = |at: usize| usize::from(matches!(text.as_bytes().get(at), Some(b'+' | b'-')));
    let mut end = sign(0) + count(sign(0));
    if text[end..].starts_with('.') {
        end += 1 + count(end + 1);
    }
    if text[end..].starts_with(['e', 'E']) {
        let exponent = end + 1 + sign(end + 1);
        end = if count(exponent) > 0 { exponent + count(exponent) } else { end };
    }
    text[..end].parse().ok().filter(|x: &f64| x.is_finite())
}

/// Hex, octal or binary digits as JavaScript reads them: one exact integer,
/// rounded once to the nearest double, ties to even. Adding the digits up in
/// floating point would round at every step and can land one step off past
/// 2^53. Only the first 64 significant bits are kept, plus whether any later
/// bit is set: that is enough to round to the 53 bits a double holds, and the
/// number of later bits only scales the result. None when a character is not
/// a digit.
fn radix_integer(digits: &str, radix: u32) -> Option<f64> {
    let width = radix.trailing_zeros();
    let (mut top, mut kept, mut later, mut later_set) = (0u64, 0u32, 0u64, false);
    for c in digits.chars() {
        let d = c.to_digit(radix)?;
        for shift in (0..width).rev() {
            let bit = u64::from((d >> shift) & 1);
            if kept == 64 {
                later += 1;
                later_set |= bit == 1;
            } else if kept > 0 || bit == 1 {
                top = (top << 1) | bit;
                kept += 1;
            }
        }
    }
    // A set later bit moves a value that sits halfway between two doubles up.
    // The lowest kept bit lies below that halfway point, so it can carry it.
    let rounded = (top | u64::from(later_set)) as f64;
    Some(if later > 1023 { f64::INFINITY } else { rounded * f64::from_bits((later + 1023) << 52) })
}

/// Unsigned decimal text as JavaScript reads it: ASCII digits with an optional
/// point, or a point and digits, then an optional exponent ("5", "5.", ".5",
/// "1e-3"). Each character is looked at once, so long text costs linear time.
pub(crate) fn js_decimal(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    let digits = |i: &mut usize| {
        let start = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i > start
    };
    let whole = digits(&mut i);
    let fraction = i < b.len() && b[i] == b'.' && {
        i += 1;
        digits(&mut i)
    };
    if !whole && !fraction {
        return false;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        if !digits(&mut i) {
            return false;
        }
    }
    i == b.len()
}

/// Values that mean "nothing chosen", as a saved graph or a wire carries them,
/// then values that are not text or a number. None is a length, size or cap
/// the run can send.
#[cfg(test)]
pub(crate) fn unset_values() -> Vec<Value> {
    use serde_json::json;
    vec![
        Value::Null, json!(""), json!(" "), json!(false), json!(0), json!(-0.0), json!(0.0),
        json!("0"), json!(" 0 "), json!("00"), json!("0.0"), json!("-0"),
        json!([0]), json!(["0"]), json!([" 0 "]), json!([[0]]), json!(["00"]), json!([]), json!([""]),
        json!(["5"]), json!([5]), json!({}), json!({"value": 5}), json!(true),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn empty_false_zero_and_anything_not_text_or_a_number_are_unset() {
        assert!(is_unset(None));
        for v in unset_values() {
            assert!(is_unset(Some(&v)), "{v}");
        }
        for v in ["+0", ".0", "0.", "0x0", "0X00", "0o0", "0b0", "0e5", "-0.0e-0", "1e-400", "\u{feff}0\u{3000}", "\t\n0\r"] {
            assert!(is_unset(Some(&json!(v))), "{v:?}");
        }
        for v in [json!(1), json!("1"), json!(" 5 "), json!("5s"), json!("auto"), json!("720p"), json!("1024x1024"),
            json!("0.5"), json!(-1), json!("-1"), json!("NaN"), json!("abc"), json!("Infinity"), json!("-0x0"),
            json!("0x"), json!("inf"), json!("."), json!("\u{85}0"), json!("0s"), json!("1e-9")]
        {
            assert!(!is_unset(Some(&v)), "{v}");
        }
    }

    #[test]
    fn the_number_that_a_text_starts_with_is_read_as_javascript_reads_it() {
        let numbers = [("5s", 5.0), (" -4.5abc", -4.5), ("1e2x", 100.0), ("5.e3", 5000.0), ("5.", 5.0), (".5", 0.5), ("1e", 1.0), ("1e+", 1.0), ("0x10", 0.0)];
        for (text, number) in numbers {
            assert_eq!(js_parse_float(text), Some(number), "{text:?}");
        }
        for text in ["", ".", "+.", "e5", "abc", "Infinity", "1e999"] {
            assert_eq!(js_parse_float(text), None, "{text:?}");
        }
    }

    #[test]
    fn text_reads_as_javascript_number_reads_it() {
        for (text, want) in [
            ("", 0.0), (" ", 0.0), ("5", 5.0), (" 5 ", 5.0), ("+5", 5.0), ("-5", -5.0), ("5.", 5.0), (".5", 0.5),
            ("1e3", 1000.0), ("1E+3", 1000.0), ("2e-1", 0.2), ("0x1e", 30.0), ("0X1E", 30.0), ("0o17", 15.0),
            ("0b101", 5.0), ("Infinity", f64::INFINITY), ("-Infinity", f64::NEG_INFINITY), ("1e400", f64::INFINITY),
        ] {
            assert_eq!(js_number(text), want, "{text:?}");
        }
        for text in ["5s", "inf", "nan", "NaN", "infinity", "-0x5", "0x", "1e", "e5", ".", "1_000", "１", "0:0", "\u{85}5"] {
            assert!(js_number(text).is_nan(), "{text:?}");
        }
        // Hex, octal and binary text past 2^53 is one integer rounded once to
        // the nearest double, ties to even. Each expected value is the bit
        // pattern JavaScript's Number() gives for the same text.
        let zeros = |n: usize| "0".repeat(n);
        for (text, bits) in [
            ("0x200000000000011".to_string(), 0x4380_0000_0000_0001_u64),
            ("0x8000000000000401".to_string(), 0x43e0_0000_0000_0001),
            ("0x20000000000001".to_string(), 0x4340_0000_0000_0000),
            ("0x20000000000003".to_string(), 0x4340_0000_0000_0002),
            ("0x20000000000005".to_string(), 0x4340_0000_0000_0002),
            ("0x1fffffffffffff".to_string(), 0x433f_ffff_ffff_ffff),
            ("0xfffffffffffffc00".to_string(), 0x43f0_0000_0000_0000),
            ("0xffffffffffffffff".to_string(), 0x43f0_0000_0000_0000),
            ("0x2000000000000100000001".to_string(), 0x4540_0000_0000_0001),
            (format!("0x8000000000000400{}1", zeros(20)), 0x4920_0000_0000_0001),
            (format!("0x8000000000000400{}", zeros(21)), 0x4920_0000_0000_0000),
            (format!("0x8000000000000c00{}", zeros(21)), 0x4920_0000_0000_0002),
            (format!("0x1{}", zeros(255)), 0x7fb0_0000_0000_0000),
            (format!("0xfffffffffffff8{}", zeros(242)), 0x7fef_ffff_ffff_ffff),
            (format!("0xfffffffffffffb{}", "f".repeat(242)), 0x7fef_ffff_ffff_ffff),
            (format!("0xfffffffffffffc{}", zeros(242)), 0x7ff0_0000_0000_0000),
            (format!("0x{}", "f".repeat(256)), 0x7ff0_0000_0000_0000),
            ("0o1000000000000000001".to_string(), 0x4350_0000_0000_0000),
            ("0o777777777777777777777".to_string(), 0x43e0_0000_0000_0000),
            ("0O7777777777777777777777777777777777777777777777".to_string(), 0x4890_0000_0000_0000),
            (format!("0b{}", "1".repeat(54)), 0x4350_0000_0000_0000),
            (format!("0b1{}11", zeros(52)), 0x4350_0000_0000_0001),
            (format!("0B1{}1{}1", zeros(52), zeros(70)), 0x47b0_0000_0000_0001),
            (format!("0b{}", "1".repeat(1023)), 0x7fe0_0000_0000_0000),
            (format!("0b{}", "1".repeat(1024)), 0x7ff0_0000_0000_0000),
            (format!("0x{}200000000000011", zeros(40)), 0x4380_0000_0000_0001),
            (format!("0x{}1", zeros(40_000)), 0x3ff0_0000_0000_0000),
            (format!("0x1{}", zeros(40_000)), 0x7ff0_0000_0000_0000),
        ] {
            let shown = &text[..text.len().min(40)];
            assert_eq!(js_number(&text).to_bits(), bits, "{shown} ({} characters)", text.len());
        }
        // Digit runs far longer than a number are read in linear time, never by trying splits.
        let digits = "9".repeat(40_000);
        assert_eq!(js_number(&digits), f64::INFINITY);
        assert!(js_number(&(digits.clone() + "x")).is_nan());
        assert!(!js_decimal(&format!("1e{digits}x")));
    }
}
