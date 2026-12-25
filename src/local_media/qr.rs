//! The black and white look of a QR code, alone and on a picture.

use super::picture::{drawn_picture, load_typed, rounded};
use super::png::{encode_png_rgba, PngImage};
use crate::media::bytes_to_data_url;
use crate::qr_code::{contents, square_size, squares};
use crate::stop::{self, Stop};
use crate::Result;

const SIZE: usize = 1024;

/// A PNG of 1024 × 1024 pixels, or the picture that the code is set on.
pub(crate) fn plain_qr(text: &str, picture: Option<&str>, place: &str) -> Result<String> {
    let (n, dark) = squares(&contents(text)?);
    if let Some(url) = picture {
        let (mut image, mime) = load_typed(url)?;
        set_on(&mut image, n, &dark, place, &stop::current())?;
        return drawn_picture(&image, mime);
    }
    let cell = SIZE / n;
    let edge = (SIZE - n * cell) / 2;
    let mut rgba = vec![255; SIZE * SIZE * 4];
    for (at, _) in dark.iter().enumerate().filter(|(_, dark)| **dark) {
        for y in edge + at / n * cell..edge + (at / n + 1) * cell {
            let start = (y * SIZE + edge + at % n * cell) * 4;
            rgba[start..start + cell * 4].chunks_exact_mut(4).for_each(|pixel| pixel[..3].fill(0));
        }
    }
    let image = PngImage { width: SIZE as u32, height: SIZE as u32, rgba };
    Ok(bytes_to_data_url(&encode_png_rgba(&image), Some("image/png")))
}

/// Where a tile of `n` squares a side lies on a picture: the pixels of a
/// square, and its left and top edge.
fn tile_place((width, height): (u32, u32), n: usize, place: &str) -> Result<(usize, usize, usize)> {
    let short = width.min(height);
    let cell = square_size(short, n)?;
    let gap = (f64::from(short) * 0.045 + 0.5) as usize;
    let room = [width, height].map(|side| side as usize - cell * n);
    let far = room.map(|room| room - gap);
    let (left, top) = match place {
        "center" => (room[0] / 2, room[1] / 2),
        "bottom left" => (gap, far[1]),
        "top right" => (far[0], gap),
        "top left" => (gap, gap),
        _ => (far[0], far[1]),
    };
    Ok((cell, left, top))
}

/// About the share of a soft edge that lies before `t`, which is counted in
/// widths of its blur.
fn soft(t: f64) -> f64 {
    1.0 / (1.0 + (-1.7 * t).exp())
}

/// Lay the code on a picture: a white tile with round corners and a soft
/// shadow. The picture becomes opaque, on black.
fn set_on(image: &mut PngImage, n: usize, dark: &[bool], place: &str, stop: &Stop) -> Result<()> {
    let (cell, left, top) = tile_place((image.width, image.height), n, place)?;
    let side = (cell * n) as f64;
    let [cell_f, left_f, top_f] = [cell, left, top].map(|length| length as f64);
    let (blur, radius) = (cell_f * 1.25, cell_f * 1.5);
    let shade = |at: f64, from: f64| soft((at + 0.5 - from) / blur) - soft((at + 0.5 - from - side) / blur);
    // How far past the middle of a corner's circle.
    let into_corner = |at: f64| (radius - at - 0.5).max(at + 0.5 - (side - radius)).max(0.0);
    let far = 6.0 * cell_f; // further away the shadow changes nothing
    let is_near = |at: f64, from: f64| at >= from - far && at < from + side + far;
    let across: Vec<f64> = (0..image.width).map(|x| shade(x.into(), left_f)).collect();
    for (y, row) in image.rgba.chunks_exact_mut(image.width as usize * 4).enumerate() {
        stop.check()?;
        let v = y as f64 - top_f;
        let down = shade(y as f64, top_f + cell_f * 0.6);
        let beside = !is_near(y as f64, top_f);
        for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
            let near = !beside && is_near(x as f64, left_f);
            if !near && pixel[3] == 255 {
                continue;
            }
            let u = x as f64 - left_f;
            let on_tile = near && u >= 0.0 && v >= 0.0 && u < side && v < side;
            let tile = if on_tile { (radius + 0.5 - into_corner(u).hypot(into_corner(v))).clamp(0.0, 1.0) } else { 0.0 };
            let ink = if on_tile && dark[(y - top) / cell * n + (x - left) / cell] { 0.0 } else { 255.0 };
            let under = if near { (1.0 - 0.45 * across[x] * down) * (1.0 - tile) } else { 1.0 };
            let alpha = f64::from(pixel[3]) / 255.0;
            for channel in &mut pixel[..3] {
                *channel = rounded(f64::from(*channel) * alpha * under + ink * tile);
            }
            pixel[3] = 255;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stop::CancelToken;
    use crate::ErrorCode;

    #[test]
    fn a_tile_lies_in_its_corner_or_in_the_middle() {
        assert_eq!(tile_place((370, 1000), 37, "top left").unwrap(), (6, 17, 17));
        assert_eq!(tile_place((369, 1000), 37, "top left").unwrap_err().code, Some(ErrorCode::MediaFailed));
        assert_eq!(tile_place((2000, 1001), 37, "center").unwrap(), (8, 852, 352));
        assert_eq!(tile_place((2000, 1000), 37, "bottom left").unwrap(), (8, 45, 659));
        assert_eq!(tile_place((2000, 1000), 37, "top right").unwrap(), (8, 1659, 45));
        assert_eq!(tile_place((2000, 1000), 37, "bottom right").unwrap(), (8, 1659, 659));
    }

    #[test]
    fn stops_when_the_run_is_cancelled() {
        let token = CancelToken::new();
        token.cancel();
        let mut image = PngImage { width: 400, height: 400, rgba: vec![255; 400 * 400 * 4] };
        let (n, dark) = squares("x");
        let error = set_on(&mut image, n, &dark, "", &Stop::new(token, None)).unwrap_err();
        assert_eq!(error.code, Some(ErrorCode::Cancelled));
    }
}
