//! A text that is longer than a Speech model takes: it is spoken in parts, one
//! paid request each, and the sounds become one. Lengths count as JavaScript
//! counts them, in UTF-16 units.

use crate::audio::{gen_audio, resume_audio};
use crate::local_media::{join_sounds, SoundFile};
use crate::media::{bytes_to_data_url, data_url_bytes};
use crate::nodes::model_of;
use crate::paid_parts::{in_parts, mark, After, Parts, Work, MOST_PARTS};
use crate::prompt_caps::speaks_in_parts;
use crate::result_files::ResultFiles;
use crate::step::{answer_text, Step};
use crate::unset::{js_space, js_trim};
use crate::values::has_prefix;
use crate::{ErrorCode, Event, NanoodleError, Node, Result};
use serde_json::{json, Map, Value};

/// A part is not shorter than this share of the limit because of a better
/// place for the cut.
const LEAST: f64 = 0.4;

pub(crate) fn length_of(text: &str) -> usize {
    text.encode_utf16().count()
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
    fn last(self, text: &str, cap: usize) -> Option<usize> {
        let (mut at, mut units, mut last) = (0, 0, None);
        while let Some(next) = text[at..].chars().next() {
            let end = self.at(&text[at..]);
            let step = end.unwrap_or(next.len_utf8());
            units += length_of(&text[at..at + step]);
            at += step;
            if units > cap {
                break;
            }
            last = end.map(|_| at).or(last);
        }
        last
    }
}

/// The first `cap` characters, but not half of an emoji.
fn first_units(text: &str, cap: usize) -> &str {
    let mut units = 0;
    let end = text.char_indices().find(|(at, c)| {
        units += c.len_utf16();
        units > cap && *at > 0
    });
    &text[..end.map_or(text.len(), |(at, _)| at)]
}

/// The texts to speak one after another, each with at most `cap` characters.
/// Without a cap it is one.
fn speech_texts(text: &str, cap: Option<usize>) -> Vec<String> {
    let mut parts = Vec::new();
    let mut rest = js_trim(text);
    while let Some(cap) = cap.filter(|cap| *cap > 0) {
        // Only this start is read for each part, so that a long text takes no
        // longer than its length.
        let start = first_units(rest, cap).len();
        if start == rest.len() {
            break;
        }
        let is_far_enough = |end: &usize| length_of(&rest[..*end]) as f64 >= cap as f64 * LEAST;
        let end = [End::Sentence, End::Clause, End::Word].iter().find_map(|end| end.last(rest, cap).filter(is_far_enough));
        let (part, more) = rest.split_at(end.unwrap_or(start));
        parts.push(js_trim(part).to_owned());
        rest = js_trim(more);
    }
    if !rest.is_empty() {
        parts.push(rest.to_owned());
    }
    parts
}

/// The texts that a step makes of this one, each of them a paid request.
pub(crate) fn texts_to_speak(node: &Node, text: &str, cap: Option<usize>) -> Vec<String> {
    if speaks_in_parts(node) { speech_texts(text, cap) } else { vec![text.to_owned()] }
}

/// Refuse a text that would take too many requests.
pub(crate) fn check_speech_texts(texts: &[String]) -> Result<()> {
    if texts.len() <= MOST_PARTS {
        return Ok(());
    }
    Err(NanoodleError::with_code(ErrorCode::UnsupportedModelInput, format!(
        "This text is too long for this model: {} characters, and at most about {} go in one run. Shorten it, or choose another model.",
        length_of(&texts.join(" ")), length_of(&texts[..MOST_PARTS].join(" "))
    )))
}

/// One sound for all the texts.
pub(crate) fn speak_in_parts(step: &Step, node: &Node, texts: &[String], params: &Map<String, Value>, files: &ResultFiles) -> Result<String> {
    check_speech_texts(texts)?;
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
                "The parts can’t be joined here, so only the first {} of {} characters are read out.",
                length_of(&spoken.join(" ")), length_of(&texts.join(" "))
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
    fn a_long_text_is_cut_after_a_sentence_a_clause_or_a_word() {
        let parts = |text: &str, cap| speech_texts(text, Some(cap));
        assert_eq!(speech_texts("  One. Two.  ", None), ["One. Two."]);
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
        assert_eq!(speech_texts(&"One two three. ".repeat(400_000), Some(200)).len(), 30_770);
        assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
    }

    #[test]
    fn forty_requests_are_the_most() {
        let texts = |count: usize| vec!["ab".to_owned(); count];
        assert!(check_speech_texts(&texts(40)).is_ok());
        let error = check_speech_texts(&texts(41)).unwrap_err();
        assert_eq!(error.message, "This text is too long for this model: 122 characters, and at most about 119 go in one run. Shorten it, or choose another model.");
    }
}
