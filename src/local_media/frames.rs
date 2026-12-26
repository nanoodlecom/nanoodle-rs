//! Taking still pictures out of a video.

use super::bad_setting;
use super::clip::{Clip, Pictures, SLACK, SQUARE};
use super::ffmpeg::{ffmpeg, ffprobe, fraction, is_final, read_output, Args, TempDir};
use super::media_failed;
use super::picture::{is_see_through, js_round};
use super::png::decode_png;
use crate::media::{bytes_to_data_url, media_bytes};
use crate::spec::MAX_FRAMES;
use crate::values::{is_blank, number, number_text, truthy, whole_number};
use crate::{ErrorCode, NanoodleError, Node, Result};
use serde_json::Value;
use std::path::Path;

const DEFAULT_GAP: f64 = 0.5;
/// Up to this many frames, jumping to each one is cheaper than reading the
/// whole clip.
const SEEK_FRAMES: usize = 2;
const TIME_EPSILON: f64 = 1e-9;
const MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;

/// What a step asks for, checked.
pub(super) struct Request {
    count: usize,
    gap: f64,
    from_end: bool,
    /// Set when the step names a range or a stride.
    range: Option<Range>,
}

#[derive(Clone, Copy)]
struct Range {
    start: f64,
    end: f64,
    stride: Option<usize>,
}

impl Request {
    pub(super) fn from_node(node: &Node) -> Result<Request> {
        let setting = |name: &str| node.fields.get(name).filter(|value| !is_blank(Some(value)));
        let seconds = |name: &str| setting(name).map(|value| {
            number(value).filter(|n| *n >= 0.0).ok_or_else(|| bad_setting(format!("{name} must be a non-negative time in seconds")))
        }).transpose();
        let (start, end) = (seconds("startSec")?, seconds("endSec")?);
        let stride = setting("stride").map(|value| {
            number(value).filter(|n| (1.0..=MAX_SAFE_INTEGER as f64).contains(n) && n.fract() == 0.0)
                .map(|n| n as usize).ok_or_else(|| bad_setting("stride must be a positive integer"))
        }).transpose()?;
        let range = (start.is_some() || end.is_some() || stride.is_some())
            .then(|| Range { start: start.unwrap_or(0.0), end: end.unwrap_or(f64::INFINITY), stride });
        if range.is_some_and(|range| range.end < range.start) {
            return Err(bad_setting("endSec must be at or after startSec"));
        }
        Ok(Request {
            count: whole_number(node.fields.get("frames"), 1).clamp(1, MAX_FRAMES) as usize,
            gap: node.fields.get("gap").and_then(number).unwrap_or(DEFAULT_GAP).max(0.0),
            from_end: truthy(node.fields.get("dir")).is_none_or(|dir| dir == "end"),
            range,
        })
    }

    /// Frame numbers for a range: real times decide, whatever the rate.
    fn in_range(&self, clip: &Timestamps, range: Range) -> Result<Vec<usize>> {
        let mut inside: Vec<(usize, f64)> = (0..clip.ticks.len()).map(|index| (index, clip.time(index)))
            .filter(|(_, time)| time + TIME_EPSILON >= range.start && *time <= range.end + TIME_EPSILON).collect();
        if inside.is_empty() {
            return Err(no_frames());
        }
        if self.from_end {
            inside.reverse();
        }
        if let Some(stride) = range.stride {
            return Ok(inside.into_iter().step_by(stride).take(self.count).map(|(index, _)| index).collect());
        }
        let mut last: Option<f64> = None;
        Ok(inside.into_iter().filter(|(_, time)| {
            let far = last.is_none_or(|last| (time - last).abs() + TIME_EPSILON >= self.gap);
            if far {
                last = Some(*time);
            }
            far
        }).take(self.count).map(|(index, _)| index).collect())
    }

    /// Frame numbers for a range of a WebM: the picture on screen at each
    /// time. A browser gets no list of the pictures in such a file, so the
    /// page cannot count them, and this step gives the same ones.
    fn on_screen(&self, file: &Path, clip: &Timestamps, range: Range) -> Result<Vec<usize>> {
        let pictures = Pictures::read(file)?;
        let length = Clip::probe(file)?.duration.or(pictures.end).filter(|length| *length > 0.0)
            .ok_or_else(|| media_failed("video has no readable duration"))?;
        let last = (length - 0.001).min(range.end); // inside the last picture
        if range.start > last {
            return Err(no_frames());
        }
        let starts: Vec<f64> = clip.ticks.iter().map(|ticks| *ticks as f64 * clip.tick.0 / clip.tick.1 - pictures.start - SLACK).collect();
        let times = (0..self.count).map(|i| if self.from_end { last - i as f64 * self.gap } else { range.start + i as f64 * self.gap });
        Ok(times.take_while(|time| (range.start - TIME_EPSILON..=last + TIME_EPSILON).contains(time))
            .map(|time| starts.partition_point(|start| *start <= time).saturating_sub(1)).collect())
    }
}

fn no_frames() -> NanoodleError {
    media_failed("No video frames in the requested range")
}

fn is_webm(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3])
}

/// The timestamp of every picture in display order.
struct Timestamps {
    ticks: Vec<i64>,
    /// Seconds in one tick, as a fraction.
    tick: (f64, f64),
}

impl Timestamps {
    fn read(file: &Path) -> Result<Timestamps> {
        let no_timestamps = || media_failed("video has no readable frame timestamps");
        let found = ffprobe("-select_streams V:0 -show_frames -show_entries stream=time_base:frame=best_effort_timestamp", file)?;
        let tick = fraction(&found["streams"][0]["time_base"]).ok_or_else(no_timestamps)?;
        let stamp = |frame: &Value| frame["best_effort_timestamp"].as_i64().filter(|ticks| ticks.abs() <= MAX_SAFE_INTEGER);
        let frames = found["frames"].as_array().filter(|frames| frames.first().and_then(stamp).is_some()).ok_or_else(no_timestamps)?;
        let ticks = frames.iter().map(stamp).collect::<Option<Vec<_>>>().filter(|ticks| ticks.is_sorted())
            .ok_or_else(|| media_failed("video frame timestamps are missing or out of order"))?;
        Ok(Timestamps { ticks, tick })
    }

    /// Seconds since the first picture.
    fn time(&self, index: usize) -> f64 {
        (self.ticks[index] - self.ticks[0]) as f64 * self.tick.0 / self.tick.1
    }

    /// The number of the first picture at or after a time, or of the last one.
    fn at(&self, time: f64) -> usize {
        let wanted = js_round(time / (self.tick.0 / self.tick.1)) as i64;
        self.ticks.partition_point(|ticks| *ticks < wanted).min(self.ticks.len() - 1)
    }
}

/// Where to jump to for a request without a range, in port order, and the
/// time at which the file starts. Going forward ffmpeg takes the first
/// picture at or after each time. Going back it is the picture that is on
/// screen at that time.
fn seek_times(file: &Path, want: &Request) -> Result<(Vec<f64>, f64)> {
    let Pictures { start, times: mut starts, .. } = Pictures::read(file)?;
    starts.iter_mut().for_each(|time| *time -= SLACK);
    let last = starts.last().map_or_else(|| last_by_length(file), |last| Ok(*last))?;
    let times = (0..want.count).map(|index| {
        let away = index as f64 * want.gap;
        let time = if want.from_end {
            let shown = starts.partition_point(|time| *time <= last - away + SLACK);
            starts.get(shown.saturating_sub(1)).copied().unwrap_or(last - away)
        } else {
            away.min(last)
        };
        time.max(0.0)
    }).collect();
    Ok((times, start))
}

/// Just before the last picture, for a file that gives no times: a full
/// picture before the end, and a little more.
fn last_by_length(file: &Path) -> Result<f64> {
    let clip = Clip::probe(file)?;
    clip.duration.map(|duration| duration - 1.5 * clip.frame).ok_or_else(|| media_failed("video has no readable duration"))
}

/// Characters that pictures with see-through parts can take together.
const MOST_CLEAR: usize = 64 * 1024 * 1024;
const AS_JPEG: &str = "-pix_fmt yuvj420p -q:v 2";

/// Jump to one time and take the picture there. None when nothing is left
/// to show.
fn grab(file: &Path, dir: &TempDir, time: f64) -> Result<Option<String>> {
    let out = dir.path("grab.jpg");
    // ffmpeg 8 needs an explicit JPEG format when a late seek has no picture
    // to take one from.
    let grab = |time: f64| ffmpeg(Args::new("-ss").arg(number_text(time)).opts("-i").arg(file)
        .opts("-map 0:V:0 -vf").arg(SQUARE).opts("-frames:v 1").opts(AS_JPEG).arg(&out));
    match grab(time) {
        // The last pictures of a damaged file cannot be decoded: step back once.
        Err(e) if !is_final(&e) && time > 0.0 => grab((time - 0.5).max(0.0)),
        done => done,
    }?;
    if !out.metadata().is_ok_and(|found| found.len() > 0) {
        return Ok(None);
    }
    let picture = read_output(&out)?;
    // The next picture must not be mistaken for this one.
    let _ = std::fs::remove_file(&out);
    Ok(Some(jpeg(&picture)))
}

fn jpeg(bytes: &[u8]) -> String {
    bytes_to_data_url(bytes, Some("image/jpeg"))
}

/// Take pictures by their number in one pass over the clip. A number may
/// come up more than once. With see-through parts each picture may take a
/// `share` of the room.
fn take(file: &Path, clip: &Clip, dir: &TempDir, numbers: &[usize], share: usize) -> Result<Vec<String>> {
    let mut wanted = numbers.to_vec();
    wanted.sort_unstable();
    wanted.dedup();
    let select = wanted.iter().map(|n| format!("eq(n,{n})")).collect::<Vec<_>>().join("+");
    let reader = clip.reader.map_or_else(|| Args::new(""), |reader| Args::new("-c:v").arg(reader));
    let save = |name: &str, square: &str, options: &str| ffmpeg(reader.clone().opts("-i").arg(file).opts("-map 0:V:0 -vf")
        .arg(format!("select='{select}',{square}")).opts("-fps_mode passthrough -frames:v").arg(wanted.len().to_string())
        .opts(options).opts("-start_number 0").arg(dir.path(name)));
    let pictures = if clip.clear {
        // A PNG holds red, green and blue, and ffmpeg would count every
        // unnamed matrix as that of a small clip.
        let square = match &clip.colors.matrix {
            Some(_) => SQUARE.to_owned(),
            None => SQUARE.replace(",setsar", &format!(":in_color_matrix={},setsar", clip.colors.usual)),
        };
        save("frame-%d.png", &square, "-pix_fmt rgba").map_err(|e| match clip.reader {
            Some(reader) if e.message.to_lowercase().contains("unknown decoder") => NanoodleError::with_code(ErrorCode::MissingTool, format!(
                "this ffmpeg cannot read the see-through parts of the clip. Install an ffmpeg build with {reader}."
            )),
            _ => e,
        })?;
        clear_stills(dir, wanted.len(), share)?
    } else {
        save("frame-%d.jpg", SQUARE, AS_JPEG)?;
        (0..wanted.len()).map(|index| Ok(jpeg(&read_output(&dir.path(&format!("frame-{index}.jpg")))?))).collect::<Result<_>>()?
    };
    Ok(numbers.iter().map(|n| pictures[wanted.binary_search(n).expect("a wanted number")].clone()).collect())
}

/// The PNG files of a clip that can have see-through parts. A JPEG would paint
/// those parts, so only a picture without any becomes one. One that takes more
/// than its `share` of the room becomes a WebP.
fn clear_stills(dir: &TempDir, count: usize, share: usize) -> Result<Vec<String>> {
    let (mut pictures, mut size, mut is_clear) = (Vec::<String>::with_capacity(count), 0, false);
    for index in 0..count {
        let file = dir.path(&format!("frame-{index}.png"));
        let bytes = read_output(&file)?;
        let save = |kind: &str, options: &str| {
            let out = dir.path(&format!("frame-{index}.{kind}"));
            ffmpeg(Args::new("-i").arg(&file).opts(options).arg(&out))?;
            Ok(bytes_to_data_url(&read_output(&out)?, Some(&format!("image/{kind}"))))
        };
        let picture = if !is_see_through(&decode_png(&bytes)?) {
            save("jpeg", AS_JPEG)?
        } else {
            is_clear = true;
            let png = bytes_to_data_url(&bytes, Some("image/png"));
            if png.len() <= share {
                png
            } else {
                match save("webp", "-c:v libwebp -quality 90") {
                    Err(e) if is_final(&e) => return Err(e),
                    // Not every ffmpeg writes WebP.
                    made => made.unwrap_or(png),
                }
            }
        };
        size += picture.len();
        if size > MOST_CLEAR && is_clear {
            return Err(media_failed("These frames are larger than 64 MB together. Take fewer frames or use a smaller video."));
        }
        pictures.push(picture);
    }
    Ok(pictures)
}

/// The pictures a step asks for, in port order. They are JPEG, but not where a
/// picture has see-through parts.
pub(super) fn extract(url: &str, want: &Request) -> Result<Vec<String>> {
    let dir = TempDir::new()?;
    let bytes = media_bytes(url)?;
    let file = dir.write("video", &bytes, url)?;
    let source = Clip::probe(&file)?;
    let share = MOST_CLEAR / want.count;
    if let Some(range) = want.range {
        let clip = Timestamps::read(&file)?;
        let by_time = is_webm(&bytes) && range.stride.is_none() && (want.gap > 0.0 || want.count == 1);
        let numbers = if by_time { want.on_screen(&file, &clip, range) } else { want.in_range(&clip, range) }?;
        return take(&file, &source, &dir, &numbers, share);
    }
    let (times, start) = seek_times(&file, want)?;
    let mut pictures = Vec::with_capacity(times.len());
    if times.len() <= SEEK_FRAMES && !source.clear {
        for time in &times {
            let Some(picture) = grab(&file, &dir, *time)? else { break };
            pictures.push(picture);
        }
    }
    let left = &times[pictures.len()..];
    if !left.is_empty() {
        let clip = Timestamps::read(&file)?;
        let numbers: Vec<usize> = left.iter().map(|time| clip.at(start + time)).collect();
        pictures.extend(take(&file, &source, &dir, &numbers, share)?);
    }
    Ok(pictures)
}
