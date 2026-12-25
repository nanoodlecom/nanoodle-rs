//! Making a picture small enough to ride in a request, while keeping as much
//! of it as possible.

use super::ffmpeg::is_final;
use super::jpeg::encode_jpeg;
use super::picture::{open_picture, resize_plan};
use super::png::{encode_png_rgba, PngImage};
use super::MAX_IMAGE_DIM;
use crate::media::{bytes_to_data_url, sniff_mime, url_bytes, MEDIA_INLINE_MAX};
use crate::page_drawing::draw_svg;
use crate::stop;
use crate::{ErrorCode, NanoodleError, Result};
use std::borrow::Cow;
use std::collections::VecDeque;

/// Room for the pictures of a request, less some for the rest of the JSON
/// around them.
pub(crate) const INLINE_IMAGE_BUDGET: usize = MEDIA_INLINE_MAX - 128 * 1024;
/// Long sides to try after the picture's own. Each step halves the pixels.
const SIDES: [u32; 7] = [4096, 2896, 2048, 1448, 1024, 724, 512];
/// JPEG qualities to try at each size.
const QUALITIES: [u32; 2] = [92, 80];
/// The longer side of a picture that is drawn for a chat model: at most, and
/// for one without pixels at least.
const DRAWN_MOST: u32 = 4096;
const DRAWN_LEAST: u32 = 1024;

type Size = (u32, u32);

/// A picture made to fit, with its size before and after.
pub(crate) struct Fitted {
    pub url: String,
    pub from: Size,
    pub to: Size,
}

/// An opened picture. One without see-through pixels goes out as a JPEG, any
/// other as a PNG.
struct Picture {
    size: Size,
    pixels: PngImage,
    opaque: bool,
}

impl Picture {
    fn open(url: &str) -> Result<Picture> {
        let (size, pixels) = open_picture(url)?;
        let opaque = pixels.rgba.chunks_exact(4).all(|pixel| pixel[3] == 255);
        Ok(Picture { size, pixels, opaque })
    }

    /// The sizes to try, largest first: its own, unless that is more than any
    /// step takes, then smaller ones.
    fn sizes(&self) -> Result<Vec<Size>> {
        let own = self.size.0.max(self.size.1).min(MAX_IMAGE_DIM);
        let sides = std::iter::once(own).chain(SIDES.into_iter().filter(|side| *side < own));
        sides.map(|side| Ok(resize_plan(self.size, "fit", (side, side))?.0)).collect()
    }

    fn scaled(&self, size: Size) -> Result<Cow<'_, PngImage>> {
        if size == (self.pixels.width, self.pixels.height) { Ok(Cow::Borrowed(&self.pixels)) } else { scale_down(&self.pixels, size).map(Cow::Owned) }
    }
}

fn png(pixels: &PngImage) -> String {
    bytes_to_data_url(&encode_png_rgba(pixels), Some("image/png"))
}

fn jpeg(pixels: &PngImage, quality: u32) -> String {
    bytes_to_data_url(&encode_jpeg(pixels, quality), Some("image/jpeg"))
}

/// The largest version of an inline picture that has at most `budget`
/// characters, or None when not even the smallest has.
pub(crate) fn fit_image_inline(url: &str, budget: usize) -> Result<Option<Fitted>> {
    let picture = Picture::open(url).map_err(|e| {
        if matches!(e.code, Some(ErrorCode::Timeout | ErrorCode::Cancelled)) {
            return e;
        }
        let code = e.code.filter(|_| is_final(&e)).unwrap_or(ErrorCode::BodyTooLarge);
        NanoodleError::with_code(code, format!(
            "image is too large to send inline (~4 MB max) and couldn't be resized down ({}) — use a smaller image", e.message
        ))
    })?;
    let qualities = if picture.opaque { QUALITIES.map(Some).to_vec() } else { vec![None] };
    let stop = stop::current();
    for to in picture.sizes()? {
        let pixels = picture.scaled(to)?;
        for quality in &qualities {
            stop.check()?;
            let url = quality.map_or_else(|| png(&pixels), |quality| jpeg(&pixels, quality));
            if url.len() <= budget {
                return Ok(Some(Fitted { url, from: picture.size, to }));
            }
        }
    }
    Ok(None)
}

/// A PNG of an inline picture of a kind that chat models do not read. None
/// for the kinds that they do, and for what is no picture.
pub(crate) fn drawn_for_models(url: &str) -> Result<Option<String>> {
    let head = url.split([';', ',']).next().unwrap_or_default().to_ascii_lowercase();
    let Some(kind) = head.strip_prefix("data:").filter(|kind| kind.starts_with("image/")) else { return Ok(None) };
    if matches!(kind, "image/png" | "image/jpeg" | "image/jpg" | "image/webp") {
        return Ok(None);
    }
    let drawn = || {
        let bytes = url_bytes(url)?;
        if sniff_mime(&bytes) == "image/svg+xml" {
            // It has no pixels of its own, and is not drawn small.
            return draw_svg(&bytes, "image/png", |own| {
                let to = within(own, own.0.max(own.1).max(DRAWN_LEAST));
                Ok((to, [0.0, 0.0, to.0.into(), to.1.into()]))
            });
        }
        let picture = Picture::open(url)?;
        let to = within(picture.size, picture.size.0.max(picture.size.1));
        picture.scaled(to).map(|pixels| png(&pixels))
    };
    drawn().map(Some).map_err(|e| {
        if matches!(e.code, Some(ErrorCode::Timeout | ErrorCode::Cancelled)) {
            return e;
        }
        let code = e.code.filter(|code| *code == ErrorCode::MissingTool).unwrap_or(ErrorCode::MediaFailed);
        NanoodleError::with_code(code, format!(
            "models read PNG, JPEG and WebP pictures, and this one ({kind}) could not be turned into a PNG ({}) — save it as a PNG first", e.message
        ))
    })
}

/// This shape with a longer side of `side`, but of no more than
/// [`DRAWN_MOST`].
fn within((width, height): Size, side: u32) -> Size {
    let scale = f64::from(side.min(DRAWN_MOST)) / f64::from(width.max(height));
    let scaled = |length: u32| (f64::from(length) * scale).round().max(1.0) as u32;
    (scaled(width), scaled(height))
}

/// The length of the smallest version that [`fit_image_inline`] can make. A
/// picture that cannot be read stays as long as it is.
pub(crate) fn smallest_inline(url: &str) -> Result<usize> {
    let smallest = || {
        let picture = Picture::open(url)?;
        let size = *picture.sizes()?.last().expect("its own size is one");
        let pixels = picture.scaled(size)?;
        Ok(if picture.opaque { jpeg(&pixels, QUALITIES[1]) } else { png(&pixels) }.len())
    };
    match smallest() {
        Err(e @ NanoodleError { code: Some(ErrorCode::Timeout | ErrorCode::Cancelled), .. }) => Err(e),
        length => Ok(length.map_or(url.len(), |length| length.min(url.len()))),
    }
}

/// For each pixel along the smaller side: the first pixel of the larger one
/// that counts, and how much it and the next ones do. Nearer ones count more.
fn weights(from: u32, to: u32) -> Vec<(usize, Vec<f32>)> {
    let ratio = f64::from(from) / f64::from(to);
    (0..to).map(|pixel| {
        let centre = (f64::from(pixel) + 0.5) * ratio;
        let range = (centre - ratio).max(0.0) as usize..((centre + ratio).ceil() as usize).min(from as usize);
        let near: Vec<f64> = range.clone().map(|at| (1.0 - (at as f64 + 0.5 - centre).abs() / ratio).max(0.0)).collect();
        let sum: f64 = near.iter().sum();
        (range.start, near.into_iter().map(|weight| (weight / sum) as f32).collect())
    }).collect()
}

/// A smaller copy in which every pixel counts, so that fine detail blurs
/// instead of turning into patterns. A color counts as much as its pixel is
/// solid.
fn scale_down(image: &PngImage, (width, height): Size) -> Result<PngImage> {
    let stop = stop::current();
    let columns = weights(image.width, width);
    let line = image.width as usize * 4;
    let narrow = |row: usize| -> Vec<[f32; 4]> {
        let row = &image.rgba[row * line..][..line];
        columns.iter().map(|(first, weights)| {
            let mut sum = [0.0; 4];
            for (pixel, weight) in row[first * 4..].chunks_exact(4).zip(weights) {
                let alpha = weight * f32::from(pixel[3]);
                for channel in 0..3 {
                    sum[channel] += alpha * f32::from(pixel[channel]);
                }
                sum[3] += alpha;
            }
            sum
        }).collect()
    };
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    // The narrowed rows that the next row of the copy still needs.
    let mut rows: VecDeque<(usize, Vec<[f32; 4]>)> = VecDeque::new();
    for (first, weights) in weights(image.height, height) {
        stop.check()?;
        rows.retain(|(row, _)| *row >= first);
        for row in rows.back().map_or(first, |(row, _)| row + 1)..first + weights.len() {
            rows.push_back((row, narrow(row)));
        }
        for x in 0..width as usize {
            let mut sum = [0.0; 4];
            for ((_, row), weight) in rows.iter().zip(&weights) {
                for channel in 0..4 {
                    sum[channel] += row[x][channel] * weight;
                }
            }
            let alpha = sum[3].max(f32::MIN_POSITIVE);
            rgba.extend([sum[0] / alpha, sum[1] / alpha, sum[2] / alpha, sum[3]].map(|value| value.round() as u8));
        }
    }
    Ok(PngImage { width, height, rgba })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_media::picture::load_pixels;

    /// Noise, which no PNG makes smaller. `alpha` is that of the first pixel.
    fn noise(width: u32, height: u32, alpha: u8) -> String {
        let mut seed = 1_u32;
        let mut rgba: Vec<u8> = (0..width * height * 4).map(|at| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            if at % 4 == 3 { 255 } else { (seed >> 24) as u8 }
        }).collect();
        rgba[3] = alpha;
        png(&PngImage { width, height, rgba })
    }

    #[test]
    fn a_picture_without_see_through_pixels_keeps_its_size_if_it_can() {
        let url = noise(700, 500, 255);
        let fitted = fit_image_inline(&url, 500_000).unwrap().unwrap();
        assert!(fitted.url.starts_with("data:image/jpeg;base64,") && fitted.url.len() <= 500_000, "{}", fitted.url.len());
        assert_eq!((fitted.from, fitted.to), ((700, 500), (700, 500)));
        let pixels = load_pixels(&fitted.url).unwrap();
        assert_eq!((pixels.width, pixels.height), (700, 500));

        let smaller = fit_image_inline(&url, 200_000).unwrap().unwrap();
        assert!(smaller.url.starts_with("data:image/jpeg;base64,") && smaller.url.len() <= 200_000, "{}", smaller.url.len());
        assert_eq!((smaller.from, smaller.to), ((700, 500), (512, 366)));
        assert!(fit_image_inline(&url, 50_000).unwrap().is_none());
        assert!((50_001..200_000).contains(&smallest_inline(&url).unwrap()));
    }

    #[test]
    fn one_see_through_pixel_keeps_a_picture_a_png() {
        let url = noise(700, 500, 254);
        let fitted = fit_image_inline(&url, 1_000_000).unwrap().unwrap();
        assert!(fitted.url.starts_with("data:image/png;base64,") && fitted.url.len() <= 1_000_000);
        assert_eq!(fitted.to, (512, 366));
        assert_eq!(smallest_inline(&url).unwrap(), fitted.url.len());
    }

    #[test]
    fn a_picture_that_cannot_be_read_says_so_and_stays_as_long_as_it_is() {
        let broken = "data:image/png;base64,iVBORw0KGgoAAAA=";
        let error = fit_image_inline(broken, 5).err().unwrap();
        assert!(error.message.contains("couldn't be resized down"), "{error}");
        assert_eq!(smallest_inline(broken).unwrap(), broken.len());
    }

    #[test]
    fn every_pixel_counts_when_a_picture_gets_smaller() {
        // Stripes of one pixel become grey, whatever the ratio.
        let stripes: Vec<u8> = (0..64 * 48).flat_map(|at| if at % 2 == 0 { [255; 4] } else { [0, 0, 0, 255] }).collect();
        let grey = scale_down(&PngImage { width: 64, height: 48, rgba: stripes }, (9, 7)).unwrap();
        assert_eq!(grey.rgba.len(), 9 * 7 * 4);
        assert!(grey.rgba.chunks_exact(4).all(|pixel| (112..=143).contains(&pixel[0]) && pixel[3] == 255), "{:?}", &grey.rgba[..36]);
        // What cannot be seen does not color what can.
        let half: Vec<u8> = (0..40 * 40).flat_map(|at| if at % 40 < 20 { [200, 10, 20, 255] } else { [0, 255, 0, 0] }).collect();
        let small = scale_down(&PngImage { width: 40, height: 40, rgba: half }, (5, 5)).unwrap();
        for pixel in small.rgba[..20].chunks_exact(4) {
            assert!(pixel[3] == 0 || pixel[..3] == [200, 10, 20], "{pixel:?}");
        }
        assert_eq!((small.rgba[3], small.rgba[19]), (255, 0));
        assert!((1..255).contains(&small.rgba[11]));
    }
}
