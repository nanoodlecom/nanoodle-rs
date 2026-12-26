//! What a picture or video model cannot run without, and what a step has no
//! port for. The catalog has no field for it, so this goes by the tags, the
//! input types and the words of the row. A run that lacks such an input would
//! be refused by the provider, or paid for a result that nobody asked for.
//!
//! nanoodle-js has the same rules in `src/model-needs.mjs`.

use crate::spec::node_spec;
use crate::values::truthy;
use crate::video::{input_mods, parameters};
use crate::wording::{asks_for_photo, is_word};
use crate::{ErrorCode, Kind, NanoodleError, Result};
use serde_json::Value;

/// Models that need a picture although neither their tags nor their names say
/// so. Live runs showed it.
const NEEDS_PICTURE: [&str; 3] = ["hidream-e1-1", "wan-2.6-image-edit", "vidu-q2-reference"];

#[derive(Clone, Copy, PartialEq)]
enum Need {
    Picture,
    /// A picture with a marked area.
    Mask,
    Audio,
    Video,
    /// A reference picture that the row has no setting for.
    Photo,
}

fn is_on(value: &Value) -> bool {
    truthy(Some(value)).is_some()
}

fn tags(row: &Value) -> impl Iterator<Item = &str> {
    row["tags"].as_array().into_iter().flatten().filter_map(Value::as_str)
}

fn image_need(row: &Value) -> Option<Need> {
    let exact = row["id"].as_str().unwrap_or_default();
    let id = exact.to_ascii_lowercase();
    if id.contains("inpaint") || id.contains("/erase") {
        return Some(Need::Mask);
    }
    let is_edit = |part: &str| part.strip_prefix("edit").is_some_and(|rest| !rest.starts_with(is_word));
    let edits = tags(row).any(|tag| matches!(tag, "image-edit" | "image-to-image")) || id.split(['-', '/']).skip(1).any(is_edit);
    let from_text = tags(row).any(|tag| tag.starts_with("text-to-") || tag == "image-generation");
    let needs = NEEDS_PICTURE.contains(&exact) || ["upscal", "image-to-image", "img2img"].iter().any(|part| id.contains(part))
        || is_on(&row["capabilities"]["image_to_image"]) && edits && !from_text;
    needs.then_some(Need::Picture)
}

/// A video row as the rules below read it.
struct Video<'c> {
    row: &'c Value,
    id: String,
    /// In lowercase.
    tags: Vec<String>,
    mods: Vec<&'c str>,
}

impl<'c> Video<'c> {
    fn new(row: &'c Value) -> Self {
        let id = row["id"].as_str().unwrap_or_default().to_ascii_lowercase();
        Video { row, id, tags: tags(row).map(str::to_lowercase).collect(), mods: input_mods(row) }
    }

    fn takes(&self, kind: &str) -> bool {
        self.mods.contains(&kind)
    }

    fn can(&self, ability: &str) -> bool {
        is_on(&self.row["capabilities"][ability])
    }

    fn is_tagged(&self, tags: &[&str]) -> bool {
        self.tags.iter().any(|tag| tags.contains(&tag.as_str()))
    }

    fn lists(&self, keys: &[&str]) -> bool {
        keys.iter().any(|key| parameters(self.row).get(key).is_some())
    }

    /// The values of a setting that is a list of choices.
    fn values(&self, key: &str) -> impl Iterator<Item = &'c Value> {
        parameters(self.row)[key]["options"].as_array().into_iter().flatten().map(|option| &option["value"]).filter(|value| is_on(value))
    }

    /// What the model cannot do without.
    fn needs(&self) -> Vec<Need> {
        let about = self.row["description"].as_str().unwrap_or_default().to_ascii_lowercase();
        // Reference models take pictures, clips or sounds as they come.
        let has_references = self.id.contains("reference-to-video")
            || self.lists(&["reference_images", "reference_audios", "reference_audio", "reference_audio_urls"]);
        // A few talking heads list their picture or clip but not the voice.
        let is_face = self.mods.len() == 1 && !self.takes("audio") && self.is_tagged(&["avatar", "talking-avatar"]);
        let mut needs = Vec::new();
        if self.is_tagged(&["audio-driven"])
            || !self.takes("text") && !has_references && (self.takes("audio") || is_face) && !about.contains("optional audio")
        {
            needs.push(Need::Audio);
        }
        // Some models that only edit or lengthen a clip say they start from
        // words too.
        let mut jobs = self.values("task").peekable();
        if is_on(&parameters(self.row)["videoUrl"]["required"]) || jobs.peek().is_some() && jobs.all(|job| job == "edit" || job == "extend")
            || self.takes("video") && !has_references && !(self.takes("text") && self.takes("image"))
        {
            needs.push(Need::Video);
        }
        if self.can("image_to_video") && self.row["capabilities"]["text_to_video"] == false && !has_references && !self.takes("video") && !self.takes("text") {
            needs.push(Need::Picture);
        }
        let mut keys = parameters(self.row).as_object().into_iter().flatten().map(|(key, _)| key.to_ascii_lowercase());
        if !self.takes("image") && !keys.any(|key| key.contains("image") || key.contains("photo")) && asks_for_photo(&about) {
            needs.push(Need::Photo);
        }
        needs
    }

    /// Is this a model for the Avatar step: a portrait or a stock face that
    /// speaks, two people, or a video for a song?
    fn is_avatar(&self, needs: &[Need]) -> bool {
        if self.takes("video") {
            return false;
        }
        let (left, right) = (self.lists(&["left_audio"]), self.lists(&["right_audio"]));
        let takes_one = ["people", "generation_mode"].iter().any(|key| self.values(key).any(|value| value == "single"));
        let hears = self.can("audio_input");
        if !takes_one && (left || right) {
            return hears && self.can("image_to_video") && left && right;
        }
        if self.lists(&["reference_audios", "reference_audio", "reference_audio_urls"]) {
            return false;
        }
        let only_hears = self.mods == ["audio"];
        let category = self.row["category"].as_str().unwrap_or_default().to_ascii_lowercase();
        let is_face = self.is_tagged(&["avatar", "lip-sync", "talking-avatar"]) || category.contains("avatar");
        (hears || needs.contains(&Need::Audio)) && (self.can("image_to_video") || only_hears && is_face)
            || hears && only_hears && self.lists(&["audio_url", "audioUrl", "audioDataUrl"])
    }

    /// The first step that can run this model, by its title.
    fn step(&self, needs: &[Need]) -> Option<&'static str> {
        let offers = |ty: &str| match ty {
            "tvideo" => self.can("text_to_video") && !(self.takes("video") && !self.takes("image")),
            "ivideo" => self.can("image_to_video"),
            "vedit" => self.can("video_to_video"),
            _ => self.is_avatar(needs),
        };
        ["tvideo", "ivideo", "vedit", "lipsync"].into_iter().find(|ty| offers(ty) && lack(ty, needs).is_none()).map(title)
    }
}

/// What this step has no port for. Video edit has one for the sound of a
/// lip-sync to a clip.
fn lack(ty: &str, needs: &[Need]) -> Option<Need> {
    let no_port: &[Need] = match ty {
        "tvideo" => &[Need::Photo, Need::Audio, Need::Video, Need::Picture],
        "ivideo" => &[Need::Photo, Need::Audio, Need::Video],
        "vedit" if !needs.contains(&Need::Video) => &[Need::Photo, Need::Audio],
        _ => &[Need::Photo],
    };
    no_port.iter().copied().find(|need| needs.contains(need))
}

fn title(ty: &str) -> &'static str {
    node_spec(ty).map_or("", |spec| spec.title)
}

fn refused(message: String) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::UnsupportedModelInput, message)
}

/// Fails when the model of this row needs something that the step has no port
/// for.
pub(crate) fn check_needs(ty: &str, row: &Value) -> Result<()> {
    let (need, step) = if matches!(ty, "image" | "edit") {
        let need = image_need(row);
        let is_mask = need == Some(Need::Mask);
        (need.filter(|_| is_mask || ty == "image"), Some(title(if is_mask { "inpaint" } else { "edit" })))
    } else {
        let video = Video::new(row);
        let needs = video.needs();
        (lack(ty, &needs), video.step(&needs))
    };
    let what = match need {
        None => return Ok(()),
        Some(Need::Photo) => return Err(refused("This model needs a reference picture, which nanoodle can’t send yet. Pick another model.".into())),
        Some(Need::Picture) => "a picture",
        Some(Need::Mask) => "a brushed area",
        Some(Need::Audio) => "a sound",
        Some(Need::Video) => "a video",
    };
    Err(refused(match step {
        Some(step) => format!("This model needs {what}. Use it on the {step} step."),
        None => format!("This model needs {what}, which this step can’t take. Pick another model."),
    }))
}

/// What a model takes of one kind of port.
pub(crate) struct PortCap<'a> {
    /// 0 when the model has no such input.
    pub cap: usize,
    pub model: &'a str,
    pub kind: Kind,
}

/// Fails when more ports of one kind are wired than the model takes. The run
/// would be paid for without the rest. `wired` are the names of those that
/// bring something, in the order of their numbers, and a gap between them is
/// no place.
pub(crate) fn check_port_cap(wired: &[String], PortCap { cap, model, kind }: PortCap) -> Result<()> {
    let Some(name) = wired.get(cap) else { return Ok(()) };
    Err(refused(match kind {
        _ if cap == 0 => format!("nanoodle can’t send “{name}” to {model}. Remove that wire or pick another model."),
        Kind::Image => format!("nanoodle’s picture limit for {model} is {cap}. Remove the wire to “{name}” or pick another model."),
        _ => format!("{model} takes up to {cap} of these. Remove the wire to “{name}” or pick another model."),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn wires_count_and_not_the_numbers_of_their_ports() {
        let over = |cap, wired: &[&str]| {
            let names: Vec<String> = wired.iter().map(|name| name.to_string()).collect();
            check_port_cap(&names, PortCap { cap, model: "M", kind: Kind::Image }).err().map(|error| error.message).unwrap_or_default()
        };
        assert_eq!(over(2, &["ref", "ref9"]), "");
        assert!(over(2, &["ref", "ref2", "ref12"]).contains("limit for M is 2. Remove the wire to “ref12”"));
        assert!(over(0, &["ref3"]).contains("can’t send “ref3” to M"));
    }

    #[test]
    fn the_step_that_a_refusal_names_takes_the_model() {
        let video = |modality: &str, flags: &[&str], more: Value| {
            let can = ["text_to_video", "image_to_video", "video_to_video", "audio_input"].map(|flag| (flag.to_owned(), flags.contains(&flag).into()));
            let mut row = json!({ "id": "m", "architecture": { "modality": modality }, "capabilities": Value::Object(can.into_iter().collect()) });
            row.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            row
        };
        let lengthens = json!({ "supported_parameters": { "parameters": { "task": { "options": [{ "value": "extend" }] } } } });
        let avatar = "Avatar / lipsync";
        let (pictures, films) = (&["image", "edit"][..], &["tvideo", "ivideo", "vedit", "lipsync"][..]);
        let rows: [(&[&str], Value, &[(&str, &str)]); 7] = [
            (pictures, json!({ "id": "acme/upscaler" }), &[("image", "Edit")]),
            (pictures, json!({ "id": "acme/inpainting" }), &[("image", "Inpaint"), ("edit", "Inpaint")]),
            (films, video("image+audio->video", &["image_to_video", "audio_input"], json!({ "tags": ["avatar", "Audio-Driven"] })), &[("tvideo", avatar), ("ivideo", avatar), ("vedit", avatar)]),
            (films, video("image->video", &["image_to_video"], json!({})), &[("tvideo", "Image→Video")]),
            (films, video("image+video->video", &["image_to_video", "video_to_video"], json!({})), &[("tvideo", "Video edit"), ("ivideo", "Video edit")]),
            (films, video("text->video", &["text_to_video", "video_to_video"], lengthens), &[("tvideo", "Video edit"), ("ivideo", "Video edit")]),
            (films, video("text+image->video", &["text_to_video", "image_to_video"], json!({})), &[]),
        ];
        for (steps, row, expected) in rows {
            let refused: Vec<(&str, String)> = steps.iter().filter_map(|ty| Some((*ty, check_needs(ty, &row).err()?.message))).collect();
            assert_eq!(refused.len(), expected.len(), "{row}: {refused:?}");
            for ((ty, message), (step, title)) in refused.iter().zip(expected) {
                assert!(ty == step && message.ends_with(&format!("Use it on the {title} step.")), "{row} on {ty}: {message}");
                assert_ne!(super::title(ty), *title, "never the step that was refused itself");
            }
        }
    }
}
