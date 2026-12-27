//! A long recording, read in mono at 16 kHz: where it is quiet, and a part of
//! it as a file. What goes into which part is in `long_recording.rs`.

use super::ffmpeg::{ffmpeg_within, is_final, missing, read_output, Args, TempDir};
use super::media_failed;
use super::sound::{cut_wav, wav_head, Quality, SPEECH_RATE, WAV};
use super::sound_length::{parse_wav, stated_seconds, Tracks};
use crate::media::sniff_mime;
use crate::{stop, NanoodleError, Result};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::time::Duration;

/// Long enough for ten hours of sound on a slow computer.
const DECODE_LIMIT: Duration = Duration::from_secs(10 * 60);
const TRY_LIMIT: Duration = Duration::from_secs(20);
/// Of the header of a WAV that is written here.
const HEAD: usize = 44;

fn unread() -> NanoodleError {
    media_failed("Couldn’t read this sound. Use an MP3 or WAV file.")
}

enum Samples {
    /// As ffmpeg decodes it, once and into a file, so that an hour of it takes
    /// no memory.
    Decoded(File),
    /// A WAV without ffmpeg.
    Wav(Vec<u8>),
}

pub(crate) struct Recording {
    dir: TempDir,
    samples: Samples,
    pub seconds: f64,
}

impl Recording {
    pub fn open(bytes: Vec<u8>, url: &str) -> Result<Self> {
        let dir = TempDir::new()?;
        let wav = if sniff_mime(&bytes) == WAV { parse_wav(&bytes) } else { None };
        if let Some(wav) = wav.filter(|_| missing("ffmpeg").is_some()) {
            let seconds = wav.seconds();
            return Ok(Recording { dir, samples: Samples::Wav(bytes), seconds });
        }
        let file = dir.write("sound", &bytes, url)?;
        let stated = stated_seconds(&bytes, Tracks::Sound);
        drop(bytes);
        let raw = dir.path("sound.raw");
        let args = Args::new("-i").arg(&file).opts("-map 0:a:0 -ac 1 -ar").arg(SPEECH_RATE.to_string()).opts("-c:a pcm_s16le -f s16le").arg(&raw);
        ffmpeg_within(args, DECODE_LIMIT).map_err(|e| if is_final(&e) { e } else { unread() })?;
        let raw = File::open(raw).map_err(|_| unread())?;
        let decoded = raw.metadata().map_or(0, |file| file.len()) as f64 / 2.0 / f64::from(SPEECH_RATE);
        // Without the silence that fills the last packet.
        Ok(Recording { dir, samples: Samples::Decoded(raw), seconds: stated.map_or(decoded, |stated| stated.min(decoded)) })
    }

    /// How many samples there are.
    pub fn len(&self) -> usize {
        (self.seconds * f64::from(SPEECH_RATE)).round() as usize
    }

    /// Samples as the bytes of a WAV, two for each.
    fn read(&self, from: usize, count: usize) -> Result<Vec<u8>> {
        match &self.samples {
            Samples::Decoded(file) => {
                let mut file = file;
                let mut bytes = Vec::with_capacity(count * 2);
                file.seek(SeekFrom::Start(from as u64 * 2)).and_then(|_| file.take(count as u64 * 2).read_to_end(&mut bytes))
                    .map_err(|e| media_failed(format!("couldn't read a temporary file: {e}")))?;
                Ok(bytes)
            }
            Samples::Wav(bytes) => {
                let rate = f64::from(SPEECH_RATE);
                let wav = parse_wav(bytes).ok_or_else(unread)?;
                let (mut piece, _) = cut_wav(&wav, from as f64 / rate, Some(count as f64 / rate), Quality::Mono(SPEECH_RATE))?;
                Ok(piece.split_off(HEAD))
            }
        }
    }

    /// The middle of the quietest third of a second of these samples. Of
    /// several that are as quiet, the one nearest to the middle of them.
    pub fn quiet_place(&self, from: usize, count: usize) -> Result<usize> {
        let bytes = self.read(from, count)?;
        let samples: Vec<f64> = bytes.chunks_exact(2).map(|two| f64::from(i16::from_le_bytes([two[0], two[1]])) / 32768.0).collect();
        Ok(from + quietest(&samples))
    }

    /// The samples from `start` to `end` as a file, and its type.
    pub fn part(&self, start: usize, end: usize, ogg: bool) -> Result<(Vec<u8>, &'static str)> {
        let samples = self.read(start, end - start)?;
        let mut wav = wav_head(samples.len() / 2, 1, SPEECH_RATE);
        wav.extend(samples);
        if !ogg {
            return Ok((wav, WAV));
        }
        let (part, out) = (self.dir.write("part", &wav, "")?, self.dir.path("part.ogg"));
        to_ogg(Args::new("-i").arg(&part), &out, DECODE_LIMIT)?;
        Ok((read_output(&out)?, "audio/ogg"))
    }

    /// Can this computer write Opus?
    pub fn writes_ogg(&self) -> Result<bool> {
        let silence = Args::new(&format!("-f lavfi -i anullsrc=r={SPEECH_RATE}:cl=mono -t 0.1"));
        let tried = to_ogg(silence, &self.dir.path("try.ogg"), TRY_LIMIT);
        stop::current().check()?;
        Ok(tried.is_ok())
    }
}

fn to_ogg(from: Args, out: &std::path::Path, limit: Duration) -> Result<()> {
    ffmpeg_within(from.opts("-c:a libopus -b:a 24k -vbr constrained -frame_duration 20 -map_metadata -1 -f ogg").arg(out), limit).map(drop)
}

fn quietest(samples: &[f64]) -> usize {
    /// Steps in the third of a second.
    const STEPS: usize = 6;
    /// Below this sum everything counts as silence.
    const SILENCE: f64 = 1e-7;
    let step = SPEECH_RATE as usize / 20;
    let loud: Vec<f64> = samples.chunks_exact(step).map(|piece| piece.iter().map(|sample| sample * sample).sum::<f64>() / step as f64).collect();
    let (mut best, mut least, mut far) = (samples.len() / 2, f64::INFINITY, f64::INFINITY);
    for (index, piece) in loud.windows(STEPS).enumerate() {
        let sum = piece.iter().sum::<f64>().max(SILENCE);
        let off = ((index + STEPS / 2) as f64 - loud.len() as f64 / 2.0).abs();
        if sum < least || sum == least && off < far {
            (least, far, best) = (sum, off, (index + STEPS / 2) * step);
        }
    }
    best
}
