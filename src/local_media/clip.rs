//! What a clip holds: the size it is shown at, and when its pictures appear.
//! Recordings are often uneven, and a file can leave its length out or state
//! a wrong one.

use super::ffmpeg::{ffprobe, fraction, positive, Args};
use super::media_failed;
use super::picture::{has_alpha, js_round};
use crate::values::number;
use crate::{ErrorCode, NanoodleError, Result};
use serde_json::Value;
use std::path::Path;

/// Half a millisecond. Times in files are rounded, in WebM to whole
/// milliseconds.
pub(super) const SLACK: f64 = 0.0005;

/// Filter that makes the pixels square, as a browser shows them: the narrow
/// side grows.
pub(super) const SQUARE: &str = r"scale=round(iw*max(sar\,1)):round(ih/min(sar\,1)),setsar=1";

/// What a file says about its picture.
pub(super) struct Clip {
    /// As shown, with the pixel shape and a phone's rotation applied.
    pub(super) size: (u32, u32),
    /// Seconds, if it says so.
    pub(super) duration: Option<f64>,
    /// Duration of the whole clip, including sound outside the picture track.
    pub(super) presentation: Option<f64>,
    /// Seconds from one picture to the next, on average.
    pub(super) frame: f64,
    /// Are all pictures that far apart, for certain?
    pub(super) even: bool,
    /// Seconds from the start of the file to the first picture.
    pub(super) begins: f64,
    pub(super) colors: Colors,
    pub(super) audio: bool,
    /// Seconds from the start of the file to its first sound, if that is
    /// known.
    pub(super) sound_begins: Option<f64>,
    /// Has its first sound one channel?
    pub(super) mono: bool,
    /// Can parts of its pictures be see-through?
    pub(super) clear: bool,
    /// The program that reads those parts, where the one that ffmpeg takes by
    /// itself leaves them out, as it does for VP8 and VP9.
    pub(super) reader: Option<&'static str>,
}

/// How the colours of a clip are stored, in ffmpeg's words.
pub(super) struct Colors {
    /// What a browser takes for a name that the file leaves out. It goes by
    /// the height the picture is stored with, but not for VP9.
    pub(super) usual: &'static str,
    pub(super) matrix: Option<String>,
    pub(super) primaries: Option<String>,
    pub(super) transfer: Option<String>,
}

impl Clip {
    pub(super) fn probe(file: &Path) -> Result<Clip> {
        let found = ffprobe(concat!(
            "-show_entries stream=codec_type,codec_name,pix_fmt,width,height,sample_aspect_ratio,color_space,color_primaries,color_transfer,",
            // Before 5.1, "stream_side_data=rotation" is an error.
            "start_time,duration,avg_frame_rate,r_frame_rate,channels:stream_disposition=attached_pic:stream_tags:stream_side_data_list:",
            "format=start_time,duration"
        ), file)?;
        let streams = found["streams"].as_array().map_or(&[][..], Vec::as_slice);
        let video = streams.iter().find(|stream| stream["codec_type"] == "video" && stream["disposition"]["attached_pic"] != 1);
        let side = |key: &str| video?[key].as_u64().and_then(|side| u32::try_from(side).ok()).filter(|side| *side > 0);
        let (Some(video), Some(width), Some(height)) = (video, side("width"), side("height")) else {
            return Err(media_failed("clip has no video track"));
        };
        let named = |key: &str| video[key].as_str().filter(|name| !["", "unknown", "reserved", "gbr"].contains(name)).map(str::to_owned);
        let colors = Colors {
            usual: if height < 720 || video["codec_name"] == "vp9" { "smpte170m" } else { "bt709" },
            matrix: named("color_space"), primaries: named("color_primaries"), transfer: named("color_transfer"),
        };
        let shape = fraction(&video["sample_aspect_ratio"]).map_or(1.0, |(across, down)| across / down);
        let width = js_round(f64::from(width) * shape.max(1.0)) as u32;
        let height = js_round(f64::from(height) / shape.min(1.0)) as u32;
        let turned = video["side_data_list"].as_array().into_iter().flatten()
            .any(|data| data["rotation"].as_f64().is_some_and(|degrees| degrees.abs() % 180.0 == 90.0));
        let duration = positive(&video["duration"]);
        let says_clear = video["tags"].as_object().into_iter().flatten()
            .any(|(name, value)| name.eq_ignore_ascii_case("alpha_mode") && value == "1");
        let reader = match video["codec_name"].as_str().filter(|_| says_clear) {
            Some("vp8") => Some("libvpx"),
            Some("vp9") => Some("libvpx-vp9"),
            _ => None,
        };
        let sound = streams.iter().find(|stream| stream["codec_type"] == "audio");
        let begins = |stream: &Value| Some(number(&stream["start_time"])? - number(&found["format"]["start_time"])?);
        Ok(Clip {
            size: if turned { (height, width) } else { (width, height) },
            // Matroska can state one rate for uneven pictures. It never
            // states the length of a stream.
            even: duration.is_some() && video["avg_frame_rate"] == video["r_frame_rate"],
            duration: duration.or_else(|| positive(&found["format"]["duration"])),
            presentation: positive(&found["format"]["duration"]),
            frame: fraction(&video["avg_frame_rate"]).map_or(1.0 / 30.0, |(n, d)| d / n),
            begins: begins(video).unwrap_or(0.0),
            colors,
            audio: sound.is_some(),
            sound_begins: sound.and_then(begins),
            mono: sound.is_some_and(|sound| sound["channels"] == 1),
            clear: reader.is_some() || video["pix_fmt"].as_str().is_some_and(has_alpha),
            reader,
        })
    }

    /// What ffmpeg needs before the file to read those parts.
    pub(super) fn reading(&self) -> Args {
        self.reader.map_or_else(Args::default, |reader| Args::new("-c:v").arg(reader))
    }
}

pub(super) fn is_webm(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3])
}

/// The same error in words that say what to install, when this ffmpeg has no
/// reader for the see-through parts of a clip.
pub(super) fn no_clear_reader(error: &NanoodleError) -> Option<NanoodleError> {
    let reader = error.message.to_ascii_lowercase().split_once("unknown decoder '").and_then(|(_, rest)| Some(rest.split_once('\'')?.0.to_owned()))?;
    Some(NanoodleError::with_code(
        ErrorCode::MissingTool, format!("this ffmpeg cannot read the see-through parts of the clip. Install an ffmpeg build with {reader}."),
    ))
}

/// The pictures of a clip in order. There are none when one of them has no
/// time, as in AVI files with B-frames.
#[derive(Default)]
pub(super) struct Pictures {
    /// Where the file's own clock starts.
    pub(super) start: f64,
    /// When each appears, in seconds from the start of the file.
    pub(super) times: Vec<f64>,
    /// When the last one ends, if that is known.
    pub(super) end: Option<f64>,
}

impl Pictures {
    /// Nothing is decoded for this.
    pub(super) fn read(file: &Path) -> Result<Pictures> {
        let found = ffprobe("-select_streams V:0 -show_entries packet=pts_time,duration_time,flags:format=start_time", file)?;
        let start = number(&found["format"]["start_time"]).unwrap_or(0.0);
        // A packet marked D is left out by the file's edit list.
        let shown = found["packets"].as_array().into_iter().flatten()
            .filter(|packet| !packet["flags"].as_str().is_some_and(|flags| flags.contains('D')));
        let mut pictures = shown.map(|packet| Some((number(&packet["pts_time"])? - start, number(&packet["duration_time"]))))
            .collect::<Option<Vec<_>>>().unwrap_or_default();
        // They come in decoding order.
        pictures.sort_by(|a, b| a.0.total_cmp(&b.0));
        // One millisecond is only the tick of a recording's clock. Without a
        // real length the last picture stays as long as the one before.
        let end = pictures.split_last().and_then(|((last, length), before)| {
            Some(last + length.filter(|length| *length > 0.001).or_else(|| Some(last - before.last()?.0))?)
        });
        Ok(Pictures { start, times: pictures.into_iter().map(|(time, _)| time).collect(), end })
    }
}
