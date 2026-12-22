//! Joining videos at the first clip's display size.

use super::ffmpeg::{ffmpeg, ffprobe, fraction, h264_args, positive, read_output, Args, Encode, TempDir};
use super::media_failed;
use super::mp4::join_mp4;
use crate::media::{bytes_to_data_url, url_bytes};
use crate::values::number_text;
use crate::Result;
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(super) const MP4: &str = "video/mp4";
pub(super) const AAC: &str = "-c:a aac -b:a 128k";

/// What ffprobe says about a clip.
pub(super) struct Clip {
    /// As shown, with a phone's rotation applied.
    pub(super) size: (u32, u32),
    duration: Option<f64>,
    /// Seconds one picture lasts, on average.
    pub(super) frame: f64,
    audio: bool,
}

impl Clip {
    pub(super) fn probe(file: &Path) -> Result<Clip> {
        let found = ffprobe(concat!(
            "-show_entries stream=codec_type,width,height,duration,avg_frame_rate:",
            "stream_disposition=attached_pic:stream_side_data=rotation:format=duration"
        ), file)?;
        let streams = found["streams"].as_array().map_or(&[][..], Vec::as_slice);
        let video = streams.iter().find(|stream| stream["codec_type"] == "video" && stream["disposition"]["attached_pic"] != 1);
        let side = |key: &str| video?[key].as_u64().and_then(|side| u32::try_from(side).ok()).filter(|side| (1..u32::MAX).contains(side));
        let (Some(video), Some(width), Some(height)) = (video, side("width"), side("height")) else {
            return Err(media_failed("clip has no video track"));
        };
        let turned = video["side_data_list"].as_array().into_iter().flatten()
            .any(|data| data["rotation"].as_f64().is_some_and(|degrees| degrees.abs() % 180.0 == 90.0));
        Ok(Clip {
            size: if turned { (height, width) } else { (width, height) },
            duration: positive(&video["duration"]).or_else(|| positive(&found["format"]["duration"])),
            frame: fraction(&video["avg_frame_rate"]).map_or(1.0 / 30.0, |(n, d)| d / n),
            audio: streams.iter().any(|stream| stream["codec_type"] == Value::from("audio")),
        })
    }
}

/// Join clips in order. Matching MP4s are copied when every picture stays.
/// Leaving out a seam means decoding the next keyframe before dropping it,
/// so ffmpeg makes that edit.
pub(super) fn join(urls: &[&str], drop_seams: bool) -> Result<String> {
    let mut kept = Vec::new();
    if !drop_seams {
        for url in urls {
            kept.push(url_bytes(url)?);
        }
        if let Some(joined) = join_mp4(&kept) {
            return Ok(bytes_to_data_url(&joined, Some(MP4)));
        }
    }
    let dir = TempDir::new()?;
    let mut kept = kept.into_iter();
    // One clip in memory at a time, and each is fetched once.
    let files = urls.iter().enumerate().map(|(index, url)| {
        let bytes = kept.next().map_or_else(|| url_bytes(url), Ok)?;
        dir.write(&format!("clip{}", index + 1), &bytes, url)
    }).collect::<Result<Vec<_>>>()?;
    encode(&files, drop_seams, &dir)
}

/// The concat demuxer can succeed with cut-off sound when sample rates
/// differ. Decode each input on its own clock, then join pictures of one
/// size and plain samples.
fn encode(files: &[PathBuf], drop_seams: bool, dir: &TempDir) -> Result<String> {
    let mut args = Args::new("-filter_complex_threads 1");
    let mut clips = Vec::with_capacity(files.len());
    for file in files {
        clips.push(Clip::probe(file)?);
        args = args.opts("-threads 2 -i").arg(file);
    }
    let (first, last) = (&clips[0], &clips[clips.len() - 1]);
    let (w, h) = (first.size.0.next_multiple_of(2), first.size.1.next_multiple_of(2));
    let audio = clips.iter().any(|clip| clip.audio);
    let mut filters = Vec::new();
    let mut parts = String::new();
    for (i, clip) in clips.iter().enumerate() {
        let skip = drop_seams && i > 0 && clip.duration.is_some_and(|duration| duration > clip.frame);
        let trim = if skip { "trim=start_frame=1," } else { "" };
        filters.push(format!(
            "[{i}:V:0]{trim}setpts=PTS-STARTPTS,scale={w}:{h}:force_original_aspect_ratio=decrease:\
             force_divisible_by=2,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,format=yuv420p[v{i}]"
        ));
        parts.push_str(&format!("[v{i}]"));
        if audio {
            // A silent clip still occupies its place on the timeline.
            let duration = clip.duration.ok_or_else(|| media_failed("clip has no readable duration"))?;
            let length = duration - if skip { clip.frame } else { 0.0 };
            let source = if clip.audio {
                let trim = if skip { format!("atrim=start={:.6},", clip.frame) } else { String::new() };
                format!("[{i}:a:0]{trim}asetpts=PTS-STARTPTS,aresample=48000,aformat=channel_layouts=stereo,apad")
            } else {
                "anullsrc=r=48000:cl=stereo".into()
            };
            filters.push(format!("{source},atrim=duration={length:.6}[a{i}]"));
            parts.push_str(&format!("[a{i}]"));
        }
    }
    let outputs = if audio { "1[v][a]" } else { "0[v]" };
    filters.push(format!("{parts}concat=n={}:v=1:a={outputs}", clips.len()));
    args = args.opts("-filter_complex").arg(filters.join(";")).opts("-map [v]");
    // setpts drops the length of each picture. With one rate for all clips
    // ffmpeg can fill it in; otherwise the last picture would get none and be
    // lost, so give it its own.
    args = if (1.0 / 240.0..=1.0).contains(&first.frame) && clips.iter().all(|clip| clip.frame == first.frame) {
        args.opts("-r").arg(number_text(first.frame.recip()))
    } else {
        args.opts("-fps_mode vfr -bsf:v").arg(format!("setts=duration=if(eq(NEXT_PTS\\,NOPTS)\\,{}/TB\\,NEXT_PTS-PTS)", last.frame))
    };
    args = args.args(h264_args(&Encode { crf: 18, preset: Some("ultrafast"), size: (w, h), fps: first.frame.recip() })?).opts("-threads 4");
    if audio {
        args = args.opts("-map [a]").opts(AAC);
    }
    let out = dir.path("out.mp4");
    ffmpeg(args.opts("-movflags +faststart").arg(&out))?;
    Ok(bytes_to_data_url(&read_output(&out)?, Some(MP4)))
}
