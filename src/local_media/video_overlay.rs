//! Overlay video: one video over another, as an MP4 that is as long and as
//! large as the one below.
//!
//! Which picture of each video shows when is worked out here, with exact
//! times. ffmpeg only follows: it gets a clock, which is a tiny film with one
//! picture for each picture of the result, and lays on that what shows at its
//! time. The same videos and settings give the same bytes in every run, as
//! with Trim video.

use super::clip::{is_webm, no_clear_reader, Clip, Pictures, SLACK, SQUARE};
use super::combine::MP4;
use super::ffmpeg::{is_final, Args, Bits, Encode, TempDir};
use super::media_failed;
use super::mix::{mix_video_sounds, start_in, VideoSound};
use super::mp4::{bx_box, bx_fullbox, is_mp4, parse_mp4, words, write_mp4, OutSample, OutTrack};
use super::picture::js_round;
use super::sound_length::{stated_seconds, Tracks};
use super::trim_video::{encode_film, encoded_sound, kept_colors, kept_sound, one_file, Cut, Part, Plan, LONGEST, TICKS};
use crate::media::{bytes_to_data_url, data_url_bytes, media_bytes};
use crate::values::{js_string, number, truthy};
use crate::{NanoodleError, Node, Result};
use std::path::PathBuf;
use std::time::Duration;

pub(crate) const NO_LOWER: &str = "Connect the video below.";
pub(crate) const NO_UPPER: &str = "Connect the video on top.";
const TOO_LONG: &str = "Each video can be 10 minutes long at most. Shorten it with a Trim video step.";
const TOO_LATE: &str = "The video on top starts after the other one has ended. Set an earlier start.";
const ENCODE_LIMIT: Duration = Duration::from_secs(60 * 60);
/// Most pictures a second in the result.
const MOST: f64 = 60.0;
/// ffmpeg rounds the times of a WebM to a thousandth of a second. A time this
/// far from where a picture begins is sure to find the right one.
const SURE: f64 = 1e-3;

fn unread() -> NanoodleError {
    media_failed("Couldn’t read one of the videos. Use an MP4 file.")
}

fn micros(seconds: f64) -> i64 {
    js_round(seconds * 1e6) as i64
}

/// Seconds that are whole millionths.
fn exact(seconds: f64) -> f64 {
    micros(seconds) as f64 / 1e6
}

// ---------------------------------------------------------------- what goes where, and when

/// Refuse a start that is sure to be too late: the lower video, when the graph
/// holds the file, says itself how long it is.
pub(crate) fn check_start(node: &Node, below: &str) -> Result<()> {
    let start = start_in(node, "start");
    let is_late = start > 0.0 && stated_seconds(&data_url_bytes(below)?.0, Tracks::All).is_some_and(|seconds| start >= seconds);
    if is_late { Err(media_failed(TOO_LATE)) } else { Ok(()) }
}

/// The part of the frame that the upper video takes, in pixels.
#[derive(Debug, PartialEq)]
struct Place {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// What a step asks for.
#[derive(Default)]
pub(super) struct Request {
    /// One of nine spots.
    place: String,
    /// They take its place: 0 is the left or top edge, 50 the middle, 100 the
    /// other edge.
    x: Option<f64>,
    y: Option<f64>,
    /// Its width in percent of the frame, so a tall one may reach over the
    /// edge.
    scale: Option<f64>,
    fit_inside: bool,
    start: f64,
    ending: Ending,
    sound: String,
}

/// What the upper video does when it is over.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Ending {
    /// Its last picture stays.
    #[default]
    Stay,
    Loop,
    Leave,
}

impl Request {
    pub(super) fn from_node(node: &Node) -> Request {
        let word = |field: &str, usual: &str| truthy(node.fields.get(field)).map_or_else(|| usual.to_owned(), js_string);
        let percent = |field: &str| node.fields.get(field).and_then(number);
        Request {
            place: word("place", "bottom right"),
            x: percent("x"),
            y: percent("y"),
            scale: percent("scale"),
            fit_inside: matches!(
                word("fitInside", "").to_ascii_lowercase().as_str(),
                "true" | "1"
            ),
            start: start_in(node, "start"),
            ending: match &*word("ending", "stay") {
                "loop" => Ending::Loop,
                "leave" => Ending::Leave,
                _ => Ending::Stay,
            },
            sound: word("sound", "below"),
        }
    }

    fn place(&self, below: (u32, u32), top: (u32, u32)) -> Place {
        let offset = |room: f64, own: Option<f64>, low: &str, high: &str| {
            let spot = if self.place.contains(low) { 0.0 } else if self.place.contains(high) { 100.0 } else { 50.0 };
            // Match the editor's order. 45 * (70 / 100) falls just below 31.5.
            js_round(room * own.unwrap_or(spot).clamp(0.0, 100.0) / 100.0)
        };
        let frame = (f64::from(below.0), f64::from(below.1));
        let (w, h) = (f64::from(top.0), f64::from(top.1));
        let mut width =
            js_round(frame.0 * self.scale.unwrap_or(30.0).clamp(1.0, 400.0) / 100.0).max(1.0);
        let mut height = js_round(width * h / w).max(1.0);
        if self.fit_inside && (width > frame.0 || height > frame.1) {
            let ratio = (frame.0 / w).min(frame.1 / h);
            width = js_round(w * ratio).max(1.0);
            height = js_round(h * ratio).max(1.0);
        }
        Place {
            x: offset(frame.0 - width, self.x, "left", "right"),
            y: offset(frame.1 - height, self.y, "top", "bottom"),
            width,
            height,
        }
    }

    /// Which moment of the upper video, which lasts so many `seconds`, shows
    /// at a time of the lower one. None when it is not there.
    fn moment(&self, time: f64, seconds: f64) -> Option<f64> {
        let at = time - self.start;
        match self.ending {
            _ if at < 0.0 => None,
            _ if at < seconds => Some(at),
            Ending::Stay => Some(seconds),
            Ending::Loop => Some(at % seconds),
            Ending::Leave => None,
        }
    }
}

/// From when to when each picture of the result shows: one for every picture
/// of the lower video, which begin at `starts`, and more in between when
/// `rate`, the higher rate of the two, asks for them.
fn times(starts: &[f64], seconds: f64, rate: f64) -> Vec<(f64, f64)> {
    let mut at = vec![0.0];
    at.extend(starts.iter().filter(|time| **time > 1e-4 && **time < seconds - 1e-4));
    at.dedup();
    at.push(seconds);
    at.windows(2).flat_map(|pair| {
        let (from, long) = (pair[0], pair[1] - pair[0]);
        let parts = js_round(long * rate).max(1.0);
        (0..parts as usize).map(move |part| (from + long * part as f64 / parts, from + long * (part + 1) as f64 / parts))
    }).collect()
}

/// A picture of the result.
struct Shown {
    /// When it appears.
    from: f64,
    /// The time at which ffmpeg finds the two pictures that show.
    clock: f64,
    /// Is the upper one there?
    on: bool,
}

/// The pictures of the result, no more than 60 a second.
fn schedule(low: &Film, high: &Film, asked: &Request) -> Vec<Shown> {
    let begins: Vec<f64> = high.starts.iter().map(|time| exact(*time)).collect();
    let mut parts: Vec<Shown> = Vec::new();
    for (from, to) in times(&low.starts, low.seconds, low.fps.max(high.fps).min(MOST)) {
        if parts.last().is_some_and(|last| from - last.from < 0.97 / MOST - SLACK) {
            continue;
        }
        // The middle: a start that is off by a thousandth of a second, as in a
        // WebM, picks no other picture.
        let middle = (from + to) / 2.0;
        let Some(moment) = asked.moment(middle, high.seconds) else {
            parts.push(Shown { from, clock: middle, on: false });
            continue;
        };
        let repeats = asked.ending == Ending::Loop;
        let passes = if repeats { js_round((middle - asked.start - moment) / high.seconds) } else { 0.0 };
        let base = asked.start + passes * micros(high.seconds) as f64 / 1e6;
        let own = begins.partition_point(|time| *time <= moment).saturating_sub(1);
        let first = base + if own > 0 { begins[own] } else { 0.0 } + SURE;
        let last = match begins.get(own + 1) {
            Some(next) => base + next - SURE,
            None if repeats => base + high.seconds - SURE,
            None => f64::INFINITY,
        };
        parts.push(Shown { from, clock: middle.max(first).min(last), on: true });
    }
    parts
}

// ---------------------------------------------------------------- reading

/// When the pictures of a film show, how long they last and how many there are
/// a second.
struct Times {
    starts: Vec<f64>,
    seconds: f64,
    fps: f64,
}

/// The same for an MP4 by its own table, which is exact. None for another
/// file.
fn table_of(bytes: &[u8]) -> Option<Times> {
    let film = parse_mp4(bytes).ok().filter(|_| is_mp4(bytes))?.into_iter().find(|track| track.kind == "video")?;
    let edit = film.edit.ok()?;
    let zero = edit.as_ref().map_or_else(|| f64::from(film.samples[0].cts), |edit| edit.start);
    let scale = f64::from(film.timescale);
    let mut at = 0.0;
    let starts = film.samples.iter().map(|sample| {
        let time = (at + f64::from(sample.cts) - zero) / scale;
        at += f64::from(sample.dur);
        time
    }).collect();
    let total = at / scale;
    let seconds = edit.map_or(total, |edit| total.min((edit.end - edit.start) / scale));
    Some(Times { starts, seconds, fps: film.samples.len() as f64 / total })
}

/// The same for any other file. A WebM counts from its first picture and ends
/// one average step after its last one. What it states itself counts only when
/// that is over a step more: a sound can go on for a moment, and then a loop
/// would drift.
fn times_of(pictures: Pictures, clip: &Clip, webm: bool) -> Result<Times> {
    let Pictures { start, times, end } = pictures;
    let (Some(first), Some(last)) = (times.first().copied(), times.last().copied()) else {
        // No picture has a time. An AVI can claim millions of them a second.
        let seconds = clip.duration.filter(|_| clip.frame >= 1e-3).ok_or_else(unread)?;
        let count = (seconds / clip.frame).ceil() as usize;
        return Ok(Times { starts: (0..count).map(|at| at as f64 * clip.frame).collect(), seconds, fps: clip.frame.recip() });
    };
    let step = if times.len() > 1 { (last - first) / (times.len() - 1) as f64 } else { clip.frame };
    if webm {
        let end = last - first + step;
        let stated = clip.duration.map(|seconds| seconds - start - first).filter(|stated| *stated > end + step);
        return Ok(Times { starts: times.iter().map(|time| time - first).collect(), seconds: stated.unwrap_or(end), fps: step.recip() });
    }
    let end = end.filter(|end| *end != 0.0).unwrap_or(last + step);
    Ok(Times { fps: times.len() as f64 / (end - first), starts: times, seconds: end })
}

/// One of the two videos.
struct Film {
    bytes: Vec<u8>,
    file: PathBuf,
    clip: Clip,
    /// When its pictures begin and it ends, in seconds.
    starts: Vec<f64>,
    seconds: f64,
    fps: f64,
    /// How long after its start its sound begins, if that is known.
    late: Option<f64>,
}

impl Film {
    fn open(dir: &TempDir, name: &str, url: &str) -> Result<Film> {
        let bytes = media_bytes(url)?;
        let file = dir.write(name, &bytes, url)?;
        let or_unread = |e: NanoodleError| if is_final(&e) { e } else { unread() };
        let clip = Clip::probe(&file).map_err(or_unread)?;
        if clip.duration.is_some_and(|seconds| seconds > 2.0 * LONGEST) {
            return Err(media_failed(TOO_LONG)); // the list of its pictures could be too much to read
        }
        let webm = is_webm(&bytes);
        let times = match table_of(&bytes) {
            Some(times) => times,
            None => times_of(Pictures::read(&file).map_err(or_unread)?, &clip, webm)?,
        };
        let Times { mut starts, seconds, fps } = times;
        starts.retain(|time| *time > -1e-4 && *time < seconds - 1e-3);
        starts.sort_by(f64::total_cmp);
        if starts.is_empty() {
            return Err(unread());
        }
        let late = clip.sound_begins.map(|begins| (begins - if webm { clip.begins } else { 0.0 }).max(0.0));
        Ok(Film { bytes, file, clip, starts, seconds, fps, late })
    }

    /// What ffmpeg needs to read it. `list` stands for the file.
    fn input(&self, list: Option<PathBuf>) -> Args {
        let reading = self.clip.reading();
        match list {
            Some(list) => reading.opts("-f concat -i").arg(list),
            None => reading.opts("-i").arg(&self.file),
        }
    }

    /// The filter that lets its pictures count from `start`, the first one too
    /// when it comes a moment later.
    fn on_time(&self, start: f64) -> String {
        format!(r"settb=1/1000000,setpts={}+if(N\,PTS-STARTPTS+{})", micros(start), micros(self.starts[0]))
    }
}

// ---------------------------------------------------------------- pictures

/// An MP4 whose pictures, all the same black one, begin at these times after
/// the first.
fn clock_file(parts: &[Shown]) -> Result<Vec<u8>> {
    const SIDE: u16 = 2;
    let black = [0; (SIDE * SIDE * 3) as usize];
    let short = |value: u16| value.to_be_bytes();
    let entry = bx_box(b"raw ", &[
        &[0; 6], &short(1), &[0; 16], &short(SIDE), &short(SIDE), &words([0x48_0000, 0x48_0000, 0]), &short(1), &[0; 32], &short(24), &short(0xffff),
    ]);
    let samples = (0..parts.len()).map(|at| {
        let dur = parts.get(at + 1).map_or(1, |next| micros(next.clock) - micros(parts[at].clock));
        OutSample { offset: 0, size: black.len(), dur, cts: 0, sync: true }
    }).collect();
    let track = OutTrack {
        is_video: true, timescale: 1_000_000, stsd_raw: bx_fullbox(b"stsd", 0, 0, &[&words([1]), &entry]),
        width: SIDE.into(), height: SIDE.into(), start: 0, samples,
    };
    write_mp4(vec![(track, &black)]).map_err(media_failed)
}

/// What of the upper picture lies in the frame, along one side.
struct InFrame {
    /// So many of its own pixels, from this one on.
    cut: f64,
    from: f64,
    /// The place and size that they take.
    at: f64,
    size: f64,
}

/// With a few pixels more for the scaler. A picture four times as wide as the
/// frame would take too much memory.
fn in_frame(at: f64, size: f64, own: u32, frame: u32) -> InFrame {
    let (own, frame) = (f64::from(own), f64::from(frame));
    let scale = size / own;
    let from = if at < 0.0 { (2.0 * (-at / scale / 2.0).floor() - 4.0).max(0.0) } else { 0.0 };
    let to = if at + size > frame { (2.0 * ((frame - at) / scale / 2.0).ceil() + 4.0).min(own) } else { own };
    InFrame { cut: to - from, from, at: at + js_round(from * scale), size: js_round((to - from) * scale).max(1.0) }
}

/// The name that the scale filter has for the matrix of a clip.
fn matrix_of(clip: &Clip) -> &str {
    match clip.colors.matrix.as_deref().unwrap_or(clip.colors.usual) {
        matrix if matrix.contains("2020") => "bt2020",
        matrix @ ("bt709" | "fcc" | "smpte240m") => matrix,
        _ => "smpte170m",
    }
}

/// The pictures of the result as H.264.
fn lay_over(dir: &TempDir, low: &Film, high: &Film, asked: &Request, tell: &dyn Fn(String)) -> Result<Cut<'static>> {
    let parts = schedule(low, high, asked);
    let plan = Plan::keep(low.clip.size, low.fps.max(high.fps));
    let (width, height) = plan.size;
    let place = asked.place(plan.size, high.clip.size);
    tell(format!("putting the videos together: {} pictures of {width}×{height}…", parts.len()));
    let clock = dir.write("clock", &clock_file(&parts)?, "")?;
    let first = micros(parts[0].clock);

    // Every pass of a video that starts again begins at its exact time.
    let passes = if asked.ending == Ending::Loop { ((low.seconds - asked.start) / high.seconds).ceil() as usize } else { 1 };
    let list = if passes > 1 { Some(dir.write_list(&high.file, high.seconds, passes)?) } else { None };

    let (scale, label) = kept_colors(&low.clip.colors);
    let recolor = format!("in_color_matrix={}:out_color_matrix={}:out_range=tv", matrix_of(&high.clip), matrix_of(&low.clip));
    let across = in_frame(place.x, place.width, high.clip.size.0, width);
    let down = in_frame(place.y, place.height, high.clip.size.1, height);
    let crop = if across.cut < f64::from(high.clip.size.0) || down.cut < f64::from(high.clip.size.1) {
        format!("crop={}:{}:{}:{}:exact=1,", across.cut, down.cut, across.from, down.from)
    } else {
        String::new()
    };
    // The colours in clear parts must not bleed over the edge when the picture
    // is scaled, so they are multiplied by the opacity meanwhile.
    let (before, after) = if high.clip.clear {
        (format!("scale={recolor},format=yuva444p,premultiply=inplace=1,"), ",unpremultiply=inplace=1".into())
    } else {
        (String::new(), format!(":{recolor},format=yuva444p"))
    };
    // Out of the frame, at W, it is not drawn. One that starts within the last
    // picture never shows.
    let edge = |part: &Shown, by: f64| (micros(part.clock) - first) as f64 / 1e6 + by;
    let mut shown = parts.iter().filter(|part| part.on);
    let left = match shown.next() {
        Some(on) => format!(r"if(between(t\,{:.6}\,{:.6})\,{}\,W)", edge(on, -SURE), edge(shown.next_back().unwrap_or(on), SURE), across.at),
        None => "W".into(),
    };
    let begin = first as f64 / 1e6;
    let graph = [
        format!("[0:V:0]scale={width}:{height}:flags=neighbor,format=yuv420p,settb=1/1000000[clock]"),
        format!("[1:V:0]{},scale={width}:{height}:{scale}[low]", low.on_time(-begin)),
        format!("[2:V:0]{},{before}{SQUARE},{crop}scale={}:{}{after}[high]", high.on_time(asked.start - begin), across.size, down.size),
        "[clock][low]overlay=format=yuv420,format=yuv444p[both]".into(),
        format!("[both][high]overlay=x={left}:y={}:format=yuv444,setsar=1,format=yuv420p,{label}[out]", down.at),
    ].join(";");
    let given = Args::new("-i").arg(clock).args(low.input(None)).args(high.input(list)).opts("-filter_complex").arg(graph)
        .opts("-map [out] -frames:v").arg(parts.len().to_string());
    let encode = Encode { crf: 18, preset: Some("veryfast"), size: plan.size, fps: parts.len() as f64 / low.seconds, bits: Bits::About(plan.bits) };
    let mut cut = encode_film(given, &encode, 4, dir, ENCODE_LIMIT).map_err(|e| no_clear_reader(&e).unwrap_or(e))?;
    if cut.track.samples.len() != parts.len() {
        return Err(unread());
    }
    let ticks = |time: f64| js_round(time * TICKS) as i64;
    let ends = parts[1..].iter().map(|part| part.from).chain([low.seconds]);
    for ((sample, part), end) in cut.track.samples.iter_mut().zip(&parts).zip(ends) {
        sample.dur = (ticks(end) - ticks(part.from)).max(1);
    }
    Ok(cut)
}

// ---------------------------------------------------------------- the step

/// The sound of the lower video as it is, or the upper one or both written
/// again. The upper one is heard while it shows.
fn sound_of<'f>(dir: &TempDir, low: &'f Film, high: &'f Film, asked: &Request) -> Result<Option<Cut<'f>>> {
    let heard = matches!(&*asked.sound, "top" | "both") && high.clip.audio && high.late.is_some_and(|late| late < high.seconds);
    let whole = Part { from: 0.0, to: low.seconds };
    let mut sounds = Vec::new();
    if asked.sound != "top" && low.clip.audio {
        if let Some(kept) = kept_sound(&low.bytes, whole).filter(|_| !heard) {
            return Ok(Some(kept).filter(|kept| !kept.track.samples.is_empty()));
        }
        sounds.push(VideoSound { file: &low.file, starts: vec![0.0], seconds: low.seconds, late: low.late.unwrap_or(0.0) });
    }
    if heard {
        let passes = if asked.ending == Ending::Loop { ((low.seconds - asked.start) / high.seconds).ceil() as usize } else { 1 };
        let starts = (0..passes).map(|pass| asked.start + pass as f64 * high.seconds).collect();
        sounds.push(VideoSound { file: &high.file, starts, seconds: high.seconds, late: high.late.unwrap_or(0.0) });
    }
    if sounds.is_empty() {
        return Ok(None);
    }
    let mix = dir.write("mix", &mix_video_sounds(&sounds, low.seconds)?, "")?;
    encoded_sound(&mix, whole, 128_000.0, dir)
}

/// One video over another. `tell` hears how far it is.
pub(super) fn overlay(below: &str, top: &str, asked: &Request, tell: &dyn Fn(String)) -> Result<String> {
    let dir = TempDir::new()?;
    tell("reading the videos…".into());
    let (low, high) = (Film::open(&dir, "below", below)?, Film::open(&dir, "top", top)?);
    if low.seconds > LONGEST || high.seconds > LONGEST {
        return Err(media_failed(TOO_LONG));
    }
    if asked.start >= low.seconds - 0.01 {
        return Err(media_failed(TOO_LATE));
    }
    let sound = sound_of(&dir, &low, &high, asked)?;
    let pictures = lay_over(&dir, &low, &high, asked, tell)?;
    Ok(bytes_to_data_url(&one_file([Some(&pictures), sound.as_ref()].into_iter().flatten())?, Some(MP4)))
}

#[cfg(test)]
mod tests {
    use super::super::ffmpeg::{ffmpeg, missing, missing_encoder, read_output};
    use super::*;
    use crate::stop::{self, CancelToken, Stop};
    use serde_json::{json, Value};
    use std::cell::RefCell;

    fn asked(fields: Value) -> Request {
        Request::from_node(&Node { id: "x".into(), ty: "overlayvideo".into(), name: None, fields: fields.as_object().unwrap().clone(), unknown: false })
    }

    #[test]
    fn where_the_upper_video_goes() {
        let wide = (320, 180);
        for (fields, top, wanted) in [
            (json!({}), wide, "192x108 at 448,252"),
            (json!({ "place": "top left", "scale": "50" }), wide, "320x180 at 0,0"),
            (json!({ "place": "middle", "y": 0 }), wide, "192x108 at 224,0"),
            (json!({ "x": "0", "y": "12.5" }), wide, "192x108 at 0,32"),
            (json!({ "scale": 100, "place": "top" }), (90, 160), "640x1138 at 0,0"),
            (json!({ "fitInside": true }), wide, "192x108 at 448,252"),
            (
                json!({ "scale": 100, "fitInside": "1", "x": 50 }),
                (90, 160),
                "203x360 at 219,0",
            ),
            (
                json!({ "scale": 200, "fitInside": true }),
                wide,
                "640x360 at 0,0",
            ),
            (
                json!({ "scale": 200, "fitInside": "false" }),
                wide,
                "1280x720 at -640,-360",
            ),
            (json!({ "scale": 900, "x": 500, "y": -5 }), wide, "2560x1440 at -1920,0"),
            (json!({ "scale": 0.1, "place": "left" }), (4000, 10), "6x1 at 0,180"),
        ] {
            let Place { x, y, width, height } = asked(fields.clone()).place((640, 360), top);
            assert_eq!(format!("{width}x{height} at {x},{y}"), wanted, "{fields}");
        }
    }

    #[test]
    fn half_pixel_offsets_round_toward_the_right_and_bottom() {
        for (scale, percent, side, offset) in [(30, 70, 19.0, 32.0), (139, 14, 89.0, -3.0)] {
            let request = asked(json!({ "scale": scale, "x": percent, "y": percent }));
            let Place { x, y, width, height } = request.place((64, 64), (64, 64));
            assert_eq!((x, y, width, height), (offset, offset, side, side));
        }
    }

    #[test]
    fn which_moment_of_the_upper_video_shows() {
        let at = |ending: &str, times: &[f64]| -> Vec<_> { times.iter().map(|time| asked(json!({ "start": 1, "ending": ending })).moment(*time, 2.0)).collect() };
        assert_eq!(at("", &[0.9, 1.0, 2.5, 3.0, 9.0]), [None, Some(0.0), Some(1.5), Some(2.0), Some(2.0)]);
        assert_eq!(at("loop", &[2.5, 3.0, 5.5]), [Some(1.5), Some(0.0), Some(0.5)]);
        assert_eq!(at("leave", &[2.5, 3.0]), [Some(1.5), None]);
    }

    #[test]
    fn a_picture_for_each_one_below_and_more_when_the_upper_video_has_more_a_second() {
        let begins = |starts: &[f64], rate: f64| -> Vec<f64> { times(starts, 1.0, rate).iter().map(|(from, _)| (from * 1e4).round() / 1e4).collect() };
        assert_eq!(begins(&[0.0, 0.5], 2.0), [0.0, 0.5]);
        assert_eq!(begins(&[0.0, 0.5], 6.0), [0.0, 0.1667, 0.3333, 0.5, 0.6667, 0.8333]);
        assert_eq!(begins(&[0.00005, 0.25, 0.25, 0.99995], 1.0), [0.0, 0.25], "a moment from either end or twice is no picture of its own");
        assert_eq!(begins(&[0.4], 1.0), [0.0, 0.4], "the first one shows from the start");
    }

    fn clip(source: &str) -> String {
        let dir = TempDir::new().unwrap();
        let out = dir.path("clip.mp4");
        ffmpeg(Args::new("-f lavfi -i").arg(source).opts("-c:v mpeg4").arg(&out)).unwrap();
        bytes_to_data_url(&read_output(&out).unwrap(), Some(MP4))
    }

    fn can_encode() -> bool {
        missing("ffmpeg").is_none() && missing("ffprobe").is_none() && missing_encoder().unwrap().is_none()
    }

    #[test]
    fn the_same_file_in_every_run_with_no_name_of_a_program_in_it() {
        if !can_encode() { return; }
        let (below, top) = (clip("testsrc2=s=320x180:r=25:d=1"), clip("testsrc=s=160x90:r=30:d=0.4"));
        let said = RefCell::new(Vec::new());
        let run = || overlay(&below, &top, &asked(json!({ "ending": "loop", "scale": "60" })), &|text| said.borrow_mut().push(text)).unwrap();
        let first = run();
        assert!(first == run());
        assert_eq!(said.take()[..2], ["reading the videos…", "putting the videos together: 25 pictures of 320×180…"]);
        let bytes = data_url_bytes(&first).unwrap().0;
        for name in ["x264", "openh264", "lavc", "lavf"] {
            assert!(!bytes.windows(name.len()).any(|part| part.eq_ignore_ascii_case(name.as_bytes())), "{name}");
        }
    }

    #[test]
    fn a_film_that_claims_too_many_pictures_a_second_is_not_read() {
        if !can_encode() { return; }
        let dir = TempDir::new().unwrap();
        let out = dir.path("clip.avi");
        ffmpeg(Args::new("-f lavfi -i testsrc=s=64x48:r=25:d=1 -c:v mpeg4 -bf 2").arg(&out)).unwrap();
        let mut avi = read_output(&out).unwrap();
        let stream = avi.windows(4).position(|name| name == b"strh").unwrap() + 8;
        let mut lay = |rate: u32| {
            for at in [24, 32] { // the pictures a second, and how many there are
                avi[stream + at..stream + at + 4].copy_from_slice(&rate.to_le_bytes());
            }
            overlay(&clip("testsrc2=s=64x48:r=5:d=1"), &bytes_to_data_url(&avi, Some("video/x-msvideo")), &asked(json!({})), &|_| ())
        };
        assert!(lay(25).is_ok());
        assert_eq!(lay(4000).err().map(|error| error.message), Some(unread().message));
    }

    #[test]
    fn a_stop_ends_the_step_also_in_the_middle_of_its_work() {
        if !can_encode() { return; }
        let (below, top) = (clip("testsrc2=s=1280x720:r=30:d=8"), clip("testsrc=s=160x90:r=30:d=0.4"));
        let token = CancelToken::new();
        let _current = stop::enter(Stop::new(token.clone(), None));
        let stopped = overlay(&below, &top, &asked(json!({})), &|text| if text.starts_with("putting") {
            let token = token.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(50));
                token.cancel();
            });
        });
        assert_eq!(stopped.unwrap_err().code, Some(crate::ErrorCode::Cancelled));
    }
}
