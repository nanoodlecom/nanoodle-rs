//! Replacing the sound of a video.

use super::combine::{Clip, AAC, MP4};
use super::ffmpeg::{ffmpeg, ffprobe, h264_args, is_final, positive, read_output, Args, Encode, TempDir};
use super::media_failed;
use crate::media::{bytes_to_data_url, url_bytes};
use crate::values::number_text;
use crate::{ErrorCode, Result};
use serde_json::Value;
use std::path::Path;

/// H.264 with 4:2:0 colour needs even sides.
pub(super) const EVEN: &str = "pad=ceil(iw/2)*2:ceil(ih/2)*2";

/// How long the picture lasts, whatever the sound does and without cover
/// images. Matroska written to a pipe does not say, so ask when its last
/// picture ends. Decoding it all is the last resort: before ffmpeg 7 its
/// clock stops where the last picture begins.
fn picture_seconds(file: &Path) -> Result<f64> {
    match ffprobe("-select_streams V:0 -show_entries stream=duration", file) {
        Ok(found) => {
            if let Some(seconds) = positive(&found["streams"][0]["duration"]) {
                return Ok(seconds);
            }
            if let Some(seconds) = last_picture_end(file)? {
                return Ok(seconds);
            }
        }
        Err(e) if is_final(&e) && e.code != Some(ErrorCode::MissingTool) => return Err(e),
        Err(_) => {}
    }
    let report = ffmpeg(Args::new("-i").arg(file).opts("-map 0:V:0 -fps_mode passthrough -f null - -progress pipe:1"))?;
    report.lines().rev().find_map(|line| line.strip_prefix("out_time_us=")?.parse::<u64>().ok()).filter(|&time| time > 0)
        .map(|time| time as f64 / 1e6)
        .ok_or_else(|| media_failed("video has no readable duration"))
}

/// When the last picture ends, from the start of the file. None when its
/// pictures have no times.
fn last_picture_end(file: &Path) -> Result<Option<f64>> {
    let found = match ffprobe("-select_streams V:0 -show_entries packet=pts_time,duration_time:format=start_time", file) {
        Err(e) if !is_final(&e) => return Ok(None),
        found => found?,
    };
    let time = |value: &Value| crate::values::number(value);
    let packets = found["packets"].as_array().map(Vec::as_slice).unwrap_or_default();
    // They come in decoding order.
    let mut times: Vec<(f64, Option<f64>)> = packets.iter()
        .filter_map(|packet| Some((time(&packet["pts_time"])?, time(&packet["duration_time"])))).collect();
    times.sort_by(|a, b| a.0.total_cmp(&b.0));
    let Some(&(last, length)) = times.last() else { return Ok(None) };
    let before = times.iter().rev().map(|(at, _)| *at).find(|at| *at < last);
    let length = length.filter(|length| *length > 0.0).or_else(|| Some(last - before?));
    let start = time(&found["format"]["start_time"]).unwrap_or(0.0);
    Ok(length.map(|length| last + length - start).filter(|end| *end > 0.0))
}

/// Keep every picture. Past the end of the new sound, repeat it or play
/// silence.
pub(super) fn replace(video_url: &str, audio_url: &str, repeat: bool) -> Result<String> {
    let dir = TempDir::new()?;
    let video = dir.write("video", &url_bytes(video_url)?, video_url)?;
    let audio = dir.write("audio", &url_bytes(audio_url)?, audio_url)?;
    let out = dir.path("out.mp4");
    let seconds = number_text(picture_seconds(&video)?);
    // A repeated MP3 can bring its encoder delay on every pass. Count
    // decoded samples instead, so that the new clock has no holes.
    let clock = format!("asettb=1/sr,asetpts=N{}", if repeat { String::new() } else { format!(",apad=whole_dur={seconds}") });
    let mux = |picture: Args| {
        let args = Args::new("-i").arg(&video).opts(if repeat { "-stream_loop -1 -i" } else { "-i" }).arg(&audio)
            .opts("-map 0:V:0 -map 1:a:0").args(picture).opts("-af").arg(&clock).opts(AAC);
        ffmpeg(args.opts("-t").arg(&seconds).opts("-movflags +faststart").arg(&out))
    };
    match mux(Args::new("-c:v copy")) {
        Err(e) if is_final(&e) => return Err(e),
        Err(e) if e.message.contains("matches no streams") => return Err(media_failed("the audio input has no sound in it")),
        Err(_) => {
            // MP4 cannot hold this picture format, so encode it.
            let clip = Clip::probe(&video)?;
            let encoder = h264_args(&Encode { crf: 18, preset: Some("ultrafast"), size: clip.size, fps: clip.frame.recip() })?;
            mux(Args::new("-vf").arg(format!("{EVEN},format=yuv420p")).args(encoder))?;
        }
        Ok(_) => {}
    }
    Ok(bytes_to_data_url(&read_output(&out)?, Some(MP4)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    #[test]
    fn a_streamed_clip_keeps_its_last_picture() {
        // Written to a pipe, so that the file does not say how long it is.
        let made = Command::new("ffmpeg").args("-v error -f lavfi -i testsrc2=s=64x48:r=2:d=3 -c:v libvpx -f webm pipe:1".split(' '))
            .stdin(Stdio::null()).output();
        let Some(clip) = made.ok().filter(|made| made.status.success()) else {
            eprintln!("skipped: ffmpeg with VP8 is not installed");
            return;
        };
        let dir = TempDir::new().unwrap();
        let file = dir.write("clip", &clip.stdout, "clip.webm").unwrap();
        // ffmpeg 7 also gets this right the long way.
        for seconds in [picture_seconds(&file).unwrap(), last_picture_end(&file).unwrap().unwrap()] {
            assert!((seconds - 3.0).abs() < 0.02, "{seconds}");
        }
    }
}
