//! What is known about a Lettering or Video lettering step without a browser.
//! The website's own modules draw them (see [`crate::page_drawing`] and
//! [`crate::local_media::vlettering`]) and have the last word.

use crate::spec::node_spec;
use crate::unset::{js_space, js_trim};
use crate::{ErrorCode, NanoodleError, Result};

pub(crate) const NO_WORDS: &str = "Type some words first.";
pub(crate) const TOO_MANY_LETTERS: &str = "That’s too many letters. Use up to 120 on at most 6 lines.";
const MAX_LETTERS: usize = 120;
const MAX_LINES: usize = 6;

/// Fails when these words cannot be drawn, as far as that is known without a
/// browser.
pub(crate) fn check_words(text: &str) -> Result<()> {
    let lines: Vec<String> = text.split(['\n', '\u{2028}', '\u{2029}'])
        .map(|line| line.split(|c: char| c.is_control() || js_space(c)).filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty()).collect();
    if lines.is_empty() {
        return Err(NanoodleError::with_code(ErrorCode::MissingInput, NO_WORDS));
    }
    if lines.len() > MAX_LINES || lines.iter().flat_map(|line| line.chars()).filter(|c| !joins(*c)).count() > MAX_LETTERS {
        return Err(NanoodleError::with_code(ErrorCode::InvalidInput, TOO_MANY_LETTERS));
    }
    Ok(())
}

/// Fails when a film with these words cannot be made. An empty line starts a
/// page, and a film may have many.
pub(crate) fn check_film_words(text: &str) -> Result<()> {
    if js_trim(text).is_empty() {
        return Err(NanoodleError::with_code(ErrorCode::MissingInput, NO_WORDS));
    }
    Ok(())
}

/// Words with a time, such as 0:12, may all start after the film ends. Only
/// the page can tell.
pub(crate) fn has_times(text: &str) -> bool {
    text.as_bytes().windows(3).any(|three| matches!(three, [b'0'..=b'9', b':', b'0'..=b'9']))
}

/// Fails when this is no finish of a film. Case, spaces and signs do not
/// count, and blank is Patch.
pub(crate) fn check_finish(finish: &str) -> Result<()> {
    let key: String = finish.to_lowercase().chars().filter(char::is_ascii_lowercase).collect();
    let settings = node_spec("vlettering").into_iter().flat_map(|spec| &spec.settings);
    let known: Vec<_> = settings.filter(|setting| setting.field == "finish").flat_map(|setting| &setting.options).copied().collect();
    if key.is_empty() || key == "northernlights" || known.contains(&&*key) {
        return Ok(());
    }
    Err(NanoodleError::with_code(ErrorCode::InvalidSetting, format!("This finish isn’t known. Pick another one: {}.", known.join(", "))))
}

/// Can it join the character before it? The drawing counts composed letters.
/// Leaving out every second part of a canonical composition in Unicode 16
/// keeps this count from going higher. SPEC-engine.md has the same list.
fn joins(c: char) -> bool {
    matches!(c,
        '\u{300}'..='\u{36f}' | '\u{653}'..='\u{655}' | '\u{93c}' | '\u{9be}' | '\u{9d7}' | '\u{b3e}' | '\u{b56}' | '\u{b57}'
        | '\u{bbe}' | '\u{bd7}' | '\u{c56}' | '\u{cc2}' | '\u{cd5}' | '\u{cd6}' | '\u{d3e}' | '\u{d57}' | '\u{dca}' | '\u{dcf}'
        | '\u{ddf}' | '\u{102e}' | '\u{1160}'..='\u{11ff}' | '\u{1b35}' | '\u{3099}' | '\u{309a}' | '\u{110ba}' | '\u{11127}'
        | '\u{1133e}' | '\u{11357}' | '\u{113b8}' | '\u{113bb}' | '\u{113c2}' | '\u{113c9}' | '\u{114b0}' | '\u{114ba}'
        | '\u{114bd}' | '\u{115af}' | '\u{11930}' | '\u{1611e}'..='\u{16120}' | '\u{16129}' | '\u{16d67}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_counted_as_the_drawing_counts_them() {
        let (x60, y60) = ("x".repeat(60), "y".repeat(60));
        for (text, refusal) in [
            (String::new(), Some(NO_WORDS)),
            (" \t\u{7}\r\n\u{2028}\u{a0}\u{feff}\u{85}".into(), Some(NO_WORDS)),
            ("x".repeat(120), None),
            ("x".repeat(121), Some(TOO_MANY_LETTERS)),
            (format!("{}a", "ab ".repeat(40)), Some(TOO_MANY_LETTERS)),
            (format!("{x60}   \t  {}  ", &y60[1..]), None),
            (format!("{x60}\r\n{y60}"), None),
            ("1\n2\u{2028}3\u{2029}4\n\n5\n6".into(), None),
            ("1\n2\n3\n4\n5\n6\n7".into(), Some(TOO_MANY_LETTERS)),
            ("e\u{301}".repeat(120), None),
            ("\u{1100}\u{1161}\u{11a8}".repeat(120), None),
        ] {
            assert_eq!(check_words(&text).err().map(|error| error.message).as_deref(), refusal, "{text:?}");
        }
    }

    /// What is checked before a browser runs, against the website's modules.
    #[test]
    fn films_are_refused_when_the_packaged_modules_refuse_them() {
        if crate::chromium::missing().is_some() { return; }
        let finishes = [
            "", " ", "42", "patch", "Candy cane", " light pen!", "NORTHERN-LIGHTS", "northern", "aurora", "gold leaf", "velvet", "patchwork", "né on",
            "\u{212a}oi", "thread\0", "constructor",
        ];
        let words = [
            "", " \n\t\u{a0}\u{feff}\u{2028}", "\u{7}", "\u{200b}", "\u{85}", "\u{ad}", "Hi", "a\n\nb", "[0:12] Hi", "0:12 a\n0:14 b", "7:30 pm", "[00:01.5]a",
            "1:02:03,5 --> 1:02:04\nHi", "1\n00:03:00,000 --> 00:03:01,000\nHi", "\u{661}:\u{661}",
        ];
        crate::chromium::with_chromium("test", |session| {
            let mut page = crate::page_drawing::Drawer::open(session, Vec::new(), None)?;
            let mut refused = |fields: serde_json::Value| {
                page.run("vletteringCheck", serde_json::json!({ "fields": fields, "wired": [] })).err().map(|error| error.code)
            };
            for finish in finishes {
                let own = check_finish(finish).err().map(|error| error.code);
                assert_eq!(own, refused(serde_json::json!({ "text": "Hi", "finish": finish })), "{finish:?}");
            }
            for text in words {
                let own = check_film_words(text).err().map(|error| error.code);
                // Only words with a time are left to the page.
                if own.is_some() || !has_times(text) {
                    assert_eq!(own, refused(serde_json::json!({ "text": text })), "{text:?}");
                }
            }
            Ok(())
        }).unwrap();
    }

    /// The list is long, and a typing error in it would go unnoticed.
    #[test]
    fn the_characters_that_join_are_those_of_the_spec() {
        let spec = include_str!("../docs/SPEC-engine.md");
        let list = spec.split_once("Those are, in hexadecimal: ").unwrap().1.split_once(".\n").unwrap().0;
        let code = |hex: &str| u32::from_str_radix(hex.trim(), 16).unwrap();
        let listed: Vec<u32> = list.split(", ").flat_map(|part| part.split(" and ")).flat_map(|part| match part.split_once(" to ") {
            Some((first, last)) => code(first)..=code(last),
            None => code(part)..=code(part),
        }).collect();
        let joining: Vec<u32> = (0..=0x10ffff).filter(|code| char::from_u32(*code).is_some_and(joins)).collect();
        assert!(listed.len() > 250 && listed == joining, "{} characters, the spec has {}", joining.len(), listed.len());
    }
}
