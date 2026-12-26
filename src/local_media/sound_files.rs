//! Sound files as they are on disk: the samples of a WAV and the frames of an
//! MP3, and several files as one, without another round of compression where
//! they are alike.

use super::ffmpeg::{ffmpeg, read_output, Args, TempDir};
use super::mp4::{is_mp4, parse_mp4, Track};
use super::sound::{parse_wav, sound_seconds, wav_chunks, wav_head, word, Copy, SPEECH_RATE, WAV};
use super::INLINE_IMAGE_BUDGET;
use crate::media::{data_url_bytes, sniff_mime};
use crate::values::has_prefix;
use crate::{stop, Result};

const JOIN_RATE: u32 = 48_000;
/// How far to look for the first frame, and past something that is none.
const MP3_SEARCH: usize = 65_536;

/// A sound and the type of its file.
pub(crate) type SoundFile = (Vec<u8>, String);

fn text_at<'b>(bytes: &'b [u8], at: usize, length: usize) -> &'b [u8] {
    bytes.get(at..).map_or(&[], |rest| &rest[..rest.len().min(length)])
}

/// A byte, or 0 past the end.
fn byte(bytes: &[u8], at: usize) -> usize {
    bytes.get(at).copied().unwrap_or(0).into()
}

fn number_at<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..)?.first_chunk().copied()
}

// ---------------------------------------------------------------- MP3

/// What an MP3 frame says about itself.
#[derive(Clone, Copy)]
struct Frame {
    rate: u32,
    samples: usize,
    /// MPEG 1, whose frames are twice as long.
    first: bool,
    mono: bool,
    size: usize,
}

impl Frame {
    /// None when no frame begins here.
    fn read(bytes: &[u8], at: usize) -> Option<Frame> {
        const KBPS: [[u32; 15]; 2] = [
            [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320],
            [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
        ];
        let [marker, kind, rates, channels] = number_at(bytes, at)?;
        let version = kind >> 3 & 3;
        // The marker of an MPEG frame, Layer III.
        if marker != 0xff || kind & 0xe6 != 0xe2 || version == 1 {
            return None;
        }
        let first = version == 3;
        let kbps = KBPS[usize::from(!first)].get(usize::from(rates >> 4)).copied().filter(|kbps| *kbps > 0)?;
        let hz = [44_100, 48_000, 32_000].get(usize::from(rates >> 2 & 3)).copied()?;
        let rate = if first { hz } else if version == 2 { hz / 2 } else { hz / 4 };
        let samples = if first { 1152 } else { 576 };
        let size = (samples / 8 * kbps * 1000 / rate + u32::from(rates >> 1 & 1)) as usize;
        Some(Frame { rate, samples: samples as usize, first, mono: channels >> 6 == 3, size })
    }

    fn is_like(&self, other: Option<Frame>) -> bool {
        other.is_some_and(|other| (self.rate, self.first) == (other.rate, other.first))
    }

    /// Where the frame that describes a file has its mark.
    fn mark(&self) -> usize {
        4 + match (self.first, self.mono) {
            (true, false) => 32,
            (true, true) | (false, false) => 17,
            (false, true) => 9,
        }
    }
}

/// The frames of an MP3.
struct Mp3<'b> {
    head: Frame,
    /// The samples that an encoder put around the sound.
    silence: usize,
    frames: Vec<&'b [u8]>,
}

/// The samples around the sound, as the frame that describes the file has them
/// behind its own fields.
fn mp3_silence(bytes: &[u8], mark: usize) -> usize {
    let flags = byte(bytes, mark + 7);
    let own = mark + 8 + [4, 4, 100, 4].into_iter().enumerate().map(|(bit, size)| if flags >> bit & 1 == 1 { size } else { 0 }).sum::<usize>();
    // LAME, or Lavf and Lavc of ffmpeg.
    if !matches!(text_at(bytes, own, 2), b"LA" | b"La") {
        return 0;
    }
    let [a, b, c] = [21, 22, 23].map(|at| byte(bytes, own + at));
    (a << 4 | b >> 4) + ((b & 15) << 8 | c)
}

impl<'b> Mp3<'b> {
    /// None for another file. A first frame that only describes the file is
    /// left out.
    fn read(bytes: &'b [u8]) -> Option<Mp3<'b>> {
        let mut at = 0;
        if bytes.starts_with(b"ID3") {
            let size = byte(bytes, 6) << 21 | byte(bytes, 7) << 14 | byte(bytes, 8) << 7 | byte(bytes, 9);
            at = 10 + size + if byte(bytes, 5) & 16 != 0 { 10 } else { 0 };
        }
        let head = |at: &usize| Frame::read(bytes, *at).filter(|found| found.is_like(Frame::read(bytes, *at + found.size)));
        at = (at..bytes.len().min(at + MP3_SEARCH)).find(|at| head(at).is_some())?;
        let head = head(&at)?;
        let mark = at + head.mark();
        let is_tagged = matches!(text_at(bytes, mark, 4), b"Xing" | b"Info");
        let silence = if is_tagged { mp3_silence(bytes, mark) } else { 0 };
        if is_tagged || text_at(bytes, at + 36, 4) == b"VBRI" {
            at += head.size;
        }
        let (mut frames, mut lost) = (Vec::new(), 0);
        while at < bytes.len() && lost < MP3_SEARCH {
            match Frame::read(bytes, at).filter(|frame| frame.is_like(Some(head))).and_then(|frame| bytes.get(at..at + frame.size)) {
                Some(frame) => {
                    frames.push(frame);
                    at += frame.len();
                    lost = 0;
                }
                None => {
                    at += 1;
                    lost += 1;
                }
            }
        }
        (!frames.is_empty()).then_some(Mp3 { head, silence, frames })
    }

    fn seconds(&self) -> f64 {
        (self.frames.len() * self.head.samples).saturating_sub(self.silence).max(1) as f64 / f64::from(self.head.rate)
    }
}

/// The frames of several MP3s, with a first one that tells players how long it
/// all is and where to find a place in it.
fn mp3_file(list: &[Mp3]) -> Vec<u8> {
    let frames: Vec<&[u8]> = list.iter().flat_map(|sound| sound.frames.iter().copied()).collect();
    let mark = list[0].head.mark();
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

// ---------------------------------------------------------------- length

/// How long a track of an MP4 plays. Its edit list leaves out what the encoder
/// put in front of the sound.
fn played_seconds(track: &Track) -> f64 {
    let all: f64 = track.samples.iter().map(|sample| f64::from(sample.dur)).sum();
    let (start, end) = track.edit.as_ref().ok().and_then(Option::as_ref).map_or((0.0, all), |edit| (edit.start, edit.end));
    (all.min(end) - start) / f64::from(track.timescale)
}

/// How long an OGG file with Opus or Vorbis plays: its last page counts the
/// samples.
fn ogg_seconds(bytes: &[u8]) -> Option<f64> {
    // The first packet, behind the header of its page.
    let at = 27 + byte(bytes, 26);
    let is_opus = text_at(bytes, at, 8) == b"OpusHead";
    if at + 19 > bytes.len() || !is_opus && text_at(bytes, at + 1, 6) != b"vorbis" {
        return None;
    }
    let last = (1..=bytes.len() - 27).rev().find(|last| text_at(bytes, *last, 4) == b"OggS").unwrap_or(0);
    let counted = i64::from_le_bytes(number_at(bytes, last + 6)?) as f64;
    let (added, rate) = if is_opus { (f64::from(word(bytes, at + 10)), JOIN_RATE) } else { (0.0, u32::from_le_bytes(number_at(bytes, at + 12)?)) };
    Some((counted - added) / f64::from(rate)).filter(|seconds| *seconds > 0.0)
}

/// How long a WAV, an MP3, an MP4, a FLAC or an OGG plays, as its own bytes
/// say. None when they do not, and for any other file.
pub(crate) fn stated_seconds(bytes: &[u8]) -> Option<f64> {
    let kind = sniff_mime(bytes);
    if kind == WAV {
        return parse_wav(bytes).map(|wav| wav.len() as f64 / f64::from(wav.sample_rate));
    }
    if is_mp4(bytes) {
        return Some(parse_mp4(bytes).ok()?.iter().map(played_seconds).fold(f64::NEG_INFINITY, f64::max));
    }
    if kind == "audio/flac" && bytes.len() >= 26 {
        let rate = u32::from_be_bytes(number_at(bytes, 18)?) >> 12;
        let samples = u64::from_be_bytes(number_at(bytes, 18)?) & 0xf_ffff_ffff;
        return Some(samples as f64 / f64::from(rate)).filter(|seconds| *seconds > 0.0 && rate > 0);
    }
    if bytes.starts_with(b"OggS") {
        return ogg_seconds(bytes);
    }
    Mp3::read(bytes).map(|mp3| mp3.seconds())
}

/// The same, measured when the bytes do not say it.
pub(crate) fn measured_seconds(bytes: &[u8], url: &str) -> Result<Option<f64>> {
    match stated_seconds(bytes).filter(|seconds| *seconds > 0.0) {
        None => sound_seconds(bytes, url),
        stated => Ok(stated),
    }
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
    match seconds.or_else(|| stated_seconds(&data_url_bytes(url).ok()?.0)) {
        Some(seconds) if fits_alone(seconds) => Copy { rate: SPEECH_RATE, channels: 1 }.chars(seconds).min(url.len() as f64),
        Some(_) => url.len() as f64,
        None => 0.0,
    }
}

// ---------------------------------------------------------------- joining

/// The format and the samples of a WAV. A header may claim more than there is.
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
            let end = bytes.len().min(body.saturating_add(size));
            match name {
                b"fmt " if size >= 16 => head = Some(&bytes[body - 8..end]),
                // A streamed WAV may state no size.
                b"data" => return Some(WavParts { head: head?, data: &bytes[body..if size == 0 { bytes.len() } else { end }] }),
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
    let mp3s: Option<Vec<Mp3>> = files.iter().zip(&wavs).map(|((bytes, _), wav)| if wav.is_some() { None } else { Mp3::read(bytes) }).collect();
    if let Some(parts) = mp3s.filter(|parts| parts.iter().all(|part| part.head.is_like(Some(parts[0].head)) && part.head.mono == parts[0].head.mono)) {
        return Ok((mp3_file(&parts), "audio/mpeg".into()));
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
mod tests {
    use super::super::sound::encode_wav;
    use super::*;

    /// An MP3 of silent frames: MPEG 1, 44.1 kHz, 128 kbit/s, mono, 417 bytes
    /// each. `tag` goes into a first frame that describes the file.
    fn mp3(count: usize, tag: Option<&[u8]>) -> Vec<u8> {
        let frame = |fill: &[u8]| {
            let mut bytes = vec![0; 417];
            bytes[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0xc0]);
            bytes[21..21 + fill.len()].copy_from_slice(fill);
            bytes
        };
        tag.map(frame).into_iter().chain(std::iter::repeat_n(frame(&[]), count)).flatten().collect()
    }

    fn wav(seconds: f64) -> Vec<u8> {
        encode_wav(std::iter::repeat_n(0.0, (seconds * 8000.0) as usize), 8000, 1).unwrap()
    }

    /// An OGG file with one packet in its first page, whose last page counts
    /// `samples`.
    fn ogg(packet: &[u8], samples: i64) -> Vec<u8> {
        let page = |count: i64, data: &[u8]| [b"OggS\0\0".as_slice(), &count.to_le_bytes(), &[0; 12], &[1, data.len() as u8], data].concat();
        [page(0, packet), page(samples, &[1, 2, 3])].concat()
    }

    fn opus() -> Vec<u8> {
        ogg(b"OpusHead\x01\x01\x38\x01\x80\xbb\0\0\0\0\0", 96_312)
    }

    fn vorbis() -> Vec<u8> {
        ogg(&[b"\x01vorbis\0\0\0\0\x01\x44\xac\0\0".as_slice(), &[0; 15]].concat(), 88_200)
    }

    fn flac() -> Vec<u8> {
        [b"fLaC\0\0\0\x22\x10\0\x10\0\0\0\0\0\0\0\x0a\xc4\x40\xf0\0\x01\x58\x88".as_slice(), &[0; 16]].concat()
    }

    /// What an encoder wrote about itself: 576 samples in front and 1000
    /// behind.
    fn encoder() -> Vec<u8> {
        [b"Info\0\0\0\0LAME3.100".as_slice(), &[0; 12], &[0x24, 0x03, 0xe8]].concat()
    }

    #[test]
    fn the_bytes_of_a_file_say_how_long_it_plays() {
        let near = |seconds: Option<f64>, wanted: f64| assert!((seconds.unwrap() - wanted).abs() < 1e-6, "{seconds:?} is not {wanted}");
        near(stated_seconds(&wav(1.5)), 1.5);
        near(stated_seconds(&mp3(100, None)), 100.0 * 1152.0 / 44_100.0);
        near(stated_seconds(&mp3(100, Some(&encoder()))), (100.0 * 1152.0 - 1576.0) / 44_100.0);
        for file in [opus(), vorbis(), flac()] {
            near(stated_seconds(&file), 2.0);
        }
        assert_eq!(stated_seconds(b"no sound at all, only words"), None);
    }

    #[test]
    fn a_file_that_is_cut_off_anywhere_is_no_reason_to_fail() {
        for whole in [wav(0.01), mp3(3, Some(&encoder())), opus(), vorbis(), flac()] {
            for length in 0..whole.len().min(1400) {
                let seconds = stated_seconds(&whole[..length]);
                assert!(seconds.is_none_or(|seconds| seconds >= 0.0), "{length} bytes gave {seconds:?}");
            }
        }
    }

    #[test]
    fn mp3s_of_one_kind_become_one_with_a_first_frame_that_describes_it() {
        let parts = [mp3(30, Some(&encoder())), mp3(20, None), mp3(50, Some(b"Xing\0\0\0\0"))];
        let (bytes, kind) = join_sounds(parts.map(|part| (part, "audio/mpeg".into())).into()).unwrap();
        assert_eq!(kind, "audio/mpeg");
        assert_eq!(Mp3::read(&bytes).unwrap().frames.len(), 100);
        assert!((stated_seconds(&bytes).unwrap() - 100.0 * 1152.0 / 44_100.0).abs() < 1e-6);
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
        assert_eq!((kind.as_str(), stated_seconds(&bytes)), (WAV, Some(0.75)));
        let (bytes, kind) = join_sounds(vec![(b"one".to_vec(), "audio/x-raw".into()), (b"two".to_vec(), "audio/x-raw".into())]).unwrap();
        assert_eq!((kind.as_str(), bytes.as_slice()), ("audio/x-raw", b"onetwo".as_slice()));
    }
}
