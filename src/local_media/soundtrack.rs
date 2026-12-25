//! Replacing the sound of a video.

use super::clip::{Clip, Pictures};
use super::combine::{AAC, MP4};
use super::ffmpeg::{ffmpeg, h264_args, is_final, read_output, Args, Bits, Encode, TempDir};
use super::media_failed;
use super::mix::{mix_soundtrack, Volumes};
use crate::media::{bytes_to_data_url, media_bytes};
use crate::values::number_text;
use crate::{ErrorCode, Result};
use std::path::Path;

/// H.264 with 4:2:0 colour needs even sides.
pub(super) const EVEN: &str = "pad=ceil(iw/2)*2:ceil(ih/2)*2";

/// How long the picture lasts, whatever the sound does and without cover
/// images. A clip that may be uneven can state a length that ends before its
/// last picture, or none, so read its pictures. Decoding it all is the last
/// resort: before ffmpeg 7 its clock stops where the last picture begins.
/// Sound can begin before the pictures. With `late` that time counts for
/// every file.
pub(super) fn picture_seconds(file: &Path, late: bool) -> Result<f64> {
    let read = || {
        let clip = Clip::probe(file)?;
        let begins = if late { clip.begins } else { 0.0 };
        if clip.even { Ok(clip.duration.map(|seconds| begins + seconds)) } else { Ok(Pictures::read(file)?.end.filter(|end| *end > 0.0)) }
    };
    match read() {
        Ok(Some(seconds)) => return Ok(seconds),
        Err(e) if is_final(&e) && e.code != Some(ErrorCode::MissingTool) => return Err(e),
        _ => {}
    }
    let report = ffmpeg(Args::new("-i").arg(file).opts("-map 0:V:0 -fps_mode passthrough -f null - -progress pipe:1"))?;
    report.lines().rev().find_map(|line| line.strip_prefix("out_time_us=")?.parse::<u64>().ok()).filter(|&time| time > 0)
        .map(|time| time as f64 / 1e6)
        .ok_or_else(|| media_failed("video has no readable duration"))
}

/// Keep every picture. Past the end of the new sound, repeat it or play
/// silence. With `volumes` the video keeps its own sound too.
pub(super) fn replace(video_url: &str, audio_url: &str, mut repeat: bool, volumes: Option<Volumes>) -> Result<String> {
    let dir = TempDir::new()?;
    let video = dir.write("video", &media_bytes(video_url)?, video_url)?;
    let new_sound = media_bytes(audio_url)?;
    let mut audio = dir.write("audio", &new_sound, audio_url)?;
    let out = dir.path("out.mp4");
    let seconds = picture_seconds(&video, volumes.is_some())?;
    if let Some(volumes) = volumes {
        audio = dir.write("mix", &mix_soundtrack(&video, (&audio, &new_sound), seconds, repeat, volumes)?, "")?;
        repeat = false;
    }
    let seconds = number_text(seconds);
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
            let encoder = h264_args(&Encode { crf: 18, preset: Some("ultrafast"), size: clip.size, fps: clip.frame.recip(), bits: Bits::Free })?;
            mux(Args::new("-vf").arg(format!("{EVEN},format=yuv420p")).opts("-fps_mode vfr").args(encoder))?;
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
        for seconds in [picture_seconds(&file, false).unwrap(), Pictures::read(&file).unwrap().end.unwrap()] {
            assert!((seconds - 3.0).abs() < 0.02, "{seconds}");
        }
    }
}
