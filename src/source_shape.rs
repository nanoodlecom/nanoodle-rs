//! An edit that keeps the shape of its picture (`matchSource`). A model with
//! an automatic choice gets that one. Any other gets the listed shape nearest
//! to the picture.

use crate::model_rules::lookup;
use crate::model_settings::sides_of;
use std::collections::HashSet;

/// Shapes this close to the nearest one count as equally near, as a
/// difference of ln(width / height).
const NEAR: f64 = 0.03;

/// Names of sizes: width and height.
const NAMED: &[(&str, (f64, f64))] = &[
    ("1k", (1024.0, 1024.0)), ("2k", (2048.0, 2048.0)), ("4k", (4096.0, 4096.0)), ("8k", (8192.0, 8192.0)),
    ("square", (1024.0, 1024.0)), ("square_hd", (1536.0, 1536.0)), ("portrait", (1024.0, 1536.0)), ("landscape", (1536.0, 1024.0)),
    ("portrait_4_3", (1024.0, 1365.0)), ("landscape_4_3", (1365.0, 1024.0)),
    ("portrait_16_9", (1080.0, 1920.0)), ("landscape_16_9", (1920.0, 1080.0)),
];

/// Is this a value that leaves the shape to the model?
pub(crate) fn is_automatic(value: &str) -> bool {
    matches!(value, "auto" | "match_input_image" | "adaptive")
}

/// What "1024x1536", "2:3" or "portrait" stands for.
struct Shape<'v> {
    value: &'v str,
    /// Width over height.
    ratio: f64,
    /// None for a bare ratio.
    pixels: Option<f64>,
}

impl<'v> Shape<'v> {
    fn of(value: &'v str) -> Option<Self> {
        let text = value.trim().to_lowercase();
        let ((width, height), bare) = match lookup(NAMED, &text) {
            Some(sides) => (sides, false),
            None => sides_of(&text)?,
        };
        Some(Shape { value, ratio: width / height, pixels: (!bare).then_some(width * height) })
    }
}

/// "2k" or "1.5K": a size, whatever its shape.
fn is_tier(value: &str) -> bool {
    value.strip_suffix(['k', 'K']).is_some_and(|number| !number.is_empty() && number.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit()).is_empty())
}

/// What goes out of the `listed` values. `size` tells how large the picture
/// is, and is only asked when that decides. None when the chosen value stays.
pub(crate) fn source_shape(listed: &[String], chosen: Option<&str>, size: impl FnOnce() -> Option<(u32, u32)>) -> Option<String> {
    if let Some(automatic) = listed.iter().find(|value| is_automatic(value)) {
        return Some(automatic.clone());
    }
    let shapes: Vec<Shape> = listed.iter().filter(|value| !is_tier(value)).filter_map(|value| Shape::of(value)).collect();
    if shapes.iter().map(|shape| format!("{:.2}", shape.ratio)).collect::<HashSet<_>>().len() < 2 {
        return None;
    }
    let (width, height) = size()?;
    let wanted = chosen.and_then(Shape::of).and_then(|shape| shape.pixels);
    let off = |shape: &Shape| (shape.ratio * f64::from(height) / f64::from(width)).ln().abs();
    let least = shapes.iter().map(off).fold(f64::INFINITY, f64::min);
    // Among those that are about as near, the closest in pixels to the
    // chosen one.
    let grown = |shape: &Shape| wanted.zip(shape.pixels).map_or(0.0, |(wanted, pixels)| (pixels / wanted).ln().abs());
    shapes.iter().filter(|shape| off(shape) <= least + NEAR)
        .min_by(|a, b| grown(a).total_cmp(&grown(b)).then(off(a).total_cmp(&off(b)))).map(|shape| shape.value.to_owned())
}
