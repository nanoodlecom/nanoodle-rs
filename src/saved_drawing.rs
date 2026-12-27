//! The picture of a Draw 2D step carries the script that drew it, so that a
//! later step can change the drawing. The page of that step writes and reads
//! it. Here a run is refused for a picture without one.

use crate::media::data_url_bytes;
use crate::{json_text, ErrorCode, NanoodleError, Result};

/// The start of the iTXt chunk that holds the script: its key, no compression,
/// no language and no translated key.
const HEAD: &[u8] = b"nanoodle\0\0\0\0\0";

/// Fails when this `data:` URL is no drawing of a Draw 2D step.
pub(crate) fn check_drawing(url: &str) -> Result<()> {
    let has_code = data_url_bytes(url).ok().and_then(|(bytes, _)| {
        let kept = json_text::parse(&String::from_utf8_lossy(note(&bytes)?)).ok()?;
        Some(kept["code"].is_string())
    });
    if has_code == Some(true) {
        return Ok(());
    }
    Err(NanoodleError::with_code(
        ErrorCode::InvalidInput, "the wired drawing holds no code to change. Wire the image of a Draw 2D step here, and any other picture into image",
    ))
}

/// What a PNG holds behind `HEAD`.
fn note(bytes: &[u8]) -> Option<&[u8]> {
    let mut rest = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n")?;
    loop {
        // A length, a type, the data and a checksum.
        let (length, tail) = rest.split_first_chunk::<4>()?;
        let (chunk, tail) = tail.split_at_checked(4 + u32::from_be_bytes(*length) as usize)?;
        rest = tail.split_at_checked(4)?.1;
        if let Some(text) = chunk.strip_prefix(b"iTXt").and_then(|data| data.strip_prefix(HEAD)) {
            return Some(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::bytes_to_data_url;

    fn chunk(ty: &[u8; 4], data: &[u8]) -> Vec<u8> {
        [&(data.len() as u32).to_be_bytes()[..], ty, data, &[0; 4]].concat()
    }

    #[test]
    fn a_drawing_is_a_png_that_holds_a_script() {
        let png = |note: &[u8]| [b"\x89PNG\r\n\x1a\n".to_vec(), chunk(b"IHDR", &[0; 13]), chunk(b"iTXt", note), chunk(b"IEND", &[])].concat();
        let kept = |text: &str| png(&[HEAD, text.as_bytes()].concat());
        let is_drawing = |bytes: &[u8]| check_drawing(&bytes_to_data_url(bytes, Some("image/png"))).is_ok();
        assert!(is_drawing(&kept(r#"{"code":"draw()","art":{}}"#)));
        for other in [kept(r#"{"code":1}"#), kept("[]"), kept("null"), kept("{"), png(b"other\0\0\0\0\0{\"code\":\"\"}"), b"no picture".to_vec()] {
            assert!(!is_drawing(&other));
        }
        let whole = kept(r#"{"code":""}"#);
        let note_ends = whole.len() - 12 - 4;
        for length in 0..whole.len() {
            assert_eq!(is_drawing(&whole[..length]), length >= note_ends + 4, "{length} bytes");
        }
        assert!(check_drawing("data:image/png;base64,***").is_err());
    }
}
