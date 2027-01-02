//! A recording that cannot go to a Transcribe model in one request goes in
//! parts, cut where it is quiet, one paid request each: 15 minutes of Opus in
//! an OGG file for the models that read it, else under two minutes of 16 kHz
//! WAV.

use crate::local_media::{pcm_wav_seconds, sound_seconds, stated_seconds, Recording, Tracks, SPEECH_RATE};
use crate::media::{data_url_bytes, sniff_mime};
use crate::paid_parts::{mark, MOST_PARTS};
use crate::values::{has_prefix, number};
use crate::{ErrorCode, NanoodleError, Result};
use serde_json::{json, Value};

/// The most bytes of an upload to a Transcribe model.
pub(crate) const TRANSCRIBE_MAX_BYTES: usize = 3_670_016;

/// Models that were tried with Opus in an OGG file and read it: those whose id
/// begins like this, and those with exactly this id.
const READS_OGG: [&str; 3] = ["nvidia/parakeet-tdt", "voxtral-mini-transcribe", "qwen/qwen3-asr-"];
const READ_OGG: [&str; 5] = ["gemini-transcribe-1", "elevenlabs/scribe-v3", "Whisper-Large-V3", "whisper-1", "microsoft/mai-transcribe-2.5"];
/// These refuse a kind of file that their catalog row does not list.
const ONLY_LISTED: [&str; 3] = ["meta/muse-voice-transcribe", "qwen/qwen3-asr-", "voxtral-"];
/// The usual threshold for measuring a file. Qwen Audio 4 always needs a length.
const MEASURED_BYTES: usize = 400_000;
const OGG_SECONDS: f64 = 15.0 * 60.0;
const WAV_SECONDS: f64 = 110.0;
/// The most time that a cut may move to where it is quiet, half of it to
/// either side.
const GIVE_SECONDS: f64 = 20.0;

pub(crate) const QWEN_ASR: &str = "qwen-audio-4-asr";

/// Qwen requires an uploaded PCM WAV even without a catalog. A stricter row
/// can lower the file, form and duration limits. Allow room for the form fields.
#[derive(Clone, Copy)]
pub(crate) struct QwenLimits {
    min: f64,
    max: f64,
    file_bytes: usize,
    pub body_bytes: usize,
}

fn cannot_fit() -> NanoodleError {
    NanoodleError::with_code(ErrorCode::UnsupportedModelInput,
        "Qwen Audio 4 ASR cannot fit this recording into its upload limits. Trim the audio or choose another model.")
}

impl QwenLimits {
    pub fn for_model(model: &str, row: Option<&Value>) -> Option<Self> {
        if model != QWEN_ASR {
            return None;
        }
        let limit = |key: &str, fallback| row.and_then(|r| number(&r["supported_parameters"][key])).filter(|v| *v > 0.0).unwrap_or(fallback);
        let bytes = |key| (limit(key, 4.0).min(4.0) * 1_048_576.0) as usize;
        let body_bytes = bytes("max_request_body_mb");
        let file_bytes = TRANSCRIBE_MAX_BYTES.min(bytes("max_file_size_mb")).min(body_bytes.saturating_sub(1024));
        Some(Self {
            min: limit("min_duration_seconds", 1.0).max(1.0), max: limit("max_duration_seconds", 300.0).min(300.0),
            file_bytes, body_bytes,
        })
    }

    fn check_min(&self, seconds: f64) -> Result<()> {
        if seconds >= self.min {
            return Ok(());
        }
        let unit = if self.min == 1.0 { "second" } else { "seconds" };
        Err(NanoodleError::with_code(ErrorCode::UnsupportedModelInput, format!("Qwen Audio 4 ASR needs at least {} {unit} of audio.", self.min)))
    }

    /// Can this exact file go directly, without conversion or cutting?
    fn accepts(&self, bytes: &[u8]) -> bool {
        bytes.len() <= self.file_bytes && pcm_wav_seconds(bytes).is_some_and(|seconds| (self.min..=self.max).contains(&seconds))
    }

    pub fn check_file(&self, bytes: &[u8]) -> Result<()> {
        if self.accepts(bytes) { Ok(()) } else { Err(cannot_fit()) }
    }

    fn plan(&self, seconds: f64) -> Result<Plan> {
        self.check_min(seconds)?;
        let samples = self.file_bytes.saturating_sub(44) / 2;
        let most = WAV_SECONDS.min(self.max).min(samples as f64 / f64::from(SPEECH_RATE));
        if most < self.min {
            return Err(cannot_fit());
        }
        let mut plan = Plan::for_length(seconds, most, false);
        plan.count = plan.count.min((seconds / self.min).floor());
        if plan.count < (seconds / most - 1e-9).ceil() {
            return Err(cannot_fit());
        }
        plan.length = seconds / plan.count;
        plan.give = plan.give.min(most - plan.length).min(plan.length - self.min).max(0.0);
        Ok(plan)
    }
}

fn begins_with_one(model: &str, starts: &[&str]) -> bool {
    starts.iter().any(|start| model.starts_with(start))
}

fn reads_ogg(model: &str) -> bool {
    begins_with_one(model, &READS_OGG) || READ_OGG.contains(&model)
}

/// What kind of sound file a media type names, as the catalog spells it, or
/// "".
fn kind_of(mime: &str) -> &'static str {
    const KINDS: [(&str, &str); 10] = [
        ("wav", "WAV"), ("mpeg", "MP3"), ("mp3", "MP3"), ("ogg", "OGG"), ("opus", "OGG"), ("flac", "FLAC"), ("webm", "WEBM"), ("aac", "AAC"),
        ("m4a", "M4A"), ("mp4", "M4A"),
    ];
    KINDS.iter().filter_map(|(name, kind)| Some((mime.find(name)?, *kind))).min_by_key(|(at, _)| *at).map_or("", |(_, kind)| kind)
}

/// The media type of a sound to send: the one it comes with, or else what its
/// first bytes show. Empty when neither tells.
pub(crate) fn sound_type(bytes: &[u8], stated: String) -> String {
    let both = [&*stated, sniff_mime(bytes)];
    let is_sound = |mime: &str| ["audio/", "video/"].iter().any(|kind| mime.strip_prefix(kind).is_some_and(|name| !name.is_empty()));
    let told = both.iter().find(|mime| !kind_of(mime).is_empty()).or_else(|| both.iter().find(|mime| is_sound(mime)));
    told.copied().unwrap_or_default().to_owned()
}

/// The longest recording that the model's row allows, in seconds.
fn longest(row: Option<&Value>) -> f64 {
    row.and_then(|row| number(&row["supported_parameters"]["max_duration_seconds"])).filter(|seconds| *seconds != 0.0).unwrap_or(f64::INFINITY)
}

/// How a recording goes out.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Plan {
    count: f64,
    /// Of each part, in seconds.
    length: f64,
    /// The seconds in which a cut may lie.
    give: f64,
    ogg: bool,
}

impl Plan {
    fn new(seconds: f64, model: &str, row: Option<&Value>, ogg: bool) -> Self {
        let ogg = ogg && reads_ogg(model);
        let most = longest(row).min(if ogg { OGG_SECONDS } else { WAV_SECONDS });
        Self::for_length(seconds, most, ogg)
    }

    fn for_length(seconds: f64, most: f64, ogg: bool) -> Self {
        let give = if seconds > most { GIVE_SECONDS.min(most / 10.0) } else { 0.0 };
        let count = if give > 0.0 { (seconds / (most - give) - 1e-9).ceil() } else { 1.0 };
        Plan { count, length: seconds / count, give, ogg }
    }

    /// Refuse a recording that would take too many requests.
    fn check(&self, seconds: f64) -> Result<()> {
        if self.count <= MOST_PARTS as f64 {
            return Ok(());
        }
        Err(NanoodleError::with_code(ErrorCode::UnsupportedModelInput, format!(
            "This recording is too long for this model: {} minutes, and at most {} go in one run. Shorten it with Trim audio, or choose another model.",
            (seconds / 60.0).ceil(), (MOST_PARTS as f64 * seconds / self.count / 60.0).floor()
        )))
    }
}

/// Can this file not go out as it is? `seconds` is None when nobody knows it.
fn goes_in_parts(model: &str, row: Option<&Value>, kind: &str, bytes: usize, seconds: Option<f64>) -> bool {
    let listed = row.and_then(|row| row["supported_parameters"]["supported_formats"].as_array()).filter(|listed| !listed.is_empty());
    let is_unread = !kind.is_empty() && begins_with_one(model, &ONLY_LISTED) && listed.is_some_and(|listed| !listed.iter().any(|one| one == kind));
    bytes > TRANSCRIBE_MAX_BYTES || seconds.is_some_and(|seconds| seconds > longest(row)) || is_unread
}

/// Does it matter for a file of this size what the catalog says about the
/// model?
pub(crate) fn limits_matter(model: &str, bytes: usize) -> bool {
    bytes > MEASURED_BYTES || begins_with_one(model, &ONLY_LISTED)
}

/// Refuse a file that the graph holds and that would take too many requests.
/// Without `seconds`, as far as its bytes tell how long it plays.
pub(crate) fn check_held_recording(url: &str, model: &str, row: Option<&Value>, seconds: Option<f64>) -> Result<()> {
    if !has_prefix(url, "data:") || model != QWEN_ASR && url.len() <= TRANSCRIBE_MAX_BYTES {
        return Ok(());
    }
    let bytes = data_url_bytes(url)?.0;
    if let Some(limits) = QwenLimits::for_model(model, row) {
        if let Some(seconds) = seconds.or_else(|| stated_seconds(&bytes, Tracks::Sound)).filter(|_| !limits.accepts(&bytes)) {
            limits.plan(seconds)?.check(seconds)?;
        }
        return Ok(());
    }
    let seconds = seconds.or_else(|| stated_seconds(&bytes, Tracks::All)).unwrap_or(0.0);
    if goes_in_parts(model, row, "", bytes.len(), Some(seconds)) { Plan::new(seconds, model, row, true).check(seconds) } else { Ok(()) }
}

/// A file that a Transcribe model does not take as it is, ready to go in
/// parts.
pub(crate) struct LongRecording {
    recording: Recording,
    plan: Plan,
    /// What its file is known by.
    mark: String,
}

impl LongRecording {
    /// None when it goes as it is. `file` has its bytes and their type, and is
    /// empty afterwards when it goes in parts.
    pub fn open(file: &mut (Vec<u8>, String), url: &str, model: &str, row: Option<&Value>) -> Result<Option<Self>> {
        let (bytes, mime) = file;
        let limits = QwenLimits::for_model(model, row);
        if let Some(limits) = limits {
            if limits.accepts(bytes) {
                *mime = "audio/wav".to_owned();
                return Ok(None);
            }
            if let Some(seconds) = stated_seconds(bytes, Tracks::Sound) {
                limits.check_min(seconds)?;
            }
        } else {
            let is_measured = bytes.len() > TRANSCRIBE_MAX_BYTES || bytes.len() > MEASURED_BYTES && longest(row).is_finite();
            let seconds = if is_measured { sound_seconds(bytes, url)? } else { None };
            if !goes_in_parts(model, row, kind_of(mime), bytes.len(), seconds) {
                return Ok(None);
            }
        }
        let mark = mark(bytes);
        let recording = Recording::open(std::mem::take(bytes), url)?;
        let plan = match limits {
            Some(limits) => limits.plan(recording.seconds)?,
            None => Plan::new(recording.seconds, model, row, reads_ogg(model) && recording.writes_ogg()?),
        };
        plan.check(recording.seconds)?;
        Ok(Some(LongRecording { recording, plan, mark }))
    }

    pub fn count(&self) -> usize {
        self.plan.count as usize
    }

    /// What it is, and how it is cut: parts that were cut in another way do
    /// not fit in between.
    pub fn name(&self) -> String {
        let Plan { count, length, give, ogg } = self.plan;
        format!("{} {}", self.mark, json!([count, length, give, ogg]))
    }

    /// Where part `index` begins, as a number of samples. Always the same
    /// place, so a part can be made again.
    fn cut(&self, index: usize) -> Result<usize> {
        if index == 0 {
            return Ok(0);
        }
        if index >= self.count() {
            return Ok(self.recording.len());
        }
        let rate = f64::from(SPEECH_RATE);
        let from = ((index as f64 * self.plan.length - self.plan.give / 2.0) * rate).round() as usize;
        if self.plan.give == 0.0 { return Ok(from); }
        self.recording.quiet_place(from, (self.plan.give * rate).round() as usize)
    }

    /// Where part `index` begins, in seconds.
    pub fn start(&self, index: usize) -> Result<f64> {
        Ok(self.cut(index)? as f64 / f64::from(SPEECH_RATE))
    }

    /// Part `index` as a file, and its type.
    pub fn part(&self, index: usize) -> Result<(Vec<u8>, String)> {
        let (bytes, kind) = self.recording.part(self.cut(index)?, self.cut(index + 1)?, self.plan.ogg)?;
        Ok((bytes, kind.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(seconds: f64) -> Value {
        json!({ "supported_parameters": { "max_duration_seconds": seconds } })
    }

    #[test]
    fn a_part_is_as_long_as_the_model_and_the_kind_of_file_allow() {
        let of = |seconds, model: &str, row: Option<&Value>, ogg| {
            let plan = Plan::new(seconds, model, row, ogg);
            (plan.count, plan.give, plan.ogg)
        };
        assert_eq!(of(900.0, "whisper-1", None, true), (1.0, 0.0, true));
        assert_eq!(of(901.0, "whisper-1", None, true), (2.0, 20.0, true));
        assert_eq!(of(901.0, "whisper-1", None, false), (10.0, 11.0, false));
        assert_eq!(of(110.0, "other", None, true), (1.0, 0.0, false));
        assert_eq!(of(198.0, "other", None, true), (2.0, 11.0, false));
        assert_eq!(of(61.0, "other", Some(&row(60.0)), true), (2.0, 6.0, false));
    }

    #[test]
    fn forty_parts_are_the_most() {
        assert!(Plan::new(99.0 * 40.0, "other", None, false).check(99.0 * 40.0).is_ok());
        let error = Plan::new(4000.0, "other", None, false).check(4000.0).unwrap_err();
        assert_eq!(error.message, "This recording is too long for this model: 67 minutes, and at most 65 go in one run. Shorten it with Trim audio, or choose another model.");
    }

    #[test]
    fn a_media_type_names_a_kind_of_file() {
        for (mime, kind) in [("audio/mpeg", "MP3"), ("audio/x-wav", "WAV"), ("audio/mp4", "M4A"), ("audio/ogg; codecs=opus", "OGG"), ("audio/webm", "WEBM"), ("text/plain", "")] {
            assert_eq!(kind_of(mime), kind, "{mime}");
        }
    }
}
