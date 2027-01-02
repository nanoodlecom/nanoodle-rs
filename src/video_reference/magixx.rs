//! MAGIXX auto-detects a first frame before references and never infers
//! Video Edit or Video Extend. Resolve the job before checking its inputs.

use super::{magixx_extends, port_word, reference_word, Address, VideoModel, MAGIXX, REFERENCES};
use crate::local_links::is_local_link;
use crate::unset::js_trim;
use crate::values::{has_prefix, is_blank, yes_no};
use crate::{ErrorCode, NanoodleError, Result};
use serde_json::{Map, Value};
use url::Url;

type Options = Map<String, Value>;

/// The same list may be saved under an alias or supplied by numbered wires.
fn has_references(options: &Options, ports: &[&str]) -> bool {
    ports.iter().any(|port| reference_word(port).is_some()) || REFERENCES.iter().any(|(_, names)| options.contains_key(names[0]))
}

fn link_error(word: &str) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::InvalidInput, if word == "refaudio" {
        "Use a public HTTPS link for each reference sound."
    } else {
        "Use public HTTPS links or uploaded files for reference images and videos."
    })
}

/// A previous step can be known to produce a file before it has run.
pub(super) fn check_links(ports: &[&str], link: &dyn Fn(&str) -> Option<Address>) -> Result<()> {
    for &port in ports {
        let Some(word) = reference_word(port) else { continue };
        match link(port) {
            None | Some(Address::Https) => {}
            Some(Address::File | Address::Drawn) if word != "refaudio" => {}
            _ => return Err(link_error(word)),
        }
    }
    Ok(())
}

fn check_reference(word: &str, value: &str) -> Result<()> {
    let upload = word != "refaudio" && crate::media::holds_file(value) && value.split_once(',').is_some_and(|(_, data)| !js_trim(data).is_empty());
    let public = has_prefix(value, "https://") && Url::parse(value).is_ok_and(|url| {
        url.username().is_empty() && url.password().is_none() && !is_local_link(url.as_str())
    });
    if upload || public {
        Ok(())
    } else {
        Err(link_error(word))
    }
}

fn seed_of(value: &Value) -> Option<i64> {
    let seed = match value {
        Value::String(text) => js_trim(text).parse().ok()?,
        Value::Number(n) => n.as_f64().filter(|n| n.fract() == 0.0)? as i64,
        _ => return None,
    };
    (-1..=2_147_483_647).contains(&seed).then_some(seed)
}

fn wrong_job() -> NanoodleError {
    NanoodleError::with_code(ErrorCode::InvalidSetting, "Choose a mode and task that match this step.")
}

fn missing_prompt() -> NanoodleError {
    NanoodleError::with_code(ErrorCode::MissingInput, "This mode needs a prompt. Describe the result you want.")
}

impl VideoModel<'_> {
    /// A wire can choose a job later, but cannot turn MAGIXX into an avatar
    /// model or supply a missing prompt through the job options.
    pub(crate) fn check_pending_magixx(&self, has_prompt: bool) -> Result<()> {
        if self.id != MAGIXX || self.row.is_none() {
            return Ok(());
        }
        match self.ty {
            "lipsync" => Err(wrong_job()),
            "ivideo" | "vedit" if !has_prompt => Err(missing_prompt()),
            _ => Ok(()),
        }
    }

    /// The wires replace saved files, including copies under a different name.
    /// Otherwise keep just the row's own key, with its own value first.
    pub(super) fn magixx_options(&self, mut options: Options, ports: &[&str]) -> Options {
        let media = [("image", "imageUrl"), ("endframe", "lastImageUrl"), ("video", "videoUrl")];
        for (port, key) in media.into_iter().chain(REFERENCES.map(|(word, keys)| (word, keys[0]))) {
            let mut value = options.shift_remove(key).filter(|v| !is_blank(Some(v)));
            let aliases = self.parameter(key).and_then(|parameter| parameter["aliases"].as_array());
            for alias in aliases.into_iter().flatten().filter_map(Value::as_str) {
                let other = options.shift_remove(alias).filter(|v| !is_blank(Some(v)));
                value = value.or(other);
            }
            if let Some(value) = value.filter(|_| !ports.iter().any(|name| port_word(name) == port)) {
                options.insert(key.into(), value);
            }
        }
        let extends = magixx_extends(&options);
        options.retain(|key, value| match key.as_str() {
            "model" | "prompt" => false, // never replace the step's model or its fitted prompt
            "task" | "mode" | "seed" | "generate_audio" => !value.is_null() && value != "",
            "aspect" | "aspect_ratio" => self.ty != "vedit",
            "duration" | "seconds" => self.ty != "vedit" || extends,
            _ => true,
        });
        if let Some(seed) = options.get("seed").and_then(seed_of) {
            options.insert("seed".into(), seed.into());
        }
        if let Some(sound) = options.get("generate_audio").and_then(yes_no) {
            options.insert("generate_audio".into(), sound.into());
        }
        if options.get("mode").is_none_or(|mode| mode == "auto") {
            if self.ty == "vedit" {
                let mode = if extends { "video-extend" } else { "video-edit" };
                options.insert("mode".into(), mode.into());
            } else if has_references(&options, ports) {
                options.insert("mode".into(), "reference-to-video".into());
            }
        }
        options
    }

    pub(super) fn check_magixx(&self, options: &Options, ports: &[&str], has_prompt: bool) -> Result<()> {
        let mode = options.get("mode").map_or(Some("auto"), Value::as_str);
        let task = match (self.ty, mode) {
            ("vedit", Some("video-edit")) => Some("edit"),
            ("vedit", Some("video-extend")) => Some("extend"),
            ("tvideo" | "ivideo", Some("auto" | "reference-to-video"))
            | ("tvideo", Some("text-to-video")) | ("ivideo", Some("image-to-video")) => Some("generate"),
            _ => None,
        };
        if task.is_none() || options.get("task").is_some_and(|saved| saved.as_str() != task) {
            return Err(wrong_job());
        }
        if options.get("seed").is_some_and(|value| seed_of(value).is_none()) {
            return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, "Choose a seed from -1 to 2147483647."));
        }
        if options.get("generate_audio").is_some_and(|value| !value.is_boolean()) {
            return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, "Turn Generate sound on or off."));
        }
        if !has_prompt {
            return Err(missing_prompt());
        }
        let unsupported = |why| NanoodleError::with_code(ErrorCode::UnsupportedModelInput, why);
        if self.ty != "vedit" && options.contains_key("videoUrl")
            || self.ty != "ivideo" && (options.contains_key("imageUrl") || options.contains_key("lastImageUrl"))
        {
            return Err(unsupported("Use a matching step for the source video or first frame."));
        }
        let references = has_references(options, ports);
        if mode == Some("reference-to-video") {
            if self.ty != "ivideo" && !references {
                return Err(NanoodleError::with_code(ErrorCode::MissingInput, "Reference-to-video needs a reference image, video or sound."));
            }
            if ports.contains(&"endframe") || options.contains_key("lastImageUrl") {
                return Err(unsupported("This model takes an end frame or references, not both. Remove one of them."));
            }
        } else if self.ty != "vedit" && references {
            return Err(unsupported("This mode does not take references. Pick reference-to-video or remove the references."));
        }
        let taken = self.takes(options);
        for (word, names) in REFERENCES {
            let key = names[0];
            let Some(saved) = options.get(key) else { continue };
            let Some(most) = taken.iter().find(|input| input.port == word).map(|input| input.most) else {
                return Err(unsupported("This mode does not take those references."));
            };
            let is_file = |item: &Value| item.is_string() && !is_blank(Some(item));
            let Some(list) = saved.as_array().filter(|list| list.len() <= most && list.iter().all(is_file)) else {
                return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, format!("Use up to {most} entries in {key}.")));
            };
            for value in list.iter().filter_map(Value::as_str) {
                check_reference(word, value)?;
            }
        }
        Ok(())
    }

    /// Check both the files already known at preflight and the values the
    /// preceding steps actually delivered when preparing the request.
    pub(crate) fn check_reference_files<'a>(&self, wired: impl Iterator<Item = (&'a str, &'a str)>) -> Result<()> {
        if self.id != MAGIXX {
            return Ok(());
        }
        for (port, value) in wired {
            if let Some(word) = reference_word(port) {
                check_reference(word, value)?;
            }
        }
        Ok(())
    }
}
