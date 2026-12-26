//! What single models need that no catalog says. Data, and beside it the
//! matching where the other executors write a regular expression. The names
//! and the order are those of the JavaScript executor's `model-rules.mjs`,
//! so the two can be compared line by line. (Prompt lengths:
//! `prompt_caps.rs`.)

use crate::unset::js_space;
use crate::values::has_prefix;
use serde_json::{json, Map, Value};

// ---- chat ----

/// Chat models without sampling or thinking controls: temperature and
/// reasoning_effort are left out.
pub(crate) const FIXED_SAMPLING_MODELS: &[&str] = &["google/gemini-4-carbon"];

/// Chat models whose temperature NanoGPT ignores: OpenAI's reasoning models
/// but not their chat versions, its search models, and the one above.
/// `(^|/)(azure-)?o[134](-|$)|(^|/)gpt-5(?![.\d-]*chat)|(^|/)gpt-latest$|
/// -search-preview$|^google/gemini-4-carbon$`
pub(crate) fn ignores_temperature(model: &str) -> bool {
    let is_locked = |name: &str| {
        let reasoning = name.strip_prefix("azure-").unwrap_or(name).strip_prefix(['o']).and_then(|rest| rest.strip_prefix(['1', '3', '4']));
        let newer = name.strip_prefix("gpt-5").map(|rest| rest.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | '-')));
        reasoning.is_some_and(|rest| rest.is_empty() || rest.starts_with('-')) || newer.is_some_and(|rest| !rest.starts_with("chat")) || name == "gpt-latest"
    };
    is_locked(model) || model.match_indices('/').any(|(at, _)| is_locked(&model[at + 1..]))
        || model.ends_with("-search-preview") || model == "google/gemini-4-carbon"
}

// ---- Decide ----

/// Decision models NanoGPT took away, and the one that took over.
pub(crate) const RETIRED_DECIDE_MODELS: &[(&str, &str)] = &[("perplexity/pplx-decider-v1.1-27b", "perplexity/pplx-decider-v1.2")];

// ---- images ----

/// Image models that take their shape as aspect_ratio beside a size in
/// megapixels, and the shape sent when the step has none. Only for a run
/// without a catalog row, and only these: a leftover `aspect` must not go to
/// any other model.
pub(crate) const ASPECT_RATIO_MODELS: &[(&str, &str)] = &[("bria/fibo-generate-1.5/text-to-image", "1:1")];

/// Settings that the provider documents and its catalog leaves out, as of
/// 2026-12-25, by name and in the form of `supported_parameters`. What a
/// catalog row declares itself comes first (`image_options.rs`).
pub(crate) fn undeclared_image_options(model: &str) -> Map<String, Value> {
    let ground = json!({ "values": ["auto", "opaque", "transparent"], "default": "auto" });
    let quality = |levels: &[&str], default: &str| json!({ "values": levels, "default": default });
    let options = match model {
        "gpt-image-1" => json!({ "quality": quality(&["low", "medium", "high"], "high"), "background": ground }),
        "gpt-image-2" => json!({ "quality": quality(&["low", "medium", "high"], "medium") }),
        model if model.starts_with("openai/gpt-image-2.5/") => json!({ "quality": quality(&["low", "medium", "high", "xhigh", "max"], "high"), "background": ground }),
        "ideogram/vector" => json!({
            "vector_operation": { "values": ["generate", "convert"], "default": "generate" },
            "mode": { "values": ["default", "simple"], "default": "default", "applies_to": ["convert"] },
        }),
        _ => Value::Null,
    };
    if let Value::Object(options) = options { options } else { Map::new() }
}

/// Sizes that a picture model takes beside the resolutions in its catalog
/// row.
pub(crate) const EXTRA_IMAGE_SIZES: &[(&str, &[&str])] = &[("gpt-image-2.6-flare", &["960x960"]), ("gpt-image-2.6-sunburst", &["960x960"])];

/// Edit models that need a fixed, ordered set of pictures. No catalog field
/// declares this. The first role is the `image` port, the second `image2`.
pub(crate) const IMG_INPUT_ROLES: &[(&str, &[&str])] = &[
    ("flux-pro/v1/vto", &["person", "garment"]),
    ("google/virtual-try-on", &["person", "garment"]),
    ("bria/virtual-try-on", &["person", "garment"]),
    ("bria/product-holding", &["person", "product"]),
];

/// Picture models that work from the picture alone, as their catalog rows say
/// (prompt_length not_applicable). They get no instruction, also without a
/// catalog.
pub(crate) const NO_PROMPT_MODELS: [&str; 24] = [
    "bria/upscale-exact", "bria/rmbg-3", "google/virtual-try-on", "recraft-ai/recraft-creative-upscale", "recraft-ai/recraft-crisp-upscale",
    "topaz/restore/image", "topaz-transparent-upscale", "topaz-denoise-max", "topaz-super-focus", "birefnet/v2", "marigold-v2", "Cropper",
    "ideogram-v3-remove-text", "vosr2/image", "seedvr2-image", "clarity-ai-crystal-upscaler", "clarity-ai-pro-upscaler",
    "clarity-ai-flux-upscaler", "clarity-ai-creative-upscaler", "flux-pro/v1/erase", "bria/fibo-edit-1.5/eraser", "Upscaler", "ghiblify",
    "background-remover",
];

/// Edit models that read an instruction at most as a hint. A blank one is fine
/// and is not sent. So is one for a vector drawing that is only converted.
pub(crate) fn has_optional_prompt(model: &str) -> bool {
    const MODELS: [&str; 6] = [
        "bria/remove-background-guided", "bria/fibo-edit-1.5/expand", "bytedance/seedream-v5.5/layer-decomposition",
        "bytedance/seedream/v5/flash/layerize", "kandinsky/image-sr-2.0", "depth-pro-2/image",
    ];
    let id = model.to_ascii_lowercase();
    MODELS.contains(&id.as_str()) || id.contains("upscal")
}

/// The longest long and short side of a picture, for models that say so in
/// their description only.
pub(crate) const PICTURE_SIDES: &[(&str, (f64, f64))] = &[("bytedance/dreamactor-v2", (1920.0, 1080.0))];

/// Models whose pictures are always SVG.
pub(crate) const SVG_MODELS: &[&str] = &["ideogram/vector", "recraft-ai/recraft-vectorize/image-to-vector"];

// ---- 3D models ----

/// Mesh models that also build from scratch. A wired mesh goes with
/// input_mode "mesh", and only that mode needs one.
pub(crate) const MESH_MODE_MODELS: &[&str] = &["hyper3d/lowpoly"];

/// Models that make one kind of file, which is no GLB.
pub(crate) const ONE_MESH_FORMAT: &[(&str, &str)] = &[("meshy/print/multi-color", "3MF"), ("tripo3d/splat", "SPLAT"), ("speridlabs/idol", "PLY")];

/// Models that make an FBX when their switch `quad` is on.
pub(crate) const FBX_QUADS: &[&str] = &["tripo3d/v2.5", "tripo3d/h3.0", "tripo3d/p2", "tripo3d/convert"];

// ---- LoRA ----

/// Words that must all be in a model id, and the way it takes LoRAs, None
/// for not at all. The first row that fits decides.
pub(crate) const LORA_FAMILIES: &[(&[&str], Option<&str>)] = &[
    (&["spicy"], None),
    (&["p-h3-image"], Some("ph3")),
    (&["p-image"], Some("pimage")),
    (&["klein"], Some("flux2klein")),
    (&["flux-2"], Some("flux2dev")),
    (&["z-image"], Some("zimage")),
    (&["ltx"], Some("ltx")),
    (&["minimax-h3"], Some("h3")),
    (&["anima", "lora"], Some("anima")),
    (&["qwen-image-2.1", "lora"], Some("qwen21")),
    (&["lora", "krea"], Some("krea")),
    (&["lora"], Some("flux")),
];

/// Families that take several, as lora_url_1, lora_scale_1, … The others
/// take one.
pub(crate) const LORA_SLOTS: &[(&str, usize)] = &[
    ("flux2dev", 4), ("flux2klein", 3), ("zimage", 3), ("ltx", 3), ("krea", 3), ("h3", 3), ("anima", 3), ("qwen21", 3), ("ph3", 3),
];

/// A video model of a known family takes LoRAs. An image model must also be
/// one of these: some of a family's edit and base models refuse the
/// parameters. `flux-2-klein|flux-3/klein/(?:base/)?(?:text-to-image|edit-image)|
/// minimax-h3/(?:text-to-image|image-edit)|p-h3-image|(?:^|[-/])lora(?:$|[-/])`,
/// without `inpaint`. Expects the id in lowercase.
pub(crate) fn image_model_takes_lora(id: &str) -> bool {
    const PARTS: [&str; 8] = [
        "flux-2-klein", "flux-3/klein/text-to-image", "flux-3/klein/base/text-to-image", "flux-3/klein/edit-image", "flux-3/klein/base/edit-image",
        "minimax-h3/text-to-image", "minimax-h3/image-edit", "p-h3-image",
    ];
    !id.contains("inpaint") && (PARTS.iter().any(|part| id.contains(part)) || id.split(['-', '/']).any(|word| word == "lora"))
}

// ---- AIR ids: custom-civitai, and catalog models named by their AIR ----

pub(crate) const CUSTOM_AIR_MODEL: &str = "custom-civitai";
pub(crate) const AIR_PREFIXES: [&str; 3] = ["persona:", "civitai:", "runware:"];

/// FLUX-family models are guidance-distilled (CFG=1), so a negative prompt
/// has no effect and is left out: 100/101 FLUX.1, 103/104 depth and canny,
/// 106 kontext, 107 krea, 111 SRPO, 160 Flex.1, 400 FLUX.2 and klein.
pub(crate) const AIR_NO_NEGATIVE: [&str; 9] = ["100", "101", "103", "104", "106", "107", "111", "160", "400"];

// ---- video and music ----

/// How many samples a model makes.
#[derive(Clone, Copy)]
pub(crate) struct SampleCount<'a> {
    /// The request key and the field in the graph.
    pub key: &'a str,
    pub min: f64,
    pub max: f64,
    pub default: Option<f64>,
}

/// Models that bill every sample they make, by the start of their id, for a
/// run without a catalog row.
pub(crate) const SAMPLE_COUNT_MODELS: &[(&str, SampleCount)] =
    &[("mirelo-ai/sfx2", SampleCount { key: "num_samples", min: 1.0, max: 4.0, default: Some(2.0) })];

// ---- audio ----

/// Native music endpoints take the text as prompt; lyrics stay separate.
/// `(?:^|/)(?:prompt-to-song|generate-bgm)$|(?:^|/)mureka-ai/[^/]+/generate-song$|^minimax/music-3$`
pub(crate) fn takes_audio_prompt(model: &str) -> bool {
    let id = model.to_ascii_lowercase();
    let mut end = id.rsplit('/');
    match end.next() {
        Some("prompt-to-song" | "generate-bgm") => true,
        Some("generate-song") => end.next().is_some_and(|name| !name.is_empty()) && end.next() == Some("mureka-ai"),
        _ => id == "minimax/music-3",
    }
}

/// Yue2 takes it as style, beside lyrics (and audio for music-to-music).
/// `yue2-3b/(?:text|music)-to-music$`
pub(crate) fn takes_audio_style(model: &str) -> bool {
    let id = model.to_ascii_lowercase();
    id.ends_with("yue2-3b/text-to-music") || id.ends_with("yue2-3b/music-to-music")
}

/// Song models that refuse a request without lyrics.
/// `/(?:generate|extend)-song$|yue2-3b/(?:text|music)-to-music$`
pub(crate) fn needs_lyrics(model: &str) -> bool {
    let id = model.to_ascii_lowercase();
    id.ends_with("/generate-song") || id.ends_with("/extend-song") || takes_audio_style(model)
}

/// Sound effect models, told by their id or their name in the catalog.
/// Nothing is sung there: lyrics and instrumental are left out.
/// `(^|[/\s._-])sfx|sound[\s_-]?effects?`
pub(crate) fn makes_sound_effects(names: &str) -> bool {
    let names = names.to_ascii_lowercase();
    let starts = |at: usize| names[..at].chars().next_back().is_none_or(|c| js_space(c) || "/._-".contains(c));
    names.match_indices("sfx").any(|(at, _)| starts(at)) || names.match_indices("sound").any(|(at, sound)| {
        let rest = &names[at + sound.len()..];
        rest.strip_prefix(|c| js_space(c) || "_-".contains(c)).unwrap_or(rest).starts_with("effect")
    })
}

/// The file types a model makes, under its own key.
#[derive(Clone, Copy)]
pub(crate) struct AudioFormat {
    pub key: &'static str,
    pub values: &'static [&'static str],
    /// The one it makes without the key.
    pub default: &'static str,
}

/// Models with their own key for the file type, by the start of their id. For
/// a run without a catalog row.
pub(crate) const AUDIO_FORMAT_MODELS: &[(&str, AudioFormat)] =
    &[("mirelo-ai/sfx2", AudioFormat { key: "upload_audio_format", values: &["wav", "mp3", "aac", "flac"], default: "wav" })];

/// Speech models that take a language. For a run without a catalog row.
/// `qwen[^/]*tts|seed-(?:speech-)?tts|^async/tts-pro|^heygen/heygen-voice`
pub(crate) fn takes_audio_language(model: &str) -> bool {
    let id = model.to_ascii_lowercase();
    id.split('/').any(|part| part.split_once("qwen").is_some_and(|(_, rest)| rest.contains("tts")))
        || ["seed-tts", "seed-speech-tts"].iter().any(|part| id.contains(part))
        || ["async/tts-pro", "heygen/heygen-voice"].iter().any(|start| id.starts_with(start))
}

/// Of those, by the start of their id: the language that the editor used to
/// fill in by itself. The others have a default, which is "Auto" or blank.
pub(crate) const FILLED_IN_LANGUAGES: &[(&str, &str)] = &[("heygen/heygen-voice", "ar")];

/// Keys that order more than one track. The steps keep one, so none is ever
/// sent. `^n$|^number_of_songs$|generation_count|num_?songs|song_?count`
pub(crate) fn orders_songs(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    matches!(key.as_str(), "n" | "number_of_songs")
        || ["generation_count", "numsongs", "num_songs", "songcount", "song_count"].iter().any(|part| key.contains(part))
}

/// Covers a hosted source given as audio_url; other remix models take it as
/// audio.
pub(crate) const AUDIO_URL_MODELS: &[&str] = &["minimax/music-cover"];

/// How a speech model takes the recording whose voice it copies.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct VoiceSample<'c> {
    /// The request key it goes out under.
    pub key: &'c str,
    /// Only as a public link, because the provider opens it itself.
    pub link: bool,
    /// The model has no voices of its own.
    pub only: bool,
}

/// Speech models that copy the voice of a recording although the catalog does
/// not say so. It also calls Zonos 2 and Chatterbox voice cloners, but the
/// provider refuses them.
pub(crate) const VOICE_SAMPLES: &[(&str, VoiceSample)] = &[
    ("voxtral-mini-tts-3-0", VoiceSample { key: "ref_audio", link: false, only: false }),
    ("f5-tts", VoiceSample { key: "ref_audio_url", link: true, only: true }),
];

/// What a table says about a model.
pub(crate) fn lookup<T: Copy>(table: &[(&str, T)], key: &str) -> Option<T> {
    table.iter().find(|(listed, _)| *listed == key).map(|(_, value)| *value)
}

/// The same for a table that lists how ids start, in any case.
pub(crate) fn lookup_start<T: Copy>(table: &[(&str, T)], id: &str) -> Option<T> {
    table.iter().find(|(start, _)| has_prefix(id, start)).map(|(_, value)| *value)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the patterns of nanoodle-js say of the same names.
    #[test]
    fn names_are_matched_like_the_patterns_of_the_reference() {
        for name in ["mirelo-ai/SFX2", "sfx", "x/my sfx", "Sound Effects 3", "a/sound_effect", "a/soundeffect"] {
            assert!(makes_sound_effects(name), "{name}");
        }
        for name in ["", "x/misfx", "a/sound--effects", "a/sound design effects"] {
            assert!(!makes_sound_effects(name), "{name}");
        }
        for model in ["Qwen/Qwen3-TTS", "x/qwen-3.5-omni-tts-2", "x/seed-tts-2", "x/seed-speech-tts", "async/tts-pro-1", "heygen/heygen-voice-2"] {
            assert!(takes_audio_language(model), "{model}");
        }
        for model in ["qwen/omni/tts", "tts-qwen", "x/async/tts-pro", "x/heygen/heygen-voice", "seedtts"] {
            assert!(!takes_audio_language(model), "{model}");
        }
        for model in ["o1", "x/o3-mini", "azure-o4", "x/azure-o1-pro", "gpt-5", "x/gpt-5.2-pro", "gpt-latest", "gpt-4o-search-preview", "google/gemini-4-carbon"] {
            assert!(ignores_temperature(model), "{model}");
        }
        for model in ["o2", "o1x", "xo1", "O1", "gpt-5-chat", "x/gpt-5.1-chat-latest", "gpt-latest-2", "x/google/gemini-4-carbon", "gpt-4o", "azure-x/o"] {
            assert!(!ignores_temperature(model), "{model}");
        }
        for (model, needs) in [("a/Generate-Song", true), ("a/extend-song", true), ("generate-song", false), ("a/generate-song-2", false), ("yue2-3b/text-to-music", true)] {
            assert_eq!(needs_lyrics(model), needs, "{model}");
        }
    }
}
