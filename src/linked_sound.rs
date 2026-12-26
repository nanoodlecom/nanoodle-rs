//! Split song and Sound for video. The provider opens the song or the video
//! itself, so only a public link will do, and it bills the whole seconds that
//! it is told, so the length has to be known.

use crate::audio::{cleanvoice_error, gen_audio, gen_stems};
use crate::inputs::Inputs;
use crate::local_media::{cut_sound, measured_seconds, Quality};
use crate::media::{bytes_to_data_url, data_url_bytes, media_bytes};
use crate::nodes::{model_of, prompt_of, NodeOutcome};
use crate::result_files::ResultFiles;
use crate::step::Step;
use crate::values::{has_prefix, is_hosted, json_number, object};
use crate::{stop, ErrorCode, NanoodleError, Node, Result};
use serde_json::{json, Map};

/// The other model that takes a song apart gives a ZIP.
const SONG_SPLITTER: &str = "demucs";
/// The others that take a video refuse a link from elsewhere.
const VIDEO_SOUND_MODEL: &str = "mmaudio-v2";
const SONG_PARTS: [&str; 6] = ["vocals", "drums", "bass", "guitar", "piano", "other"];
const SONG_SECONDS: f64 = 3600.0;
const CLIP_SECONDS: f64 = 30.0;

const SONG_FILE: &str = "Split song needs a public link to the song. A file from your device has none, and neither has a sound that was cut or mixed here. Paste a link into the Audio input, or connect a Music step.";
const CLIP_FILE: &str = "Sound for video needs a public link to the video. A file from your device has none, and neither has a video that was cut or joined here. Paste a link into the Video input, or connect a step that makes a video.";

fn refused(message: impl Into<String>) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::InvalidInput, message)
}

/// Fails when a Split song or Sound for video step gets a file and no link.
pub(crate) fn check_link(ty: &str, source: &str) -> Result<()> {
    if is_hosted(source) { Ok(()) } else { Err(refused(if ty == "splitsong" { SONG_FILE } else { CLIP_FILE })) }
}

/// The seconds that a video is billed for. The model gives back up to 0.08 s
/// more than it is told, and cuts the rest off.
fn clip_seconds(seconds: f64) -> f64 {
    (seconds - 0.08).ceil().clamp(1.0, CLIP_SECONDS)
}

/// The length of what a link leads to. The error is `message` when nobody can
/// tell.
pub(crate) fn linked_seconds(url: &str, message: &str) -> Result<f64> {
    let measured = media_bytes(url).and_then(|bytes| measured_seconds(&bytes, url));
    stop::current().check()?;
    match measured {
        Ok(seconds) => seconds.filter(|seconds| *seconds > 0.0).ok_or_else(|| refused(message)),
        Err(_) => Err(NanoodleError::with_code(ErrorCode::Download, message).with_url(url)),
    }
}

/// One sound for each part of a song.
pub(crate) fn run_splitsong(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let song = inputs.text("audio").unwrap_or_default();
    check_link(&node.ty, song)?;
    let seconds = linked_seconds(song, "The length of this song can’t be read. Check that its link opens in a new tab, or use a link to an MP3 or WAV file.")?;
    if seconds > SONG_SECONDS {
        return Err(refused("This recording is too long. Split song takes up to 60 minutes."));
    }
    let model = Some(model_of(node)).filter(|model| !model.is_empty()).unwrap_or_else(|| SONG_SPLITTER.into());
    let extra = Map::from_iter([("audio".to_owned(), json!(song)), ("duration".to_owned(), json_number(seconds.ceil().max(1.0)))]);
    let (first, files) = gen_stems(step, &model, extra).map_err(cleanvoice_error)?;
    let link_of = |part: &str| files.iter().find(|(stem, _)| stem == part).filter(|(_, link)| !link.is_empty()).map(|(_, link)| json!(link));
    let mut out: Map<_, _> = SONG_PARTS.iter().filter_map(|part| Some(((*part).to_owned(), link_of(part)?))).collect();
    if let Some(first) = first.filter(|_| out.is_empty()) {
        out.insert(SONG_PARTS[0].into(), first.into()); // the job's own link is the voice
    }
    Ok(NodeOutcome::Done(out))
}

/// A video with sound that fits it, and that sound alone.
pub(crate) fn run_videosound(node: &Node, inputs: &Inputs, step: &Step, files: &ResultFiles) -> Result<NodeOutcome> {
    let clip = inputs.text("video").unwrap_or_default();
    check_link(&node.ty, clip)?;
    let seconds = linked_seconds(clip, "The length of this video can’t be read. Check that its link opens in a new tab, or use a link to an MP4 file.")?;
    let told = clip_seconds(seconds);
    if told < seconds - 0.5 {
        return Err(refused(format!("This video is {} s long. Sound for video takes up to {CLIP_SECONDS} s.", seconds.ceil())));
    }
    let model = Some(model_of(node)).filter(|model| !model.is_empty()).unwrap_or_else(|| VIDEO_SOUND_MODEL.into());
    let extra = Map::from_iter([("video_url".to_owned(), json!(clip)), ("duration".to_owned(), json_number(told))]);
    let made = gen_audio(step, &model, &prompt_of(node), extra)?;
    // A link that cannot be read here still plays.
    let Some(file) = files.open(&made)? else { return Ok(NodeOutcome::Done(object("video", made))) };
    let (bytes, _) = data_url_bytes(&file)?;
    if bytes.get(4..8) != Some(b"ftyp") {
        // The sound alone.
        return Ok(NodeOutcome::Done(object("audio", if has_prefix(&made, "data:") { made } else { file })));
    }
    let video = bytes_to_data_url(&bytes, Some("video/mp4"));
    let sound = cut_sound(&video, 0.0, None, Quality::Full);
    stop::current().check()?;
    let mut out = object("video", video);
    match sound {
        Ok((sound, _)) => drop(out.insert("audio".into(), sound.into())),
        Err(e) => step.warn(ErrorCode::OutputMissing, format!("the sound alone could not be cut out of the video ({})", e.message)),
    }
    Ok(NodeOutcome::Done(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_video_is_billed_by_the_whole_second() {
        for (seconds, billed) in [(0.04, 1.0), (1.08, 1.0), (1.09, 2.0), (29.5, 30.0), (30.4, 30.0)] {
            assert_eq!(clip_seconds(seconds), billed, "{seconds}");
        }
    }
}
