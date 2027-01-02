//! What a video model can do beside a plain clip: a portrait that talks, new
//! lips for a clip, the video of a 3D layout in the look of a picture. Its
//! catalog row says how to ask for such a job and which settings it has.
//! Asked for wrongly, the model makes another clip, at full price.

use crate::model_settings::video_settings;
use crate::values::{js_string, number, truthy, value_text};
use crate::video::parameters;
use crate::{ErrorCode, NanoodleError, Node, Result};
use serde_json::{Map, Value};
use std::borrow::Cow;

const TALK: &str = "talking-avatar";
const LAYOUT: &str = "layout-to-render";
pub(crate) const MAGIXX: &str = "magixx";
pub(crate) const OLD_MAGIXX: &str = "wavespeed-ai/magixx";
pub(crate) const FABRIC: &str = "veed-fabric-1.0";

/// The video service renamed MAGIXX. Old catalog rows and workflows still
/// describe the same job, but only the current ID may be submitted.
pub(crate) fn video_id(id: &str) -> &str {
    if id == OLD_MAGIXX { MAGIXX } else { id }
}

/// The option and its wire that switch these portraits between one and
/// two voices. A two-voice-only model has no such switch.
pub(crate) fn speaker_option(ty: &str, id: &str) -> Option<(&'static str, &'static str)> {
    match (ty, id) {
        ("lipsync", "longcat-avatar-1.6") => Some(("generation_mode", "modelOpts.generation_mode")),
        ("lipsync", "infinitetalk") => Some(("people", "modelOpts.people")),
        _ => None,
    }
}

/// MAGIXX cannot auto-detect a source clip. Video edit uses the edit job
/// unless an explicit mode or the task asks for an extension.
pub(crate) fn magixx_extends(options: &Options) -> bool {
    match options.get("mode").and_then(Value::as_str) {
        Some("video-extend") => true,
        None | Some("" | "auto") => options.get("task").is_some_and(|task| task == "extend"),
        _ => false,
    }
}

/// The settings that can name a job.
pub(crate) const JOB_KEYS: [&str; 2] = ["generation_mode", "mode"];

type Options = Map<String, Value>;

/// Two names used for the sound switch by different video models.
pub(crate) const SOUND_SWITCHES: [&str; 2] = ["generate_audio", "generateAudio"];

/// When a model lists just one name, use it. An explicit value under that
/// name wins, including false.
pub(crate) fn name_sound_switch(row: &Value, options: &mut Options) {
    let params = parameters(row);
    let [snake, camel] = SOUND_SWITCHES;
    for (key, other) in [(snake, camel), (camel, snake)] {
        if matches!(params[key]["type"].as_str(), Some("switch" | "boolean")) && truthy(params.get(other)).is_none()
            && options.get(other).is_some_and(|value| !value.is_null())
        {
            let saved = options.shift_remove(other).unwrap();
            if options.get(key).is_none_or(Value::is_null) {
                options.insert(key.into(), saved);
            }
            break;
        }
    }
}

/// Neither null nor an empty text.
pub(crate) fn is_set(value: &Value) -> bool {
    !value.is_null() && *value != ""
}

// ---- the settings of a row. Without one they are `Value::Null` ----

/// The values that a setting lists.
pub(crate) fn option_values(row: &Value, key: &str) -> Vec<String> {
    let options = parameters(row)[key]["options"].as_array().into_iter().flatten();
    options.map(|option| &option["value"]).filter(|value| is_set(value)).map(value_text).collect()
}

fn lists(row: &Value, key: &str, value: &str) -> bool {
    option_values(row, key).iter().any(|listed| listed == value)
}

/// Is `name` another name for this setting?
pub(crate) fn is_alias(row: &Value, key: &str, name: &str) -> bool {
    key == name || parameters(row)[key]["aliases"].as_array().is_some_and(|names| names.iter().any(|alias| alias == name))
}

/// The catalog's default of a setting.
pub(crate) fn default_of<'c>(row: &'c Value, key: &str) -> Option<&'c Value> {
    [&row["supported_parameters"]["defaults"][key], &parameters(row)[key]["default"]].into_iter().find(|value| !value.is_null())
}

/// What a setting is now: the saved value, else the catalog's default, else
/// the first option of a list. None when the row does not tell.
pub(crate) fn value_now(row: &Value, options: &Options, key: &str) -> Option<String> {
    let parameter = &parameters(row)[key];
    let ty = parameter["type"].as_str().unwrap_or_default();
    let first = || Some(&parameter["options"][0]["value"]).filter(|value| matches!(ty, "select" | "string" | "text") && !value.is_null());
    let value = options.get(key).filter(|value| is_set(value)).or_else(|| default_of(row, key)).or_else(first);
    value.map(js_string).or_else(|| matches!(ty, "switch" | "boolean").then(|| "false".into()))
}

/// Does a setting have one of these values now? One that the row does not
/// describe cannot be judged, so it counts.
pub(crate) fn is_one_of(row: &Value, options: &Options, key: &str, allowed: &Value) -> bool {
    let allowed = allowed.as_array().map_or(std::slice::from_ref(allowed), Vec::as_slice);
    value_now(row, options, key).is_none_or(|now| allowed.iter().any(|value| value_text(value) == now))
}

/// Does a setting apply with these options? `showWhen` names other settings
/// and the values they may have.
pub(crate) fn is_shown(row: &Value, options: &Options, key: &str) -> bool {
    parameters(row)[key]["showWhen"].as_object().into_iter().flatten().all(|(key, allowed)| is_one_of(row, options, key, allowed))
}

// ---- which job ----

/// The setting in which a model that makes plain clips offers to make a
/// portrait talk. An avatar step always asks for that.
pub(crate) fn talk_key(row: &Value) -> Option<&'static str> {
    JOB_KEYS.into_iter().find(|key| lists(row, key, TALK))
}

/// Is this the job of another model? It never stands for a setting of the
/// same name that means something else here.
pub(crate) fn is_other_talk(row: &Value, key: &str, value: &Value) -> bool {
    *value == TALK && talk_key(row) != Some(key)
}

/// Does the job work on one sound? A mode that the model of the row does not
/// list was saved for another one, and asks for nothing.
pub(crate) fn is_sound_job(options: &Options, row: Option<&Value>) -> bool {
    JOB_KEYS.into_iter().any(|key| {
        let job = options.get(key).map(js_string).filter(|job| [TALK, "lipsync"].contains(&job.as_str()));
        job.is_some_and(|job| row.is_none_or(|row| lists(row, key, &job)))
    })
}

pub(crate) fn is_layout_job(options: &Options) -> bool {
    options.get("mode").is_some_and(|mode| mode == LAYOUT)
}

/// Can only the row of the model tell how to ask for what this step wants?
/// `model` is None as long as a wire still has to name it.
pub(crate) fn needs_video_list(ty: &str, model: Option<&str>, options: &Options) -> bool {
    // Models that make plain clips and can make a portrait talk. A step saved
    // without the mode is known by these while there is no list.
    const TALKERS: [&str; 6] = [
        "bytedance/seedance-2.6", "bytedance/seedance-2.6-flash", "alibaba/happy-wan", "alibaba/happy-wan/prime", "pruna-ai/p-video-2-pro",
        "pruna-ai/p-video-2-pro/text-to-video",
    ];
    if !matches!(ty, "tvideo" | "ivideo" | "vedit" | "lipsync") {
        return false;
    }
    // Any unresolved model wire can choose MAGIXX. Ask for the list
    // before paying the writer if the caller did not supply one.
    let Some(model) = model else { return true };
    video_id(model) == MAGIXX || is_sound_job(options, None) || is_layout_job(options)
        || ty == "lipsync" && TALKERS.contains(&model)
}

// ---- the row for one job ----

/// A portrait talks for as long as the sound, in the shape of the picture,
/// and always with a sound.
fn is_for_talk(key: &str, parameter: &Value) -> bool {
    let makes_sound = || {
        let key = key.to_ascii_lowercase();
        let verb = key.strip_suffix("sound").map(|verb| verb.strip_suffix('_').unwrap_or(verb));
        key.contains("audio") || matches!(verb, Some("" | "generate" | "with" | "enable")) && !key.starts_with('_')
    };
    !matches!(key, "duration" | "seconds" | "aspect_ratio" | "orientation" | "resolution_ratio" | "size")
        && !(matches!(parameter["type"].as_str(), Some("switch" | "boolean")) && makes_sound())
}

/// The rates that a model lists for a talking portrait.
fn talk_rates(row: &Value) -> Option<&Map<String, Value>> {
    let pricing = &row["pricing"];
    truthy(pricing["talking_avatar"].get("per_second_by_resolution")).unwrap_or(&pricing["talking_avatar_per_second_by_resolution"]).as_object()
}

/// The longest sound that a talking portrait is made for, in seconds, where
/// the model has a price for that.
pub(crate) fn longest_talk(row: &Value) -> Option<f64> {
    let (key, pricing) = (talk_key(row), &row["pricing"]);
    let longest = [&pricing["talking_avatar"]["max_duration"], &pricing["maximum_billable_duration"]].into_iter().find(|longest| !longest.is_null());
    key.and(talk_rates(row)).and(longest).and_then(number).filter(|longest| *longest > 0.0)
}

/// The prices of the job, where it has its own.
fn job_prices<'c>(row: &'c Value, options: &Options, is_dub: bool) -> Option<&'c Value> {
    let pricing = &row["pricing"];
    if is_dub {
        return truthy(pricing.get("lipsync"));
    }
    let mode = options.get("mode").filter(|mode| !mode.is_null()).or_else(|| default_of(row, "mode"))?;
    truthy(pricing["modes"].get(value_text(mode)))
}

/// Older Fabric rows do not distinguish versions.
pub(crate) fn fabric_versions<'c>(ty: &str, row: &'c Value) -> Option<&'c Map<String, Value>> {
    if ty != "lipsync" || row["id"] != FABRIC {
        return None;
    }
    row["pricing"]["versions"].as_object().filter(|versions| !versions.is_empty())
}

/// Fabric's resolution choices and audio limit both depend on its version.
/// Only an absent version takes the default: even a null in modelOpts goes out.
pub(crate) fn fabric_terms<'c>(ty: &str, row: &'c Value, selected: Option<&Value>) -> Result<Option<&'c Value>> {
    let Some(versions) = fabric_versions(ty, row) else { return Ok(None) };
    let version = selected.or_else(|| row["pricing"].get("default_version")).or_else(|| default_of(row, "version"));
    let terms = version.map_or(Some("1.0"), Value::as_str).and_then(|key| versions.get(key)).filter(|terms| terms.is_object());
    terms.map(Some).ok_or_else(|| NanoodleError::with_code(ErrorCode::InvalidSetting, "Choose a listed Fabric version."))
}

/// Check the resolution that would actually go out. A fitted node setting
/// wins over a saved copy, and a pending wire can still change it.
pub(crate) fn check_fabric(node: &Node, row: &Value, options: &Options, known_resolution: bool) -> Result<()> {
    let Some(terms) = fabric_terms(&node.ty, row, options.get("version"))?.filter(|_| known_resolution) else { return Ok(()) };
    let Some(rates) = terms["per_second_by_resolution"].as_object().filter(|rates| !rates.is_empty()) else { return Ok(()) };
    let job = job_row(&node.ty, row, options);
    let settings = video_settings(node, Some(&job), options);
    if let Some(resolution) = settings.sent("resolution").or_else(|| options.get("resolution")) {
        if !resolution.as_str().is_some_and(|key| rates.contains_key(key)) {
            return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, "Choose a resolution supported by this Fabric version."));
        }
    }
    Ok(())
}

/// The catalog row as this step uses it: with the settings of its job, and
/// with the prices of that job where it has its own. The row itself for all
/// other jobs. `options` name the job that the wires ask for.
pub(crate) fn job_row<'c>(ty: &str, row: &'c Value, options: &Options) -> Cow<'c, Value> {
    // This row also serves the setting wires before the version is final.
    // Keep the full list so an explicit, incompatible pair can be refused.
    if let Ok(Some(terms)) = fabric_terms(ty, row, options.get("version")) {
        let resolution = &row["supported_parameters"]["parameters"]["resolution"];
        let default = &terms["default_resolution"];
        if resolution.is_object() && default.is_string() && resolution["default"] != *default {
            let mut job = row.clone();
            job["supported_parameters"]["parameters"]["resolution"]["default"] = default.clone();
            return Cow::Owned(job);
        }
    }
    let talks = talk_key(row).filter(|_| ty == "lipsync");
    if talks.is_none() && ty != "vedit" {
        return Cow::Borrowed(row);
    }
    let is_dub = talks.is_none() && is_sound_job(options, Some(row));
    let rates = talks.and_then(|_| talk_rates(row));
    let prices = match (talks, rates) {
        (Some(_), Some(_)) => Some(&Value::Null),
        (Some(_), None) => None,
        (None, _) => job_prices(row, options, is_dub),
    };
    let magixx_source = ty == "vedit" && row["id"].as_str().map(video_id) == Some(MAGIXX);
    let has_settings = talks.is_some() || is_dub || is_layout_job(options) || magixx_source;
    if prices.is_none() && !has_settings {
        return Cow::Borrowed(row);
    }
    let mut job = row.clone();
    if let Some(prices) = prices {
        job["pricing"] = prices.clone();
    }
    if has_settings {
        let mut now = options.clone();
        now.extend(talks.map(|key| (key.to_owned(), TALK.into())));
        let mut own = parameters(row).as_object().cloned().unwrap_or_default();
        own.retain(|key, parameter| is_shown(row, &now, key) && (talks.is_none_or(|talks| talks == key) || is_for_talk(key, parameter)));
        if magixx_source {
            own.shift_remove("aspect_ratio");
            if !magixx_extends(options) {
                own.shift_remove("duration");
            }
        }
        if let Some((rates, listed)) = rates.zip(own.get_mut("resolution").and_then(|resolution| resolution["options"].as_array_mut())) {
            listed.retain(|option| option.get("value").is_some_and(|value| rates.contains_key(&value_text(value))));
        }
        if !job["supported_parameters"].is_object() {
            job["supported_parameters"] = Value::Object(Map::new());
        }
        job["supported_parameters"]["parameters"] = own.into();
    }
    Cow::Owned(job)
}

/// The saved options that the job has a use for. The others were chosen for
/// another job. `job` is the row of [`job_row`].
pub(crate) fn job_options(ty: &str, row: &Value, job: &Value, options: &Options) -> Options {
    let has_own_sizes = ty == "lipsync" && talk_key(row).is_some() && talk_rates(row).is_some();
    let (all, own) = (parameters(row), parameters(job));
    let fits = |key: &str, value: &Value| match own.get(key) {
        None => all.get(key).is_none(),
        Some(_) => key != "resolution" || !has_own_sizes || lists(job, key, &js_string(value)),
    };
    options.iter().filter(|(key, value)| fits(key, value)).map(|(key, value)| (key.clone(), value.clone())).collect()
}

/// A model can read the link of a clip or a sound as a reference, and take
/// those of a job on one sound under names of their own. `wires` are what the
/// wires bring, `saved` the options, both under their names in the request.
pub(crate) fn name_files(row: &Value, saved: &mut Options, wires: &mut Vec<(&'static str, Value)>) {
    if !is_sound_job(saved, Some(row)) {
        return;
    }
    let has = |key: &str| truthy(parameters(row).get(key)).is_some();
    for (own, names) in [("video", ["videoUrl", "videoDataUrl"]), ("audio", ["audioUrl", "audioDataUrl"])] {
        let is_apart = has(own) && parameters(row).as_object().is_some_and(|all| all.keys().any(|key| key != own && is_alias(row, key, names[0])));
        if !is_apart {
            continue;
        }
        let wired = wires.iter().find(|(key, _)| names.contains(key)).map(|(_, value)| value.clone());
        wires.retain(|(key, _)| !names.contains(key));
        let kept = names.map(|name| saved.shift_remove(name)).into_iter().flatten().find(is_set);
        let file = wired.or_else(|| saved.get(own).filter(|value| !value.is_null()).cloned()).or(kept);
        saved.extend(file.filter(is_set).map(|file| (own.to_owned(), file)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn talker() -> Value {
        json!({ "id": "m", "supported_parameters": { "parameters": {
            "mode": { "options": [{ "value": "text-to-video" }, { "value": "talking-avatar" }] },
            "duration": { "type": "number" }, "with_sound": { "type": "switch" }, "generateAudio": { "type": "boolean" }, "ultrasound": { "type": "switch" },
            "voice": { "showWhen": { "mode": ["talking-avatar"] } }, "camera": { "showWhen": { "mode": "text-to-video" } },
            "resolution": { "options": [{ "value": "720p" }, { "value": 1080 }] },
        } }, "pricing": { "per_second": 1, "talking_avatar": { "per_second_by_resolution": { "1080": 2 }, "max_duration": 45 } } })
    }

    #[test]
    fn only_a_switch_with_one_listed_name_is_renamed() {
        let saved = json!({"generate_audio": false});
        let rename = |row: &Value, saved: &Value| {
            let mut options = saved.as_object().unwrap().clone();
            name_sound_switch(row, &mut options);
            Value::from(options)
        };
        let mut row = talker();
        assert_eq!(rename(&row, &saved), json!({"generateAudio": false}));
        assert_eq!(rename(&row, &json!({"generate_audio": false, "generateAudio": true})), json!({"generateAudio": true}));
        assert_eq!(rename(&row, &json!({"generate_audio": false, "generateAudio": null})), json!({"generateAudio": false}));
        row["supported_parameters"]["parameters"]["generate_audio"] = json!({"type":"switch"});
        assert_eq!(rename(&row, &saved), saved);
        let words = json!({"supported_parameters":{"generateAudio":{"type":"select"}}});
        assert_eq!(rename(&words, &saved), saved);
    }

    #[test]
    fn a_portrait_that_talks_has_settings_of_its_own() {
        let row = talker();
        let options = json!({ "resolution": "720p", "camera": "pan", "note": 1, "voice": "a" }).as_object().unwrap().clone();
        let job = job_row("lipsync", &row, &options);
        let kept: Vec<&String> = parameters(&job).as_object().unwrap().keys().collect();
        assert_eq!(kept, ["mode", "ultrasound", "voice", "resolution"]);
        assert_eq!(option_values(&job, "resolution"), ["1080"]);
        assert_eq!(Value::from(job_options("lipsync", &row, &job, &options)), json!({ "note": 1, "voice": "a" }));
        assert_eq!(longest_talk(&row), Some(45.0));
        assert!(matches!(job_row("tvideo", &row, &options), Cow::Borrowed(_)));
        assert!(matches!(job_row("vedit", &row, &options), Cow::Borrowed(_)));
    }

    #[test]
    fn the_clip_and_the_sound_of_new_lips_have_names_of_their_own() {
        let row = json!({ "supported_parameters": { "parameters": {
            "mode": { "options": [{ "value": "lipsync" }] }, "video": {}, "audio": {}, "reference_videos": { "aliases": ["videoUrl"] }, "audioUrl": {},
        } } });
        let mut saved = json!({ "mode": "lipsync", "audio": "old", "videoDataUrl": "kept" }).as_object().unwrap().clone();
        let mut wires = vec![("audioUrl", json!("https://a.b/c")), ("last_image", json!("d"))];
        name_files(&row, &mut saved, &mut wires);
        assert_eq!(Value::from(saved), json!({ "mode": "lipsync", "audio": "https://a.b/c", "video": "kept" }));
        assert_eq!(wires, [("last_image", json!("d"))]);
    }

    #[test]
    fn only_jobs_that_need_the_entry_of_their_model_wait_for_the_list() {
        let options = |options: Value| options.as_object().unwrap().clone();
        for ty in ["tvideo", "ivideo", "vedit", "lipsync"] {
            assert!(needs_video_list(ty, None, &Map::new()), "{ty}");
            assert!(!needs_video_list(ty, Some("plain"), &Map::new()), "{ty}");
        }
        assert!(!needs_video_list("image", None, &Map::new()));
        for model in ["bytedance/seedance-2.6", "alibaba/happy-wan/prime", "pruna-ai/p-video-2-pro"] {
            assert!(needs_video_list("lipsync", Some(model), &Map::new()), "{model}");
            assert!(!needs_video_list("tvideo", Some(model), &Map::new()), "{model}");
        }
        for (ty, chosen, waits) in [
            ("lipsync", json!({ "generation_mode": "single" }), false), ("lipsync", json!({ "mode": "talking-avatar" }), true),
            ("vedit", json!({ "generation_mode": "lipsync" }), true), ("vedit", json!({ "mode": "layout-to-render" }), true),
            ("image", json!({ "mode": "layout-to-render" }), false),
        ] {
            assert_eq!(needs_video_list(ty, Some("new"), &options(chosen.clone())), waits, "{ty} {chosen}");
        }
    }
}
