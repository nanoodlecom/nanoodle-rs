//! Taking still pictures out of a video.

use super::bad_setting;
use super::ffmpeg::{ffmpeg, ffprobe, fraction, is_final, positive, read_output, Args, TempDir};
use super::media_failed;
use crate::media::{bytes_to_data_url, url_bytes};
use crate::spec::MAX_FRAMES;
use crate::values::{is_blank, number, number_text, whole_number};
use crate::{Node, Result};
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

const WHOLE_CLIP: Range = Range { start: 0.0, end: f64::INFINITY, stride: None };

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
            from_end: node.field_str("dir").is_none_or(|dir| dir.is_empty() || dir == "end"),
            range,
        })
    }

    /// Frame numbers for a range: real times decide, whatever the rate.
    fn in_range(&self, clip: &Clip, range: Range) -> Result<Vec<usize>> {
        let mut inside: Vec<(usize, f64)> = (0..clip.ticks.len()).map(|index| (index, clip.time(index)))
            .filter(|(_, time)| time + TIME_EPSILON >= range.start && *time <= range.end + TIME_EPSILON).collect();
        if inside.is_empty() {
            return Err(media_failed("no video frames in the requested time range"));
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

    /// Frame numbers for `count` times past which there is no picture: some
    /// files only state the length of their sound. Counting back, go on from
    /// the real last picture; forward, repeat it.
    fn from_tail(&self, clip: &Clip, count: usize) -> Result<Vec<usize>> {
        let mut picked = if self.from_end && self.gap > 0.0 { self.in_range(clip, WHOLE_CLIP)? } else { vec![clip.ticks.len() - 1] };
        let last = *picked.last().expect("a clip has a picture");
        picked.resize(count, last);
        Ok(picked)
    }
}

/// The timestamp of every picture in display order.
struct Clip {
    ticks: Vec<i64>,
    /// Seconds in one tick, as a fraction.
    tick: (f64, f64),
}

impl Clip {
    fn read(file: &Path) -> Result<Clip> {
        let no_timestamps = || media_failed("video has no readable frame timestamps");
        let found = ffprobe("-select_streams V:0 -show_frames -show_entries stream=time_base:frame=best_effort_timestamp", file)?;
        let tick = fraction(&found["streams"][0]["time_base"]).ok_or_else(no_timestamps)?;
        let stamp = |frame: &Value| frame["best_effort_timestamp"].as_i64().filter(|ticks| ticks.abs() <= MAX_SAFE_INTEGER);
        let frames = found["frames"].as_array().filter(|frames| frames.first().and_then(stamp).is_some()).ok_or_else(no_timestamps)?;
        let ticks = frames.iter().map(stamp).collect::<Option<Vec<_>>>().filter(|ticks| ticks.is_sorted())
            .ok_or_else(|| media_failed("video frame timestamps are missing or out of order"))?;
        Ok(Clip { ticks, tick })
    }

    /// Seconds since the first picture.
    fn time(&self, index: usize) -> f64 {
        (self.ticks[index] - self.ticks[0]) as f64 * self.tick.0 / self.tick.1
    }

    /// The picture that ffmpeg shows first after "-ss time": the first one
    /// at or after it.
    fn at(&self, time: f64) -> Option<usize> {
        let wanted = (time * self.tick.1 / self.tick.0).round() as i64;
        Some(self.ticks.partition_point(|ticks| *ticks < wanted)).filter(|index| *index < self.ticks.len())
    }
}

/// The times a request without a range asks for, in port order, and the
/// time at which the file starts.
fn seek_times(file: &Path, want: &Request) -> Result<(Vec<f64>, f64)> {
    let found = ffprobe("-select_streams V:0 -show_entries stream=duration,avg_frame_rate:format=duration,start_time", file)?;
    let stream = &found["streams"][0];
    // The container's duration includes the sound, which often outlasts the
    // last picture. Nothing is left to decode near that end.
    let duration = [&stream["duration"], &found["format"]["duration"]].into_iter().filter_map(positive).reduce(f64::min)
        .ok_or_else(|| media_failed("video has no readable duration"))?;
    // The last picture starts a full frame before the end, so step back by
    // more than one: 1.5 at the stated rate, 0.1 s when there is none.
    let last = (duration - fraction(&stream["avg_frame_rate"]).map_or(0.1, |(n, d)| 1.5 * d / n)).max(0.0);
    let times = (0..want.count).map(|index| {
        let away = index as f64 * want.gap;
        (if want.from_end { last - away } else { away }).clamp(0.0, last)
    }).collect();
    Ok((times, number(&found["format"]["start_time"]).unwrap_or(0.0)))
}

/// Jump to one time and take the picture there. None when nothing is left
/// to show.
fn grab(file: &Path, dir: &TempDir, time: f64) -> Result<Option<String>> {
    let out = dir.path("grab.jpg");
    // ffmpeg 8 needs an explicit JPEG format when a late seek has no picture
    // to take one from.
    let grab = |time: f64| ffmpeg(Args::new("-ss").arg(number_text(time)).opts("-i").arg(file)
        .opts("-map 0:V:0 -frames:v 1 -pix_fmt yuvj420p -q:v 2").arg(&out));
    match grab(time) {
        // Stated durations can overshoot the last picture: step back once.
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
/// come up more than once.
fn take(file: &Path, dir: &TempDir, numbers: &[usize]) -> Result<Vec<String>> {
    let mut wanted = numbers.to_vec();
    wanted.sort_unstable();
    wanted.dedup();
    let select = wanted.iter().map(|n| format!("eq(n,{n})")).collect::<Vec<_>>().join("+");
    ffmpeg(Args::new("-i").arg(file).opts("-map 0:V:0 -vf").arg(format!("select='{select}'"))
        .opts("-fps_mode passthrough -frames:v").arg(wanted.len().to_string())
        .opts("-pix_fmt yuvj420p -q:v 2 -start_number 0").arg(dir.path("frame-%d.jpg")))?;
    let pictures = (0..wanted.len()).map(|index| Ok(jpeg(&read_output(&dir.path(&format!("frame-{index}.jpg")))?)))
        .collect::<Result<Vec<_>>>()?;
    Ok(numbers.iter().map(|n| pictures[wanted.binary_search(n).expect("a wanted number")].clone()).collect())
}

/// The pictures a step asks for, as JPEG, in port order.
pub(super) fn extract(url: &str, want: &Request) -> Result<Vec<String>> {
    let dir = TempDir::new()?;
    let file = dir.write("video", &url_bytes(url)?, url)?;
    if let Some(range) = want.range {
        let clip = Clip::read(&file)?;
        return take(&file, &dir, &want.in_range(&clip, range)?);
    }
    // Without a range the clip's stated length decides the times, as the
    // app does it.
    let (times, start) = seek_times(&file, want)?;
    let mut pictures = Vec::with_capacity(times.len());
    if times.len() <= SEEK_FRAMES {
        for time in &times {
            let Some(picture) = grab(&file, &dir, *time)? else { break };
            pictures.push(picture);
        }
    }
    let left = &times[pictures.len()..];
    if !left.is_empty() {
        let clip = Clip::read(&file)?;
        let mut numbers: Vec<usize> = left.iter().map_while(|time| clip.at(start + time)).collect();
        numbers.extend(want.from_tail(&clip, left.len() - numbers.len())?);
        pictures.extend(take(&file, &dir, &numbers)?);
    }
    Ok(pictures)
}
