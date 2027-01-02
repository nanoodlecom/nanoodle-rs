//! Adding sounds up: Mix audio, and the soundtrack that keeps the video's own
//! sound. ffmpeg decodes every sound to 32-bit samples. The sums are made
//! here, a block at a time, so a long sound costs no memory.

use super::ffmpeg::{ffmpeg, is_final, missing_audio, Args, TempDir};
use super::media_failed;
use super::picture::js_round;
use super::sound::{wav_head, WAV};
use super::sound_length::{stated_seconds, wav_chunks, word, Tracks};
use crate::io::sound_ports;
use crate::inputs::Inputs;
use crate::media::{bytes_to_data_url, media_bytes};
use crate::values::{number, number_text};
use crate::{stop, ErrorCode, NanoodleError, Node, Result};
use serde_json::Value;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Most seconds a mix can last.
const LONGEST: f64 = 1200.0;
const MIX_RATE: u32 = 44100;
const VIDEO_RATE: u32 = 48000;
/// The sound of a video may start late or have holes. Silence fills them, so
/// that it stays with the pictures.
const WITH_PICTURES: &str = "aresample=async=1:first_pts=0";
/// Samples of each channel that are added at a time.
const BLOCK: usize = 65536;

fn no_sound() -> NanoodleError {
    NanoodleError::with_code(ErrorCode::MissingInput, "Connect at least one sound.")
}

fn too_long(code: ErrorCode) -> NanoodleError {
    NanoodleError::with_code(code, "The result would be longer than 20 minutes. Use shorter sounds.")
}

/// A volume in percent as a factor. What is no number is 100.
pub(super) fn loudness(percent: Option<&Value>) -> f64 {
    percent.and_then(number).unwrap_or(100.0).clamp(0.0, 400.0) / 100.0
}

/// The start that this field sets, in seconds.
pub(super) fn start_in(node: &Node, field: &str) -> f64 {
    node.fields.get(field).and_then(number).unwrap_or(0.0).max(0.0)
}

/// When the sound on a port starts.
fn start_of(node: &Node, port: &str) -> f64 {
    start_in(node, &port.replace("audio", "start"))
}

fn in_sequence(node: &Node) -> bool {
    node.field_str("mode").as_deref() == Some("sequence")
}

/// Fails when a mix is sure to have no sound, or one that starts too late.
/// `ports` are its ports that are sure to bring something.
pub(crate) fn check_mix<'p>(node: &Node, ports: impl Iterator<Item = &'p str>, mode_known: bool) -> Result<()> {
    let mut sounds = sound_ports(ports).peekable();
    if sounds.peek().is_none() {
        return Err(no_sound());
    }
    if mode_known && !in_sequence(node) && sounds.any(|port| start_of(node, port) >= LONGEST) {
        return Err(too_long(ErrorCode::InvalidSetting));
    }
    Ok(())
}

/// The seconds of a file that are sound. ffmpeg also decodes the silence that
/// fills the last packet.
fn heard_seconds(bytes: &[u8]) -> f64 {
    stated_seconds(bytes, Tracks::Sound).unwrap_or(f64::INFINITY)
}

/// A decoded sound.
struct Sound {
    file: File,
    /// Where the samples start in the file.
    start: u64,
    channels: usize,
    /// Samples of each channel.
    frames: usize,
    /// All samples of a short one, which would be read far too often when it
    /// repeats.
    whole: Option<Vec<f32>>,
}

impl Sound {
    /// Decode the first sound in a file. One channel stays one, more than
    /// two become two. `clock` is a filter for the times of the samples.
    fn decode(input: &Path, rate: u32, seconds: f64, clock: &str) -> Result<Sound> {
        let mut out = input.as_os_str().to_owned();
        out.push(".wav");
        let out = PathBuf::from(out);
        ffmpeg(Args::new("-i").arg(input).opts("-map 0:a:0 -af")
            .arg(format!("aformat=sample_fmts=flt:sample_rates={rate}:channel_layouts=mono|stereo,{clock}"))
            .opts("-t").arg(number_text(seconds)).opts("-c:a pcm_f32le -fflags +bitexact -f wav").arg(&out))?;
        let read = || -> io::Result<(File, Vec<u8>, u64)> {
            let file = File::open(&out)?;
            let mut head = Vec::new();
            (&file).take(4096).read_to_end(&mut head)?;
            let length = file.metadata()?.len();
            Ok((file, head, length))
        };
        let (file, head, length) = read().map_err(unreadable)?;
        let part = |wanted: &[u8]| wav_chunks(&head).find(|(name, ..)| *name == wanted).map(|(_, body, _)| body);
        let (Some(format), Some(start)) = (part(b"fmt "), part(b"data")) else { return Err(media_failed("ffmpeg wrote no sound")) };
        let channels = usize::from(word(&head, format + 2));
        let start = start as u64;
        let mut sound = Sound { file, start, channels, frames: ((length - start) / (channels as u64 * 4)) as usize, whole: None };
        if sound.frames <= BLOCK {
            sound.whole = Some(sound.read(0, sound.frames)?);
        }
        Ok(sound)
    }

    fn read(&self, first: usize, count: usize) -> Result<Vec<f32>> {
        let width = self.channels * 4;
        let mut bytes = vec![0; count * width];
        let mut file = &self.file;
        file.seek(SeekFrom::Start(self.start + (first * width) as u64)).and_then(|_| file.read_exact(&mut bytes)).map_err(unreadable)?;
        Ok(bytes.chunks_exact(4).map(|sample| f32::from_le_bytes(sample.try_into().expect("four bytes"))).collect())
    }
}

fn unreadable(e: io::Error) -> NanoodleError {
    media_failed(format!("couldn't read a temporary file: {e}"))
}

/// A sound with its place in the mix.
struct Part {
    sound: Rc<Sound>,
    /// The sample of the mix that it starts at.
    from: usize,
    volume: f64,
    /// After its last sample comes its first one again, up to the end.
    repeat: bool,
}

impl Part {
    /// Add its samples to a block of the mix that begins at `start`. One
    /// channel is as loud in both.
    fn add_to(&self, block: &mut [f64], channels: usize, start: usize) -> Result<()> {
        let end = start + block.len() / channels;
        let mut at = start.max(self.from);
        while at < end {
            let (sound, place) = (&self.sound, at - self.from);
            let first = if self.repeat { place % sound.frames } else { place };
            if first >= sound.frames {
                break;
            }
            let count = (end - at).min(sound.frames - first);
            let read;
            let samples = match &sound.whole {
                Some(whole) => &whole[first * sound.channels..][..count * sound.channels],
                None => {
                    read = sound.read(first, count)?;
                    &read
                }
            };
            for (sums, given) in block[(at - start) * channels..].chunks_exact_mut(channels).zip(samples.chunks_exact(sound.channels)) {
                for (channel, sum) in sums.iter_mut().enumerate() {
                    *sum += f64::from(given[channel % sound.channels]) * self.volume;
                }
            }
            at += count;
        }
        Ok(())
    }
}

/// Add sounds up to a 16-bit WAV. A sum over full scale makes the whole mix
/// quieter.
fn add_up(parts: &[Part], channels: usize, frames: usize, rate: u32) -> Result<Vec<u8>> {
    let stop = stop::current();
    let mut sums = vec![0.0; BLOCK * channels];
    let mut each_block = |using: &mut dyn FnMut(&[f64])| -> Result<()> {
        for start in (0..frames).step_by(BLOCK) {
            stop.check()?;
            let block = &mut sums[..(frames - start).min(BLOCK) * channels];
            block.fill(0.0);
            for part in parts {
                part.add_to(block, channels, start)?;
            }
            using(block);
        }
        Ok(())
    };
    let mut peak: f64 = 1.0;
    each_block(&mut |sums| peak = sums.iter().fold(peak, |peak, sum| peak.max(sum.abs())))?;
    let mut out = wav_head(frames, channels as u16, rate);
    each_block(&mut |sums| out.extend(sums.iter().flat_map(|sum| (js_round(sum * 32767.0 / peak) as i16).to_le_bytes())))?;
    Ok(out)
}

/// The sounds of a Mix audio step as one WAV, all at their own start or one
/// after the other.
pub(super) fn mix(node: &Node, inputs: &Inputs) -> Result<String> {
    let ports = inputs.ports();
    let sounds: Vec<_> = sound_ports(ports.iter().map(|(port, _)| *port)).filter_map(|port| Some((port, inputs.text(port)?))).collect();
    let dir = TempDir::new()?;
    let mut parts: Vec<Part> = Vec::new();
    let mut frames = 0;
    for (port, url) in sounds {
        let bytes = media_bytes(url)?;
        let file = dir.write(port, &bytes, url)?;
        let sound = Sound::decode(&file, MIX_RATE, heard_seconds(&bytes).min(LONGEST + 1.0), "asetpts=N/SR/TB")
            .and_then(|sound| if sound.frames > 0 { Ok(sound) } else { Err(media_failed("the file is empty")) })
            .map_err(|e| if is_final(&e) { e } else { media_failed("Couldn’t read one of the sounds. Use an MP3 or WAV file.") })?;
        let from = if in_sequence(node) { frames } else { js_round(start_of(node, port) * f64::from(MIX_RATE)) as usize };
        frames = frames.max(from.saturating_add(sound.frames));
        if frames as f64 > LONGEST * f64::from(MIX_RATE) {
            return Err(too_long(ErrorCode::MediaFailed));
        }
        parts.push(Part { sound: sound.into(), from, volume: loudness(node.fields.get(&port.replace("audio", "volume"))), repeat: false });
    }
    let channels = parts.iter().map(|part| part.sound.channels).max().ok_or_else(no_sound)?;
    Ok(bytes_to_data_url(&add_up(&parts, channels, frames, MIX_RATE)?, Some(WAV)))
}

/// Factors for the two sounds of a video that keeps its own.
#[derive(Clone, Copy)]
pub(super) struct Volumes {
    pub(super) own: f64,
    pub(super) added: f64,
}

/// A video's own sound and a new one as a WAV that lasts `seconds`. A video
/// without sound gives the new one alone. `audio` is the file with the new
/// sound and what is in it.
pub(super) fn mix_soundtrack(video: &Path, audio: (&Path, &[u8]), seconds: f64, repeat: bool, volumes: Volumes) -> Result<Vec<u8>> {
    if seconds > LONGEST {
        return Err(media_failed("This video is longer than 20 minutes. Use a shorter one to keep its own sound."));
    }
    let mut parts = Vec::new();
    match Sound::decode(video, VIDEO_RATE, seconds, WITH_PICTURES) {
        Ok(sound) if sound.frames > 0 => parts.push(Part { sound: sound.into(), from: 0, volume: volumes.own, repeat: false }),
        Err(e) if is_final(&e) => return Err(e),
        Err(e) if missing_audio(&e) => {}
        _ => return Err(media_failed("Couldn’t read the video’s own sound. Turn off “keep the video’s own sound”, or use an MP4 file.")),
    }
    let no_sound = || media_failed("the audio input has no sound in it");
    let (file, bytes) = audio;
    let sound = Sound::decode(file, VIDEO_RATE, heard_seconds(bytes).min(seconds), "asetpts=N/SR/TB")
        .map_err(|e| if missing_audio(&e) { no_sound() } else { e })?;
    if sound.frames == 0 {
        return Err(no_sound());
    }
    parts.push(Part { sound: sound.into(), from: 0, volume: volumes.added, repeat });
    let frames = js_round(seconds * f64::from(VIDEO_RATE)).max(1.0) as usize;
    add_up(&parts, 2, frames, VIDEO_RATE)
}

/// The sound of a video, and where it is heard.
pub(super) struct VideoSound<'f> {
    pub(super) file: &'f Path,
    /// When it plays, in seconds.
    pub(super) starts: Vec<f64>,
    /// How much of the video plays each time.
    pub(super) seconds: f64,
    /// How long after the start of the video its sound begins.
    pub(super) late: f64,
}

/// The sounds of videos added up to a WAV that lasts `seconds`.
pub(super) fn mix_video_sounds(videos: &[VideoSound], seconds: f64) -> Result<Vec<u8>> {
    let mut parts = Vec::new();
    for video in videos {
        let clock = format!("asetpts=PTS-STARTPTS+{}/TB,{WITH_PICTURES}", number_text(video.late));
        let sound = Sound::decode(video.file, VIDEO_RATE, video.seconds, &clock)
            .map_err(|e| if is_final(&e) { e } else { media_failed("Couldn’t read this video’s sound. Save it as an MP4 file and try again.") })?;
        let sound = Rc::new(sound);
        parts.extend(video.starts.iter().map(|start| {
            Part { sound: sound.clone(), from: js_round(start * f64::from(VIDEO_RATE)) as usize, volume: 1.0, repeat: false }
        }));
    }
    let channels = parts.iter().map(|part| part.sound.channels).max().ok_or_else(no_sound)?;
    add_up(&parts, channels, js_round(seconds * f64::from(VIDEO_RATE)).max(1.0) as usize, VIDEO_RATE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_media::ffmpeg::missing;

    #[test]
    fn a_long_output_name_cannot_hide_a_missing_audio_stream() {
        if missing("ffmpeg").is_some() {
            return;
        }
        let dir = TempDir::new().unwrap();
        let clip = include_bytes!("../../conformance/cases/media/fixtures/one-frame.mp4");
        let video = dir.write(&format!("private-{}", "v".repeat(184)), clip, "").unwrap();
        let error = Sound::decode(&video, VIDEO_RATE, 1.0, WITH_PICTURES).err().unwrap();
        assert_eq!(error.code, Some(ErrorCode::MediaFailed));
        assert!(error.message.contains("Stream map '0:a:0' matches no streams."));
        assert!(!error.message.contains("private-"));
        assert!(error.message.len() < 100);
    }

    #[test]
    fn a_corrupt_video_named_matches_no_streams_is_not_silent() {
        if missing("ffmpeg").is_some() {
            return;
        }
        let dir = TempDir::new().unwrap();
        let video = dir.path("matches no streams.mp4");
        std::fs::write(&video, b"broken").unwrap();
        let mut bytes = wav_head(100, 1, VIDEO_RATE);
        bytes.extend([0; 200]);
        let file = dir.write("sound", &bytes, "").unwrap();
        let error = mix_soundtrack(&video, (&file, &bytes), 1.0, true, Volumes { own: 1.0, added: 1.0 }).err().unwrap();
        assert!(error.message.contains("Couldn’t read the video’s own sound."));
    }

    #[test]
    fn a_repeated_sound_goes_on_with_its_first_sample_right_after_its_last_one() {
        if missing("ffmpeg").is_some() {
            return;
        }
        // One shorter and one longer than a block, for a video without sound.
        let dir = TempDir::new().unwrap();
        let video = Path::new(env!("CARGO_MANIFEST_DIR")).join("conformance/cases/media/fixtures/one-frame.mp4");
        let video = dir.write(&"v".repeat(192), &std::fs::read(video).unwrap(), "").unwrap();
        for length in [100, 70_001] {
            let sound: Vec<i16> = (0..length).map(|at| (at % 30_011) as i16).collect();
            let mut bytes = wav_head(length, 1, VIDEO_RATE);
            bytes.extend(sound.iter().flat_map(|sample| sample.to_le_bytes()));
            let file = dir.write("sound", &bytes, "").unwrap();
            let mixed = mix_soundtrack(&video, (&file, &bytes), 3.5, true, Volumes { own: 1.0, added: 1.0 }).unwrap();
            let mixed: Vec<_> = mixed[44..].chunks_exact(2).map(|sample| i16::from_le_bytes([sample[0], sample[1]])).collect();
            assert_eq!(mixed.len(), 7 * 48000);
            assert_eq!(mixed.iter().enumerate().position(|(at, sample)| (sample - sound[at / 2 % length]).abs() > 1), None, "{length} samples");
        }
    }
}
