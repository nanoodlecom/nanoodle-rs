//! Trim video: a part of a clip as an MP4, small enough for a request or at a
//! chosen size.
//!
//! A paid step after this one finds a job it already paid for by exactly what
//! it sent. So the same part of the same clip has the same bytes in every
//! run: ffmpeg always encodes with the same number of threads, and the file is
//! written here, without a date or the name of a program.

use super::clip::{Clip, Colors, Pictures, SLACK};
use super::combine::MP4;
use super::ffmpeg::{ffmpeg_within, h264_args, is_final, read_output, Args, Bits, Encode, TempDir};
use super::media_failed;
use super::mp4::{is_mp4, parse_mp4, sound_track, write_mp4, OutSample, OutTrack, Sample, Track};
use super::picture::js_round;
use crate::media::{bytes_to_data_url, media_bytes};
use crate::unset::js_trim;
use crate::values::{js_string, number, text_number};
use crate::{Node, Result};
use std::borrow::Cow;
use std::path::Path;
use std::time::Duration;

/// A request holds about 4.4 MB of text, and a file grows by a third in it.
/// This leaves room for pictures and a prompt.
const SEND_BYTES: f64 = 3_000_000.0;
/// The longest sides to try for a request, each with the bits that a pixel
/// needs to look right.
const SIDES: [(f64, f64); 7] = [(1920.0, 0.07), (1280.0, 0.07), (1024.0, 0.07), (854.0, 0.07), (640.0, 0.07), (480.0, 0.07), (360.0, 0.03)];
/// Most seconds of a result.
pub(super) const LONGEST: f64 = 600.0;
const TOO_LONG: &str = "This part is too long to fit in 3 MB. Choose a shorter length, or another size.";
/// A second in the result.
pub(super) const TICKS: f64 = 90000.0;
const ENCODE_LIMIT: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Size {
    /// At most 3,000,000 bytes.
    Send,
    Keep,
    /// The longest side in pixels.
    Side(f64),
}

/// What the step asks for.
pub(super) struct Request {
    start: f64,
    /// Seconds. None is up to the end of the clip.
    length: Option<f64>,
    size: Size,
}

impl Request {
    pub(super) fn from_node(node: &Node) -> Request {
        let time = |field: &str| node.fields.get(field).and_then(number).filter(|seconds| *seconds > 0.0);
        let size = node.fields.get("size").filter(|size| !size.is_null()).map(js_string).unwrap_or_default();
        Request {
            start: time("start").unwrap_or(0.0),
            length: time("length"),
            size: match js_trim(&size).to_lowercase().as_str() {
                "" | "send" => Size::Send,
                "keep" => Size::Keep,
                side => Size::Side(text_number(side).filter(|side| *side > 0.0).unwrap_or(1280.0)),
            },
        }
    }
}

/// The size, the most pictures a second and the bits a second of a result.
#[derive(Debug, PartialEq)]
pub(super) struct Plan {
    pub(super) size: (u32, u32),
    most: f64,
    pub(super) bits: f64,
}

impl Plan {
    /// For a result that keeps the size of the clip.
    pub(super) fn keep(shown: (u32, u32), fps: f64) -> Plan {
        Plan::sized(shown, fps, 4096.0)
    }

    /// No side longer than `side`, whatever the result weighs.
    pub(super) fn sized(shown: (u32, u32), fps: f64, side: f64) -> Plan {
        let (size, most) = (fit(shown, side), 60.0);
        Plan { size, most, bits: js_round(good_bits(size, fps.min(most), 0.2)) }
    }

    /// `shown` is the size of the clip and `fps` its pictures a second.
    /// `sound` are the bytes that its sound takes, `room` those there are for
    /// a request.
    fn new(shown: (u32, u32), fps: f64, seconds: f64, size: Size, sound: f64, room: f64) -> Result<Plan> {
        match size {
            Size::Keep => Ok(Plan::keep(shown, fps)),
            Size::Side(side) => Ok(Plan::sized(shown, fps, side)),
            Size::Send => {
                // The largest picture that still looks right with the bits there are.
                let (there, most) = ((room * 0.92 - sound) * 8.0 / seconds, 30.0);
                let rate = fps.min(most);
                let size = SIDES.into_iter().map(|(side, need)| (fit(shown, side), need))
                    .find(|(size, need)| there >= bits(*size, rate, *need)).ok_or_else(|| media_failed(TOO_LONG))?.0;
                Ok(Plan { size, most, bits: js_round(there.min(good_bits(size, rate, 0.5))) })
            }
        }
    }
}

/// The size of a clip with no side longer than `side`. H.264 takes only even
/// ones.
fn fit((width, height): (u32, u32), side: f64) -> (u32, u32) {
    let (width, height) = (f64::from(width), f64::from(height));
    let scale = (side / width.max(height)).min(1.0);
    let even = |side: f64| (2.0 * js_round(side * scale / 2.0)).max(2.0) as u32;
    (even(width), even(height))
}

/// Bits a second for `share` bits in every pixel.
fn bits((width, height): (u32, u32), rate: f64, share: f64) -> f64 {
    f64::from(width) * f64::from(height) * rate * share
}

fn good_bits(size: (u32, u32), rate: f64, share: f64) -> f64 {
    bits(size, rate, share).clamp(2e5, 4e7)
}

/// A clip that is cut. Times are seconds since the start of the file.
struct Source<'a> {
    bytes: &'a [u8],
    file: &'a Path,
    clip: Clip,
    /// When each picture appears.
    times: Vec<f64>,
    end: f64,
    fps: f64,
}

impl Source<'_> {
    fn read<'a>(bytes: &'a [u8], file: &'a Path) -> Result<Source<'a>> {
        let clip = Clip::probe(file)?;
        let Pictures { times, end, .. } = match Pictures::read(file) {
            Err(e) if is_final(&e) => return Err(e),
            // More pictures than fit in the answer: go by what the file states.
            read => read.unwrap_or_default(),
        };
        let end = end.filter(|end| *end != 0.0)
            .unwrap_or_else(|| times.last().unwrap_or(&0.0) + clip.duration.unwrap_or(clip.frame));
        let fps = times.first().map_or(clip.frame.recip(), |first| times.len() as f64 / (end - first));
        Ok(Source { bytes, file, clip, times, end, fps })
    }
}

/// The time that is cut out.
#[derive(Clone, Copy)]
pub(super) struct Part {
    pub(super) from: f64,
    pub(super) to: f64,
}

/// One track of the result.
pub(super) struct Cut<'f> {
    pub(super) track: OutTrack,
    /// The file that its packets lie in.
    file: Cow<'f, [u8]>,
}

impl Cut<'_> {
    /// A track as ffmpeg wrote it.
    fn written(track: Track, file: Vec<u8>) -> Cut<'static> {
        let start = track.edit.as_ref().ok().and_then(Option::as_ref).map_or(0.0, |edit| edit.start);
        Cut { track: track.cut(start), file: Cow::Owned(file) }
    }

    /// The bytes it takes in the file, with its share of the tables.
    fn weight(&self) -> f64 {
        self.track.samples.iter().map(|sample| sample.size + 16).sum::<usize>() as f64
    }
}

/// One MP4 of these tracks.
pub(super) fn one_file<'c>(cuts: impl Iterator<Item = &'c Cut<'c>>) -> Result<Vec<u8>> {
    write_mp4(cuts.map(|cut| (cut.track.clone(), &*cut.file)).collect())
        .map_err(|_| media_failed("The result would be larger than 4 GB. Choose a shorter length."))
}

impl Track {
    /// The same samples for a new file, playing from tick `start` on.
    fn cut(self, start: f64) -> OutTrack {
        let samples = self.samples.into_iter().map(|sample| OutSample {
            offset: sample.offset, size: sample.size, dur: sample.dur.into(), cts: sample.cts.into(), sync: sample.sync,
        }).collect();
        OutTrack {
            is_video: self.kind == "video", timescale: self.timescale, stsd_raw: self.stsd_raw,
            width: self.width, height: self.height, start: start as i64, samples,
        }
    }
}

// ---------------------------------------------------------------- sound

/// The AAC packets that are heard in the part, unchanged, or None when they
/// have to be encoded. The track says how far into the first one it begins.
/// It has no samples when the sound ends before the part.
pub(super) fn kept_sound(bytes: &[u8], part: Part) -> Option<Cut<'_>> {
    let mut track = sound_track(bytes)?;
    let edit = std::mem::replace(&mut track.edit, Ok(None)).ok()?;
    // A QuickTime entry of another version has other fields.
    if track.codec_cfg.as_ref()?.get(4..8)? != b"esds" || track.stsd_raw.get(32..34)? != [0, 0] {
        return None;
    }
    let (zero, end) = edit.map_or((0.0, f64::INFINITY), |edit| (edit.start, edit.end));
    let scale = f64::from(track.timescale);
    let (first, last) = (part.from * scale + zero, (part.to * scale + zero).min(end));
    let mut begins = None;
    let mut at = 0.0;
    let mut samples = std::mem::take(&mut track.samples).into_iter().peekable();
    while let Some(sample) = samples.next() {
        let length = f64::from(sample.dur);
        // One packet more in front: a decoder needs it to get the next one right.
        let next = samples.peek().map_or(0.0, |next| next.dur.into());
        if at + length + next > first && at < last {
            begins.get_or_insert(at);
            track.samples.push(Sample { cts: 0, sync: true, ..sample });
        }
        at += length;
    }
    // It may start later than the part.
    let begins = begins.unwrap_or(first);
    (begins <= first).then(|| Cut { track: track.cut(js_round(first - begins)), file: bytes.into() })
}

/// The sound of the part as AAC, or None when there is none left.
pub(super) fn encoded_sound(file: &Path, part: Part, bits: f64, dir: &TempDir) -> Result<Option<Cut<'static>>> {
    let out = dir.path("sound.m4a");
    let layout = if bits < 48000.0 { "mono" } else { "mono|stereo" };
    ffmpeg_within(Args::seek(part.from).opts(&format!("-t {:.6} -i", part.to - part.from)).arg(file).opts("-map 0:a:0 -af")
        .arg(format!("aresample=48000:async=1:first_pts=0,aformat=channel_layouts={layout}"))
        .opts(&format!("-c:a aac -b:a {bits} -map_metadata -1 -map_chapters -1 -fflags +bitexact -flags:a +bitexact")).arg(&out), ENCODE_LIMIT)?;
    let bytes = read_output(&out)?;
    Ok(sound_track(&bytes).map(|track| Cut::written(track, bytes)))
}

/// The sound of the part: its packets as they are, or encoded again when they
/// would take more than `most` bytes.
fn sound_of<'f>(source: &Source<'f>, part: Part, most: f64, dir: &TempDir) -> Result<Option<Cut<'f>>> {
    if !source.clip.audio {
        return Ok(None);
    }
    let kept = kept_sound(source.bytes, part);
    if kept.as_ref().is_some_and(|kept| kept.weight() <= most) {
        return Ok(kept.filter(|kept| !kept.track.samples.is_empty()));
    }
    let bits = js_round((most * 8.0 / (part.to - part.from)).clamp(24_000.0, 128_000.0));
    match encoded_sound(source.file, part, bits, dir) {
        Err(e) if is_final(&e) => Err(e),
        Err(_) if kept.is_none() => Err(media_failed("Couldn’t read this video’s sound. Save it as an MP4 file and try again.")),
        Err(_) => Ok(kept),
        made => made,
    }
}

// ---------------------------------------------------------------- pictures

/// How the scale filter keeps the colours of a clip, and the filter that
/// names them all in the result: at another height a browser would take it for
/// something else. The scale filter also drops the name of the matrix when it
/// changes a full range.
pub(super) fn kept_colors(colors: &Colors) -> (String, String) {
    let usual = colors.usual;
    let matrix = if colors.matrix.is_some() { String::new() } else { format!(":in_color_matrix={usual}:out_color_matrix={usual}") };
    let unnamed = |name: &Option<String>, option: &str| if name.is_some() { String::new() } else { format!(":{option}={usual}") };
    let label = format!(
        "setparams=colorspace={}{}{}", colors.matrix.as_deref().unwrap_or(usual),
        unnamed(&colors.primaries, "color_primaries"), unnamed(&colors.transfer, "color_trc")
    );
    (format!("out_range=tv{matrix}"), label)
}

/// Pictures as H.264, at most 60 from one that can be shown by itself to the
/// next. `given` are the inputs, filters and maps for ffmpeg.
pub(super) fn encode_film(given: Args, rate: &Encode, threads: u32, dir: &TempDir, limit: Duration) -> Result<Cut<'static>> {
    let out = dir.path("pictures.mp4");
    ffmpeg_within(given.opts("-fps_mode passthrough -enc_time_base").arg(format!("1/{TICKS}")).args(h264_args(rate)?)
        // The messages (SEI) in the stream hold the name and the settings of libx264.
        .opts(&format!("-g 60 -threads {threads} -bsf:v filter_units=remove_types=6 -map_metadata -1 -map_chapters -1 -fflags +bitexact \
            -flags:v +bitexact -video_track_timescale {TICKS}")).arg(&out), limit)?;
    let bytes = read_output(&out)?;
    let track = parse_mp4(&bytes).ok().and_then(|tracks| tracks.into_iter().next()).ok_or_else(|| media_failed("Couldn’t read this video."))?;
    let mut cut = Cut::written(track, bytes);
    if let Some(name) = cut.track.stsd_raw.get_mut(66..98) {
        name.fill(0); // of the encoder
    }
    Ok(cut)
}

/// The pictures of the part.
fn pictures_of(source: &Source, part: Part, plan: &Plan, send: bool, dir: &TempDir) -> Result<Cut<'static>> {
    let (Part { from, to }, seconds) = (part, part.to - part.from);
    // The picture that is on screen at the start is the first one, also when
    // it began earlier.
    let shown = source.times.iter().rfind(|at| **at <= from + 0.001).or(source.times.first()).copied().unwrap_or(from);
    if shown.max(from) >= to - 0.001 {
        return Err(media_failed("There is no picture in this part of the video. Choose another start or a longer part."));
    }
    let seek = (shown - SLACK).max(0.0);
    let begins = (from - seek).max(0.0);
    // At 60 pictures a second, times in whole milliseconds are 16 or 17 ms
    // apart.
    let apart = 0.97 / plan.most - SLACK;
    // Under a limit, libx264 with several threads gives other bytes every
    // time. What fits in a request is soon done with one.
    let (preset, threads, bits) = if send { ("medium", 1, Bits::AtMost(plan.bits, seconds)) } else { ("veryfast", 4, Bits::About(plan.bits)) };
    let ((width, height), (scale, label)) = (plan.size, kept_colors(&source.clip.colors));
    let given = Args::new(&format!("-ss {seek:.6} -t {:.6} -i", to - 0.001 - seek)).arg(source.file).opts("-map 0:V:0 -vf").arg(format!(
        "select=isnan(prev_selected_t)+gte(t-max(prev_selected_t\\,{begins:.6})\\,{apart:.6}),\
         scale={width}:{height}:{scale},setsar=1,format=yuv420p,{label}"
    ));
    let rate = Encode { crf: 18, preset: Some(preset), size: plan.size, fps: plan.most.min(source.fps), bits };
    let mut cut = encode_film(given, &rate, threads, dir, ENCODE_LIMIT)?;
    // The first picture counts from the start of the part, and the last one
    // stays until its end.
    let samples = &mut cut.track.samples;
    samples[0].dur = (samples[0].dur - js_round((from - shown) * TICKS) as i64).max(1);
    let last = samples.len() - 1;
    let before: i64 = samples[..last].iter().map(|sample| sample.dur).sum();
    samples[last].dur = (js_round(seconds * TICKS) as i64 - before).max(TICKS as i64 / 1000);
    Ok(cut)
}

// ---------------------------------------------------------------- the step

/// The part of a clip that `asked` wants. An MP4 of which nothing is cut and
/// that already fits comes back as it was given.
pub(super) fn trim(url: &str, asked: &Request) -> Result<String> {
    let bytes = media_bytes(url)?;
    let dir = TempDir::new()?;
    let file = dir.write("video", &bytes, url)?;
    let source = Source::read(&bytes, &file)?;
    let (from, end, size, send) = (asked.start, source.end, asked.size, asked.size == Size::Send);
    if from >= end - 0.01 {
        return Err(media_failed("The start is after the end of this video."));
    }
    let to = asked.length.map_or(end, |length| end.min(from + length));
    let fits = match size {
        Size::Keep => true,
        Size::Send => bytes.len() as f64 <= SEND_BYTES,
        Size::Side(side) => f64::from(source.clip.size.0.max(source.clip.size.1)) <= side,
    };
    if from < 0.01 && to > end - 0.01 && fits && is_mp4(&bytes) {
        return Ok(url.to_owned());
    }
    let (part, seconds) = (Part { from, to }, to - from);
    if seconds > LONGEST {
        return Err(media_failed("The result would be longer than 10 minutes. Choose a shorter length."));
    }

    let sound = sound_of(&source, part, if send { SEND_BYTES / 4.0 } else { f64::INFINITY }, &dir)?;
    let mut room = SEND_BYTES;
    for _ in 0..4 {
        let plan = Plan::new(source.clip.size, source.fps, seconds, size, sound.as_ref().map_or(0.0, Cut::weight), room)?;
        let pictures = pictures_of(&source, part, &plan, send, &dir)?;
        let out = one_file([Some(&pictures), sound.as_ref()].into_iter().flatten())?;
        if !send || out.len() as f64 <= SEND_BYTES {
            return Ok(bytes_to_data_url(&out, Some(MP4)));
        }
        room *= 0.92 * SEND_BYTES / out.len() as f64;
    }
    Err(media_failed(TOO_LONG))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_size_that_means_nothing_is_720p() {
        for (size, wanted) in [
            (json!(null), "Send"), (json!(" "), "Send"), (json!(" Keep "), "Keep"), (json!("640"), "Side(640.0)"),
            (json!("-3"), "Side(1280.0)"), (json!("huge"), "Side(1280.0)"), (json!({ "a": 1 }), "Side(1280.0)"),
        ] {
            let fields = json!({ "size": size }).as_object().unwrap().clone();
            let node = Node { id: "x".into(), ty: "trimvideo".into(), name: None, fields, unknown: false };
            assert_eq!(format!("{:?}", Request::from_node(&node).size), wanted, "{size}");
        }
    }

    #[test]
    fn a_longer_part_gets_a_smaller_picture_and_fits() {
        let plan = |size, fps, seconds, asked, sound| Plan::new(size, fps, seconds, asked, sound, SEND_BYTES)
            .map(|Plan { size: (w, h), most, bits }| (format!("{w}x{h} at {most}"), bits * seconds / 8.0 + sound));
        for (size, fps, seconds, sound, wanted) in [
            ((1920, 1080), 60.0, 4.0, 0.0, "1920x1080 at 30"), ((1920, 1080), 30.0, 8.0, 0.0, "1280x720 at 30"),
            ((1080, 1920), 30.0, 30.0, 0.0, "360x640 at 30"), ((832, 480), 24.0, 5.0, 0.0, "832x480 at 30"),
            ((1920, 1080), 30.0, 90.0, 5e5, "360x202 at 30"),
        ] {
            let (planned, bytes) = plan(size, fps, seconds, Size::Send, sound).unwrap();
            assert_eq!(planned, wanted);
            assert!(bytes <= 2.76e6 + 10.0, "{bytes}");
        }
        for (size, fps, asked, wanted) in [
            ((1000, 563), 60.0, Size::Keep, "1000x564 at 60"), ((1080, 1920), 30.0, Size::Side(1280.0), "720x1280 at 60"),
            ((640, 360), 30.0, Size::Side(1280.0), "640x360 at 60"),
        ] {
            assert_eq!(plan(size, fps, 60.0, asked, 0.0).unwrap().0, wanted);
        }
        assert_eq!(plan((1920, 1080), 30.0, 600.0, Size::Send, 0.0).unwrap_err().message, TOO_LONG);
    }
}
