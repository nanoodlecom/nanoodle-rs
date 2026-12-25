//! Sound: cutting a piece out of a clip as mono 16-bit WAV. Common WAV files
//! are read here; everything else, and the sound of a video, goes through
//! ffmpeg.

use super::ffmpeg::{ffmpeg, ffprobe, is_final, positive, read_output, Args, TempDir};
use super::media_failed;
use super::picture::js_round;
use crate::media::{bytes_to_data_url, media_bytes, sniff_mime};
use crate::values::number_text;
use crate::{stop, ErrorCode, Result};

const MIN_SECONDS: f64 = 0.05;
pub(super) const WAV: &str = "audio/wav";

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
        let frame = self.width * self.channels;
        self.data[index * frame..][..frame].chunks_exact(self.width).map(self.read).sum::<f64>() / self.channels as f64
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

/// Mono samples as a 16-bit WAV.
pub(super) fn encode_wav(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let mut out = wav_head(samples.len(), 1, sample_rate);
    for &sample in samples {
        let sample = f64::from(sample).clamp(-1.0, 1.0);
        out.extend(((sample * if sample < 0.0 { 32768.0 } else { 32767.0 }) as i16).to_le_bytes());
    }
    out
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

/// A piece of a WAV at another rate: linear between the two nearest samples.
fn cut_wav(wav: &Wav, start: f64, seconds: Option<f64>, rate: u32) -> Result<Vec<u8>> {
    let source_rate = f64::from(wav.sample_rate);
    let (start, seconds) = piece(start, seconds, Some(wav.len() as f64 / source_rate))?;
    let first = (start * source_rate) as usize;
    let count = ((seconds.unwrap_or_default() * source_rate) as usize).max(1);
    let last = wav.len().min(first + count) - 1;
    let step = source_rate / f64::from(rate);
    let stop = stop::current();
    let samples = (0..(((last - first + 1) as f64 / step) as usize).max(1)).map(|index| {
        if index % 65536 == 0 {
            stop.check()?;
        }
        let position = index as f64 * step;
        let part = position - (position as usize) as f64;
        let left = first + position as usize;
        let sample = match wav.sample(left) {
            sample if part > 0.0 => sample * (1.0 - part) + wav.sample((left + 1).min(last)) * part,
            sample => sample,
        };
        Ok(sample as f32)
    }).collect::<Result<Vec<_>>>()?;
    Ok(encode_wav(&samples, rate))
}

fn cut_with_ffmpeg(url: &str, bytes: Vec<u8>, start: f64, seconds: Option<f64>, rate: u32) -> Result<Vec<u8>> {
    let dir = TempDir::new()?;
    let file = dir.write("sound", &bytes, url)?;
    drop(bytes);
    // Without ffprobe, or for a file that does not say how long it is,
    // ffmpeg still cuts what there is.
    let duration = match ffprobe("-show_entries format=duration", &file) {
        Ok(found) => positive(&found["format"]["duration"]),
        Err(e) if is_final(&e) && e.code != Some(ErrorCode::MissingTool) => return Err(e),
        Err(_) => None,
    };
    let (start, seconds) = piece(start, seconds, duration)?;
    let out = dir.path("out.wav");
    let mut args = Args::new("-ss").arg(number_text(start)).opts("-i").arg(&file);
    if let Some(seconds) = seconds {
        args = args.opts("-t").arg(number_text(seconds));
    }
    ffmpeg(args.opts("-vn -ac 1 -ar").arg(rate.to_string()).opts("-f wav").arg(&out)).map_err(|e| {
        if is_final(&e) {
            return e;
        }
        let said = e.message.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|word| said.contains(word));
        if has(&["does not contain any stream", "no audio", "matches no streams"]) {
            media_failed("this video is silent — generated videos usually have no audio track to extract")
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
    Ok(piece)
}

/// Cut a piece out of the sound of a clip as mono WAV at `rate` Hz. No
/// length means up to the end.
pub(crate) fn cut_sound(url: &str, start: f64, seconds: Option<f64>, rate: u32) -> Result<String> {
    let bytes = media_bytes(url)?;
    stop::current().check()?;
    let wav = if sniff_mime(&bytes) == WAV { parse_wav(&bytes) } else { None };
    let piece = match wav {
        Some(wav) => cut_wav(&wav, start, seconds, rate),
        None => cut_with_ffmpeg(url, bytes, start, seconds, rate),
    }?;
    Ok(bytes_to_data_url(&piece, Some(WAV)))
}
