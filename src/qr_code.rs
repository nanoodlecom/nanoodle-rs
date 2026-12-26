//! QR code: what it holds, and which picture it fits on. The black and white
//! look is drawn here (see [`crate::local_media`]). The other looks, and a code
//! with a texture, a color or a picture of its own, are drawn by the website's
//! own module in a browser (see [`crate::page_drawing`]).

mod writer;

pub(crate) use writer::squares;

use crate::inputs::Inputs;
use crate::json_text::readable;
use crate::known_picture::KnownPicture;
use crate::nodes::NodeOutcome;
use crate::page_drawing::{draw_qr, word};
use crate::step::Step;
use crate::texture_recipe::is_texture_mix;
use crate::unset::{js_space, js_trim};
use crate::values::{object, truthy};
use crate::{local_media, ErrorCode, NanoodleError, Node, Result};
use serde_json::Value;

const NO_TEXT: &str = "Type a link or some text for the QR code.";
const TOO_LONG: &str = "That’s too long for a QR code. Use a shorter link.";
const TOO_SMALL: &str = "The picture is too small for this QR code. Use a larger picture or a shorter link.";
/// The most bytes that a code holds: those of version 20 with level M.
const MOST: usize = 666;

/// The endings that make a link of a name typed without https://. The same as
/// in `page-assets/qr/qr.mjs`, which cannot be asked before a browser runs.
const ENDINGS: &str = " com org net edu gov info biz io ai app dev co me tv gg xyz shop store site online cafe page link bio art studio agency cloud \
    tech club uk us ca au nz ie de fr es pt it nl be ch at dk se no fi pl cz gr eu jp kr cn in br mx ar cl za ";

/// What the code will hold: the text without outer spaces, and with https://
/// in front of a bare domain. Fails when no code can hold it.
pub(crate) fn contents(text: &str) -> Result<String> {
    let text = readable(js_trim(text));
    let fits = |text: String| if text.len() <= MOST { Ok(text) } else { Err(NanoodleError::with_code(ErrorCode::InvalidInput, TOO_LONG)) };
    if text.is_empty() {
        return Err(NanoodleError::with_code(ErrorCode::MissingInput, NO_TEXT));
    }
    let text = fits(text.into_owned())?;
    if is_bare_link(&text) { fits(format!("https://{text}")) } else { Ok(text) }
}

/// A domain, perhaps with a port and a path, and nothing in front of it.
fn is_bare_link(text: &str) -> bool {
    let (host, rest) = text.split_at(text.find(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '.')).unwrap_or(text.len()));
    let path = match rest.strip_prefix(':') {
        Some(port) if port.starts_with(|c: char| c.is_ascii_digit()) => port.trim_start_matches(|c: char| c.is_ascii_digit()),
        Some(_) => return false,
        None => rest,
    };
    let Some((names, ending)) = host.rsplit_once('.') else { return false };
    let is_name = |name: &str| !name.is_empty() && !name.starts_with('-') && !name.ends_with('-');
    if !names.split('.').all(is_name) || ending.len() < 2 || !ending.bytes().all(|b| b.is_ascii_alphabetic())
        || !(path.is_empty() || path.starts_with(['/', '?', '#']) && !path.contains(js_space))
    {
        return false;
    }
    // "end.Start" is a missing space.
    let is_sentence = host.as_bytes().windows(4)
        .any(|part| part[0].is_ascii_lowercase() && part[1] == b'.' && part[2].is_ascii_uppercase() && part[3].is_ascii_lowercase());
    let is_known = || ENDINGS.split(' ').any(|known| known == ending.to_ascii_lowercase());
    let is_www = || host.get(..4).is_some_and(|start| start.eq_ignore_ascii_case("www."));
    !is_sentence && (is_known() || is_www() || !path.is_empty() && !host.contains(|c: char| c.is_ascii_uppercase()))
}

pub(crate) fn is_plain(node: &Node) -> bool {
    word(node.fields.get("look")) == "plain"
}

/// Does this code have more of its own than a look: a texture or a color of a
/// side, or a picture for one? `has` says whether a port brings something.
pub(crate) fn has_own_sides(node: &Node, has: impl Fn(&str) -> bool) -> bool {
    has("material") || has("background")
        || ["codeTexture", "codeColor", "backTexture", "backColor"].iter().any(|field| truthy(node.fields.get(*field)).is_some())
}

/// Refuse a texture that was not made by the Texture maker, or not saved
/// whole. A picture on the port takes its place.
pub(crate) fn check_sides(node: &Node, has: impl Fn(&str) -> bool) -> Result<()> {
    for (field, port) in [("codeTexture", "material"), ("backTexture", "background")] {
        let is_broken = match node.fields.get(field) {
            Some(Value::Object(recipe)) => !is_texture_mix(recipe),
            own => own.is_some_and(Value::is_array),
        };
        if is_broken && !has(port) {
            return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, format!(
                "{field} does not hold a whole Texture maker recipe. Make the texture again, or choose one by its name."
            )));
        }
    }
    Ok(())
}

/// The error of a look that lacks its browser, with the way out that needs
/// none.
pub(crate) fn or_plain(error: NanoodleError) -> NanoodleError {
    let end = if error.message.ends_with('.') { "" } else { "." };
    let message = format!("{}{end} Or set look to plain: that QR code needs no other program, unless it lies on an SVG.", error.message);
    NanoodleError { message, ..error }
}

/// Pixels of one square of a code of `n` squares a side, on a picture whose
/// shorter side is `short`.
pub(crate) fn square_size(short: u32, n: usize) -> Result<usize> {
    let cell = ((f64::from(short) * 0.3 / n as f64 + 0.5) as usize).max(6);
    if (cell * n) as f64 > f64::from(short) * 0.6 {
        return Err(NanoodleError::with_code(ErrorCode::MediaFailed, TOO_SMALL));
    }
    Ok(cell)
}

/// Refuse a picture that is sure to be too small for the code of this step's
/// text. It holds for every look.
pub(crate) fn check_picture(node: &Node, picture: &KnownPicture) -> Result<()> {
    let Some(short) = picture.short else { return Ok(()) };
    square_size(short, squares(&contents(&node.field_str("text").unwrap_or_default())?).0).map(drop)
}

pub(crate) fn run_qr(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let is_own = has_own_sides(node, |port| inputs.text(port).is_some());
    if is_plain(node) && !is_own {
        let code = local_media::plain_qr(&node.field_str("text").unwrap_or_default(), inputs.text("image"), &word(node.fields.get("place")))?;
        return Ok(NodeOutcome::Done(object("image", code)));
    }
    let (code, note) = draw_qr(node, inputs).map_err(|e| if e.code == Some(ErrorCode::MissingTool) && !is_own { or_plain(e) } else { e })?;
    if let Some(note) = note {
        step.warn(ErrorCode::QrColors, note);
    }
    Ok(NodeOutcome::Done(object("image", code)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(text: &str) -> (Option<ErrorCode>, String) {
        contents(text).map_err(|e| (e.code, e.message)).unwrap_err()
    }

    #[test]
    fn the_way_out_is_a_sentence_of_its_own() {
        for reason in ["could not reach Chromium", "install Chromium."] {
            let message = or_plain(NanoodleError::new(reason)).message;
            assert!(message.starts_with("could not reach Chromium. Or set look") || message.starts_with("install Chromium. Or set look"), "{message}");
        }
    }

    #[test]
    fn a_text_that_no_code_can_hold_is_refused() {
        for text in ["x".repeat(666), "é".repeat(333), format!("example.com/{}", "x".repeat(646))] {
            assert!(squares(&contents(&text).unwrap()).0 == 105, "version 20");
        }
        for text in ["x".repeat(667), "é".repeat(334), format!("example.com/{}", "x".repeat(647)), "a.".repeat(2_000_000)] {
            assert_eq!(refusal(&text), (Some(ErrorCode::InvalidInput), TOO_LONG.into()));
        }
        for none in ["", " \n\u{feff}"] {
            assert_eq!(refusal(none), (Some(ErrorCode::MissingInput), NO_TEXT.into()));
        }
        // Half of a character takes the place of U+FFFD.
        let half = crate::json_text::stand_in(0xD800).to_string();
        assert_eq!(contents(&format!(" {half} ")).unwrap(), "\u{fffd}");
        assert!(contents(&half.repeat(222)).is_ok());
        assert!(contents(&half.repeat(223)).is_err());
    }

    /// For every length of text, a square has at least 6 pixels and the tile
    /// at most 60 % of the short side.
    #[test]
    fn a_picture_that_is_too_small_is_refused() {
        for length in 1..=MOST {
            let n = squares(&"x".repeat(length)).0;
            let least = (n * 10) as u32;
            assert_eq!(square_size(least, n).unwrap(), 6, "{length} bytes");
            assert_eq!(square_size(least - 1, n).unwrap_err().message, TOO_SMALL, "{length} bytes");
        }
        assert_eq!(square_size(1001, 37).unwrap(), 8);
    }
}
