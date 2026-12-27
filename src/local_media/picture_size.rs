//! How large a picture is, and how large it may be for a model. The size is
//! read from the first bytes of a file, so nothing is decoded.

use super::picture::js_round;
use super::{png::png_size, sprite_orientation};
use crate::media::sniff_mime;
use crate::image_options::row_options;
use crate::model_rules::{lookup, PICTURE_SIDES};
use crate::model_settings::image_settings;
use crate::nodes::model_of;
use crate::values::number;
use crate::video::model_opts;
use crate::{Ctx, Node};
use serde_json::{json, Value};

/// Width and height.
pub(crate) type Size = (u32, u32);

/// Upright size of a PNG, JPEG, WebP or GIF. None for anything else, or a
/// damaged start.
pub(super) fn header_size(bytes: &[u8]) -> Option<Size> {
    let short = |at: usize| Some(u32::from(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?)));
    let (width, height) = match sniff_mime(bytes) {
        "image/png" => png_size(bytes)?,
        "image/gif" => (short(6)?, short(8)?),
        "image/jpeg" => jpeg_size(bytes)?,
        "image/webp" => {
            let long = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
            match bytes.get(12..16)? {
                b"VP8 " => (short(26)? & 0x3fff, short(28)? & 0x3fff),
                b"VP8L" => {
                    let sides = long(21)?;
                    ((sides & 0x3fff) + 1, ((sides >> 14) & 0x3fff) + 1)
                }
                b"VP8X" => ((long(23)? >> 8) + 1, (long(26)? >> 8) + 1),
                _ => return None,
            }
        }
        _ => return None,
    };
    let is_turned = sprite_orientation::tag(bytes) >= 5;
    Some(if is_turned { (height, width) } else { (width, height) }).filter(|_| width > 0 && height > 0)
}

/// As it is stored. The segments before the picture data are FF, a marker,
/// and a size that counts itself.
fn jpeg_size(bytes: &[u8]) -> Option<Size> {
    let long = |at: usize| Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
    let mut at = 2;
    while *bytes.get(at)? == 0xff {
        match *bytes.get(at + 1)? {
            0xff => at += 1, // padding
            0xda | 0xd9 => return None,
            // These start a frame, except C4, C8 and CC.
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => return Some((long(at + 7)?.into(), long(at + 5)?.into())),
            _ => at += 2 + usize::from(long(at + 2)?),
        }
    }
    None
}

/// The largest picture that a model takes.
pub(crate) struct PictureLimit {
    /// Of the longer and the shorter side.
    sides: (f64, f64),
    width: f64,
    height: f64,
    pixels: f64,
}

impl PictureLimit {
    /// What the catalog and `model_rules.rs` say about the model of a step.
    /// None when they say nothing.
    pub fn of(ctx: &Ctx, node: &Node) -> Option<Self> {
        let list = match node.ty.as_str() {
            "llm" | "vision" | "game" | "draw2d" | "build3d" => "chat",
            "image" | "edit" | "inpaint" => "image",
            "model3d" => "model3d",
            _ => "video",
        };
        let model = model_of(node);
        let row = ctx.cat_item(list, &model).cloned().unwrap_or_else(|| json!({ "id": model }));
        let given = |value: Option<&Value>| value.and_then(number).filter(|number| *number != 0.0);
        let parameter = |key: &str| row.get("supported_parameters")?.get(key);
        let price = |key: &str| given(row.get("pricing").and_then(|pricing| pricing.get(key)));
        let provider = parameter("input_image_constraints").and_then(|constraints| constraints.get("provider"));
        let side = |own: &str, priced: &str| {
            given(provider.and_then(|provider| provider.get(own))).or_else(|| price(priced)).unwrap_or(f64::INFINITY)
        };
        // What an upscaler makes has a limit too, so its factor counts twice:
        // once for each side. One that lists only "scale" gets that, whatever
        // is saved.
        let scales = if list == "image" {
            image_settings(node, Some(&row), &model_opts(node), || None).sent("size").is_some_and(|size| size == "scale")
        } else {
            node.fields.get("size").is_some_and(|size| size == "scale")
        };
        let factor = if scales {
            let option = || row_options(&row).into_iter().find(|(name, _)| name == "upscale_factor").and_then(|(_, option)| given(option.default.as_ref()));
            given(node.fields.get("modelOpts").and_then(|options| options.get("upscale_factor"))).or_else(|| given(parameter("fixed_upscale_factor")))
                .or_else(|| parameter("upscale_factor").map_or_else(option, |chosen| given(chosen.get("default")))).unwrap_or(1.0)
        } else {
            1.0
        };
        let made = given(parameter("max_output_pixels")).or_else(|| price("max_output_megapixels").map(|millions| millions * 1e6));
        let limit = PictureLimit {
            sides: lookup(PICTURE_SIDES, &model).unwrap_or((f64::INFINITY, f64::INFINITY)),
            width: side("max_width", "max_input_width"),
            height: side("max_height", "max_input_height"),
            pixels: given(provider.and_then(|provider| provider.get("max_total_pixels"))).unwrap_or(f64::INFINITY).min(made.unwrap_or(f64::INFINITY) / (factor * factor)),
        };
        let all = [limit.sides.0, limit.sides.1, limit.width, limit.height, limit.pixels];
        all.iter().any(|most| most.is_finite()).then_some(limit)
    }

    #[cfg(test)]
    pub fn most_wide(width: f64) -> Self {
        PictureLimit { sides: (f64::INFINITY, f64::INFINITY), width, height: f64::INFINITY, pixels: f64::INFINITY }
    }

    /// The size at which a picture fits. It keeps its shape and is never made
    /// larger.
    pub fn fit(&self, size: Size) -> Size {
        let (width, height) = (f64::from(size.0), f64::from(size.1));
        let long = width.max(height);
        // Rounding the other side must not bring the pixels back over the
        // limit.
        let by_pixels = if width * height > self.pixels { (self.pixels * 0.998 / (width * height)).sqrt() } else { 1.0 };
        let scales = [self.sides.0 / long, self.sides.1 / width.min(height), self.width / width, self.height / height, by_pixels];
        let most = (long * scales.into_iter().fold(1.0, f64::min) + 1e-9).floor();
        if most >= long {
            return size;
        }
        let scaled = |length: f64| js_round(length * most / long).max(1.0) as u32;
        (scaled(width), scaled(height))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_media::jpeg::encode_jpeg;
    use crate::local_media::png::{encode_png_rgba, PngImage};
    use serde_json::json;

    #[test]
    fn the_size_of_a_picture_is_read_from_its_first_bytes() {
        let image = PngImage { width: 301, height: 77, rgba: vec![255; 301 * 77 * 4] };
        let webp = |kind: &[u8], rest: &[u8]| [&b"RIFF\0\0\0\0WEBP"[..], kind, &[0; 4], rest].concat();
        // 301 - 1 = 0x12c and 77 - 1 = 0x4c
        for (name, bytes) in [
            ("png", encode_png_rgba(&image)),
            ("jpeg", encode_jpeg(&image, 90)),
            ("gif", b"GIF89a\x2d\x01\x4d\x00\0\0\0".to_vec()),
            ("lossy webp", webp(b"VP8 ", &[0, 0, 0, 0x9d, 0x01, 0x2a, 0x2d, 0x01, 0x4d, 0x00])),
            ("lossless webp", webp(b"VP8L", &[0x2f, 0x2c, 0x01, 0x13, 0x00])),
            ("extended webp", webp(b"VP8X", &[0, 0, 0, 0, 0x2c, 0x01, 0, 0x4c, 0, 0])),
            // Browsers do not turn a WebP, whatever its camera noted.
            ("turned webp", webp(b"VP8X", b"\x08\0\0\0\x2c\x01\0\x4c\0\0EXIF\x1a\0\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0")),
        ] {
            assert_eq!(header_size(&bytes), Some((301, 77)), "{name}");
            assert_eq!(header_size(&bytes[..8]), None, "{name}, cut off");
        }
        // A camera's rotation counts.
        let exif = b"\xff\xe1\x00\x22Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        let jpeg = encode_jpeg(&image, 90);
        assert_eq!(header_size(&[&jpeg[..2], exif, &jpeg[2..]].concat()), Some((77, 301)));
        assert_eq!(header_size(b"<svg/>"), None);
    }

    fn limit(parameters: Value, fields: Value) -> Option<PictureLimit> {
        let mut ctx = Ctx::new("http://127.0.0.1:9", "");
        ctx.catalog = Some(json!({ "image": [{ "id": "m", "supported_parameters": parameters }] }));
        let mut fields = fields.as_object().unwrap().clone();
        fields.insert("model".into(), "m".into());
        PictureLimit::of(&ctx, &Node { id: "n".into(), ty: "edit".into(), name: None, fields, unknown: false })
    }

    #[test]
    fn a_limit_never_enlarges_keeps_the_shape_and_counts_rounded_sides() {
        let pixels = limit(json!({ "input_image_constraints": { "provider": { "max_total_pixels": 1_000_000 } } }), json!({})).unwrap();
        let mut seed = 1_u32;
        let mut side = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            1 + (seed >> 16) % 6000
        };
        for _ in 0..500 {
            let (width, height) = (side(), side());
            let made = pixels.fit((width, height));
            assert!(made.0 <= width && made.1 <= height && made.0 * made.1 <= 1_000_000, "{width}×{height} → {made:?}");
            assert!(width * height > 1_000_000 || made == (width, height), "{width}×{height} → {made:?}");
        }
        assert!(limit(json!({}), json!({})).is_none(), "nothing listed, no limit");
        // What an upscaler makes has a limit too.
        let upscaler = json!({ "max_output_pixels": 4_000_000, "fixed_upscale_factor": 4 });
        assert_eq!(limit(upscaler.clone(), json!({ "size": "scale" })).unwrap().fit((1000, 1000)), (499, 499));
        assert_eq!(limit(upscaler, json!({ "size": "2k" })).unwrap().fit((1000, 1000)), (1000, 1000));
    }
}
