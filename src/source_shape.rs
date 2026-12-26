//! An edit that keeps the shape of its picture (`matchSource`). A model with
//! an automatic choice gets that one. Any other gets the listed shape nearest
//! to the picture.

use crate::model_rules::lookup;
use crate::unset::{js_space, js_trim};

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

/// How many digits the text starts with.
pub(crate) fn digits(text: &str) -> usize {
    text.bytes().take_while(u8::is_ascii_digit).count()
}

/// The two numbers of "1024x1536" or "2:3", and whether they are a bare ratio.
pub(crate) fn sides_of(text: &str) -> Option<((f64, f64), bool)> {
    let (width, rest) = text.split_at(digits(text));
    let rest = rest.trim_start_matches(js_space);
    let height = rest.strip_prefix(['x', 'X', '×', '*', ':'])?.trim_start_matches(js_space);
    let side = |text: &str| text.parse::<f64>().ok().filter(|side| digits(text) == text.len() && *side > 0.0);
    Some(((side(width)?, side(height)?), rest.starts_with(':')))
}

fn far_apart(a: f64, b: f64) -> f64 {
    (a / b).ln().abs()
}

/// What "1024x1536", "2:3" or "portrait" stands for.
#[derive(Clone, Copy)]
pub(crate) struct Shape {
    /// Width over height.
    pub ratio: f64,
    /// None for a bare ratio.
    pub pixels: Option<f64>,
}

impl Shape {
    pub fn of(value: &str) -> Option<Self> {
        let text = js_trim(value).to_lowercase();
        let ((width, height), bare) = match lookup(NAMED, &text) {
            Some(sides) => (sides, false),
            None => sides_of(&text)?,
        };
        Some(Shape { ratio: width / height, pixels: (!bare).then_some(width * height) })
    }

    /// How different two shapes are. The ratio counts four times as much as
    /// the pixels, which a bare ratio does not have.
    pub fn unlike(self, other: Self) -> f64 {
        4.0 * far_apart(self.ratio, other.ratio) + self.pixels.zip(other.pixels).map_or(0.0, |(a, b)| far_apart(a, b))
    }
}

/// "2k" or "1.5K": a size, whatever its shape.
fn is_tier(value: &str) -> bool {
    value.strip_suffix(['k', 'K']).is_some_and(|number| !number.is_empty() && number.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit()).is_empty())
}

/// Are these ratios of more than one shape? They count to two decimals, as
/// toFixed() writes them. It rounds a number in the middle up, `{:.2}` to the
/// even side.
pub(crate) fn several_shapes(ratios: impl IntoIterator<Item = f64>) -> bool {
    let mut ratios = ratios.into_iter().map(|ratio| format!("{:.2}", if ratio * 8.0 % 2.0 == 1.0 { ratio.next_up() } else { ratio }));
    let first = ratios.next();
    ratios.any(|ratio| Some(ratio) != first)
}

/// The listed values that are shapes: 1k and 2k are sizes. None when they all
/// have the same one.
fn shapes_of(listed: &[String]) -> Vec<(&String, Shape)> {
    let shapes: Vec<_> = listed.iter().filter(|value| !is_tier(value)).filter_map(|value| Some((value, Shape::of(value)?))).collect();
    if several_shapes(shapes.iter().map(|(_, shape)| shape.ratio)) { shapes } else { Vec::new() }
}

/// Which of the `listed` values stands for the shape of the picture: the
/// automatic one, or an empty text when the picture decides. None when a list
/// has no shapes.
pub(crate) fn source_choice(listed: &[String]) -> Option<&str> {
    let automatic = listed.iter().map(String::as_str).find(|value| is_automatic(value));
    automatic.or_else(|| (!shapes_of(listed).is_empty()).then_some(""))
}

/// What goes out of the `listed` values. `size` tells how large the picture
/// is, and is only asked when that decides. None when the chosen value stays.
pub(crate) fn source_shape(listed: &[String], chosen: Option<&str>, size: impl FnOnce() -> Option<(u32, u32)>) -> Option<String> {
    if let Some(automatic) = source_choice(listed).filter(|choice| !choice.is_empty()) {
        return Some(automatic.to_owned());
    }
    let shapes = shapes_of(listed);
    if shapes.is_empty() {
        return None;
    }
    let (width, height) = size()?;
    let wanted = chosen.and_then(Shape::of).and_then(|shape| shape.pixels);
    let off = |shape: Shape| far_apart(shape.ratio, f64::from(width) / f64::from(height));
    let least = shapes.iter().map(|(_, shape)| off(*shape)).fold(f64::INFINITY, f64::min);
    // Among those that are about as near, the closest in pixels to the
    // chosen one.
    let grown = |shape: Shape| wanted.zip(shape.pixels).map_or(0.0, |(wanted, pixels)| far_apart(pixels, wanted));
    shapes.into_iter().filter(|(_, shape)| off(*shape) <= least + NEAR)
        .min_by(|(_, a), (_, b)| grown(*a).total_cmp(&grown(*b)).then(off(*a).total_cmp(&off(*b)))).map(|(value, _)| value.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ratio_counts_to_two_decimals_and_a_middle_goes_up() {
        for (listed, want) in [(["63:100", "5:8"], None), (["62:100", "5:8"], Some("")), (["113:100", "9:8"], None), (["2:3", "3:2"], Some(""))] {
            assert_eq!(source_choice(&listed.map(str::to_owned)), want, "{listed:?}");
        }
    }
}
