//! How long a sound file plays, by its own bytes: without what an encoder put
//! in front of it and behind it, which ffprobe counts and a player does not
//! play. The files come from anybody, so nothing here makes a list of their
//! parts.

use super::mp4::{be_u32, boxes, is_mp4, read_edit, Found};
use super::sound::WAV;
use crate::media::sniff_mime;
use std::ops::Range;

/// How far to look for the first frame of an MP3, and past something that is
/// none.
const MP3_SEARCH: usize = 65_536;
/// The most bytes that a page of an OGG file has.
const OGG_PAGE: usize = 27 + 255 + 255 * 255;

pub(super) fn text_at(bytes: &[u8], at: usize, length: usize) -> &[u8] {
    bytes.get(at..).map_or(&[], |rest| &rest[..rest.len().min(length)])
}

/// A byte, or 0 past the end.
fn byte(bytes: &[u8], at: usize) -> usize {
    bytes.get(at).copied().unwrap_or(0).into()
}

fn number_at<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..)?.first_chunk().copied()
}

// ---------------------------------------------------------------- WAV

/// The sound in a WAV. Samples are read when they are asked for, so a long
/// file costs nothing extra.
pub(super) struct Wav<'a> {
    pub(super) sample_rate: u32,
    pub(super) channels: usize,
    /// Bytes in one sample of one channel.
    width: usize,
    integer: bool,
    read: fn(&[u8]) -> f64,
    data: &'a [u8],
}

impl Wav<'_> {
    /// How many samples each channel has.
    pub(super) fn len(&self) -> usize {
        self.data.len() / (self.width * self.channels)
    }

    pub(super) fn seconds(&self) -> f64 {
        self.len() as f64 / f64::from(self.sample_rate)
    }

    /// The mean of the channels.
    pub(super) fn sample(&self, index: usize) -> f64 {
        (0..self.channels).map(|channel| self.of_channel(index, channel)).sum::<f64>() / self.channels as f64
    }

    pub(super) fn of_channel(&self, index: usize, channel: usize) -> f64 {
        (self.read)(&self.data[(index * self.channels + channel) * self.width..][..self.width])
    }
}

pub(super) fn word(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(bytes[at..at + 2].try_into().expect("two bytes"))
}

pub(super) fn dword(bytes: &[u8], at: usize) -> u32 {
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

/// The samples in the data chunk at this place. A header may claim more than
/// the file holds, and one that was streamed says 0.
pub(super) fn wav_data(bytes: &[u8], body: usize, size: usize) -> &[u8] {
    &bytes[body..if size == 0 { bytes.len() } else { bytes.len().min(body.saturating_add(size)) }]
}

/// The duration of a PCM WAV, from the samples actually present. IEEE float
/// WAVs can be decoded here too, but must first be converted for a PCM upload.
pub(crate) fn pcm_wav_seconds(bytes: &[u8]) -> Option<f64> {
    let wav = Some(bytes).filter(|bytes| sniff_mime(bytes) == WAV).and_then(parse_wav)?;
    wav.integer.then(|| wav.seconds())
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
                let format = word(bytes, body);
                layout = sample_reader(format, word(bytes, body + 14))
                    .map(|reader| (usize::from(word(bytes, body + 2)), dword(bytes, body + 4), format == 1, reader))
                    .filter(|(channels, sample_rate, _, _)| *channels > 0 && *sample_rate > 0);
            }
            b"data" => {
                let (channels, sample_rate, integer, (width, read)) = layout?;
                return Some(Wav { sample_rate, channels, width, integer, read, data: wav_data(bytes, body, size) });
            }
            _ => {}
        }
    }
    None
}

// ---------------------------------------------------------------- MP3

/// What an MP3 frame says about itself.
#[derive(Clone, Copy)]
pub(super) struct Frame {
    rate: u32,
    samples: usize,
    /// MPEG 1, whose frames are twice as long.
    first: bool,
    pub(super) mono: bool,
    pub(super) size: usize,
}

impl Frame {
    /// None when no frame begins here.
    pub(super) fn read(bytes: &[u8], at: usize) -> Option<Frame> {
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

    pub(super) fn is_like(&self, other: Option<Frame>) -> bool {
        other.is_some_and(|other| (self.rate, self.first) == (other.rate, other.first))
    }

    /// Where the frame that describes a file has its mark.
    pub(super) fn mark(&self) -> usize {
        4 + match (self.first, self.mono) {
            (true, false) => 32,
            (true, true) | (false, false) => 17,
            (false, true) => 9,
        }
    }
}

/// The samples that an encoder put around the sound, as the frame that
/// describes the file has them behind its own fields.
fn mp3_silence(bytes: &[u8], mark: usize) -> usize {
    let flags = byte(bytes, mark + 7);
    let own = mark + 8 + [4, 4, 100, 4].into_iter().enumerate().map(|(bit, size)| if flags >> bit & 1 == 1 { size } else { 0 }).sum::<usize>();
    if !matches!(text_at(bytes, own, 4), b"LAME" | b"Lavc" | b"Lavf") {
        return 0;
    }
    let [a, b, c] = [21, 22, 23].map(|at| byte(bytes, own + at));
    (a << 4 | b >> 4) + ((b & 15) << 8 | c)
}

/// Where the sound begins behind a tag with the title and the pictures.
fn behind_tag(bytes: &[u8]) -> usize {
    if !bytes.starts_with(b"ID3") {
        return 0;
    }
    let size = byte(bytes, 6) << 21 | byte(bytes, 7) << 14 | byte(bytes, 8) << 7 | byte(bytes, 9);
    10 + size + if byte(bytes, 5) & 16 != 0 { 10 } else { 0 }
}

pub(super) struct Mp3<'b> {
    bytes: &'b [u8],
    pub(super) head: Frame,
    /// Where its first frame with sound is.
    start: usize,
    /// The samples that an encoder put around the sound.
    silence: usize,
}

impl<'b> Mp3<'b> {
    /// None for another file. A first frame that only describes the file is
    /// left out.
    pub(super) fn open(bytes: &'b [u8]) -> Option<Mp3<'b>> {
        let start = behind_tag(bytes);
        let head = |at| Some((at, Frame::read(bytes, at).filter(|found| found.is_like(Frame::read(bytes, at + found.size)))?));
        let (at, head) = (start..bytes.len().min(start + MP3_SEARCH)).find_map(head)?;
        let mark = at + head.mark();
        let is_tagged = matches!(text_at(bytes, mark, 4), b"Xing" | b"Info");
        let silence = if is_tagged { mp3_silence(bytes, mark) } else { 0 };
        let describes = is_tagged || text_at(bytes, at + 36, 4) == b"VBRI";
        Some(Mp3 { bytes, head, start: if describes { at + head.size } else { at }, silence })
    }

    /// Where its frames are, one after another.
    pub(super) fn frames(&self) -> impl Iterator<Item = Range<usize>> + use<'b> {
        let Mp3 { bytes, head, start: mut at, .. } = *self;
        std::iter::from_fn(move || (at..bytes.len().min(at.saturating_add(MP3_SEARCH))).find_map(|from| {
            let frame = Frame::read(bytes, from).filter(|frame| frame.is_like(Some(head)) && from + frame.size <= bytes.len())?;
            at = from + frame.size;
            Some(from..at)
        }))
    }

    /// None for a file with something long behind the last frame, which can
    /// hold more sound.
    fn seconds(&self) -> Option<f64> {
        let (count, end) = self.frames().fold((0, 0), |(count, _), frame| (count + 1, frame.end));
        let samples = (count * self.head.samples).saturating_sub(self.silence).max(1);
        (count > 0 && self.bytes.len() - end < MP3_SEARCH).then(|| samples as f64 / f64::from(self.head.rate))
    }
}

// ---------------------------------------------------------------- the others

/// AAC in a bare stream: each of its frames says how many samples it has. None
/// when something else is among them.
fn aac_seconds(bytes: &[u8]) -> Option<f64> {
    const HZ: [f64; 13] = [
        96_000.0, 88_200.0, 64_000.0, 48_000.0, 44_100.0, 32_000.0, 24_000.0, 22_050.0, 16_000.0, 12_000.0, 11_025.0, 8_000.0, 7_350.0,
    ];
    let (mut at, mut blocks) = (behind_tag(bytes), 0);
    let rate = byte(bytes, at + 2) >> 2 & 15;
    while let Some([marker, kind, rates, high, middle, low, last]) = number_at(bytes, at) {
        let size = usize::from(high & 3) << 11 | usize::from(middle) << 3 | usize::from(low >> 5);
        if marker != 0xff || kind & 0xf6 != 0xf0 || usize::from(rates >> 2 & 15) != rate || size < 7 {
            return None;
        }
        at += size;
        if at <= bytes.len() {
            blocks += u32::from(last & 3) + 1;
        }
    }
    HZ.get(rate).filter(|_| blocks > 0).map(|hz| f64::from(blocks) * 1024.0 / hz)
}

fn box_in(bytes: &[u8], parent: Found, path: &[&[u8; 4]]) -> Option<Found> {
    path.iter().try_fold(parent, |parent, ty| boxes(bytes, parent.body, parent.end).find(|found| found.ty == **ty))
}

/// How long a track plays. Its edit list leaves out what the encoder put in
/// front of the sound and behind it.
fn track_seconds(bytes: &[u8], track: Found, clock: Option<Found>) -> Option<f64> {
    let media = box_in(bytes, track, &[b"mdia"])?;
    let (head, times) = (box_in(bytes, media, &[b"mdhd"])?, box_in(bytes, media, &[b"minf", b"stbl", b"stts"])?);
    let number = |at: usize| be_u32(bytes, at).ok();
    let scale = number(head.body + if bytes.get(head.body)? == &1 { 20 } else { 12 }).filter(|scale| *scale > 0)?;
    let rows = (number(times.body + 4)? as usize).min((times.end - times.body).saturating_sub(8) / 8);
    let mut all = 0.0;
    for row in 0..rows {
        let at = times.body + 8 + row * 8;
        all += f64::from(number(at)?) * f64::from(number(at + 4)?);
    }
    let edit = read_edit(bytes, box_in(bytes, track, &[b"edts", b"elst"]).as_ref(), clock.as_ref(), scale).ok().flatten();
    let (start, end) = edit.map_or((0.0, all), |edit| (edit.start, edit.end));
    Some((all.min(end) - start) / f64::from(scale))
}

fn mp4_seconds(bytes: &[u8], only_sound: bool) -> Option<f64> {
    let mut movie = None;
    for found in boxes(bytes, 0, bytes.len()) {
        match &found.ty {
            b"moof" => return None, // its times stand in many places
            b"moov" => movie = movie.or(Some(found)),
            _ => {}
        }
    }
    let movie = movie?;
    let clock = box_in(bytes, movie, &[b"mvhd"]);
    let mut longest = 0.0;
    for track in boxes(bytes, movie.body, movie.end).filter(|found| &found.ty == b"trak") {
        let Some(kind) = box_in(bytes, track, &[b"mdia", b"hdlr"]) else { continue };
        if only_sound && text_at(bytes, kind.body + 8, 4) != b"soun" {
            continue;
        }
        longest = f64::max(longest, track_seconds(bytes, track, clock)?);
        if only_sound {
            break;
        }
    }
    Some(longest)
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
    let last = (bytes.len().saturating_sub(OGG_PAGE)..=bytes.len() - 27).rev().find(|last| text_at(bytes, *last, 5) == b"OggS\0")?;
    let counted = i64::from_le_bytes(number_at(bytes, last + 6)?) as f64;
    let (added, rate) = if is_opus { (f64::from(word(bytes, at + 10)), 48_000) } else { (0.0, dword(bytes, at + 12)) };
    (rate > 0).then(|| (counted - added) / f64::from(rate))
}

fn flac_seconds(bytes: &[u8]) -> Option<f64> {
    let rate = u32::from_be_bytes(number_at(bytes, 18)?) >> 12;
    let samples = u64::from_be_bytes(number_at(bytes, 18)?) & 0xf_ffff_ffff;
    (rate > 0).then(|| samples as f64 / f64::from(rate))
}

/// Which tracks of an MP4 count.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Tracks {
    /// The longest one.
    All,
    /// The first sound, however long the picture is.
    Sound,
}

/// How long a WAV, an MP3, an MP4, a FLAC, an OGG or a bare AAC plays, as its
/// own bytes say. None when they do not, and for any other file.
pub(crate) fn stated_seconds(bytes: &[u8], tracks: Tracks) -> Option<f64> {
    let stated = match sniff_mime(bytes) {
        _ if is_mp4(bytes) => mp4_seconds(bytes, tracks == Tracks::Sound),
        WAV => return parse_wav(bytes).map(|wav| wav.seconds()), // it can be empty
        "audio/flac" => flac_seconds(bytes),
        "audio/ogg" => ogg_seconds(bytes),
        // A few other bytes can come first.
        "audio/mpeg" | "application/octet-stream" => Mp3::open(bytes).and_then(|mp3| mp3.seconds()).or_else(|| aac_seconds(bytes)),
        _ => None,
    };
    stated.filter(|seconds| *seconds > 0.0)
}

#[cfg(test)]
mod tests {
    use super::super::mp4::{bx_box, bx_fullbox, words};
    use super::super::sound_files::tests::{encoder, mp3, wav};
    use super::*;
    use crate::cpu_time;

    /// An OGG file with one packet in its first page, whose last page counts
    /// `samples`.
    fn ogg(packet: &[u8], samples: i64) -> Vec<u8> {
        let page = |count: i64, data: &[u8]| [b"OggS\0\0".as_slice(), &count.to_le_bytes(), &[0; 12], &[1, data.len() as u8], data].concat();
        [page(0, packet), page(samples, &[1, 2, 3])].concat()
    }

    fn opus() -> Vec<u8> {
        ogg(b"OpusHead\x01\x01\x38\x01\x80\xbb\0\0\0\0\0", 96_312)
    }

    fn vorbis(rate: [u8; 2]) -> Vec<u8> {
        ogg(&[b"\x01vorbis\0\0\0\0\x01".as_slice(), &rate, &[0; 17]].concat(), 88_200)
    }

    fn flac() -> Vec<u8> {
        [b"fLaC\0\0\0\x22\x10\0\x10\0\0\0\0\0\0\0\x0a\xc4\x40\xf0\0\x01\x58\x88".as_slice(), &[0; 16]].concat()
    }

    /// A track with these counts of samples and their ticks, 1000 a second.
    /// `edit` is the length and the start of its edit list.
    fn track(kind: &[u8; 4], times: &[[u32; 2]], edit: Option<[u32; 2]>) -> Vec<u8> {
        let stts = bx_fullbox(b"stts", 0, 0, &[&words([times.len() as u32]), &words(times.concat())]);
        let edits = edit.map(|edit| bx_box(b"edts", &[&bx_fullbox(b"elst", 0, 0, &[&words([1]), &words(edit), &words([0x1_0000])])]));
        bx_box(b"trak", &[&edits.unwrap_or_default(), &bx_box(b"mdia", &[
            &bx_fullbox(b"mdhd", 0, 0, &[&words([0, 0, 1000, 0, 0])]), &bx_fullbox(b"hdlr", 0, 0, &[&[0; 4], kind, &[0; 12]]),
            &bx_box(b"minf", &[&bx_box(b"stbl", &[&stts])]),
        ])])
    }

    fn film(tracks: &[Vec<u8>]) -> Vec<u8> {
        let head = bx_fullbox(b"mvhd", 0, 0, &[&words([0, 0, 1000]), &[0; 80]]);
        [bx_box(b"ftyp", &[b"M4A ", &[0; 4]]), bx_box(b"moov", &[&head, &tracks.concat()])].concat()
    }

    /// Frames of 7 bytes: AAC with 48,000 samples a second.
    fn aac(count: usize, blocks: u8) -> Vec<u8> {
        [0xff, 0xf1, 0x4c, 0x40, 0, 0xff, 0xfc | (blocks - 1)].repeat(count)
    }

    #[test]
    fn the_bytes_of_a_file_say_how_long_it_plays() {
        let near = |file: &[u8], wanted: f64| {
            let seconds = stated_seconds(file, Tracks::All);
            assert!((seconds.unwrap() - wanted).abs() < 1e-6, "{seconds:?} is not {wanted}");
        };
        near(&wav(1.5), 1.5);
        near(&mp3(100, None), 100.0 * 1152.0 / 44_100.0);
        near(&mp3(100, Some(&encoder())), (100.0 * 1152.0 - 1576.0) / 44_100.0);
        for file in [opus(), vorbis([0x44, 0xac]), flac()] {
            near(&file, 2.0);
        }
        assert_eq!(stated_seconds(&vorbis([0, 0]), Tracks::All), None, "no samples a second");
        assert_eq!(stated_seconds(b"no sound at all, only words", Tracks::All), None);
    }

    #[test]
    fn an_mp4_plays_as_long_as_its_longest_track_and_its_sound_as_long_as_its_edit_list_says() {
        let picture = || track(b"vide", &[[40, 100]], None);
        let file = film(&[picture(), track(b"soun", &[[2, 1000], [1, 500]], Some([2300, 50])), track(b"soun", &[[9, 1000]], None)]);
        assert_eq!(stated_seconds(&file, Tracks::All), Some(9.0));
        assert_eq!(stated_seconds(&file, Tracks::Sound), Some(2.3));
        assert_eq!(stated_seconds(&film(&[picture()]), Tracks::Sound), None, "no sound");
        assert_eq!(stated_seconds(&film(&[track(b"soun", &[], None)]), Tracks::All), None, "nothing in it");
    }

    #[test]
    fn the_frames_of_a_bare_aac_are_counted_and_anything_between_them_is_no_guess() {
        let seconds = |file: &[u8]| stated_seconds(file, Tracks::All);
        assert_eq!(seconds(&aac(375, 1)), Some(8.0));
        assert_eq!(seconds(&aac(375, 2)), Some(16.0));
        assert_eq!(seconds(&aac(375, 1)[..375 * 7 - 3]), Some(374.0 * 1024.0 / 48_000.0), "the last one is cut off");
        assert_eq!(seconds(&[aac(10, 1), vec![0; 20], aac(10, 1)].concat()), None);
        assert_eq!(seconds(&[&[0xff, 0xf1, 0x4c, 0x40][..], &[0; 96]].concat()), None, "a frame without a length");
    }

    #[test]
    fn a_file_that_is_cut_off_anywhere_is_no_reason_to_fail() {
        let film = film(&[track(b"soun", &[[2, 1000]], Some([1500, 50]))]);
        for whole in [wav(0.01), mp3(3, Some(&encoder())), opus(), vorbis([0x44, 0xac]), flac(), film, aac(20, 1)] {
            for length in 0..whole.len().min(1400) {
                let seconds = stated_seconds(&whole[..length], Tracks::All);
                assert!(seconds.is_none_or(|seconds| seconds >= 0.0), "{length} bytes gave {seconds:?}");
            }
        }
    }

    #[test]
    fn a_file_that_was_made_to_cost_time_or_memory_costs_neither() {
        const LENGTH: usize = 40_000_000;
        let behind = |mut head: Vec<u8>, part: &[u8]| {
            head.extend(part.iter().copied().cycle().take((LENGTH - head.len()) / part.len() * part.len()));
            head
        };
        let long = || track(b"soun", &[[1_000_000, 5]], None);
        let head = &opus()[..38];
        for (name, file, wanted) in [
            ("300 tracks that claim a million samples each", film(&vec![long(); 300]), Some(5000.0)),
            ("more times than there are", film(&[track(b"soun", &[[u32::MAX, 1]], None)]), Some(4_294_967.295)),
            ("millions of empty chunks", behind(b"RIFF\0\0\0\0WAVE".to_vec(), &[0]), None),
            ("millions of empty boxes", behind(film(&[track(b"soun", &[[1, 1000]], None)]), &bx_box(b"free", &[])), Some(1.0)),
            ("an OGG without an end", behind(head.to_vec(), &[0]), None),
            ("an OGG full of false ends", behind(head.to_vec(), b"O"), None),
            ("an MP3 of the smallest frames", behind(Vec::new(), &[&[0xff, 0xf3, 0x14, 0xc0][..], &[0; 20]].concat()), Some(40_000.0)),
            ("a bare AAC of the smallest frames", aac(5_000_000, 1), Some(5e6 * 1024.0 / 48_000.0)),
        ] {
            let before = cpu_time::seconds();
            let found = stated_seconds(&file, Tracks::All);
            let taken = cpu_time::seconds() - before;
            assert!(found.zip(wanted).map_or(found == wanted, |(found, wanted)| (found - wanted).abs() < 1.0), "{name}: {found:?}");
            assert!(taken < 10.0, "{name} took {taken} s");
        }
    }
}
