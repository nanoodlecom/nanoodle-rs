//! Join two clips on a 30 fps clock. A frame is exactly 1,600 audio samples at 48 kHz.

use super::clip::{Clip, SQUARE};
use super::combine::{Part, AAC, MP4};
use super::ffmpeg::{ffmpeg_within, h264_args, read_output, Args, Bits, Encode, TempDir};
use super::trim_video::{Plan, LONGEST};
use super::{bad_setting, field_number, media_failed};
use crate::media::{bytes_to_data_url, media_bytes};
use crate::{Node, Result};
use std::time::Duration;

/// Only the five known names may enter the filter graph.
pub(super) fn effect(node: &Node) -> Result<&'static str> {
    Ok(match node.fields.get("effect").and_then(|v| v.as_str()) {
        None if node.fields.get("effect").is_none_or(|v| v.is_null()) => "fade",
        Some("" | "crossfade") => "fade",
        Some("wipeleft") => "wipeleft",
        Some("wiperight") => "wiperight",
        Some("wipeup") => "wipeup",
        Some("wipedown") => "wipedown",
        _ => return Err(bad_setting("Choose Crossfade or a wipe direction.")),
    })
}

pub(super) fn overlap(node: &Node) -> Result<f64> {
    if node
        .fields
        .get("duration")
        .is_none_or(|v| v.is_null() || v == "")
    {
        return Ok(1.0);
    }
    field_number(node, "duration")
        .filter(|duration| (0.1..=10.0).contains(duration))
        .ok_or_else(|| bad_setting("duration must be between 0.1 and 10"))
}

/// Both tracks must have a common time base and pixel shape. A silent clip
/// still takes up its place in the soundtrack.
fn filters(
    clips: &[Clip],
    (w, h): (u32, u32),
    frames: &[u32],
    overlap: u32,
    effect: &str,
    audio: bool,
) -> String {
    let mut graph = Vec::new();
    for (i, c) in clips.iter().enumerate() {
        let count = frames[i];
        let offset = c.sound_begins.unwrap_or(c.begins) - c.begins;
        let hold = ((-offset * 30.0).round() as u32).min(count);
        graph.push(format!(
            "[{i}:V:0]setpts=PTS-STARTPTS,{SQUARE},scale={w}:{h}:force_original_aspect_ratio=decrease:force_divisible_by=2,\
             pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,format=yuv444p,fps=30,tpad=start_mode=clone:start={hold}:stop_mode=clone:stop=-1,trim=end_frame={count}[v{i}]"
        ));
        if audio {
            let samples = count * 1600;
            let src = if c.audio {
                let wait = ((offset * 48000.0).round() as u32).min(samples);
                let stereo = if c.mono {
                    "pan=stereo|c0=c0|c1=c0"
                } else {
                    "aformat=channel_layouts=stereo"
                };
                format!(
                    "[{i}:a:0]asetpts=PTS-STARTPTS,aresample=48000,{stereo},adelay={wait}S:all=1,apad"
                )
            } else {
                "anullsrc=r=48000:cl=stereo".into()
            };
            graph.push(format!("{src},atrim=end_sample={samples}[a{i}]"));
        }
    }
    let (length, start) = (
        f64::from(overlap) / 30.0,
        f64::from(frames[0] - overlap) / 30.0,
    );
    graph.push(format!(
        "[v0][v1]xfade=transition={effect}:duration={length:.6}:offset={start:.6},format=yuv420p[v]"
    ));
    if audio {
        graph.push(format!("[a0][a1]acrossfade=ns={}[a]", overlap * 1600));
    }
    graph.join(";")
}

pub(super) fn transition(node: &Node, urls: [&str; 2], tell: &dyn Fn(String)) -> Result<String> {
    let effect = effect(node)?;
    let duration = overlap(node)?;
    let dir = TempDir::new()?;
    let mut inputs = Args::new("-filter_complex_threads 1");
    let (mut clips, mut frames) = (Vec::new(), [0; 2]);
    for (index, url) in urls.into_iter().enumerate() {
        tell(format!("reading clip {}/2…", index + 1));
        let file = dir.write(&format!("clip{index}"), &media_bytes(url)?, url)?;
        let clip = Part::measure(&file)?.clip;
        let mut seconds = clip.duration.unwrap_or(0.0);
        if clip.audio {
            seconds = seconds.max(clip.presentation.unwrap_or(0.0));
        }
        if seconds > LONGEST {
            return Err(media_failed(
                "Each video can be 10 minutes long at most. Shorten it with a Trim video step.",
            ));
        }
        frames[index] = (seconds * 30.0).round() as u32;
        if frames[index] < 2 {
            return Err(media_failed("Use two clips at least two frames long."));
        }
        clips.push(clip);
        inputs = inputs.opts("-threads 2 -i").arg(file);
    }
    let overlap = ((duration * 30.0).round() as u32).min(frames[0].min(frames[1]) - 1);
    let size = Plan::sized(clips[0].size, 30.0, 1920.0).size;
    let audio = clips.iter().any(|c| c.audio);
    let encoder = h264_args(&Encode {
        crf: 18,
        preset: Some("veryfast"),
        size,
        fps: 30.0,
        bits: Bits::Free,
    })?;
    let graph = filters(&clips, size, &frames, overlap, effect, audio);
    let args = inputs
        .opts("-filter_complex")
        .arg(graph)
        .opts("-map [v]")
        .args(encoder)
        .opts("-threads 4");
    let args = if audio {
        args.opts("-map [a]").opts(AAC)
    } else {
        args
    };
    let out = dir.path("out.mp4");
    tell("joining the clips…".into());
    ffmpeg_within(
        args.opts("-movflags +faststart").arg(&out),
        Duration::from_secs(3600),
    )?;
    Ok(bytes_to_data_url(&read_output(&out)?, Some(MP4)))
}
