//! The voice sample of a Speech step: some models copy the voice of a
//! recording that is wired in. The key it goes out under is in the catalog
//! row, or known from live runs (`VOICE_SAMPLES` in `model_rules.rs`).

use crate::audio_params::extra_json;
use crate::local_media::{sample_file, INLINE_IMAGE_BUDGET};
use crate::media::sound_format;
use crate::model_rules::{lookup, VoiceSample, VOICE_SAMPLES};
use crate::nodes::model_of;
use crate::step::Step;
use crate::unset::js_trim;
use crate::values::has_prefix;
use crate::wired_settings::unread;
use crate::{cat_item, ErrorCode, NanoodleError, Node, Result};
use serde_json::{Map, Value};

/// How a model takes the recording. None when it copies no voice, or nothing
/// says.
fn sample_of<'c>(model: &str, row: Option<&'c Value>) -> Option<VoiceSample<'c>> {
    let listed = row.and_then(|row| row["supported_parameters"].as_object()).into_iter().flatten();
    let mut listed = listed.filter(|(key, value)| {
        let kind = key.strip_prefix("ref").map(|rest| rest.strip_prefix("erence").unwrap_or(rest));
        matches!(kind, Some("_audio" | "_audio_url")) && (value.is_object() || value.is_array())
    });
    match listed.next() {
        Some((key, value)) => Some(VoiceSample { key, link: key.ends_with("_url"), only: value["required"] == true }),
        None => lookup(VOICE_SAMPLES, model),
    }
}

fn row_of<'c>(catalog: Option<&'c Value>, model: &str) -> Option<&'c Value> {
    cat_item(catalog?, "audio", model)
}

/// Does the list of models have to say whether this one takes a sample?
pub(crate) fn is_unknown_sampler(model: &str, catalog: Option<&Value>) -> bool {
    let row = row_of(catalog, model);
    row.is_none() && sample_of(model, row).is_none()
}

/// Is this value of a request a sample? Every value counts that JavaScript
/// takes for a yes, so a list or an object does too.
fn is_sample(value: Option<&Value>) -> bool {
    value.is_some_and(|value| !value.is_null() && *value != false && *value != "" && value.as_f64() != Some(0.0))
}

/// Refuse a sample that this model cannot use, or its absence where the model
/// has no other voice. `sound` is what the wire brings, when there is one, and
/// None in it is not known yet. `known_extra`: extraJson is known, which can
/// hold a sample too.
pub(crate) fn check_voice_sample(node: &Node, sound: Option<Option<&str>>, known_extra: bool, catalog: Option<&Value>) -> Result<()> {
    let model = model_of(node);
    let row = row_of(catalog, &model);
    let sample = sample_of(&model, row);
    let name = row.and_then(|row| row["name"].as_str()).filter(|name| !name.is_empty()).unwrap_or(&model);
    let unsupported = |message: String| Err(NanoodleError::with_code(ErrorCode::UnsupportedModelInput, message));
    match (sound, sample) {
        (Some(_), None) if row.is_none() => Err(unread()),
        (Some(_), None) => unsupported(format!("{name} can’t use a voice sample. Pick another model.")),
        (Some(Some(sound)), Some(sample)) if sample.link && !sound.is_empty() && !has_prefix(js_trim(sound), "https:") => unsupported(format!(
            "{name} only takes a voice sample by public link. Give the Audio input a link instead of a file, or pick another model."
        )),
        (None, Some(sample)) if sample.only && known_extra && !is_sample(extra_json(node)?.get(sample.key)) => Err(NanoodleError::with_code(
            ErrorCode::MissingInput, format!("{name} needs a voice sample. Connect an Audio input with a public link to a recording."),
        )),
        _ => Ok(()),
    }
}

/// Is this sound a file that goes out itself and is no WAV? Then it is
/// measured first, and most are converted.
pub(crate) fn needs_converting(node: &Node, sound: &str, catalog: Option<&Value>) -> bool {
    let model = model_of(node);
    has_prefix(sound, "data:") && sample_of(&model, row_of(catalog, &model)).is_some_and(|sample| !sample.link) && sound_format(sound) != "wav"
}

/// The request keys of a Speech step with its sample: a link, or the file as
/// bare base64. It takes the place of the voice, also when extraJson holds it.
pub(crate) fn with_voice_sample(node: &Node, sound: Option<&str>, mut params: Map<String, Value>, step: &Step) -> Result<Map<String, Value>> {
    /// Plenty to copy a voice. More only makes the request larger.
    const SECONDS: f64 = 30.0;
    let model = model_of(node);
    let catalog = step.catalog.as_ref();
    let sound = sound.filter(|sound| !sound.is_empty());
    let Some(sample) = sample_of(&model, row_of(catalog, &model)) else { return Ok(params) };
    if let Some(sound) = sound {
        check_voice_sample(node, Some(Some(sound)), true, catalog)?;
        let sent = if sample.link {
            sound.to_owned()
        } else {
            let (file, was_cut) = sample_file(sound, SECONDS, INLINE_IMAGE_BUDGET)?;
            if was_cut {
                step.warn(ErrorCode::AudioTrimmed, "only the first 30 s of the voice sample were used: that is enough to copy a voice".into());
            }
            file.split_once(',').map(|(_, data)| data.to_owned()).unwrap_or_default()
        };
        params.insert(sample.key.to_owned(), sent.into());
    }
    if is_sample(params.get(sample.key)) {
        params.shift_remove("voice");
    }
    Ok(params)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_an_entry_of_its_own_names_the_key() {
        let of = |listed: Value| {
            let row = json!({ "supported_parameters": listed });
            sample_of("m", Some(&row)).map(|sample| (sample.key.to_owned(), sample.link, sample.only))
        };
        let link = of(json!({ "ref_audio": true, "reference_audio_url": { "required": true } }));
        assert_eq!(link, Some(("reference_audio_url".into(), true, true)));
        assert_eq!(of(json!({ "reference_audio": { "type": "string" } })), Some(("reference_audio".into(), false, false)));
        for odd in [
            json!({ "ref_audio": "yes" }), json!({ "ref_audio": null }), json!({ "my_ref_audio": {} }), json!({ "ref_audios": {} }), json!({}), json!(null),
            json!(5), json!([{}]),
        ] {
            assert_eq!(of(odd.clone()), None, "{odd}");
        }
    }

    #[test]
    fn extra_json_can_hold_a_sample_of_any_shape() {
        let is_enough = |sample: Value| {
            let extra = json!({ "ref_audio_url": sample }).to_string();
            let fields = Map::from_iter([("model".to_owned(), json!("f5-tts")), ("extraJson".to_owned(), extra.into())]);
            check_voice_sample(&Node { id: "s".into(), ty: "tts".into(), name: None, fields, unknown: false }, None, true, None).is_ok()
        };
        for sample in [json!("https://a.example/v.mp3"), json!(["https://a.example/v.mp3"]), json!({ "url": "u" }), json!(true), json!("0")] {
            assert!(is_enough(sample.clone()), "{sample}");
        }
        for nothing in [json!(null), json!(false), json!(0), json!("")] {
            assert!(!is_enough(nothing.clone()), "{nothing}");
        }
    }

    #[test]
    fn a_known_model_needs_no_list() {
        assert!(VOICE_SAMPLES.iter().all(|(model, _)| !is_unknown_sampler(model, None)));
        let listed = json!({ "audio": [{ "id": "some-voice" }] });
        assert!(is_unknown_sampler("some-voice", None) && !is_unknown_sampler("some-voice", Some(&listed)));
    }
}
