//! Sound files as they are on disk: the samples of a WAV and the frames of an
//! MP3, and several files as one, without another round of compression where
//! they are alike.

use super::ffmpeg::{ffmpeg, read_output, Args, TempDir};
use super::sound::{wav_head, Copy, SPEECH_RATE, WAV};
use super::sound_length::{stated_seconds, text_at, wav_chunks, wav_data, word, Frame, Mp3, Tracks};
use super::INLINE_IMAGE_BUDGET;
use crate::media::data_url_bytes;
use crate::values::has_prefix;
use crate::{stop, Result};

const JOIN_RATE: u32 = 48_000;

/// A sound and the type of its file.
pub(crate) type SoundFile = (Vec<u8>, String);

/// The frames of MP3s, with a first one that tells players how long it all is
/// and where to find a place in it. `like` is a frame of the same kind.
fn mp3_file(like: Frame, frames: &[&[u8]]) -> Vec<u8> {
    let mark = like.mark();
    let mut head = [frames[0][0], frames[0][1] | 1, frames[0][2], frames[0][3]]; // no checksum
    let keeps = head[2] & 12;
    let size_of = |head: &[u8]| Frame::read(head, 0).map_or(0, |frame| frame.size);
    for kbps in 1..15 {
        head[2] = kbps << 4 | keeps;
        if size_of(&head) >= mark + 116 {
            break;
        }
    }
    let mut out = vec![0; size_of(&head)];
    let size = out.len() + frames.iter().map(|frame| frame.len()).sum::<usize>();
    out[..4].copy_from_slice(&head);
    out[mark..mark + 8].copy_from_slice(b"Info\0\0\0\x07"); // frames, bytes and places follow
    out[mark + 8..mark + 12].copy_from_slice(&(frames.len() as u32).to_be_bytes());
    out[mark + 12..mark + 16].copy_from_slice(&(size as u32).to_be_bytes());
    let (mut next, mut at) = (0, out.len());
    for index in 0..100 {
        while next < index * frames.len() / 100 {
            at += frames[next].len();
            next += 1;
        }
        out[mark + 16 + index] = (at * 256 / size).min(255) as u8;
    }
    out.reserve(size - out.len());
    frames.iter().for_each(|frame| out.extend_from_slice(frame));
    out
}

/// Does a sound of this length fit into a request at all?
pub(crate) fn fits_alone(seconds: f64) -> bool {
    seconds > 0.0 && seconds <= longest_sound()
}

/// The longest sound that does.
pub(crate) fn longest_sound() -> f64 {
    INLINE_IMAGE_BUDGET as f64 / (f64::from(SPEECH_RATE) * 2.0 * 4.0 / 3.0)
}

/// The fewest characters that this sound can go out in. When neither
/// `seconds` nor its bytes say how long it is, it counts as small: it is
/// measured before the run.
pub(crate) fn least_sound(url: &str, seconds: Option<f64>) -> f64 {
    if !has_prefix(url, "data:") || url.split_once(',').is_none_or(|(_, file)| file.is_empty()) {
        return 0.0;
    }
    match seconds.or_else(|| stated_seconds(&data_url_bytes(url).ok()?.0, Tracks::All)) {
        Some(seconds) if fits_alone(seconds) => Copy { rate: SPEECH_RATE, channels: 1 }.chars(seconds).min(url.len() as f64),
        Some(_) => url.len() as f64,
        None => 0.0,
    }
}

// ---------------------------------------------------------------- joining

/// The format and the samples of a WAV.
struct WavParts<'b> {
    /// Its fmt chunk.
    head: &'b [u8],
    data: &'b [u8],
}

impl<'b> WavParts<'b> {
    fn read(bytes: &'b [u8]) -> Option<WavParts<'b>> {
        if text_at(bytes, 0, 4) != b"RIFF" || text_at(bytes, 8, 4) != b"WAVE" {
            return None;
        }
        let mut head = None;
        for (name, body, size) in wav_chunks(bytes) {
            match name {
                b"fmt " if size >= 16 => head = Some(&bytes[body - 8..bytes.len().min(body.saturating_add(size))]),
                b"data" => return Some(WavParts { head: head?, data: wav_data(bytes, body, size) }),
                _ => {}
            }
        }
        None
    }

    fn channels(&self) -> usize {
        word(self.head, 10).into()
    }
}

/// Files with the same format as one.
fn wav_file(parts: &[WavParts]) -> Vec<u8> {
    let head = parts[0].head;
    let size: usize = parts.iter().map(|part| part.data.len()).sum();
    let mut out = Vec::with_capacity(20 + head.len() + size);
    out.extend(b"RIFF");
    out.extend(((12 + head.len() + size) as u32).to_le_bytes());
    out.extend(b"WAVE");
    out.extend(head);
    out.extend(b"data");
    out.extend((size as u32).to_le_bytes());
    parts.iter().for_each(|part| out.extend(part.data));
    out
}

/// Sounds of different kinds as one WAV. A sound with one channel is as loud
/// in both.
fn decoded_together(files: &[SoundFile]) -> Result<Vec<u8>> {
    let sounds = files.iter().map(|(bytes, _)| {
        let dir = TempDir::new()?;
        let (file, out) = (dir.write("sound", bytes, "")?, dir.path("out.wav"));
        ffmpeg(Args::new("-i").arg(file).opts("-map 0:a:0 -af")
            .arg(format!("aformat=sample_fmts=s16:sample_rates={JOIN_RATE}:channel_layouts=mono|stereo"))
            .opts("-c:a pcm_s16le -fflags +bitexact -f wav").arg(&out))?;
        read_output(&out)
    }).collect::<Result<Vec<_>>>()?;
    let sounds: Vec<WavParts> = sounds.iter().filter_map(|sound| WavParts::read(sound)).collect();
    let channels = sounds.iter().map(WavParts::channels).max().unwrap_or(1);
    let frames = sounds.iter().map(|sound| sound.data.len() / 2 / sound.channels()).sum();
    let mut out = wav_head(frames, channels as u16, JOIN_RATE);
    for sound in &sounds {
        for sample in sound.data.chunks_exact(2) {
            for _ in 0..channels / sound.channels() {
                out.extend(sample);
            }
        }
    }
    Ok(out)
}

/// Sounds one after another as one file. MP3s and WAVs that match are put
/// together as they are. Others are decoded and become a WAV. What nothing
/// here can read is still all handed on, one file behind the other.
pub(crate) fn join_sounds(mut files: Vec<SoundFile>) -> Result<SoundFile> {
    if files.len() == 1 {
        return Ok(files.remove(0));
    }
    let wavs: Vec<Option<WavParts>> = files.iter().map(|(bytes, _)| WavParts::read(bytes)).collect();
    if let Some(parts) = wavs.iter().map(Option::as_ref).collect::<Option<Vec<_>>>().filter(|parts| parts.iter().all(|part| part.head == parts[0].head)) {
        let parts: Vec<WavParts> = parts.into_iter().map(|part| WavParts { ..*part }).collect();
        return Ok((wav_file(&parts), WAV.into()));
    }
    let mp3s: Option<Vec<(Frame, Vec<&[u8]>)>> = files.iter().zip(&wavs).map(|((bytes, _), wav)| {
        let mp3 = Mp3::open(bytes).filter(|_| wav.is_none())?;
        let frames: Vec<&[u8]> = mp3.frames().map(|place| &bytes[place]).collect();
        (!frames.is_empty()).then_some((mp3.head, frames))
    }).collect();
    let are_alike = |parts: &Vec<(Frame, Vec<&[u8]>)>| parts.iter().all(|(head, _)| head.is_like(Some(parts[0].0)) && head.mono == parts[0].0.mono);
    if let Some(parts) = mp3s.filter(are_alike) {
        let frames: Vec<&[u8]> = parts.iter().flat_map(|(_, frames)| frames).copied().collect();
        return Ok((mp3_file(parts[0].0, &frames), "audio/mpeg".into()));
    }
    if let Ok(bytes) = decoded_together(&files) {
        return Ok((bytes, WAV.into()));
    }
    stop::current().check()?;
    let mut files = files.into_iter();
    let (mut bytes, kind) = files.next().unwrap_or_default();
    files.for_each(|(more, _)| bytes.extend(more));
    Ok((bytes, kind))
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::sound::encode_wav;
    use super::*;

    /// An MP3 of silent frames: MPEG 1, 44.1 kHz, 128 kbit/s, mono, 417 bytes
    /// each. `tag` goes into a first frame that describes the file.
    pub fn mp3(count: usize, tag: Option<&[u8]>) -> Vec<u8> {
        let frame = |fill: &[u8]| {
            let mut bytes = vec![0; 417];
            bytes[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0xc0]);
            bytes[21..21 + fill.len()].copy_from_slice(fill);
            bytes
        };
        tag.map(frame).into_iter().chain(std::iter::repeat_n(frame(&[]), count)).flatten().collect()
    }

    pub fn wav(seconds: f64) -> Vec<u8> {
        encode_wav(std::iter::repeat_n(0.0, (seconds * 8000.0) as usize), 8000, 1).unwrap()
    }

    /// What an encoder wrote about itself: 576 samples in front and 1000
    /// behind.
    pub fn encoder() -> Vec<u8> {
        [b"Info\0\0\0\0LAME3.100".as_slice(), &[0; 12], &[0x24, 0x03, 0xe8]].concat()
    }

    #[test]
    fn mp3s_of_one_kind_become_one_with_a_first_frame_that_describes_it() {
        let parts = [mp3(30, Some(&encoder())), mp3(20, None), mp3(50, Some(b"Xing\0\0\0\0"))];
        let (bytes, kind) = join_sounds(parts.map(|part| (part, "audio/mpeg".into())).into()).unwrap();
        assert_eq!(kind, "audio/mpeg");
        assert_eq!(Mp3::open(&bytes).unwrap().frames().count(), 100);
        assert!((stated_seconds(&bytes, Tracks::All).unwrap() - 100.0 * 1152.0 / 44_100.0).abs() < 1e-6);
        let at = 21;
        assert_eq!(&bytes[at..at + 4], b"Info");
        assert_eq!(bytes[at + 8..at + 12], 100_u32.to_be_bytes());
        assert_eq!(bytes[at + 12..at + 16], (bytes.len() as u32).to_be_bytes());
        let places = &bytes[at + 16..at + 116];
        assert!(places.is_sorted() && places[50].abs_diff(128) < 3);
    }

    #[test]
    fn wavs_with_the_same_format_become_one_and_others_are_put_together_as_far_as_anything_can_read_them() {
        let (bytes, kind) = join_sounds(vec![(wav(0.5), WAV.into()), (wav(0.25), WAV.into())]).unwrap();
        assert_eq!((kind.as_str(), stated_seconds(&bytes, Tracks::All)), (WAV, Some(0.75)));
        let (bytes, kind) = join_sounds(vec![(b"one".to_vec(), "audio/x-raw".into()), (b"two".to_vec(), "audio/x-raw".into())]).unwrap();
        assert_eq!((kind.as_str(), bytes.as_slice()), ("audio/x-raw", b"onetwo".as_slice()));
    }
}
