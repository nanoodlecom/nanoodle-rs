//! The longest sound that a video model takes. A longer one is refused by the
//! provider, so it is not sent.

use crate::fitted_sound::sound_ports;
use crate::inputs::Inputs;
use crate::linked_sound::linked_seconds;
use crate::local_media::{sound_seconds, stated_seconds, Tracks};
use crate::media::data_url_bytes;
use crate::nodes::model_of;
use crate::unset::js_space;
use crate::values::{has_prefix, number, truthy};
use crate::video::{model_opts, parameters};
use crate::video_jobs::{fabric_terms, fabric_versions, is_sound_job, longest_talk};
use crate::wording::is_word;
use crate::{cat_item, stop, ErrorCode, NanoodleError, Node, Result};
use serde_json::Value;

/// Encoders round a length up a little.
const SPARE_SECONDS: f64 = 0.2;

/// The number of seconds or minutes at the start of this text, in seconds, and
/// what follows it.
fn length_at(text: &str) -> Option<(f64, &str)> {
    let digits = text.find(|c: char| !c.is_ascii_digit()).filter(|digits| *digits > 0)?;
    let (count, rest) = (text[..digits].parse::<f64>().ok()?, text[digits..].trim_start_matches(js_space));
    let (seconds, rest) = match rest.strip_prefix("second") {
        Some(rest) => (count, rest),
        None => (count * 60.0, rest.strip_prefix("minute")?),
    };
    let rest = rest.strip_prefix('s').unwrap_or(rest);
    (!rest.starts_with(is_word)).then_some((seconds, rest))
}

/// The lengths in seconds that a text names as an upper limit: "up to 30
/// seconds", "at most 2 minutes", "2–15 seconds".
fn lengths_in(text: &str) -> Vec<f64> {
    let text = text.to_ascii_lowercase();
    let (mut found, mut rest, mut before) = (Vec::new(), text.as_str(), None);
    while let Some(first) = rest.chars().next() {
        let range = || rest.strip_prefix(|c: char| c.is_ascii_digit())?.trim_start_matches(js_space).strip_prefix(['–', '-']);
        let whole_word = || rest.strip_prefix("to").filter(|_| !before.is_some_and(is_word));
        let after = rest.strip_prefix("up to").or_else(|| rest.strip_prefix("at most")).or_else(range).or_else(whole_word);
        match after.and_then(|after| length_at(after.trim_start_matches(js_space))) {
            Some((seconds, after)) => {
                found.push(seconds);
                before = rest[..rest.len() - after.len()].chars().next_back();
                rest = after;
            }
            None => {
                before = Some(first);
                rest = &rest[first.len_utf8()..];
            }
        }
    }
    found
}

/// Is this the name of a limit for sounds, such as `max_audio_seconds`?
fn is_limit(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    let named = key.strip_prefix("max").map(|rest| rest.strip_prefix("imum").unwrap_or(rest)).and_then(|rest| rest.strip_prefix('_'));
    let unit = named.and_then(|named| named.split_once("audio")).map_or("", |(_, unit)| unit);
    unit.ends_with("seconds") || unit.ends_with("duration")
}

/// The limit in seconds that a catalog row states. `maximum_billable_duration`
/// is none: a longer sound runs and costs no more.
fn longest_sound(row: &Value) -> Option<f64> {
    truthy(row["capabilities"].get("audio_input"))?;
    if let Some(longest) = longest_talk(row) {
        return Some(longest);
    }
    let lists = [&row["pricing"], &row["supported_parameters"]].into_iter().filter_map(Value::as_object).flatten();
    if let Some(most) = lists.filter(|(key, _)| is_limit(key)).filter_map(|(_, value)| number(value)).find(|most| *most > 0.0) {
        return Some(most);
    }
    let own = ["audio", "audio_url", "audioUrl"].iter().find_map(|key| truthy(parameters(row).get(*key)));
    let described = own.and_then(|own| own["description"].as_str()).map(lengths_in).unwrap_or_default();
    // One sentence can name a length for a clip and a greater one for the
    // sound.
    let in_sentences = || {
        let about = row["description"].as_str().unwrap_or_default().to_ascii_lowercase();
        let ends: Vec<usize> = about.match_indices('.').map(|(at, _)| at + 1).filter(|at| about[*at..].starts_with(js_space)).collect();
        let mut start = 0;
        let sentences = ends.into_iter().chain([about.len()]).map(|end| &about[std::mem::replace(&mut start, end)..end]);
        // LongCat trims the clip to its billing ceiling. That number in the
        // model description is not a refusal limit on the recording.
        let pricing = &row["pricing"];
        let trimmed = pricing["maximum_billable_duration"].as_f64().filter(|limit| {
            row["id"] == "longcat-avatar-1.6" && *limit > 0.0 && (about.contains("longer audio is trimmed")
                || pricing["billing"].as_str().is_some_and(|text| text.to_ascii_lowercase().contains("longer audio is trimmed")))
        });
        let named = sentences.flat_map(|sentence| sentence.split('\n')).filter(|line| line.contains("audio") || line.contains("voice")).flat_map(lengths_in);
        named.filter(|seconds| Some(*seconds) != trimmed).reduce(f64::max)
    };
    described.first().copied().or_else(in_sentences).filter(|most| *most > 0.0)
}

/// The limit for this step, and the sounds that it holds for: the voices of an
/// avatar and the sound of a video, but no references. None when there is no
/// limit.
fn limited<'a>(node: &Node, wired: &[(&'a str, &'a str)], catalog: Option<&Value>, version_known: bool) -> Result<Option<(f64, Vec<&'a str>)>> {
    if !matches!(node.ty.as_str(), "tvideo" | "ivideo" | "vedit" | "lipsync") {
        return Ok(None);
    }
    let Some(row) = catalog.and_then(|catalog| cat_item(catalog, "video", &model_of(node))) else { return Ok(None) };
    // New lips for a clip end with the shorter of the two, so their sound can
    // be longer.
    if node.ty == "vedit" && is_sound_job(&model_opts(node), Some(row)) {
        return Ok(None);
    }
    let cap = |terms: &Value| terms["maximum_duration"].as_f64().filter(|limit| limit.is_finite() && *limit > 0.0);
    let longest = if let Some(versions) = fabric_versions(&node.ty, row).filter(|_| !version_known) {
        // An earlier step still chooses the version. Refuse only if every
        // version declares a limit and the recording exceeds all of them.
        versions.values().try_fold(0.0_f64, |most, terms| Some(most.max(cap(terms)?)))
    } else {
        let version = node.fields.get("modelOpts").and_then(|options| options.get("version"));
        fabric_terms(&node.ty, row, version)?.and_then(cap).or_else(|| longest_sound(row))
    };
    let Some(most) = longest else { return Ok(None) };
    let ports = sound_ports(node, wired, catalog)?;
    let goes_out = |port: &str| node.ty == "lipsync" && port == "audio" || ports.contains(&port);
    let sounds = ["audio", "audio2"].iter().filter(|port| goes_out(port)).filter_map(|port| wired.iter().find(|(own, _)| own == port));
    Ok(Some((most, sounds.map(|(_, url)| *url).collect())))
}

fn check(seconds: Option<f64>, most: f64) -> Result<()> {
    match seconds.filter(|seconds| *seconds > most + SPARE_SECONDS) {
        Some(seconds) => Err(NanoodleError::with_code(ErrorCode::UnsupportedModelInput, format!(
            "This audio is {} s long. The model takes up to {most} s. Trim the audio or pick another model.", seconds.ceil()
        ))),
        None => Ok(()),
    }
}

/// Before the run: the files that the graph holds, as long as their bytes say.
pub(crate) fn check_held_length(node: &Node, media: &[(&str, &str)], catalog: Option<&Value>, version_known: bool) -> Result<()> {
    let held: Vec<(&str, &str)> = media.iter().copied().filter(|(_, url)| has_prefix(url, "data:")).collect();
    let Some((most, sounds)) = limited(node, &held, catalog, version_known)? else { return Ok(()) };
    sounds.into_iter().try_for_each(|url| check(stated_seconds(&data_url_bytes(url)?.0, Tracks::All), most))
}

/// In the step: all of them. One that cannot be measured goes out, and the
/// provider decides.
pub(crate) fn check_sound_length(node: &Node, inputs: &Inputs, catalog: Option<&Value>) -> Result<()> {
    let Some((most, sounds)) = limited(node, &inputs.filled(), catalog, true)? else { return Ok(()) };
    for url in sounds {
        let seconds = if has_prefix(url, "data:") {
            data_url_bytes(url).and_then(|(bytes, _)| sound_seconds(&bytes, url))
        } else {
            linked_seconds(url, "").map(Some)
        };
        stop::current().check()?;
        check(seconds.ok().flatten(), most)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Map};

    #[test]
    fn a_text_names_the_longest_length() {
        for (text, lengths) in [
            ("Up to 30 seconds of speech", vec![30.0]), ("at most 2 minutes, or up to 5 minute clips", vec![120.0, 300.0]), ("2–15 seconds", vec![15.0]),
            ("from 5 to 60 s", vec![]), ("from 5 to 60 seconds", vec![60.0]), ("photo 60 seconds, 3 - 4 secondary", vec![]), ("up to 10 to 20 seconds", vec![20.0]),
        ] {
            assert_eq!(lengths_in(text), lengths, "{text}");
        }
    }

    #[test]
    fn a_row_states_its_limit_in_one_of_several_places() {
        let of = |mut row: Value| {
            row["capabilities"] = json!({ "audio_input": true });
            longest_sound(&row)
        };
        assert_eq!(of(json!({ "pricing": { "maximum_audio_duration": "30" }, "supported_parameters": { "max_audio_seconds": 20 } })), Some(30.0));
        assert_eq!(of(json!({ "pricing": { "maximum_billable_duration": 30, "max_seconds_audio": 5 } })), None);
        assert_eq!(of(json!({ "supported_parameters": { "parameters": { "audio": { "description": "A voice, up to 15 seconds." } } } })), Some(15.0));
        assert_eq!(of(json!({ "description": "Clips of up to 90 seconds. Takes audio of 2-30 seconds, at most 1 minute.\nUp to 5 minutes." })), Some(60.0));
        assert_eq!(longest_sound(&json!({ "pricing": { "max_audio_seconds": 30 } })), None);
    }

    #[test]
    fn a_longcat_billing_ceiling_leaves_explicit_audio_limits_in_force() {
        let mut row = json!({
            "id": "longcat-avatar-1.6", "capabilities": { "audio_input": true },
            "description": "Clips are limited to 64 seconds; longer audio is trimmed.",
            "pricing": { "maximum_billable_duration": 64 }
        });
        assert_eq!(longest_sound(&row), None);
        row["id"] = "other".into();
        assert_eq!(longest_sound(&row), Some(64.0));
        row["id"] = "longcat-avatar-1.6".into();
        row["pricing"]["maximum_billable_duration"] = 60.into();
        assert_eq!(longest_sound(&row), Some(64.0));
        row["pricing"]["maximum_billable_duration"] = 64.into();
        row["description"] = "Audio up to 64 seconds.".into();
        assert_eq!(longest_sound(&row), Some(64.0));
        row["pricing"]["billing"] = "Longer audio is trimmed.".into();
        assert_eq!(longest_sound(&row), None);
        row["supported_parameters"] = json!({ "parameters": { "audio": { "description": "Audio up to 64 seconds." } } });
        assert_eq!(longest_sound(&row), Some(64.0));
        row["pricing"]["maximum_input_audio_seconds"] = 75.into();
        assert_eq!(longest_sound(&row), Some(75.0));
    }

    #[test]
    fn a_portrait_talks_as_long_as_its_own_limit_says() {
        // Mono at 8 kHz, 8 bits.
        let wav = |seconds: u32| {
            let (length, rate) = (8000 * seconds, 8000_u32.to_le_bytes());
            let head = [b"RIFF", &(length + 36).to_le_bytes()[..], b"WAVEfmt ", &16_u32.to_le_bytes(), &[1, 0, 1, 0], &rate, &rate, &[1, 0, 8, 0], b"data", &length.to_le_bytes()];
            crate::media::bytes_to_data_url(&[head.concat(), vec![0; length as usize]].concat(), Some("audio/wav"))
        };
        let row = |id: &str, mode: &str, pricing: Value| {
            let mut row = json!({ "id": id, "capabilities": { "audio_input": true, "image_to_video": true }, "pricing": pricing, "supported_parameters": { "parameters": {
                "audio": { "description": "Talking Avatar follows the supplied audio for 1–180 seconds; Lipsync dubs up to 60 seconds." }, "video": {},
            } } });
            row["supported_parameters"]["parameters"][mode] = json!({ "options": [{ "value": "auto" }, { "value": "talking-avatar" }, { "value": "lipsync" }] });
            row
        };
        let catalog = json!({ "video": [
            row("seedance", "mode", json!({ "talking_avatar": { "per_second_by_resolution": { "720p": 0.5 }, "max_duration": 120 } })),
            row("wan", "mode", json!({ "talking_avatar_per_second_by_resolution": { "720p": 0.1 }, "maximum_billable_duration": 45 })),
            row("p-video", "generation_mode", json!({ "per_second": 0.04, "lipsync": { "per_second": 0.025 } })),
        ] });
        let check = |ty: &str, model: &str, seconds: u32, options: Value| {
            let fields = Map::from_iter([("model".into(), model.into()), ("modelOpts".into(), options)]);
            let node = Node { id: "n".into(), ty: ty.into(), fields, name: None, unknown: false };
            check_held_length(&node, &[("image", "https://m.example/a.png"), ("audio", &wav(seconds))], Some(&catalog), true)
        };
        for (model, longest) in [("seedance", 120), ("wan", 45), ("p-video", 180)] {
            check("lipsync", model, longest, json!({})).unwrap();
            let error = check("lipsync", model, longest + 1, json!({})).unwrap_err();
            assert!(error.code == Some(ErrorCode::UnsupportedModelInput) && error.message.contains(&format!("takes up to {longest} s")), "{model}: {error}");
        }
        // New lips end with the clip.
        check("vedit", "p-video", 200, json!({ "generation_mode": "lipsync" })).unwrap();
    }
}
