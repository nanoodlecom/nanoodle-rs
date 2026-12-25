//! A clip at a glance, for a chat model that writes a game with it.

use super::ffmpeg::{ffmpeg, ffprobe, positive, read_output, Args, TempDir};
use super::media_failed;
use crate::media::{bytes_to_data_url, url_bytes};
use crate::values::{json_number, number_text};
use crate::Result;
use serde_json::{json, Value};

const COUNT: usize = 16;

/// The size, length and sound of a video, and stills from evenly spread
/// places in it.
pub(crate) fn video_stills(url: &str) -> Result<Value> {
    let dir = TempDir::new()?;
    let file = dir.write("video", &url_bytes(url)?, url)?;
    let found = ffprobe("-show_entries stream=codec_type,width,height,duration:stream_disposition=attached_pic:format=duration", &file)?;
    let streams = found["streams"].as_array().map_or(&[][..], Vec::as_slice);
    let picture = streams.iter().find(|stream| stream["codec_type"] == "video" && stream["disposition"]["attached_pic"] != 1)
        .ok_or_else(|| media_failed("the file has no picture track"))?;
    let seconds = [&picture["duration"], &found["format"]["duration"]].into_iter().filter_map(positive).reduce(f64::min)
        .ok_or_else(|| media_failed("video has no readable duration"))?;
    // Each still shows the middle of its share of the clip, so that the last
    // one is never past the end.
    let filter = format!("fps={COUNT}/{}:round=near,scale=480:480:force_original_aspect_ratio=decrease:force_divisible_by=2", number_text(seconds));
    ffmpeg(Args::new("-i").arg(&file).opts("-map 0:V:0 -vf").arg(filter)
        .opts("-frames:v").arg(COUNT.to_string()).opts("-pix_fmt yuvj420p -q:v 4 -start_number 0").arg(dir.path("still-%d.jpg")))?;
    let made = (0..COUNT).map(|at| dir.path(&format!("still-{at}.jpg"))).filter(|still| still.exists());
    let mut stills = made.map(|still| read_output(&still)).collect::<Result<Vec<_>>>()?;
    stills.retain(|still| !still.is_empty());
    if stills.is_empty() {
        return Err(media_failed("no picture could be read from the video"));
    }
    // A phone stores an upright clip lying down. The stills stand right.
    let still = ffprobe("-select_streams v:0 -show_entries stream=width,height", &dir.path("still-0.jpg"))?;
    let lies = |of: &Value| of["width"].as_f64().zip(of["height"].as_f64()).map_or(0.0, |(width, height)| width - height);
    let turned = lies(picture) * lies(&still["streams"][0]) < 0.0;
    let (width, height) = if turned { ("height", "width") } else { ("width", "height") };
    Ok(json!({
        "width": picture[width], "height": picture[height], "seconds": json_number((seconds * 100.0).round() / 100.0),
        "sound": streams.iter().any(|stream| stream["codec_type"] == "audio"),
        "stills": stills.iter().map(|still| bytes_to_data_url(still, Some("image/jpeg"))).collect::<Vec<_>>(),
    }))
}
