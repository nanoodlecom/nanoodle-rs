//! A text that is longer than a Speech model takes: it is spoken in parts, one
//! paid request each, and the sounds become one. The model's count applies
//! both to choosing the split and to reporting what was spoken.

use crate::audio::{gen_audio, resume_audio};
use crate::audio_params::speech_limit;
use crate::local_media::{join_sounds, SoundFile};
use crate::media::{bytes_to_data_url, data_url_bytes};
use crate::model_rules::{takes_audio_prompt, takes_audio_style};
use crate::nodes::model_of;
use crate::paid_parts::{in_parts, mark, After, Parts, Work, MOST_PARTS};
use crate::prompt_caps::speaks_in_parts;
use crate::result_files::ResultFiles;
use crate::step::{answer_text, Step};
use crate::unset::{js_space, js_trim};
use crate::values::{has_prefix, number};
use crate::{ErrorCode, Event, NanoodleError, Node, Result};
use serde_json::{json, Map, Value};

/// A part is not shorter than this share of the limit because of a better
/// place for the cut.
const LEAST: f64 = 0.4;

/// Unicode 17 Script=Han, including radicals and supplementary ideographs.
/// This is the same set as /\p{Script=Han}/u in Node.js 24.
fn han(c: char) -> bool {
    matches!(c as u32,
        0x2e80..=0x2e99 | 0x2e9b..=0x2ef3 | 0x2f00..=0x2fd5 | 0x3005 | 0x3007 | 0x3021..=0x3029 | 0x3038..=0x303b
        | 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfa6d | 0xfa70..=0xfad9 | 0x16fe2..=0x16fe3 | 0x16ff0..=0x16ff6
        | 0x20000..=0x2a6df | 0x2a700..=0x2b81d | 0x2b820..=0x2cead | 0x2ceb0..=0x2ebe0 | 0x2ebf0..=0x2ee5d
        | 0x2f800..=0x2fa1d | 0x30000..=0x3134a | 0x31350..=0x33479)
}

#[derive(Clone, Copy, PartialEq)]
enum Units {
    Utf16,
    DoubleHan,
    Utf8,
}

impl Units {
    fn width(self, c: char) -> usize {
        match self {
            Self::Utf16 => c.len_utf16(),
            Self::DoubleHan => 1 + usize::from(han(c)),
            // TextEncoder counts an isolated surrogate as U+FFFD.
            Self::Utf8 if crate::json_text::half(c).is_some() => 3,
            Self::Utf8 => c.len_utf8(),
        }
    }

    fn name(self) -> &'static str {
        if self == Self::Utf8 { "UTF-8 bytes" } else { "characters" }
    }

    fn length(self, text: &str) -> usize {
        text.chars().map(|c| self.width(c)).sum()
    }

    /// Legacy notices count a space between parts. Weighted ones count only
    /// the texts that go in the requests.
    fn total(self, texts: &[String]) -> usize {
        let spaces = if self == Self::Utf16 { texts.len().saturating_sub(1) } else { 0 };
        texts.iter().map(|text| self.length(text)).sum::<usize>() + spaces
    }
}

/// Where a text can be cut, best first.
#[derive(Clone, Copy)]
enum End {
    /// After a sentence or a line.
    Sentence,
    /// After a comma or a dash.
    Clause,
    Word,
}

impl End {
    /// The length of such an end at the start of this text, if there is one.
    fn at(self, text: &str) -> Option<usize> {
        let first = text.chars().next()?;
        let size = first.len_utf8();
        let before_space = |rest: &str| rest.starts_with(js_space);
        let behind = |closers: &[char]| text.len() - text[size..].trim_start_matches(closers).len();
        match (self, first) {
            (End::Sentence, '\n') => Some(size),
            (End::Sentence, '.' | '!' | '?' | '…') => {
                Some(behind(&['"', '\'', '”', '’', '»', ')', ']'])).filter(|end| before_space(&text[*end..]))
            }
            (End::Sentence, '。' | '！' | '？') => Some(behind(&['"', '\'', '”', '’', '」', '』', '）'])),
            (End::Clause, '、' | '，' | '；' | '：') => Some(size),
            (End::Clause, ',' | ';' | ':') => Some(size).filter(|end| before_space(&text[*end..])),
            (End::Clause, space) if js_space(space) => {
                let dash = text[size..].chars().next().filter(|dash| matches!(dash, '—' | '–'))?;
                Some(size + dash.len_utf8()).filter(|end| before_space(&text[*end..]))
            }
            (End::Word, space) if js_space(space) => Some(size),
            _ => None,
        }
    }

    /// Where the last one ends that is within so many characters of the text.
    /// The one behind the limit still counts as the space after an end.
    fn last(self, text: &str, cap: usize, count: Units) -> Option<usize> {
        let (mut at, mut units, mut last) = (0, 0, None);
        while let Some(next) = text[at..].chars().next() {
            let end = self.at(&text[at..]);
            let step = end.unwrap_or(next.len_utf8());
            units += count.length(&text[at..at + step]);
            at += step;
            if units > cap {
                break;
            }
            last = end.map(|_| at).or(last);
        }
        last
    }
}

/// The first `cap` units, keeping whole characters.
fn first_units(text: &str, cap: usize, count: Units) -> &str {
    let mut units = 0;
    let end = text.char_indices().find(|(at, c)| {
        units += count.width(*c);
        units > cap && *at > 0
    });
    &text[..end.map_or(text.len(), |(at, _)| at)]
}

/// The texts to speak one after another, each with at most `cap` units.
/// Without a cap it is one.
fn speech_texts(text: &str, cap: Option<usize>, count: Units) -> Vec<String> {
    let mut parts = Vec::new();
    let mut rest = js_trim(text);
    while let Some(cap) = cap.filter(|cap| *cap > 0) {
        // Only this start is read for each part, so that a long text takes no
        // longer than its length.
        let start = first_units(rest, cap, count).len();
        if start == rest.len() {
            break;
        }
        let is_far_enough = |end: &usize| count.length(&rest[..*end]) as f64 >= cap as f64 * LEAST;
        let end = [End::Sentence, End::Clause, End::Word].iter().find_map(|end| end.last(rest, cap, count).filter(is_far_enough));
        let (part, more) = rest.split_at(end.unwrap_or(start));
        parts.push(js_trim(part).to_owned());
        rest = js_trim(more);
    }
    if !rest.is_empty() {
        parts.push(rest.to_owned());
    }
    parts
}

/// Select the input before planning parts. An override left in the request
/// parameters would replace every part with the same complete text.
pub(crate) fn speech_input(node: &Node, params: &mut Map<String, Value>, prompt: impl FnOnce() -> String) -> Result<String> {
    if speaks_in_parts(node) {
        if let Some(input) = params.shift_remove("input") {
            // Song requests discard input and take the prompt as prompt or style.
            let model = model_of(node);
            if takes_audio_prompt(&model) || takes_audio_style(&model) {
                return Ok(prompt());
            }
            return match input {
                Value::String(text) if !js_trim(&text).is_empty() => Ok(text),
                _ => Err(NanoodleError::with_code(ErrorCode::InvalidSetting, "The extraJson.input setting for Speech must be a nonempty string.")),
            };
        }
    }
    Ok(prompt())
}

/// Each text is a paid request.
pub(crate) struct Speech {
    texts: Vec<String>,
    count: Units,
}

impl Speech {
    pub fn is_joined(&self) -> bool {
        self.texts.len() > 1
    }

    pub fn first(&self) -> &str {
        self.texts.first().map_or("", String::as_str)
    }
}

/// A byte limit can apply to an uploaded file. Use it for text only when
/// the model charges per UTF-8 byte and has no character limit.
fn byte_limit(row: &Value) -> Option<usize> {
    let price = number(&row["pricing"]["per_thousand_utf8_bytes"])?;
    let supported = &row["supported_parameters"];
    if price <= 0.0 || number(&supported["max_chars"]).is_some_and(|n| n > 0.0) {
        return None;
    }
    speech_limit(&supported["max_input_bytes"])
}

pub(crate) fn texts_to_speak(node: &Node, text: &str, row: Option<&Value>, cap: Option<usize>) -> Result<Speech> {
    if !speaks_in_parts(node) {
        return Ok(Speech { texts: vec![text.to_owned()], count: Units::Utf16 });
    }
    let rule = row.and_then(|row| row.pointer("/supported_parameters/character_weighting")).and_then(Value::as_str);
    let (count, cap) = if rule == Some("Han characters count twice. Other Unicode code points count once.") {
        (Units::DoubleHan, cap)
    } else if let Some(bytes) = row.and_then(byte_limit) {
        // A shorter limit learned from this model still wins.
        (Units::Utf8, cap.or(Some(bytes)))
    } else {
        (Units::Utf16, cap)
    };
    if cap == Some(1) && count == Units::DoubleHan && text.chars().any(han) {
        return Err(NanoodleError::with_code(ErrorCode::UnsupportedModelInput,
            "A Han character needs two units, but this model allows only one. Choose another model."));
    }
    if count == Units::Utf8 && cap.is_some_and(|cap| cap < 4 && text.chars().any(|c| count.width(c) > cap)) {
        return Err(NanoodleError::with_code(ErrorCode::UnsupportedModelInput,
            "A character needs more UTF-8 bytes than this model allows. Choose another model."));
    }
    // A short hand-written input goes out verbatim, including spaces. An
    // over-limit one follows the normal splitting and trimming rules.
    let texts = if text != js_trim(text) && cap.is_none_or(|cap| count.length(text) <= cap) {
        vec![text.to_owned()]
    } else {
        speech_texts(text, cap, count)
    };
    check_speech_texts(&texts, count)?;
    Ok(Speech { texts, count })
}

/// Refuse a text that would take too many requests.
fn check_speech_texts(texts: &[String], count: Units) -> Result<()> {
    if texts.len() <= MOST_PARTS {
        return Ok(());
    }
    Err(NanoodleError::with_code(ErrorCode::UnsupportedModelInput, format!(
        "This text is too long for this model: {} {}, and at most about {} go in one run. Shorten it, or choose another model.",
        count.total(texts), count.name(), count.total(&texts[..MOST_PARTS])
    )))
}

/// One sound for all the texts.
pub(crate) fn speak_in_parts(step: &Step, node: &Node, speech: &Speech, params: &Map<String, Value>, files: &ResultFiles) -> Result<String> {
    let Speech { texts, count } = speech;
    let model = model_of(node);
    let tell = |index: usize| step.report(Event::NodeProgress { message: format!("speaking part {}/{}…", index + 1, texts.len()) });
    let prepare = |index: usize, job: Option<Value>| {
        let (model, text, params) = (model.clone(), texts[index].clone(), params.clone());
        let work: Work = Box::new(move |step| match job {
            Some(job) => resume_audio(step, &model, &job),
            None => gen_audio(step, &model, &text, params),
        }.map(Value::from));
        Ok(work)
    };
    let parts = Parts {
        name: format!("speech {}", mark(json!([model, params, texts]).to_string().as_bytes())),
        shared: false, count: texts.len(), tell: &tell, prepare: &prepare,
    };
    let after = |link: &Value| {
        let link = answer_text(link);
        if has_prefix(&link, "data:") {
            return Ok(After::GoOn);
        }
        // A sound that cannot be read here cannot be joined, so nothing more
        // is paid for.
        Ok(files.open(&link)?.map_or(After::End, |file| After::Keep(file.into())))
    };
    in_parts(step, &parts, after, |links| {
        let mut links: Vec<String> = links.iter().map(answer_text).collect();
        let first = links.first().cloned().unwrap_or_default();
        links.retain(|link| has_prefix(link, "data:"));
        if links.len() < texts.len() {
            let spoken = &texts[..links.len().max(1)];
            step.warn(ErrorCode::TextCut, format!(
                "The parts can’t be joined here, so only the first {} of {} {} are read out.",
                count.total(spoken), count.total(texts), count.name()
            ));
        }
        if links.len() < 2 {
            return Ok(links.pop().unwrap_or(first));
        }
        let sounds = links.iter().map(|link| data_url_bytes(link)).collect::<Result<Vec<SoundFile>>>()?;
        let (bytes, kind) = join_sounds(sounds)?;
        Ok(bytes_to_data_url(&bytes, Some(&kind)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_measures_the_split_floor_and_report_in_bytes() {
        let parts = |text: &str, cap| speech_texts(text, Some(cap), Units::Utf8);
        assert_eq!(parts("語。abcdefghijk", 15), ["語。", "abcdefghijk"]);
        assert_eq!(parts("語。abcdefghijk", 16), ["語。abcdefghij", "k"]);
        assert_eq!(parts("a😀𠀀é", 5), ["a😀", "𠀀", "é"]);
        assert_eq!(Units::Utf8.total(&parts("語。  😀", 6)), 10);
        let half = crate::json_text::stand_in(0xd800);
        assert_eq!(parts(&format!("a{half}é"), 4), [format!("a{half}"), "é".into()]);
    }

    #[test]
    fn a_byte_limit_needs_byte_pricing_and_yields_to_character_rules() {
        let mut row = json!({ "pricing": { "per_thousand_utf8_bytes": 0.0255 }, "supported_parameters": { "max_input_bytes": 4 } });
        let node = Node { id: "s".into(), ty: "tts".into(), name: None, fields: Map::new(), unknown: false };
        let texts = |row: &Value, cap| texts_to_speak(&node, "漢aé", Some(row), cap).unwrap().texts;
        assert_eq!(texts(&row, None), ["漢a", "é"]);
        assert_eq!(texts(&row, Some(3)), ["漢", "aé"]);
        row["pricing"]["per_thousand_utf8_bytes"] = json!("0.0255");
        row["supported_parameters"]["max_input_bytes"] = json!(" 4 ");
        assert_eq!(texts(&row, None), ["漢a", "é"]);
        for value in [json!(0), json!(-1), json!("4x"), json!(" "), json!("Infinity"), json!(true), json!([4]), json!({}), Value::Null] {
            let mut bad = row.clone();
            bad["pricing"]["per_thousand_utf8_bytes"] = value.clone();
            assert_eq!(texts(&bad, None), ["漢aé"]);
            bad = row.clone();
            bad["supported_parameters"]["max_input_bytes"] = value;
            assert_eq!(texts(&bad, None), ["漢aé"]);
        }
        for value in [json!("4.5"), json!("9007199254740992"), json!(9_007_199_254_740_992_u64)] {
            let mut bad = row.clone();
            bad["supported_parameters"]["max_input_bytes"] = value;
            assert_eq!(byte_limit(&bad), None);
        }
        row["supported_parameters"]["max_chars"] = json!("3");
        assert_eq!(texts(&row, Some(3)), ["漢aé"]);
        row["supported_parameters"]["max_chars"] = Value::Null;
        row["supported_parameters"]["character_weighting"] = json!("Han characters count twice. Other Unicode code points count once.");
        assert_eq!(texts(&row, Some(3)), ["漢a", "é"]);
    }

    #[test]
    fn han_has_double_weight_at_hard_cuts_and_at_the_forty_percent_floor() {
        let parts = |text: &str, cap| speech_texts(text, Some(cap), Units::DoubleHan);
        assert_eq!(parts("汉𠀀😀A", 6), ["汉𠀀😀A"]);
        assert_eq!(parts("A😀汉𠀀B", 3), ["A😀", "汉", "𠀀B"]);
        assert_eq!(parts("汉a。abcdefgh", 10), ["汉a。", "abcdefgh"]);
        assert_eq!(parts("汉。abcdefgh", 10), ["汉。abcdefg", "h"]);
        assert_eq!(parts("甲乙，abcdef", 8), ["甲乙，", "abcdef"]);
        assert_eq!(parts("〇々か。", 4), ["〇々", "か。"]);
        assert!(han('\u{33479}') && !han('\u{3347a}') && !han('\u{2e9a}'));
    }

    #[test]
    fn a_long_text_is_cut_after_a_sentence_a_clause_or_a_word() {
        let parts = |text: &str, cap| speech_texts(text, Some(cap), Units::Utf16);
        assert_eq!(speech_texts("  One. Two.  ", None, Units::Utf16), ["One. Two."]);
        assert_eq!(parts("One two. Three four. Five", 21), ["One two. Three four.", "Five"]);
        // The space behind the limit still ends the sentence.
        assert_eq!(parts("One two. Three.. Five", 16), ["One two. Three..", "Five"]);
        assert_eq!(parts("He said: \"No.\" Then he left", 16), ["He said: \"No.\"", "Then he left"]);
        // The sentence ends too early for this limit.
        assert_eq!(parts("Ah. One, two three four", 22), ["Ah. One, two three", "four"]);
        assert_eq!(parts("Ah. One two, three four", 18), ["Ah. One two,", "three four"]);
        assert_eq!(parts("one two — three four", 12), ["one two —", "three four"]);
        assert_eq!(parts("これは。それは、あれは", 6), ["これは。", "それは、", "あれは"]);
        assert_eq!(parts("version 1.25 costs", 12), ["version", "1.25 costs"]);
        assert_eq!(parts("abcdefgh", 3), ["abc", "def", "gh"]);
        assert_eq!(parts("ab\u{1f600}cd", 3), ["ab", "\u{1f600}c", "d"]);
        assert_eq!(parts("\u{1f600}\u{1f600}", 1), ["\u{1f600}", "\u{1f600}"]);
        assert_eq!(parts("one\ntwo three", 7), ["one", "two", "three"]);
    }

    #[test]
    fn a_very_long_text_is_cut_in_time() {
        let start = std::time::Instant::now();
        assert_eq!(speech_texts(&"One two three. ".repeat(400_000), Some(200), Units::Utf16).len(), 30_770);
        assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
    }

    #[test]
    fn forty_requests_are_the_most() {
        let texts = |count: usize| vec!["ab".to_owned(); count];
        assert!(check_speech_texts(&texts(40), Units::Utf16).is_ok());
        let error = check_speech_texts(&texts(41), Units::Utf16).unwrap_err();
        assert_eq!(error.message, "This text is too long for this model: 122 characters, and at most about 119 go in one run. Shorten it, or choose another model.");
    }
}
