//! Transcribe: what is asked for, and how the answer becomes text. The
//! requests are in `transcribe.rs`.

use crate::media::is_https;
use crate::step::{answer_text, empty_result};
use crate::unset::{js_parse_float, js_trim};
use crate::values::{js_string, value_text};
use crate::{ErrorCode, NanoodleError, Result};
use serde_json::{json, Map, Value};

/// The public link of a step without a wired sound.
pub(crate) fn public_link(url: &str) -> Result<&str> {
    let link = js_trim(url);
    if link.is_empty() {
        return Err(NanoodleError::with_code(ErrorCode::MissingInput, "no audio input — wire a sound in, or give a public link to one"));
    }
    if !is_https(link) {
        return Err(NanoodleError::with_code(ErrorCode::InvalidInput, "the public link must start with https://"));
    }
    Ok(link)
}

/// What the provider said about a recording.
pub(crate) enum Heard {
    Whole(Value),
    /// It went out in parts: where each begins, in seconds, and the answer to
    /// it.
    Parts(Vec<(f64, Value)>),
}

impl Heard {
    /// The text without anything else, or None when there is none.
    fn words(&self) -> Option<String> {
        let parts = match self {
            Heard::Whole(answer) => return plain_text(answer),
            Heard::Parts(parts) => parts,
        };
        let texts: Vec<String> = parts.iter().filter_map(|(_, reply)| plain_text(reply)).collect();
        // Japanese and Chinese are written without spaces.
        let is_joined = |c: char| matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '。' | '！' | '？');
        let join = |mut all: String, text: &str| {
            if !all.is_empty() && !all.ends_with(is_joined) {
                all.push(' ');
            }
            all + text
        };
        (!texts.is_empty()).then(|| texts.iter().map(|text| js_trim(text)).filter(|text| !text.is_empty()).fold(String::new(), join))
    }

    /// The lines of all parts at their place in the recording. A part without
    /// times is one line.
    fn lines(&self, by_speaker: bool) -> Vec<Line> {
        let parts = match self {
            Heard::Whole(answer) => return spoken_lines(answer, by_speaker),
            Heard::Parts(parts) => parts,
        };
        let own: Vec<Vec<Line>> = parts.iter().map(|(_, reply)| spoken_lines(reply, by_speaker)).collect();
        if own.iter().all(Vec::is_empty) {
            return Vec::new();
        }
        let of_part = |(&(start, ref reply), mut lines): (&(f64, Value), Vec<Line>)| {
            let text = plain_text(reply).filter(|_| lines.is_empty()).map(|text| js_trim(&text).to_owned()).filter(|text| !text.is_empty());
            lines.extend(text.map(|text| Line { start: 0.0, end: f64::NAN, text, who: Value::Null }));
            lines.into_iter().map(move |line| Line { start: line.start + start, end: line.end + start, ..line })
        };
        parts.iter().zip(own).flat_map(of_part).collect()
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Output {
    Text,
    Times,
    Srt,
    Speakers,
}

impl Output {
    /// The choice in the step's field. Blank is the text.
    pub fn of(field: Option<&Value>) -> Result<Self> {
        let text = field.map(js_string).unwrap_or_default();
        Ok(match js_trim(&text) {
            "" | "text" => Output::Text,
            "times" => Output::Times,
            "srt" => Output::Srt,
            "speakers" => Output::Speakers,
            other => return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, format!(
                "output must be one of text, times, srt, speakers — got {}", Value::from(other.chars().take(40).collect::<String>())
            ))),
        })
    }

    /// The request keys that this output needs. `row` is the model's catalog
    /// row. Qwen Audio 4 returns only text even without a row. Refuse outputs
    /// that a paid answer cannot supply.
    pub fn fields(self, model: &str, row: Option<&Value>) -> Result<Map<String, Value>> {
        let mut fields = Map::new();
        if self == Output::Text {
            return Ok(fields);
        }
        let by_speaker = self == Output::Speakers;
        let supported = row.and_then(|row| row.get("supported_parameters")).filter(|listed| !listed.is_null());
        let listed = |key: &str| supported.and_then(|supported| supported[key].as_array()).cloned().unwrap_or_default();
        let is_timed = supported.is_none() || listed("response_formats").contains(&json!("verbose_json"));
        let capabilities = row.and_then(|row| row.get("capabilities")).filter(|listed| !listed.is_null());
        let lacks_speakers = capabilities.is_some_and(|listed| listed["diarization"] != true);
        // Its row lists only JSON, yet its finished job has the times of each
        // word. It needs no key for them.
        let has_job_times = || row.is_some_and(|row| row["id"] == "Elevenlabs-STT");
        let unavailable = if by_speaker { lacks_speakers } else { !is_timed && !has_job_times() };
        if model == crate::long_recording::QWEN_ASR || unavailable {
            return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, format!(
                "this model cannot return {} — set the output to text, or pick another model", if by_speaker { "who speaks" } else { "times" }
            )));
        }
        if is_timed {
            fields.insert("response_format".into(), "verbose_json".into());
        }
        let mut granularities = listed("timestamp_granularities");
        if !by_speaker && granularities.contains(&json!("segment")) {
            granularities = vec!["segment".into()];
        }
        if !granularities.is_empty() {
            fields.insert("timestamp_granularities".into(), granularities.into());
        }
        if by_speaker {
            fields.insert("diarize".into(), true.into());
        }
        Ok(fields)
    }

    /// An answer as the text that a step hands on, and what was asked for and
    /// did not come. The answer is paid for, so its plain text stands in.
    pub fn read(self, heard: &Heard) -> Result<(String, Option<&'static str>)> {
        match heard {
            Heard::Parts(parts) if self == Output::Speakers && parts.len() > 1 => speakers_by_part(parts),
            heard => self.read_or(heard, None),
        }
    }

    /// `none` is the text of an answer without one. Without it that is an
    /// error.
    fn read_or(self, heard: &Heard, none: Option<&str>) -> Result<(String, Option<&'static str>)> {
        let by_speaker = self == Output::Speakers;
        let lines = if self == Output::Text { Vec::new() } else { heard.lines(by_speaker) };
        if by_speaker && lines.iter().any(|line| !line.who.is_null()) {
            return Ok((with_speakers(&lines), None));
        }
        if !by_speaker && !lines.is_empty() && lines.iter().all(|line| line.start.is_finite()) {
            return Ok((if self == Output::Srt { subtitles(&lines) } else { with_times(&lines) }, None));
        }
        let Some(text) = heard.words() else {
            return none.map(|text| (text.to_owned(), None)).ok_or_else(|| empty_result("no transcription in response"));
        };
        Ok((text, match self {
            Output::Text => None,
            Output::Speakers => Some("speakers"),
            Output::Times | Output::Srt => Some("times"),
        }))
    }
}

/// The text of an answer, or None when it has none.
fn plain_text(answer: &Value) -> Option<String> {
    ["/transcription", "/text", "/data/transcription", "/data/text"].iter()
        .filter_map(|place| answer.pointer(place)).find(|text| !text.is_null()).map(answer_text)
}

/// The job that an answer names, as the status check wants it, or None when
/// the answer is the transcript.
pub(crate) fn job_in(answer: &Value, asked: &Map<String, Value>) -> Option<Value> {
    let id = ["run_id", "runId"].iter().filter_map(|key| answer.get(*key)).find(|id| !value_text(id).is_empty())?;
    if plain_text(answer).is_some() {
        return None;
    }
    let mut job = Map::from_iter([("runId".to_owned(), id.clone())]);
    for key in ["cost", "paymentSource", "isApiRequest", "fileName", "fileSize", "chargedDuration", "diarize"] {
        let own = answer.get(key).filter(|value| !value.is_null());
        if let Some(value) = own.or_else(|| asked.get(key).filter(|_| key == "diarize")) {
            job.insert(key.into(), value.clone());
        }
    }
    Some(job.into())
}

/// One thing that was said. A time that is not known is NaN.
struct Line {
    start: f64,
    end: f64,
    text: String,
    who: Value,
}

/// Segments or words in one shape, without the spaces and the empty ones
/// among them.
fn read_pieces(list: &Value) -> Vec<Line> {
    let time = |value: &Value| js_parse_float(&value_text(value)).unwrap_or(f64::NAN);
    let first = |item: &Value, keys: &[&str]| keys.iter().filter_map(|key| item.get(*key)).find(|value| !value.is_null()).cloned().unwrap_or_default();
    list.as_array().into_iter().flatten().filter(|item| item.is_object() && item["type"] != "spacing").map(|item| Line {
        start: time(&item["start"]),
        end: time(&item["end"]),
        text: js_trim(&value_text(&first(item, &["text", "word"]))).to_owned(),
        who: first(item, &["speaker", "speaker_id", "speaker_label"]),
    }).filter(|line| !line.text.is_empty()).collect()
}

/// The lines of an answer: its segments, or else its words put together. A
/// finished job keeps both in `metadata`.
fn spoken_lines(answer: &Value, by_speaker: bool) -> Vec<Line> {
    let has = |part: &Value, key: &str| part[key].as_array().is_some_and(|list| !list.is_empty());
    let found = [answer, &answer["data"], &answer["metadata"]].into_iter()
        .find(|part| has(part, "segments") || has(part, "words") || part["diarization"].is_object()).unwrap_or(answer);
    for list in [&found["diarization"]["segments"], &found["segments"]] {
        let segments = read_pieces(list);
        if !segments.is_empty() && (!by_speaker || segments.iter().any(|segment| !segment.who.is_null())) {
            return segments;
        }
    }
    let mut lines: Vec<Line> = Vec::new();
    for word in read_pieces(&found["words"]) {
        // A time that is not known ends no line.
        let goes_on = |line: &&mut Line| line.who == word.who && !(word.start - line.end > 1.0 || word.end - line.start > 6.0)
            && !line.text.ends_with(['.', '!', '?', '。', '！', '？']);
        match lines.last_mut().filter(goes_on) {
            Some(line) => {
                // Japanese and Chinese are written without spaces, also
                // around their commas.
                let joined = word.text.starts_with([',', '.', '!', '?', ';', ':', '%', ')', '、', '，', '。', '！', '？'])
                    || line.text.ends_with(|c| matches!(c, '、' | '，' | '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}'));
                if !joined {
                    line.text.push(' ');
                }
                line.text.push_str(&word.text);
                line.end = word.end;
            }
            None => lines.push(word),
        }
    }
    lines
}

/// The model tells the speakers apart in each part on its own, so every part
/// has a heading. A part in which nobody speaks costs the others nothing.
fn speakers_by_part(parts: &[(f64, Value)]) -> Result<(String, Option<&'static str>)> {
    let is_heard = parts.iter().any(|(_, reply)| plain_text(reply).is_some() || !spoken_lines(reply, true).is_empty());
    let (mut texts, mut missing) = (Vec::new(), None);
    for (index, (start, reply)) in parts.iter().enumerate() {
        let (text, lacks) = Output::Speakers.read_or(&Heard::Whole(reply.clone()), Some("").filter(|_| is_heard))?;
        missing = missing.or(lacks);
        texts.push(format!("[Part {}, from {}]\n{text}", index + 1, clock_text(start.floor())));
    }
    Ok((texts.join("\n\n"), missing))
}

/// Speakers are numbered in the order in which they first speak.
fn with_speakers(lines: &[Line]) -> String {
    let mut known: Vec<&Value> = Vec::new();
    let mut text = String::new();
    let mut last = None;
    for line in lines {
        let number = known.iter().position(|who| **who == line.who).unwrap_or_else(|| {
            known.push(&line.who);
            known.len() - 1
        });
        match last {
            Some(speaker) if speaker == number => text.push(' '),
            _ => text.push_str(&format!("{}Speaker {}: ", if last.is_some() { "\n" } else { "" }, number + 1)),
        }
        text.push_str(&line.text);
        last = Some(number);
    }
    text
}

/// Hours, minutes, seconds and milliseconds.
fn clock(seconds: f64) -> [u64; 4] {
    let ms = (seconds * 1000.0).round().max(0.0) as u64;
    [ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000]
}

/// 14:32, and 1:02:07 from one hour on.
fn clock_text(at: f64) -> String {
    let [hours, minutes, seconds, _] = clock(at);
    let minutes = if hours > 0 { format!("{hours}:{minutes:02}") } else { minutes.to_string() };
    format!("{minutes}:{seconds:02}")
}

fn with_times(lines: &[Line]) -> String {
    lines.iter().map(|line| format!("[{}] {}", clock_text(line.start), line.text)).collect::<Vec<_>>().join("\n")
}

/// SubRip. A line without an end lasts until the next one, and the last one
/// for 3 seconds.
fn subtitles(lines: &[Line]) -> String {
    let stamp = |at: f64| {
        let [hours, minutes, seconds, ms] = clock(at);
        format!("{hours:02}:{minutes:02}:{seconds:02},{ms:03}")
    };
    let entries: Vec<String> = lines.iter().enumerate().map(|(index, line)| {
        let next = || lines.get(index + 1).map_or(line.start + 3.0, |next| next.start);
        let end = if line.end.is_finite() { line.end } else { next() };
        format!("{}\n{} --> {}\n{}", index + 1, stamp(line.start), stamp(end), line.text)
    }).collect();
    entries.join("\n\n") + "\n"
}
