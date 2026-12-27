//! What is known of a picture before the run, so that a step that is sure to
//! fail with it is refused while nothing has been paid for.

use crate::image_options::row_options;
use crate::media::{data_url_bytes, sniff_mime};
use crate::nodes::model_of;
use crate::values::{js_string, truthy};
use crate::video::model_opts;
use crate::{cat_item, Node};
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct KnownPicture {
    /// It is sure to have no see-through parts.
    pub solid: bool,
    /// The pixels of its shorter side, which a stored rotation does not
    /// change.
    pub short: Option<u32>,
}

/// The same from the first bytes of a `data:` URL. Nothing for a link and for
/// a kind that is not looked into.
pub(crate) fn picture_head(url: &str) -> KnownPicture {
    let Ok((bytes, _)) = data_url_bytes(url) else { return KnownPicture::default() };
    let known = match sniff_mime(&bytes) {
        "image/png" => png(&bytes),
        "image/jpeg" => jpeg(&bytes),
        "image/webp" => webp(&bytes),
        _ => None,
    };
    known.unwrap_or_default() // it may be cut off
}

fn part<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn shorter(width: u32, height: u32) -> Option<u32> {
    Some(width.min(height)).filter(|short| *short > 0)
}

fn png(bytes: &[u8]) -> Option<KnownPicture> {
    let number = |at| part(bytes, at).map(u32::from_be_bytes);
    if part(bytes, 12)? != *b"IHDR" {
        return None;
    }
    // The kinds without a channel for opacity. One color can still be clear.
    let mut solid = [0, 2, 3].contains(bytes.get(25)?);
    let mut at = 33_usize;
    while solid && at + 12 <= bytes.len() {
        match &part(bytes, at + 4)? {
            b"IDAT" => break,
            b"tRNS" => solid = false,
            _ => at = at.saturating_add(12 + number(at)? as usize),
        }
    }
    Some(KnownPicture { solid, short: shorter(number(16)?, number(20)?) })
}

/// Segments before the picture data: FF, marker, big-endian size that counts
/// itself.
fn jpeg(bytes: &[u8]) -> Option<KnownPicture> {
    let number = |at| part(bytes, at).map(u16::from_be_bytes).map(u32::from);
    let mut at = 2;
    while at + 9 <= bytes.len() && bytes[at] == 0xff {
        match bytes[at + 1] {
            0xff => at += 1, // padding
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                return Some(KnownPicture { solid: true, short: shorter(number(at + 7)?, number(at + 5)?) });
            }
            _ => at += 2 + number(at + 2)? as usize,
        }
    }
    Some(KnownPicture { solid: true, short: None })
}

/// Of a plain lossy WebP. In the other kinds some parts may be clear.
fn webp(bytes: &[u8]) -> Option<KnownPicture> {
    let side = |at| part(bytes, at).map(|side| u32::from(u16::from_le_bytes(side)) & 0x3fff);
    (part(bytes, 12)? == *b"VP8 ").then_some(KnownPicture { solid: true, short: shorter(side(26)?, side(28)?) })
}

/// Is the picture that this step makes sure to be a JPEG, which has no
/// see-through parts?
pub(crate) fn makes_jpeg(node: &Node, catalog: Option<&Value>) -> bool {
    let model = model_of(node);
    let row = catalog.and_then(|catalog| cat_item(catalog, "image", &model)).cloned().unwrap_or_else(|| json!({ "id": model }));
    let usual = || row_options(&row).into_iter().find(|(name, _)| name == "output_format").and_then(|(_, option)| option.default);
    let format = truthy(model_opts(node).get("output_format")).cloned().or_else(usual);
    format.is_some_and(|format| ["jpg", "jpeg"].iter().any(|jpeg| js_string(&format).eq_ignore_ascii_case(jpeg)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::bytes_to_data_url;

    fn head(bytes: &[u8]) -> KnownPicture {
        picture_head(&bytes_to_data_url(bytes, None))
    }

    fn png_of(kind: u8, chunks: &[&[u8; 4]]) -> Vec<u8> {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x01\x2c\0\0\0\xc8\x08".to_vec();
        png.extend([kind, 0, 0, 0, 1, 2, 3, 4]);
        for name in chunks {
            png.extend([0, 0, 0, 2]);
            png.extend(*name);
            png.extend([0; 6]);
        }
        png
    }

    const JPEG: &[u8] = b"\xff\xd8\xff\xe0\0\x04ab\xff\xff\xc4\0\x03a\xff\xc2\0\x11\x08\0\xc8\x01\x2c\x03";

    #[test]
    fn the_shorter_side_and_what_is_sure_to_be_solid() {
        let known = |solid, short| KnownPicture { solid, short };
        for kind in [0, 2, 3] {
            assert_eq!(head(&png_of(kind, &[b"PLTE", b"IDAT", b"tRNS"])), known(true, Some(200)));
            assert_eq!(head(&png_of(kind, &[b"PLTE", b"tRNS", b"IDAT"])), known(false, Some(200)), "a clear color");
        }
        for kind in [4, 6] {
            assert_eq!(head(&png_of(kind, &[b"IDAT"])), known(false, Some(200)), "a channel for opacity");
        }
        assert_eq!(head(JPEG), known(true, Some(200)));
        let webp = |kind: &[u8]| [b"RIFF\x20\0\0\0WEBP", kind, b"\x14\0\0\0\0\0\0\x9d\x01\x2a\x2c\x01\xc8\x40"].concat();
        assert_eq!(head(&webp(b"VP8 ")), known(true, Some(200)));
        assert_eq!(head(&webp(b"VP8L")), KnownPicture::default());
        assert_eq!(head(&webp(b"VP8X")), KnownPicture::default());
        assert_eq!(head(b"GIF89a\x2c\x01\xc8\0"), KnownPicture::default());
    }

    #[test]
    fn a_file_that_is_cut_off_or_no_picture_says_nothing_it_cannot_know() {
        for file in [JPEG, &png_of(2, &[b"PLTE", b"IDAT"])] {
            for length in 0..file.len() {
                assert!([None, Some(200)].contains(&head(&file[..length]).short), "{length} bytes");
            }
        }
        // The first bytes count, not the stated type.
        assert!(picture_head(&bytes_to_data_url(b"\xff\xd8\xff\xe0\0\x10", Some("image/png"))).solid);
        for none in ["", "https://files.example/a.jpg", "data:image/png,%", "data:text/plain,hello"] {
            assert_eq!(picture_head(none), KnownPicture::default(), "{none}");
        }
    }
}
