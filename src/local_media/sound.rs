//! Sound: cutting a piece out of a clip as 16-bit WAV. Common WAV files
//! are read here; everything else, and the sound of a video, goes through
//! ffmpeg.

use super::ffmpeg::{ffmpeg_within, ffprobe, is_final, missing, positive, read_output, Args, TempDir};
use super::{media_failed, INLINE_IMAGE_BUDGET};
use super::picture::js_round;
use crate::media::{bytes_to_data_url, media_bytes, sniff_mime};
use crate::values::number_text;
use crate::{stop, ErrorCode, Result};
use std::io::Read;
use std::path::Path;
use std::time::Duration;

const MIN_SECONDS: f64 = 0.05;
pub(super) const WAV: &str = "audio/wav";
/// The bytes that a WAV header of ffmpeg can take before the sound.
const WAV_HEADER_ROOM: u64 = 128;
/// What models that listen to speech take: mono at this rate, which is small
/// to send.
pub(crate) const SPEECH_RATE: u32 = 16_000;

/// A cut for speech that is longer than this many seconds is small from the
/// start.
const LONG_SPEECH: f64 = 600.0;
/// The most characters that a cut may have as a `data:` URL in a file, which
/// has to fit into one text.
const MOST_IN_A_FILE: f64 = 256.0 * 1024.0 * 1024.0 * 4.0 / 3.0;
/// Long enough for ten hours of sound on a slow computer.
const CUT_LIMIT: Duration = Duration::from_secs(10 * 60);
/// ffmpeg begins to decode this many seconds before a cut: the first frames of
/// an MP3 need the ones before them, and would be silent.
const RUN_UP: f64 = 1.0;

/// How good a cut sound must be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Quality {
    /// One channel at this rate.
    Mono(u32),
    /// The clip's own rate with up to two channels, for listening, saving and
    /// steps that work here. A request gets a smaller copy
    /// ([`crate::fitted_sound`]).
    Full,
    /// The same, but small when it is long.
    Speech,
    /// The best that can go out inside a request.
    Fit,
}

impl Quality {
    /// The quality for the steps of these types, which take the sound. A game
    /// carries its sound inside it.
    pub fn for_steps(types: &[&str]) -> Self {
        if types.contains(&"game") {
            Quality::Fit
        } else if !types.is_empty() && types.iter().all(|ty| matches!(*ty, "transcribe" | "llm" | "lipsync")) {
            Quality::Speech
        } else {
            Quality::Full
        }
    }

    /// The most characters as a `data:` URL.
    fn room(self) -> f64 {
        if self == Quality::Fit { INLINE_IMAGE_BUDGET as f64 } else { MOST_IN_A_FILE }
    }

    /// The rate in mono for a cut of so many seconds that is small from the
    /// start.
    fn small(self, seconds: Option<f64>) -> Option<u32> {
        match self {
            Quality::Mono(rate) => Some(rate),
            Quality::Speech => seconds.filter(|seconds| *seconds > LONG_SPEECH).map(|_| SPEECH_RATE),
            Quality::Full | Quality::Fit => None,
        }
    }
}

/// One way to write a sound.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Copy {
    pub rate: u32,
    pub channels: usize,
}

impl Copy {
    /// The characters that so many seconds take in a request.
    pub fn chars(self, seconds: f64) -> f64 {
        seconds * f64::from(self.rate) * self.channels as f64 * 2.0 * 4.0 / 3.0 + 100.0
    }

    /// The ways to write this sound, the best one first: as it is, then in
    /// mono.
    fn and_smaller(self) -> impl Iterator<Item = Copy> {
        let mono = [self.rate.min(44_100), 24_000, SPEECH_RATE].into_iter().filter(move |rate| *rate <= self.rate);
        std::iter::once(self).chain(mono.map(|rate| Copy { rate, channels: 1 }))
    }

    /// The smallest way to write it.
    pub fn smallest(self) -> Copy {
        self.and_smaller().last().expect("a sound as it is")
    }

    /// The best way that takes at most `room` characters for so many seconds,
    /// else the smallest.
    pub fn that_fits(self, seconds: f64, room: f64) -> Copy {
        self.and_smaller().find(|copy| copy.chars(seconds) <= room).unwrap_or_else(|| self.smallest())
    }
}

/// The sound in a WAV. Samples are read when they are asked for, so a long
/// file costs nothing extra.
pub(super) struct Wav<'a> {
    pub(super) sample_rate: u32,
    channels: usize,
    /// Bytes in one sample of one channel.
    width: usize,
    read: fn(&[u8]) -> f64,
    data: &'a [u8],
}

impl Wav<'_> {
    /// How many samples each channel has.
    pub(super) fn len(&self) -> usize {
        self.data.len() / (self.width * self.channels)
    }

    /// The mean of the channels.
    pub(super) fn sample(&self, index: usize) -> f64 {
        (0..self.channels).map(|channel| self.of_channel(index, channel)).sum::<f64>() / self.channels as f64
    }

    fn of_channel(&self, index: usize, channel: usize) -> f64 {
        (self.read)(&self.data[(index * self.channels + channel) * self.width..][..self.width])
    }
}

pub(super) fn word(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().expect("two bytes"))
}

fn dword(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

/// Sample size and reader for a WAV format (1 is whole numbers, 3 is
/// floating point) and its bits per sample.
fn sample_reader(format: u16, bits: u16) -> Option<(usize, fn(&[u8]) -> f64)> {
    macro_rules! read {
        ($ty:ty) => { |b| <$ty>::from_le_bytes(b.try_into().expect("one sample")).into() };
    }
    match (format, bits) {
        (1, 8) => Some((1, |b| (f64::from(b[0]) - 128.0) / 128.0)),
        (1, 16) => Some((2, |b| f64::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0)),
        (1, 32) => Some((4, |b| f64::from(i32::from_le_bytes(b.try_into().expect("one sample"))) / 2_147_483_648.0)),
        (3, 32) => Some((4, read!(f32))),
        (3, 64) => Some((8, read!(f64))),
        _ => None,
    }
}

/// The parts of a WAV: the name of each, where its contents start, and how
/// long the file says they are.
pub(super) fn wav_chunks(bytes: &[u8]) -> impl Iterator<Item = (&[u8], usize, usize)> {
    let mut at = 12;
    std::iter::from_fn(move || {
        let head = bytes.get(at..)?.get(..8)?;
        let (size, body) = (dword(head, 4) as usize, at + 8);
        at = body.saturating_add(size).saturating_add(size & 1);
        Some((&head[..4], body, size))
    })
}

/// The sound of a WAV, or None when ffmpeg must read it.
pub(super) fn parse_wav(bytes: &[u8]) -> Option<Wav<'_>> {
    let mut layout = None;
    for (name, body, size) in wav_chunks(bytes) {
        match name {
            b"fmt " => {
                if size < 16 || body + 16 > bytes.len() {
                    return None;
                }
                layout = sample_reader(word(bytes, body), word(bytes, body + 14))
                    .map(|reader| (usize::from(word(bytes, body + 2)), dword(bytes, body + 4), reader))
                    .filter(|(channels, sample_rate, _)| *channels > 0 && *sample_rate > 0);
            }
            b"data" => {
                let (channels, sample_rate, (width, read)) = layout?;
                // A header may claim more than the file holds.
                let data = &bytes[body..bytes.len().min(body.saturating_add(size))];
                return Some(Wav { sample_rate, channels, width, read, data });
            }
            _ => {}
        }
    }
    None
}

/// A 16-bit WAV up to its first sample, with room for `frames` of them on
/// each channel.
pub(super) fn wav_head(frames: usize, channels: u16, sample_rate: u32) -> Vec<u8> {
    let width = channels * 2;
    let length = frames * usize::from(width);
    let mut out = Vec::with_capacity(44 + length);
    out.extend(b"RIFF");
    out.extend((36 + length as u32).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes()); // PCM
    out.extend(channels.to_le_bytes());
    out.extend(sample_rate.to_le_bytes());
    out.extend((sample_rate * u32::from(width)).to_le_bytes());
    out.extend(width.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend((length as u32).to_le_bytes());
    out
}

/// Samples as a 16-bit WAV. Those of several channels take turns. A sample
/// that was read from such a file comes out the same.
pub(super) fn encode_wav(samples: impl ExactSizeIterator<Item = f32>, sample_rate: u32, channels: usize) -> Result<Vec<u8>> {
    let mut out = wav_head(samples.len() / channels, channels as u16, sample_rate);
    let stop = stop::current();
    for (index, sample) in samples.enumerate() {
        if index % 65536 == 0 {
            stop.check()?;
        }
        out.extend((js_round(f64::from(sample) * 32768.0).clamp(-32768.0, 32767.0) as i16).to_le_bytes());
    }
    Ok(out)
}

/// Where a piece starts and how long it is. No length means up to the end,
/// which is unknown while the clip's duration is.
fn piece(start: f64, seconds: Option<f64>, duration: Option<f64>) -> Result<(f64, Option<f64>)> {
    let start = start.max(0.0);
    let Some(duration) = duration else { return Ok((start, seconds)) };
    if start >= duration {
        return Err(media_failed(format!(
            "the start point ({}s) is past the end of this clip, which is only {duration:.1}s long — pick an earlier start",
            number_text(js_round(start * 10.0) / 10.0)
        )));
    }
    let start = start.min((duration - MIN_SECONDS).max(0.0));
    Ok((start, Some(seconds.unwrap_or(f64::INFINITY).min(duration - start).max(MIN_SECONDS))))
}

/// A piece of a WAV in this quality, and the rate of a full cut that is too
/// long for that and becomes mono. Another rate is linear between the two
/// nearest samples.
pub(super) fn cut_wav(wav: &Wav, start: f64, seconds: Option<f64>, quality: Quality) -> Result<(Vec<u8>, Option<u32>)> {
    let source_rate = f64::from(wav.sample_rate);
    let (start, seconds) = piece(start, seconds, Some(wav.len() as f64 / source_rate))?;
    let first = (start * source_rate) as usize;
    let count = ((seconds.unwrap_or_default() * source_rate) as usize).max(1);
    let last = wav.len().min(first + count) - 1;
    let count = last - first + 1;
    let (seconds, own) = (count as f64 / source_rate, Copy { rate: wav.sample_rate, channels: wav.channels });
    let copy = match quality.small(Some(seconds)) {
        Some(rate) => Copy { rate, channels: 1 },
        None => own.that_fits(seconds, quality.room()),
    };
    let read = |index: usize, channel: usize| if copy.channels == wav.channels { wav.of_channel(index, channel) } else { wav.sample(index) };
    let step = source_rate / f64::from(copy.rate);
    let samples = (0..((count as f64 / step) as usize).max(1) * copy.channels).map(|index| {
        let position = (index / copy.channels) as f64 * step;
        let part = position - (position as usize) as f64;
        let (left, channel) = (first + position as usize, index % copy.channels);
        let sample = match read(left, channel) {
            sample if part > 0.0 => sample * (1.0 - part) + read((left + 1).min(last), channel) * part,
            sample => sample,
        };
        sample as f32
    });
    let reduced = Some(copy.rate).filter(|_| quality == Quality::Full && copy.channels < wav.channels);
    Ok((encode_wav(samples, copy.rate, copy.channels)?, reduced))
}

/// How long the sound in this file is. None without ffprobe, or for a file
/// that does not say so. ffmpeg still cuts what there is.
fn length_of(file: &Path) -> Result<Option<f64>> {
    match ffprobe("-show_entries format=duration", file) {
        Ok(found) => Ok(positive(&found["format"]["duration"])),
        Err(e) if is_final(&e) && e.code != Some(ErrorCode::MissingTool) => Err(e),
        Err(_) => Ok(None),
    }
}

/// The same with ffmpeg.
fn cut_with_ffmpeg(url: &str, bytes: Vec<u8>, start: f64, seconds: Option<f64>, quality: Quality) -> Result<(Vec<u8>, Option<u32>)> {
    let dir = TempDir::new()?;
    let file = dir.write("sound", &bytes, url)?;
    drop(bytes);
    let (start, seconds) = piece(start, seconds, length_of(&file)?)?;
    let out = dir.path("out.wav");
    let early = start.min(RUN_UP);
    let mut args = Args::seek(start - early).opts("-i").arg(&file).opts(&format!("-ss {early:.6}"));
    if let Some(seconds) = seconds {
        args = args.opts("-t").arg(number_text(seconds));
    }
    // ffmpeg stops soon after `most` bytes of samples, so a file that is not
    // longer is complete.
    let write = |quality: Args, most: Option<u64>| {
        let most = most.map_or_else(|| Args::new(""), |most| Args::new(&format!("-fs {}", most + WAV_HEADER_ROOM)));
        ffmpeg_within(args.clone().opts("-vn").args(quality).args(most).opts("-c:a pcm_s16le -f wav").arg(&out), CUT_LIMIT)
    };
    let mono = |rate: u32, most: Option<u64>| write(Args::new(&format!("-ac 1 -ar {rate}")), most);
    let length = || out.metadata().map_or(0, |file| file.len());
    let written = || {
        if let Some(rate) = quality.small(seconds) {
            return mono(rate, None).map(|_| None);
        }
        let most = ((quality.room() - 100.0) * 3.0 / 4.0) as u64;
        write(Args::new("-af aformat=channel_layouts=mono|stereo"), Some(most))?;
        let own = own_copy(&out)?;
        if quality.small(Some(length() as f64 / f64::from(own.rate) / own.channels as f64 / 2.0)).is_some() {
            return mono(SPEECH_RATE, None).map(|_| None);
        }
        let mut reduced = None;
        let mut smaller = own.and_smaller().skip(1).peekable();
        while length() > most + WAV_HEADER_ROOM {
            let Some(copy) = smaller.next() else { break };
            mono(copy.rate, smaller.peek().map(|_| most))?;
            reduced = Some(copy.rate).filter(|_| quality == Quality::Full);
        }
        Ok(reduced)
    };
    let reduced = written().map_err(|e| {
        if is_final(&e) {
            return e;
        }
        let said = e.message.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|word| said.contains(word));
        if has(&["does not contain any stream", "no audio", "matches no streams"]) {
            media_failed("this clip has no sound in it — pick one that has, or turn on audio in the step that makes the video")
        } else if has(&["invalid data", "could not find codec"]) {
            media_failed("couldn't decode that audio for trimming (unsupported format?)")
        } else {
            e
        }
    })?;
    let piece = read_output(&out)?;
    if piece.len() <= 100 {
        // Only a header.
        return Err(media_failed("there is no sound at the start point — pick an earlier start"));
    }
    Ok((piece, reduced))
}

/// The rate and the channels in the header of a WAV that ffmpeg wrote.
fn own_copy(file: &Path) -> Result<Copy> {
    let mut head = [0; 28];
    std::fs::File::open(file).and_then(|mut file| file.read_exact(&mut head)).map_err(|e| media_failed(e.to_string()))?;
    Ok(Copy { rate: dword(&head, 24), channels: word(&head, 22).into() })
}

/// Cut a piece out of the sound of a clip as WAV. No length means up to the
/// end. With it comes the rate of a full cut that is too long to keep as it
/// is, and is in mono.
pub(crate) fn cut_sound(url: &str, start: f64, seconds: Option<f64>, quality: Quality) -> Result<(String, Option<u32>)> {
    let bytes = media_bytes(url)?;
    stop::current().check()?;
    // ffmpeg knows how to mix more channels down to two. Without it they
    // become one.
    let mixes = |wav: &Wav| wav.channels > 2 && !matches!(quality, Quality::Mono(_));
    let wav = if sniff_mime(&bytes) == WAV { parse_wav(&bytes) } else { None };
    let (piece, reduced) = match wav.filter(|wav| !mixes(wav) || missing("ffmpeg").is_some()) {
        Some(wav) => cut_wav(&wav, start, seconds, if mixes(&wav) { Quality::Mono(SPEECH_RATE) } else { quality }),
        None => cut_with_ffmpeg(url, bytes, start, seconds, quality),
    }?;
    Ok((bytes_to_data_url(&piece, Some(WAV)), reduced))
}

/// The rate and the channels of a WAV that is read here.
pub(crate) fn wav_copy(bytes: &[u8]) -> Option<Copy> {
    let wav = Some(bytes).filter(|bytes| sniff_mime(bytes) == WAV).and_then(parse_wav)?;
    Some(Copy { rate: wav.sample_rate, channels: wav.channels })
}

/// The length of a sound in seconds, when something here can tell.
pub(crate) fn sound_seconds(bytes: &[u8], url: &str) -> Result<Option<f64>> {
    if let Some(wav) = Some(bytes).filter(|bytes| sniff_mime(bytes) == WAV).and_then(parse_wav) {
        return Ok(Some(wav.len() as f64 / f64::from(wav.sample_rate)));
    }
    let dir = TempDir::new()?;
    length_of(&dir.write("sound", bytes, url)?)
}

/// A recording for a model that copies its voice, and whether a part of it was
/// left out. An MP3 or WAV that is short enough and has at most `most`
/// characters as a `data:` URL stays as it is. Anything else becomes a mono
/// WAV of its first `seconds`.
pub(crate) fn sample_file(url: &str, seconds: f64, most: usize) -> Result<(String, bool)> {
    /// What voice models take: mono at this rate.
    const SAMPLE_RATE: u32 = 24_000;
    /// This much more than the limit still goes out whole.
    const SPARE_SECONDS: f64 = 0.5;
    let bytes = media_bytes(url)?;
    let kind = sniff_mime(&bytes);
    let length = sound_seconds(&bytes, url)?;
    // AAC in a bare stream starts almost like an MP3, but names no layer.
    let is_mp3 = kind == "audio/mpeg" && (bytes[0] != 0xff || bytes[1] & 0x06 != 0);
    let file = bytes_to_data_url(&bytes, None);
    let is_short = length.is_some_and(|length| length <= seconds + SPARE_SECONDS);
    if is_short && (is_mp3 || kind == WAV) && file.len() <= most {
        return Ok((file, false));
    }
    let (piece, _) = cut_sound(&file, 0.0, Some(seconds), Quality::Mono(SAMPLE_RATE))?;
    let is_full = piece.len() as f64 * 3.0 / 4.0 >= seconds * f64::from(SAMPLE_RATE) * 2.0;
    Ok((piece, if length.is_some() { !is_short } else { is_full }))
}
