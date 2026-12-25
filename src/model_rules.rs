//! What single models need that no catalog says. Data, and beside it the
//! matching where the other executors write a regular expression. The names
//! and the order are those of the JavaScript executor's `model-rules.mjs`,
//! so the two can be compared line by line. (Prompt lengths:
//! `prompt_caps.rs`.)

// ---- chat ----

/// Chat models without sampling or thinking controls: temperature and
/// reasoning_effort are left out.
pub(crate) const FIXED_SAMPLING_MODELS: &[&str] = &["google/gemini-4-carbon"];

// ---- Decide ----

/// Decision models NanoGPT took away, and the one that took over.
pub(crate) const RETIRED_DECIDE_MODELS: &[(&str, &str)] = &[("perplexity/pplx-decider-v1.1-27b", "perplexity/pplx-decider-v1.2")];

// ---- images ----

/// Image models that take their shape as aspect_ratio beside a size in
/// megapixels, and the shape sent when the step has none. Only these: a
/// leftover `aspect` must not go to any other model.
pub(crate) const ASPECT_RATIO_MODELS: &[(&str, &str)] = &[("bria/fibo-generate-1.5/text-to-image", "1:1")];

/// Edit models that need a fixed, ordered set of pictures. No catalog field
/// declares this. The first role is the `image` port, the second `image2`.
pub(crate) const IMG_INPUT_ROLES: &[(&str, &[&str])] = &[("flux-pro/v1/vto", &["person", "garment"])];

/// Models whose pictures are always SVG.
pub(crate) const SVG_MODELS: &[&str] = &["ideogram/vector", "recraft-ai/recraft-vectorize/image-to-vector"];

// ---- 3D models ----

/// Mesh models that also build from scratch. A wired mesh goes with
/// input_mode "mesh", and only that mode needs one.
pub(crate) const MESH_MODE_MODELS: &[&str] = &["hyper3d/lowpoly"];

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
/// parameters. `flux-2-klein|flux-3/klein/(?:base/)?text-to-image|
/// minimax-h3/(?:text-to-image|image-edit)|p-h3-image|(?:^|[-/])lora(?:$|[-/])`,
/// without `inpaint`. Expects the id in lowercase.
pub(crate) fn image_model_takes_lora(id: &str) -> bool {
    const PARTS: [&str; 6] = [
        "flux-2-klein", "flux-3/klein/text-to-image", "flux-3/klein/base/text-to-image",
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

/// What a table says about a model.
pub(crate) fn lookup<T: Copy>(table: &[(&str, T)], key: &str) -> Option<T> {
    table.iter().find(|(listed, _)| *listed == key).map(|(_, value)| *value)
}
