//! Mask: a picture of what is solid or bright in another one, in black and
//! white only.

use super::picture::{js_round, load_pixels};
use super::png::{encode_png_rgba, PngImage};
use super::{field_number, is_on, media_failed, text};
use crate::known_picture::KnownPicture;
use crate::media::bytes_to_data_url;
use crate::stop::{self, Stop};
use crate::{NanoodleError, Node, Result};

/// What a Mask step was asked for. Both numbers are moved into their range.
pub(super) struct Request {
    by_brightness: bool,
    /// The smallest value that is white, of 255.
    least: f64,
    /// Pixels to widen the white by. Below zero it gets narrower.
    grow: i32,
    invert: bool,
}

impl Request {
    pub fn from_node(node: &Node) -> Request {
        let number = |field, unset| field_number(node, field).unwrap_or(unset);
        Request {
            by_brightness: by_brightness(node),
            least: number("level", 50.0).clamp(1.0, 100.0) * 2.55,
            grow: js_round(number("grow", 0.0).clamp(-1000.0, 1000.0)) as i32,
            invert: is_on(node.fields.get("invert")),
        }
    }
}

fn by_brightness(node: &Node) -> bool {
    text(node, "from") == "brightness"
}

fn no_see_through() -> NanoodleError {
    media_failed("This picture has no see-through parts. Connect a cutout, or go by brightness instead.")
}

/// Refuse a picture that is sure to have no see-through parts, unless the
/// mask goes by brightness.
pub(crate) fn check_source(node: &Node, picture: &KnownPicture) -> Result<()> {
    if picture.solid && !by_brightness(node) { Err(no_see_through()) } else { Ok(()) }
}

/// The mask of a picture as a PNG of the same size.
pub(super) fn mask(url: &str, request: &Request) -> Result<String> {
    let mut image = load_pixels(url)?;
    let white = white_parts(&image, request, &stop::current())?;
    for (pixel, white) in image.rgba.chunks_exact_mut(4).zip(white) {
        pixel.copy_from_slice(if white { &[255; 4] } else { &[0, 0, 0, 255] });
    }
    Ok(bytes_to_data_url(&encode_png_rgba(&image), Some("image/png")))
}

fn white_parts(image: &PngImage, request: &Request, stop: &Stop) -> Result<Vec<bool>> {
    let width = image.width as usize;
    let mut white = Vec::with_capacity(width * image.height as usize);
    let mut solid = true;
    for row in image.rgba.chunks_exact(width * 4) {
        stop.check()?;
        white.extend(row.chunks_exact(4).map(|pixel| {
            let [red, green, blue, alpha] = [pixel[0], pixel[1], pixel[2], pixel[3]].map(f64::from);
            solid &= pixel[3] == 255;
            let value = if request.by_brightness { (0.299 * red + 0.587 * green + 0.114 * blue) * alpha / 255.0 } else { alpha };
            // The grey 51 is 50.99999999999999 bright, and 20 % are 51.
            (value + 1e-6 >= request.least) != request.invert
        }));
    }
    if solid && !request.by_brightness {
        return Err(no_see_through());
    }
    if request.grow > 0 {
        white = spread(&white, width, request.grow as usize, stop)?;
    } else if request.grow < 0 {
        // The black grows instead.
        let black: Vec<bool> = white.iter().map(|white| !white).collect();
        white = spread(&black, width, request.grow.unsigned_abs() as usize, stop)?;
        white.iter_mut().for_each(|part| *part = !*part);
    }
    if !white.contains(&true) {
        return Err(media_failed("Nothing is white in this mask. Change the cut-off, or swap black and white."));
    }
    Ok(white)
}

/// Every pixel within `reach` of one that is on: dx² + dy² ≤ reach². First
/// the distance up or down in each column, then, in each row, how far to both
/// sides every column reaches.
fn spread(on: &[bool], width: usize, reach: usize, stop: &Stop) -> Result<Vec<bool>> {
    let mut far = vec![reach as u16 + 1; on.len()];
    let rows = on.len() / width;
    let mut last = vec![reach as u16 + 1; width];
    for (index, y) in (0..rows).chain((0..rows).rev()).enumerate() {
        stop.check()?;
        if index == rows {
            last.fill(reach as u16 + 1);
        }
        let row = y * width..(y + 1) * width;
        for ((far, last), on) in far[row.clone()].iter_mut().zip(&mut last).zip(&on[row]) {
            *last = if *on { 0 } else { *last + 1 }.min(*far);
            *far = *last;
        }
    }
    let half: Vec<usize> = (0..=reach).map(|down| (reach * reach - down * down).isqrt()).collect();
    let mut out = Vec::with_capacity(on.len());
    let mut edges = vec![0_i32; width + 1];
    for row in far.chunks_exact(width) {
        stop.check()?;
        edges.fill(0);
        for (x, far) in row.iter().enumerate() {
            if let Some(half) = half.get(usize::from(*far)) {
                edges[x.saturating_sub(*half)] += 1;
                edges[(x + half + 1).min(width)] -= 1;
            }
        }
        let mut inside = 0;
        out.extend(edges[..width].iter().map(|edge| {
            inside += edge;
            inside > 0
        }));
    }
    Ok(out)
}

/// A mask with black and white turned round, for a model that changes the
/// black part.
pub(crate) fn turned_mask(url: &str) -> Result<String> {
    let mut image = load_pixels(url)?;
    for pixel in image.rgba.chunks_exact_mut(4) {
        pixel[..3].iter_mut().for_each(|channel| *channel = 255 - *channel);
    }
    Ok(bytes_to_data_url(&encode_png_rgba(&image), Some("image/png")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stop::CancelToken;
    use std::time::{Duration, Instant};

    fn picture(width: u32, on: &[bool], alpha: impl Fn(bool) -> u8) -> PngImage {
        PngImage { width, height: on.len() as u32 / width, rgba: on.iter().flat_map(|on| [0, 0, 0, alpha(*on)]).collect() }
    }

    fn grown(image: &PngImage, grow: i32) -> Result<Vec<bool>> {
        white_parts(image, &Request { by_brightness: false, least: 127.5, grow, invert: false }, &Stop::default())
    }

    #[test]
    fn grows_and_shrinks_by_every_pixel_within_the_distance() {
        let mut seed = 7_u64;
        let on: Vec<bool> = (0..37 * 23).map(|_| {
            seed = seed * 16807 % 2_147_483_647;
            (seed as f64 / 2_147_483_647.0) < 0.02
        }).collect();
        let near = |at: usize, reach: i32| on.iter().enumerate().any(|(other, on)| {
            let distance = |a: usize, b: usize| (a as i32 - b as i32).pow(2);
            *on && distance(at % 37, other % 37) + distance(at / 37, other / 37) <= reach * reach
        });
        for reach in [1, 3, 8] {
            let wider = grown(&picture(37, &on, |on| if on { 255 } else { 0 }), reach).unwrap();
            assert!((0..on.len()).all(|at| wider[at] == near(at, reach)), "{reach} pixels wider");
            if reach < 8 { // nothing white would be left
                let narrower = grown(&picture(37, &on, |on| if on { 0 } else { 255 }), -reach).unwrap();
                assert!((0..on.len()).all(|at| narrower[at] != near(at, reach)), "{reach} pixels narrower");
            }
        }
        let error = grown(&picture(37, &on, |on| if on { 0 } else { 255 }), -1000).unwrap_err();
        assert_eq!(error.message, "Nothing is white in this mask. Change the cut-off, or swap black and white.");
    }

    #[test]
    fn a_large_picture_and_a_long_distance_take_no_time_to_speak_of() {
        let on: Vec<bool> = (0..1500 * 1200).map(|at| at % 97 == 0).collect();
        let start = Instant::now();
        assert!(!grown(&picture(1500, &on, |on| if on { 255 } else { 0 }), 1000).unwrap().contains(&false));
        assert!(start.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn stops_when_the_run_is_cancelled() {
        let token = CancelToken::new();
        token.cancel();
        let _current = stop::enter(Stop::new(token, None));
        let request = Request { by_brightness: true, least: 1.0, grow: 0, invert: false };
        assert_eq!(mask("data:image/png;base64,AA==", &request).unwrap_err().code, Some(crate::ErrorCode::Cancelled));
    }

    #[test]
    fn a_mask_turned_round_keeps_its_size() {
        let image = PngImage { width: 3, height: 1, rgba: vec![0, 0, 0, 255, 255, 255, 255, 255, 200, 100, 0, 255] };
        let turned = load_pixels(&turned_mask(&bytes_to_data_url(&encode_png_rgba(&image), Some("image/png"))).unwrap()).unwrap();
        assert_eq!((turned.width, turned.height, turned.rgba), (3, 1, vec![255, 255, 255, 255, 0, 0, 0, 255, 55, 155, 255, 255]));
    }
}
