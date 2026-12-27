//! The settings that a text wire can fill, by step type. A Choice, a Text, a
//! Decide or a chat model sets a length, a shape, a voice or an option of the
//! model that way. How the text is read: `wired_settings.rs`.

use crate::spec::node_spec;

fn setting_ports(ty: &str) -> &'static [&'static str] {
    match ty {
        "image" | "edit" | "inpaint" => &["size", "aspect", "variations", "seed"],
        "tvideo" | "ivideo" | "vedit" | "lipsync" => &["resolution", "aspect", "size", "duration", "fps", "num_samples"],
        "music" => &["duration", "num_samples", "seed", "response_format", "instrumental"],
        "remix" => &["duration", "response_format", "music_mode", "strength", "repainting_start", "repainting_end"],
        "tts" => &["voice", "language", "speed", "response_format"],
        "transcribe" => &["language"],
        "trim" | "extractaudio" | "trimvideo" => &["start", "length"],
        "overlayvideo" => &["scale", "x", "y", "start"],
        "lettering" | "vlettering" => &["x", "y"],
        "llm" => &["temperature", "showThinking"],
        "resize" => &["width", "height"],
        _ => &[],
    }
}

/// Does this step also take a wire into one option of its model, on the port
/// `modelOpts.` and its key?
pub(crate) fn takes_options(ty: &str) -> bool {
    node_spec(ty).is_some_and(|spec| spec.wireable_options)
}

/// The key of the model option that a port fills, if it fills one.
pub(crate) fn option_key(port: &str) -> Option<&str> {
    let key = port.strip_prefix("modelOpts.")?;
    let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    (key.bytes().next().is_some_and(plain) && key.bytes().all(|b| plain(b) || b == b'-')).then_some(key)
}

pub(crate) fn is_setting_port(ty: &str, port: &str) -> bool {
    setting_ports(ty).contains(&port) || takes_options(ty) && option_key(port).is_some()
}
