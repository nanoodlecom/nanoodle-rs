//! PixVerse V7 advertises more inputs on auto than on its explicit fal route.
//! The provider and aliases are also available on graphs with no catalog.

use super::{is_set, VideoModel};
use crate::unset::js_trim;
use crate::values::{is_blank, value_text};
use crate::{ErrorCode, NanoodleError, Result};
use serde_json::{Map, Value};

pub(crate) const PIXVERSE_V7: &str = "pixverse-v7";
type Options = Map<String, Value>;

const START: [&str; 4] = ["imageUrl", "image", "image_url", "imageDataUrl"];
const OTHER_MEDIA: [&str; 17] = [
    "reference_images", "images", "referenceImages", "image_urls",
    "reference_videos", "videos", "referenceVideos", "video_urls", "videoUrl",
    "reference_audios", "audios", "referenceAudios", "audio_urls", "audioUrl",
    "videoDataUrl", "audioDataUrl", "last_image",
];

fn selection(options: &Options, key: &str) -> String {
    options.get(key).map_or_else(String::new, |value| js_trim(&value_text(value)).to_ascii_lowercase())
}

impl VideoModel<'_> {
    pub(super) fn pixverse_fal(&self, options: &Options) -> bool {
        self.id == PIXVERSE_V7 && selection(options, "provider") == "fal"
    }

    /// Check the requested task and mode before the usual job selection can
    /// turn an incompatible choice into another job. A later prompt is
    /// checked when its wire has delivered.
    pub(crate) fn check_pixverse(&self, options: &Options, ports: &[&str], prompt: Option<&str>) -> Result<()> {
        if !self.pixverse_fal(options) {
            return Ok(());
        }
        let mut starts = START.iter().filter_map(|key| options.get(*key)).filter(|value| !is_blank(Some(value)));
        let first = starts.next();
        let wired = ports.contains(&"image");
        let image = wired || first.is_some();
        let bad_start = !wired && (first.is_some_and(|value| !value.is_string()) || starts.next().is_some());
        let extra = OTHER_MEDIA.iter().filter_map(|key| options.get(*key)).any(|value| is_set(value) && !value.as_array().is_some_and(Vec::is_empty));
        let fits = match selection(options, "mode").as_str() {
            "" | "auto" => true,
            "text-to-video" => !image,
            "image-to-video" => image,
            _ => false,
        };
        if !fits || !matches!(selection(options, "task").as_str(), "" | "generate")
            || !matches!(self.ty, "tvideo" | "ivideo") || ports.iter().any(|port| *port != "image")
            || bad_start || extra
        {
            return Err(NanoodleError::with_code(ErrorCode::UnsupportedModelInput,
                "PixVerse V7 on fal takes text or one starting image. Choose auto for references."));
        }
        if prompt == Some("") {
            return Err(NanoodleError::with_code(ErrorCode::MissingInput, "This mode needs a prompt. Describe the result you want."));
        }
        if prompt.is_some_and(|text| text.len() > 2048) {
            return Err(NanoodleError::with_code(ErrorCode::UnsupportedModelInput,
                "PixVerse V7 on fal takes prompts up to 2048 UTF-8 bytes. Shorten the prompt or choose auto."));
        }
        Ok(())
    }

    /// Only send the checked model, prompt and single starting frame.
    pub(super) fn fal_options(&self, mut options: Options, ports: &[&str]) -> Options {
        options.retain(|key, value| match key.as_str() {
            "model" | "prompt" => false,
            key if START.contains(&key) => !ports.contains(&"image") && !is_blank(Some(value)),
            _ => true,
        });
        for key in ["provider", "mode", "task"] {
            let value = selection(&options, key);
            if value.is_empty() {
                options.shift_remove(key);
            } else {
                options.insert(key.to_owned(), value.into());
            }
        }
        options
    }
}
