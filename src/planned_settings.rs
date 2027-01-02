//! What is known before a run about the text wires into settings
//! (`wired_settings.rs`): the texts of Text, Choice and Document inputs that
//! no other step fills. So a wire that is sure to fail stops the run before
//! anything is paid.

use crate::audio_params::needs_audio_row;
use crate::documents::document_text;
use crate::model3d_request::MODEL3D_DEFAULT;
use crate::model_lists::list_of;
use crate::model_settings::{image_settings, video_settings};
use crate::music_files::brings_music_file;
use crate::nodes::basic::chosen_option;
use crate::nodes::image::image_option;
use crate::nodes::{model_id, model_of};
use crate::preflight::{time_limit, with_changes, Changes};
use crate::quiet_wires::is_quiet_text;
use crate::requirements::{stored_field, wired_field};
use crate::setting_kit::SettingKit;
use crate::setting_ports::{is_setting_port, option_key};
use crate::transcript::Output;
use crate::unset::is_unset;
use crate::video::model_opts;
use crate::video_jobs::SOUND_SWITCHES;
use crate::voice_sample::is_unknown_sampler;
use crate::wired_model;
use crate::wired_settings::{check_option_wire, check_switch_wire, fill_wired_settings, unread};
use crate::{cat_item, Link, Node, Result};
use serde_json::{Map, Value};
use std::borrow::Cow;

/// What a wire brings.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Brought {
    /// Only the run can tell.
    Later,
    /// It comes from an optional input that was left empty, which leaves a
    /// field alone (`quiet_wires.rs`).
    Nothing,
    Text(String),
}

impl Brought {
    pub fn text(self) -> Option<String> {
        if let Brought::Text(text) = self { Some(text) } else { None }
    }
}

/// A step with its fields as far as they are known before the run.
pub(crate) struct Settled<'n> {
    pub node: Cow<'n, Node>,
    /// The fields whose text is still to come.
    pub later: Vec<&'n str>,
}

/// What a step brings on the wires of this port. `is_filled`: it has wires
/// itself. The document of a Document input is its `data:` URL.
pub(crate) fn sure_text(source: &Node, port: &str, is_filled: bool) -> Brought {
    let text = match source.ty.as_str() {
        _ if is_filled => None,
        "text" => Some(source.field_str("text").unwrap_or_default()),
        "choice" => Some(chosen_option(source)),
        "dupload" => {
            let document = source.field_str("document").unwrap_or_default();
            if port == "text" { document_text(&document) } else { Some(document) }
        }
        _ => None,
    };
    match text {
        None => Brought::Later,
        Some(text) if is_quiet_text(source, port, Some(&Value::from(text.as_str()))) => Brought::Nothing,
        Some(text) => Brought::Text(text),
    }
}

/// What all wires into this port bring. Which of two texts comes, only the run
/// can tell.
pub(crate) fn brought_to(port: &str, wires: &[&Link], text_of: &dyn Fn(&Link) -> Brought) -> Brought {
    let mut texts = wires.iter().filter(|link| link.to_port == port).map(|link| text_of(link)).filter(|text| *text != Brought::Nothing);
    let Some(first) = texts.next() else { return Brought::Nothing };
    // Two wires can bring the same one.
    if texts.all(|text| text == first) { first } else { Brought::Later }
}

fn setting_wires<'l>(ty: &str, wires: &[&'l Link]) -> Vec<&'l Link> {
    wires.iter().copied().filter(|link| is_setting_port(ty, &link.to_port)).collect()
}

/// Fails when a wire that is sure to bring a text goes into a setting, and no
/// list says what the model takes.
pub(crate) fn refuse_unread(ty: &str, wires: &[&Link], is_sure: impl Fn(&Link) -> bool) -> Result<()> {
    if setting_wires(ty, wires).into_iter().any(is_sure) { Err(unread()) } else { Ok(()) }
}

/// The model that a step will run, or None when an earlier step still has to
/// name it. `wires` are those into its fields.
pub(crate) fn planned_model(node: &Node, wires: &[&Link], text_of: &dyn Fn(&Link) -> Brought) -> Option<String> {
    let name = match brought_to("model", wires, text_of) {
        Brought::Later => return None,
        Brought::Nothing => node.field_str("model").unwrap_or_default(),
        Brought::Text(name) => name,
    };
    Some(model_id(node, &name))
}

/// The saved values below these wires, read as they are without a wire.
pub(crate) fn stored_settings<'l>(node: &Node, wires: impl Iterator<Item = &'l Link>, defaults: bool) -> Changes {
    let plain = wires.map(|link| &link.to_port).filter(|port| option_key(port).is_none());
    plain.filter_map(|port| Some((port.clone(), stored_field(node, port, defaults)?))).collect()
}

/// Whether a saved setting would be left out, or go under a name the model
/// may not read, without its catalog entry. Use the same settings readers
/// as the requests so defaults and explicit overrides agree.
pub(crate) fn needs_entry(node: &Node, model: Option<&str>, wires: &[&Link], text_of: &dyn Fn(&Link) -> Brought) -> bool {
    let Some(kind @ ("image" | "video" | "audio" | "model3d")) = list_of(&node.ty) else { return false };
    let mut changes = Changes::new();
    let options = node.fields.get("modelOpts").and_then(Value::as_object);
    if model != Some(model_of(node).as_str()) {
        // A wire can name another model. The settings saved for the first
        // one must then be fitted to the new one.
        if (kind == "image" && !is_unset(node.fields.get("size")))
            || (kind != "audio" && options.is_some_and(|options| options.values().any(|value| !is_unset(Some(value)))))
        {
            return true;
        }
        changes.insert("model".into(), Some(model.unwrap_or_default().into()));
    }
    // Stand-ins for values another step still has to write. The ports read
    // as model settings already ask for a list.
    for (port, any) in [("steps", "1"), ("guidance", "1"), ("negativePrompt", "any"), ("promptExpansion", "true"), ("output", "times")] {
        if !wires.iter().any(|wire| wire.to_port == port) || is_setting_port(&node.ty, port) {
            continue;
        }
        let value = match brought_to(port, wires, text_of) {
            Brought::Nothing => continue,
            Brought::Later => any.into(),
            Brought::Text(text) => text,
        };
        changes.insert(port.to_owned(), Some(value.into()));
    }
    let own = with_changes(node, changes);
    match kind {
        "image" => {
            let mut taken = model_opts(&own);
            // An explicit aspect on the step may override a copied one.
            taken.retain(|key, _| key != "aspect_ratio" && image_option(key));
            image_settings(&own, None, &taken, || None).needs_row()
        }
        "video" => {
            matches!(model, Some("kling-4.0" | "vidu-q4"))
                || ["aspect", "duration"].iter().any(|key| !is_unset(own.fields.get(*key)))
                || video_settings(&own, None, &Map::new()).needs_row()
                || SOUND_SWITCHES.iter().any(|key| options.and_then(|opts| opts.get(*key)).is_some_and(|value| !value.is_null()))
        }
        "audio" if own.ty == "transcribe" => model != Some(crate::long_recording::QWEN_ASR)
            && matches!(Output::of(own.fields.get("output")), Ok(Output::Times | Output::Srt | Output::Speakers)),
        "audio" => needs_audio_row(&own),
        _ => false,
    }
}

/// The list that this step waits for because its model is not in it. Without
/// it nothing says how to read a text for a setting, or whether the model
/// takes a voice sample, a picture or a video. Chat uses a supplied list
/// without requesting one. `counts` also covers other details, such as
/// how many pictures the model makes, or how to ask for a job.
pub(crate) fn missing_list(ty: &str, model: Option<&str>, wires: &[&Link], catalog: Option<&Value>, counts: bool) -> Option<&'static str> {
    let kind = list_of(ty).filter(|kind| !matches!(*kind, "chat" | "decision"))?;
    let has_sample = ty == "tts" && wires.iter().any(|link| link.to_port == "audio");
    let asks_for_sampler = has_sample && model.is_none_or(|model| is_unknown_sampler(model, catalog));
    let automatic = ty == "transcribe" && model == Some(crate::long_recording::QWEN_ASR);
    if !counts && (automatic || setting_wires(ty, wires).is_empty()) && !asks_for_sampler && !brings_music_file(ty, wires) {
        return None;
    }
    let is_missing = match model.map(|model| if ty == "model3d" && model.is_empty() { MODEL3D_DEFAULT } else { model }) {
        Some(model) => !model.is_empty() && catalog.and_then(|catalog| cat_item(catalog, kind, model)).is_none(),
        None => catalog.and_then(|catalog| catalog[kind].as_array()).is_none_or(Vec::is_empty),
    };
    is_missing.then_some(kind)
}

/// The step for this model with the texts that are known, and the ports whose
/// wire is settled that way. Fails for a wire that is sure to stop the step.
pub(crate) fn planned_settings<'n>(
    node: &'n Node, model: &str, wires: &[&'n Link], text_of: &dyn Fn(&Link) -> Brought, catalog: Option<&Value>,
) -> Result<(Cow<'n, Node>, Vec<&'n str>)> {
    let settings = setting_wires(&node.ty, wires);
    let mut known: Vec<&str> = wires.iter().map(|link| link.to_port.as_str()).filter(|port| *port == "model").collect();
    if settings.is_empty() && known.is_empty() {
        return Ok((Cow::Borrowed(node), known));
    }
    let mut changes = stored_settings(node, settings.iter().copied(), true);
    changes.insert("model".into(), Some(model.into()));
    let planned = with_changes(node, changes);
    let (changes, _) = wired_model::fit(catalog, node, &planned, &["model"]);
    let mut planned = with_changes(&planned, changes).into_owned();
    let kit = SettingKit::new(&node.ty, &model_of(&planned), catalog);
    let mut texts: Vec<(String, String)> = Vec::new();
    for link in &settings {
        let port = link.to_port.as_str();
        if known.contains(&port) {
            continue; // Another wire into the same port.
        }
        if let Some(kit) = &kit {
            check_option_wire(port, kit)?;
        }
        let brought = brought_to(port, &settings, text_of);
        // An option that only other models have is left out, whatever the text.
        let is_foreign = kit.as_ref().zip(option_key(port)).is_some_and(|(kit, key)| !kit.has(key));
        if brought != Brought::Later || is_foreign {
            known.push(port);
        }
        if let Brought::Text(text) = brought {
            texts.push((port.to_owned(), text));
        }
    }
    fill_wired_settings(&mut planned, &texts, kit.as_ref())?;
    Ok((Cow::Owned(planned), known))
}

/// Fails when one of these wires, which bring the yes or no of a step, goes
/// into a switch of this model.
pub(crate) fn refuse_answers(node: &Node, model: &str, wires: &[&Link], catalog: Option<&Value>) -> Result<()> {
    let settings = setting_wires(&node.ty, wires);
    if settings.is_empty() {
        return Ok(());
    }
    let own = with_changes(node, Changes::from([("model".to_owned(), Some(model.into()))]));
    let Some(kit) = SettingKit::new(&own.ty, &model_of(&own), catalog) else { return Ok(()) };
    settings.iter().try_for_each(|link| check_switch_wire(&link.to_port, &kit, &own))
}

/// What the wires into the fields of this step are sure to bring, for steps
/// whose fields are read before the run. The settings that
/// [`planned_settings`] reads are not among them.
pub(crate) fn brought_fields(node: &Node, wires: &[&Link], text_of: &dyn Fn(&Link) -> Brought, defaults: bool) -> Result<Changes> {
    let mut changes = Changes::new();
    for port in wires.iter().map(|link| &link.to_port).filter(|port| !is_setting_port(&node.ty, port)) {
        let value = match brought_to(port, wires, text_of) {
            Brought::Later => continue,
            Brought::Nothing => stored_field(node, port, defaults).unwrap_or_else(|| node.fields.get(port).cloned()),
            Brought::Text(text) => wired_field(node, port, &text.into())?,
        };
        changes.insert(port.clone(), value);
    }
    time_limit(changes.get("timeoutMs").and_then(Option::as_ref))?;
    Ok(changes)
}
