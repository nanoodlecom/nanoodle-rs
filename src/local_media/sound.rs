//! Sound: cutting a piece out of a clip as mono 16-bit WAV. Common WAV files
//! are read here; everything else, and the sound of a video, goes through
//! ffmpeg.

use super::ffmpeg::{ffmpeg, ffprobe, is_final, positive, read_output, Args, TempDir};
use super::media_failed;
use super::picture::js_round;
use crate::media::{bytes_to_data_url, sniff_mime, url_bytes};
use crate::values::number_text;
use crate::{stop, ErrorCode, Result};

/// Most samples read in memory: about 17 minutes of mono at 48 kHz.
const MAX_WAV_SAMPLES: usize = 50_000_000;
const MIN_SECONDS: f64 = 0.05;
const WAV: &str = "audio/wav";

pub(super) struct Wav {
    pub(super) sample_rate: u32,
    pub(super) mono: Vec<f32>,
}

fn word(bytes: &[u8], at: usize) -> u16 {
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

/// The sound of a WAV, or None when ffmpeg must read it.
pub(super) fn parse_wav(bytes: &[u8]) -> Result<Option<Wav>> {
    let mut layout = None;
    let mut at = 12;
    while at + 8 <= bytes.len() {
        let (size, body) = (dword(bytes, at + 4) as usize, at + 8);
        match &bytes[at..at + 4] {
            b"fmt " => {
                if size < 16 || body + 16 > bytes.len() {
                    return Ok(None);
                }
                layout = sample_reader(word(bytes, body), word(bytes, body + 14))
                    .map(|reader| (usize::from(word(bytes, body + 2)), dword(bytes, body + 4), reader))
                    .filter(|(channels, sample_rate, _)| *channels > 0 && *sample_rate > 0);
            }
            b"data" => {
                let Some((channels, sample_rate, (width, read))) = layout else { return Ok(None) };
                // A header may claim more than the file holds.
                let data = &bytes[body..bytes.len().min(body.saturating_add(size))];
                if data.len() / width > MAX_WAV_SAMPLES {
                    return Err(media_failed("audio is too long to trim in-process — use a shorter clip"));
                }
                let mono = data.chunks_exact(width * channels)
                    .map(|frame| (frame.chunks_exact(width).map(read).sum::<f64>() / channels as f64) as f32).collect();
                return Ok(Some(Wav { sample_rate, mono }));
            }
            _ => {}
        }
        at = body.saturating_add(size).saturating_add(size & 1);
    }
    Ok(None)
}

/// Mono samples as a 16-bit WAV.
pub(super) fn encode_wav(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let length = samples.len() * 2;
    let mut out = Vec::with_capacity(44 + length);
    out.extend(b"RIFF");
    out.extend((36 + length as u32).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend([1, 0, 1, 0]); // PCM, one channel
    out.extend(sample_rate.to_le_bytes());
    out.extend((sample_rate * 2).to_le_bytes());
    out.extend([2, 0, 16, 0]); // bytes per frame, bits per sample
    out.extend(b"data");
    out.extend((length as u32).to_le_bytes());
    for &sample in samples {
        let sample = f64::from(sample).clamp(-1.0, 1.0);
        out.extend(((sample * if sample < 0.0 { 32768.0 } else { 32767.0 }) as i16).to_le_bytes());
    }
    out
}

/// Linear interpolation between samples.
fn resample(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to {
        return samples.to_vec();
    }
    let ratio = f64::from(from) / f64::from(to);
    let count = ((samples.len() as f64 / ratio) as usize).max(1);
    (0..count).map(|index| {
        let position = index as f64 * ratio;
        let first = position as usize;
        let part = position - first as f64;
        (f64::from(samples[first]) * (1.0 - part) + f64::from(samples[(first + 1).min(samples.len() - 1)]) * part) as f32
    }).collect()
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

fn cut_wav(wav: &Wav, start: f64, seconds: Option<f64>, rate: u32) -> Result<Vec<u8>> {
    let source_rate = f64::from(wav.sample_rate);
    let (start, seconds) = piece(start, seconds, Some(wav.mono.len() as f64 / source_rate))?;
    let first = (start * source_rate) as usize;
    let count = ((seconds.unwrap_or_default() * source_rate) as usize).max(1);
    let samples = &wav.mono[first..wav.mono.len().min(first + count)];
    Ok(encode_wav(&resample(samples, wav.sample_rate, rate), rate))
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
    let bytes = url_bytes(url)?;
    stop::current().check()?;
    let wav = if sniff_mime(&bytes) == WAV { parse_wav(&bytes)? } else { None };
    let piece = match wav {
        Some(wav) => cut_wav(&wav, start, seconds, rate),
        None => cut_with_ffmpeg(url, bytes, start, seconds, rate),
    }?;
    Ok(bytes_to_data_url(&piece, Some(WAV)))
}
