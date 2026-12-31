//! Pictures: resizing, masks, composites, and shrinking one for a decision
//! model. Shrinking one to fit any other request is in `fit`.
//!
//! PNG is read, drawn and written here, with the geometry of a browser
//! canvas. WebP and AVIF are read by the decoders of the sprite steps, SVG is
//! drawn in Chromium, and other formats go through ffmpeg. Camera orientation
//! counts everywhere, as it does in a browser.

use super::ffmpeg::{ffmpeg, ffprobe, is_final, read_output, Args, TempDir};
use super::png::{decode_png, encode_png_fast, encode_png_rgba, png_size, PngImage};
use super::sprite_codecs::{decode_image, decode_image_up_to};
use super::{bad_setting, media_failed, sprite_orientation, MAX_IMAGE_DIM};
use crate::media::{bytes_to_data_url, data_url_bytes, media_bytes, sniff_mime};
use crate::page_drawing::draw_svg;
use crate::stop::{self, Stop};
use crate::values::whole_number;
use crate::{ErrorCode, NanoodleError, Node, Result};
use std::borrow::Cow;
use std::path::PathBuf;

const PNG: &str = "image/png";
const JPEG: &str = "image/jpeg";
pub(super) const SVG: &str = "image/svg+xml";

/// JavaScript's Math.round.
pub(super) fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

// ---------------------------------------------------------------- reading

/// The ffmpeg filters that turn a stored picture upright, by orientation tag.
const UPRIGHT: [&str; 9] =
    ["", "", "hflip,", "hflip,vflip,", "vflip,", "transpose=0,", "transpose=1,", "transpose=3,", "transpose=2,"];

/// The ffmpeg filters that lay a picture on black, before it is scaled. Its
/// opacity is kept beside it. With 8 bits a colour, ffmpeg 8 makes 254 of a
/// white 255.
const ON_BLACK: &str = "format=gbrap16le,premultiply=inplace=1,";

const TOO_LARGE: &str = "the picture is too large";

fn is_too_large(e: &NanoodleError) -> bool {
    e.message.starts_with(TOO_LARGE)
}

fn check_size((width, height): (u32, u32)) -> Result<()> {
    if width.max(height) <= MAX_IMAGE_DIM {
        return Ok(());
    }
    Err(media_failed(format!("{TOO_LARGE} ({width}×{height}, at most {MAX_IMAGE_DIM} pixels a side)")))
}

/// Upright pixels of a PNG, SVG, WebP or AVIF. None for a picture that is
/// left to ffmpeg. That cannot draw an SVG or read an animated WebP, and it
/// hands over the opacity of an AVIF apart from its colours. An SVG gets the
/// size a browser gives it, or `size`.
fn own_pixels(bytes: &[u8], size: Option<(u32, u32)>) -> Result<Option<PngImage>> {
    match sniff_mime(bytes) {
        PNG => match png_pixels(bytes) {
            Err(e) if !is_too_large(&e) => Ok(None), // ffmpeg reads some damaged ones
            done => done.map(Some),
        },
        SVG => {
            let png = draw_svg(bytes, Some(PNG), |own| {
                let (w, h) = size.unwrap_or(own);
                check_size((w, h))?;
                Ok(((w, h), [0.0, 0.0, w.into(), h.into()]))
            })?;
            decode_png(&data_url_bytes(&png)?.0).map(Some)
        }
        // ffmpeg reads larger ones.
        kind => Ok(matches!(kind, "image/webp" | "image/avif").then(|| decode_image(bytes).ok()).flatten()),
    }
}

/// A picture on disk for ffmpeg.
struct Stored {
    file: PathBuf,
    /// Its upright size.
    size: (u32, u32),
    /// Filters that turn it upright or solid, each followed by a comma.
    turn: &'static str,
    /// May it have see-through parts?
    alpha: bool,
}

/// Can a picture in this pixel format of ffmpeg have see-through parts?
pub(super) fn has_alpha(format: &str) -> bool {
    ["rgba", "bgra", "argb", "abgr", "gbrap", "yuva", "ayuv", "vuya", "pal8", "ya"].iter().any(|kind| {
        format.strip_prefix(kind).is_some_and(|rest| *kind != "ya" || rest.starts_with(|c: char| c.is_ascii_digit()))
    })
}

pub(super) fn is_see_through(image: &PngImage) -> bool {
    image.rgba.chunks_exact(4).any(|pixel| pixel[3] != 255)
}

impl Stored {
    fn write(dir: &TempDir, name: &str, bytes: &[u8], url: &str) -> Result<Stored> {
        if sniff_mime(bytes) != PNG || sprite_orientation::tag(bytes) != 1 {
            if let Some(image) = own_pixels(bytes, None)? {
                return Ok(Stored {
                    file: dir.write(name, &encode_png_fast(&image), "")?, size: (image.width, image.height), turn: "", alpha: is_see_through(&image),
                });
            }
        }
        let (tag, bytes) = if sniff_mime(bytes) == JPEG { sprite_orientation::take_from_jpeg(bytes) } else { (1, Cow::Borrowed(bytes)) };
        let file = dir.write(name, &bytes, url)?;
        let found = ffprobe("-select_streams v:0 -show_entries stream=width,height,pix_fmt", &file)?;
        let side = |key: &str| found["streams"][0][key].as_u64().and_then(|side| u32::try_from(side).ok()).filter(|side| *side > 0);
        let (Some(width), Some(height)) = (side("width"), side("height")) else {
            return Err(media_failed("couldn't read that image"));
        };
        if sniff_mime(&bytes) == "image/bmp" && bytes.get(14) == Some(&40) {
            // A BMP with the short header has a fourth byte that means
            // nothing. ffmpeg takes it for opacity, browsers do not.
            return Ok(Stored { file, size: (width, height), turn: "format=rgb24,", alpha: false });
        }
        let size = if tag >= 5 { (height, width) } else { (width, height) };
        let alpha = found["streams"][0]["pix_fmt"].as_str().is_none_or(has_alpha);
        Ok(Stored { file, size, turn: UPRIGHT[usize::from(tag)], alpha })
    }
}

/// Upright pixels of a PNG.
fn png_pixels(bytes: &[u8]) -> Result<PngImage> {
    png_size(bytes).map_or(Ok(()), check_size)?;
    Ok(sprite_orientation::apply(bytes, decode_png(bytes)?))
}

/// The size of a picture, and `own` or its upright pixels as another decoder
/// here or ffmpeg reads them. Those of a picture with a side over
/// [`MAX_IMAGE_DIM`] can be those of a copy that is just within it.
fn or_decoded(own: Option<PngImage>, bytes: &[u8], url: &str) -> Result<((u32, u32), PngImage)> {
    if let Some(image) = own.or_else(|| decode_image_up_to(bytes, (MAX_IMAGE_DIM as usize).pow(2)).ok()) {
        return Ok(((image.width, image.height), image));
    }
    let dir = TempDir::new()?;
    let picture = Stored::write(&dir, "image", bytes, url)?;
    let ((w, h), _) = resize_plan(picture.size, "fit", (MAX_IMAGE_DIM, MAX_IMAGE_DIM))?;
    let out = dir.path("out.png");
    ffmpeg(Args::new("-i").arg(&picture.file).opts("-vf").arg(format!("{}scale={w}:{h}:flags=bicubic+accurate_rnd+full_chroma_int,format=rgba", picture.turn))
        .opts("-frames:v 1").arg(&out))?;
    Ok((picture.size, decode_png(&read_output(&out)?)?))
}

/// Upright pixels of any picture that is not too large to work on.
pub(super) fn load_pixels(url: &str) -> Result<PngImage> {
    load_typed(url).map(|(image, _)| image)
}

/// The same, and the type of the file.
pub(super) fn load_typed(url: &str) -> Result<(PngImage, &'static str)> {
    let bytes = media_bytes(url)?;
    stop::current().check()?;
    let (size, image) = or_decoded(own_pixels(&bytes, None)?, &bytes, url)?;
    check_size(size).map(|()| (image, sniff_mime(&bytes)))
}

/// The size of any picture, and its upright pixels or those of a copy that is
/// not too large to work on.
pub(super) fn open_picture(url: &str) -> Result<((u32, u32), PngImage)> {
    let bytes = media_bytes(url)?;
    stop::current().check()?;
    let own = match own_pixels(&bytes, None) {
        Err(e) if is_too_large(&e) && sniff_mime(&bytes) == PNG => None,
        own => own?,
    };
    or_decoded(own, &bytes, url)
}

/// The pixels of a file of type `mime` as a `data:` URL, once something opaque
/// was drawn over all of it. A PNG or SVG becomes a PNG, which needs no other
/// program. Anything else becomes a JPEG: a photo is several times larger as a
/// PNG, too large for a request.
pub(super) fn drawn_picture(image: &PngImage, mime: &str) -> Result<String> {
    if matches!(mime, PNG | SVG) {
        return Ok(bytes_to_data_url(&encode_png_rgba(image), Some(PNG)));
    }
    let dir = TempDir::new()?;
    let (pixels, out) = (dir.write("pixels", &image.rgba, "")?, dir.path("out.jpg"));
    ffmpeg(Args::new("-f rawvideo -pixel_format rgba -video_size").arg(format!("{}x{}", image.width, image.height)).opts("-i").arg(&pixels)
        .opts("-frames:v 1 -pix_fmt yuvj420p -q:v 2").arg(&out))?;
    Ok(bytes_to_data_url(&read_output(&out)?, Some(JPEG)))
}

// ---------------------------------------------------------------- drawing

/// Where a picture goes on a canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Place {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// The picture with every block of `nx` × `ny` pixels averaged into one.
/// Those at the right and bottom edge hold what is left.
fn averaged(img: &PngImage, nx: usize, ny: usize, stop: &Stop) -> Result<PngImage> {
    let width = img.width as usize;
    // Colours times their opacity, and the opacity itself.
    let mut sums = vec![[0u64; 4]; width.div_ceil(nx)];
    let height = (img.height as usize).div_ceil(ny);
    let mut rgba = Vec::with_capacity(sums.len() * height * 4);
    for rows in img.rgba.chunks(width * 4 * ny) {
        stop.check()?;
        sums.fill([0; 4]);
        for row in rows.chunks_exact(width * 4) {
            for (sum, block) in sums.iter_mut().zip(row.chunks(nx * 4)) {
                let mut part = [0u32; 4]; // enough for a row, and faster
                for pixel in block.chunks_exact(4) {
                    let alpha = u32::from(pixel[3]);
                    part[0] += u32::from(pixel[0]) * alpha;
                    part[1] += u32::from(pixel[1]) * alpha;
                    part[2] += u32::from(pixel[2]) * alpha;
                    part[3] += alpha;
                }
                for (sum, part) in sum.iter_mut().zip(part) {
                    *sum += u64::from(part);
                }
            }
        }
        let rows = rows.len() / (width * 4);
        for (column, [red, green, blue, alpha]) in sums.iter().enumerate() {
            let pixels = nx.min(width - column * nx) * rows;
            let mean = |sum: u64, count: u64| (sum + count / 2).checked_div(count).unwrap_or(0) as u8;
            rgba.extend([mean(*red, *alpha), mean(*green, *alpha), mean(*blue, *alpha), mean(*alpha, pixels as u64)]);
        }
    }
    Ok(PngImage { width: sums.len() as u32, height: height as u32, rgba })
}

struct Canvas(PngImage);

impl Canvas {
    fn new((width, height): (u32, u32), fill: [u8; 4]) -> Canvas {
        Canvas(PngImage { width, height, rgba: fill.repeat(width as usize * height as usize) })
    }

    /// The canvas drawImage with smoothing. A side that shrinks to half or
    /// less is first made smaller by averaging. Then sample at pixel centres,
    /// blending the four nearest pixels, and lay the result over what is
    /// there, or write it as it is when the canvas is `empty`. Colours count
    /// by their opacity.
    fn draw(&mut self, source: &PngImage, at: Place, empty: bool, stop: &Stop) -> Result<()> {
        let block = |size: u32, length: f64| (f64::from(size) / length).max(1.0) as usize;
        let (nx, ny) = (block(source.width, at.w), block(source.height, at.h));
        let img = if (nx, ny) == (1, 1) { Cow::Borrowed(source) } else { Cow::Owned(averaged(source, nx, ny, stop)?) };
        // Source position of a destination pixel along one side: the two
        // nearest pixels and the weight of the second.
        let sample = |pixel: u32, start: f64, length: f64, size: u32, block: usize, last: u32| {
            let size = f64::from(size);
            let position = (f64::from(pixel) + 0.5 - start) / length * size / block as f64 - 0.5;
            let inside = (-0.5..=size / block as f64 - 0.5).contains(&position);
            inside.then(|| {
                let position = position.clamp(0.0, last.into());
                let first = position as usize;
                (first, (first + 1).min(last as usize), position - first as f64)
            })
        };
        let span = |start: f64, length: f64, limit: u32| start.floor().max(0.0) as u32..((start + length).ceil().max(0.0) as u32).min(limit);
        let columns: Vec<_> = span(at.x, at.w, self.0.width)
            .filter_map(|x| sample(x, at.x, at.w, source.width, nx, img.width - 1).map(|found| (x as usize * 4, found))).collect();
        let line = self.0.width as usize * 4;
        for y in span(at.y, at.h, self.0.height) {
            stop.check()?;
            let Some((top, bottom, fy)) = sample(y, at.y, at.h, source.height, ny, img.height - 1) else { continue };
            let row = |y: usize| &img.rgba[y * img.width as usize * 4..][..img.width as usize * 4];
            let (top, bottom) = (row(top), row(bottom));
            let out = &mut self.0.rgba[y as usize * line..][..line];
            for &(x, (left, right, fx)) in &columns {
                let pixel = |row: &[u8], x: usize| [row[x * 4], row[x * 4 + 1], row[x * 4 + 2], row[x * 4 + 3]].map(f64::from);
                let [a, b, c, d] = [pixel(top, left), pixel(top, right), pixel(bottom, left), pixel(bottom, right)];
                let (wa, wb) = ((1.0 - fx) * (1.0 - fy) * a[3], fx * (1.0 - fy) * b[3]);
                let (wc, wd) = ((1.0 - fx) * fy * c[3], fx * fy * d[3]);
                let opacity = wa + wb + wc + wd;
                if opacity > 0.0 {
                    let blend = |i: usize| rounded((a[i] * wa + b[i] * wb + c[i] * wc + d[i] * wd) / opacity);
                    let (under, pixel) = (&mut out[x..x + 4], [blend(0), blend(1), blend(2), rounded(opacity)]);
                    if empty { under.copy_from_slice(&pixel) } else { over(under, pixel) }
                }
            }
        }
        Ok(())
    }

    fn into_url(self) -> String {
        bytes_to_data_url(&encode_png_rgba(&self.0), Some(PNG))
    }
}

/// js_round for a byte. Adding 0.5 would make 1 of the number just below 0.5.
pub(super) fn rounded(value: f64) -> u8 {
    (value + 0.5_f64.next_down()) as u8
}

/// Lay one pixel over another. Halves round to even, as canvas bytes do. One
/// that nobody can see changes nothing.
fn over(under: &mut [u8], pixel: [u8; 4]) {
    if pixel[3] == 0 {
        return;
    }
    if under[3] == 0 || pixel[3] == 255 {
        under.copy_from_slice(&pixel);
    } else {
        let alpha = f64::from(pixel[3]) / 255.0;
        let below = f64::from(under[3]) / 255.0 * (1.0 - alpha);
        let total = alpha + below;
        for channel in 0..3 {
            under[channel] = ((f64::from(pixel[channel]) * alpha + f64::from(under[channel]) * below) / total).round_ties_even() as u8;
        }
        under[3] = (total * 255.0).round_ties_even() as u8;
    }
}

// ---------------------------------------------------------------- resize

/// The size a resize asks for. Zero for one side means that it follows the
/// other.
pub(super) fn resize_target(node: &Node) -> Result<(u32, u32)> {
    let side = |key| whole_number(node.fields.get(key), 0).clamp(0, u32::MAX.into()) as u32;
    match (side("width"), side("height")) {
        (0, 0) => Err(bad_setting("set a width or height to resize to")),
        (width, height) => output_size(f64::from(width), f64::from(height)).map(|()| (width, height)),
    }
}

fn output_size(width: f64, height: f64) -> Result<()> {
    if width.max(height) <= f64::from(MAX_IMAGE_DIM) {
        return Ok(());
    }
    let side = |side: f64| if side > 0.0 { side.to_string() } else { "?".into() };
    Err(bad_setting(format!("the resized image would be {}×{} — at most {MAX_IMAGE_DIM} pixels a side", side(width), side(height))))
}

/// Canvas size, and where the whole source picture lands on it.
pub(super) fn resize_plan(
    source: (u32, u32),
    mode: &str,
    target: (u32, u32),
) -> Result<((u32, u32), Place)> {
    crop_plan(source, mode, target, [0.5; 2])
}

fn crop_plan(
    (sw, sh): (u32, u32),
    mode: &str,
    (tw, th): (u32, u32),
    [x, y]: [f64; 2],
) -> Result<((u32, u32), Place)> {
    let (sw, sh, tw, th) = (f64::from(sw), f64::from(sh), f64::from(tw), f64::from(th));
    let side = |length: f64| js_round(length).max(1.0);
    let wanted = |target: f64, source: f64| if target > 0.0 { target / source } else { f64::INFINITY };
    let (width, height) = if mode == "fit" {
        let scale = wanted(tw, sw).min(wanted(th, sh)).min(1.0); // never upscale
        (side(sw * scale), side(sh * scale))
    } else {
        (if tw > 0.0 { tw } else { side(th * sw / sh) }, if th > 0.0 { th } else { side(tw * sh / sw) })
    };
    output_size(width, height)?;
    let place = if matches!(mode, "fit" | "exact") {
        Place { x: 0.0, y: 0.0, w: width, h: height }
    } else {
        // Fill: the focus selects how much of the excess lands above and to the left.
        let scale = (width / sw).max(height / sh);
        let (w, h) = (sw * scale, sh * scale);
        Place {
            x: (width - w) * x,
            y: (height - h) * y,
            w,
            h,
        }
    };
    Ok(((width as u32, height as u32), place))
}

/// Resize a picture. `mode` is fit, fill or exact. A PNG stays a PNG and
/// needs no other program. Anything else comes back as a JPEG, or as a PNG
/// when some of the result is see-through. The size is limited in pixels only: whether the result fits into a request is
/// up to the step that sends it.
pub(super) fn resize(url: &str, mode: &str, target: (u32, u32), focus: [f64; 2]) -> Result<String> {
    let plan = |size| crop_plan(size, mode, target, focus);
    let bytes = media_bytes(url)?;
    let kind = sniff_mime(&bytes);
    if kind == SVG {
        return draw_svg(&bytes, None, |own| {
            plan(own).map(|(size, at)| (size, [at.x, at.y, at.w, at.h]))
        });
    }
    if kind == PNG {
        let img = png_pixels(&bytes)?;
        let (size, place) = plan((img.width, img.height))?;
        let mut canvas = Canvas::new(size, [0; 4]);
        canvas.draw(&img, place, true, &stop::current())?;
        return Ok(canvas.into_url());
    }
    let dir = TempDir::new()?;
    let picture = Stored::write(&dir, "image", &bytes, url)?;
    let ((w, h), place) = plan(picture.size)?;
    let scale = if (place.w, place.h) == (w.into(), h.into()) {
        format!("scale={w}:{h}")
    } else {
        let [x, y] = focus;
        format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}:(iw-ow)*{x}:(ih-oh)*{y}:exact=1")
    };
    let draw = |name: &str, filters: String, options: &str| {
        let out = dir.path(name);
        ffmpeg(Args::new("-i").arg(&picture.file).opts("-vf").arg(filters).opts("-frames:v 1").opts(options).arg(&out))?;
        read_output(&out)
    };
    if picture.alpha {
        let filters = format!("{}{ON_BLACK}{scale},format=gbrap16le,unpremultiply=inplace=1", picture.turn);
        let png = draw("out.png", filters, "-pix_fmt rgba")?;
        if is_see_through(&decode_png(&png)?) {
            return Ok(bytes_to_data_url(&png, Some(PNG)));
        }
    }
    Ok(bytes_to_data_url(&draw("out.jpg", format!("{}{scale}", picture.turn), "-q:v 2")?, Some(JPEG)))
}

// ---------------------------------------------------------------- fitting a decision model

fn too_large(message: impl Into<String>) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::BodyTooLarge, message)
}

/// A JPEG for a decision model: long edge up to `max_side` and a data: URL
/// up to `budget` characters. On white, so that a transparent picture does
/// not turn black. Quality goes down first, then the size.
pub(crate) fn fit_image_jpeg(url: &str, max_side: i64, budget: usize) -> Result<String> {
    let dir = TempDir::new()?;
    let picture = Stored::write(&dir, "image", &media_bytes(url)?, url)?;
    let (sw, sh) = (f64::from(picture.size.0), f64::from(picture.size.1));
    let mut scale = (max_side as f64 / sw.max(sh)).min(1.0);
    let out = dir.path("out.jpg");
    for _ in 0..6 {
        let even = |side: f64| (js_round(side * scale / 2.0) * 2.0).max(2.0);
        let (w, h) = (even(sw), even(sh));
        for quality in ["3", "5", "8", "12"] {
            ffmpeg(Args::new("-i").arg(&picture.file).opts("-filter_complex")
                .arg(format!(
                    "color=c=white:s={w}x{h}[bg];[0:v]{}{ON_BLACK}scale={w}:{h},format=rgba[fg];\
                     [bg][fg]overlay=shortest=1:format=rgb:alpha=premultiplied,format=yuvj420p",
                    picture.turn
                ))
                .opts("-frames:v 1 -q:v").arg(quality).arg(&out))?;
            let fitted = bytes_to_data_url(&read_output(&out)?, Some(JPEG));
            if fitted.len() <= budget {
                return Ok(fitted);
            }
        }
        scale *= 0.75;
    }
    Err(too_large("couldn't shrink an image small enough for the decision model"))
}

// ---------------------------------------------------------------- inpaint mask

/// Is this mask a cutout? It has see-through parts, and colors or one flat
/// tone: its shape is the mask. Brush strokes are white already, and a drawn
/// mask has dark and light parts in shades of grey. Very faint pixels do not
/// tell their color.
fn is_cutout(mask: &PngImage) -> bool {
    let (mut clear, mut white) = (false, true);
    let (mut seen, mut hued, mut dark, mut light) = (0_usize, 0_usize, 255, 0);
    for pixel in mask.rgba.chunks_exact(4) {
        let opacity = f64::from(pixel[3]);
        clear |= pixel[3] < 250;
        if pixel[3] == 0 {
            continue;
        }
        // A canvas keeps a color multiplied by its opacity, in whole numbers,
        // so a faint one comes back changed.
        let shown = [pixel[0], pixel[1], pixel[2]].map(|color| js_round(js_round(f64::from(color) * opacity / 255.0) * 255.0 / opacity) as i32);
        let (low, high) = (shown[0].min(shown[1]).min(shown[2]), shown[0].max(shown[1]).max(shown[2]));
        white &= low >= 250;
        if pixel[3] >= 32 {
            seen += 1;
            hued += usize::from(high - low > 24);
            dark = dark.min(high);
            light = light.max(low);
        }
    }
    clear && !white && (hued as f64 > seen as f64 / 100.0 || light - dark < 96)
}

/// The mask that goes out: on black, and a cutout in white.
fn on_black(mut mask: PngImage) -> String {
    let is_cutout = is_cutout(&mask);
    for pixel in mask.rgba.chunks_exact_mut(4) {
        let opacity = f64::from(pixel[3]);
        for color in &mut pixel[..3] {
            *color = (if is_cutout { 255.0 } else { f64::from(*color) } * opacity / 255.0).round_ties_even() as u8;
        }
        pixel[3] = 255;
    }
    Canvas(mask).into_url()
}

/// The mask on opaque black at the source picture's size: white is painted
/// over, black is kept. A cutout becomes white, whatever its colors. Two PNGs
/// need no other program.
pub(crate) fn mask_to_source(mask_url: &str, source_url: &str) -> Result<String> {
    let (source, mask) = (media_bytes(source_url)?, media_bytes(mask_url)?);
    // Name the picture that failed, unless something else ended the work.
    let reading = |what: &'static str| move |e: NanoodleError| {
        if is_final(&e) || is_too_large(&e) { e } else { media_failed(format!("couldn't read the {what}")) }
    };
    let (w, h) = own_pixels(&source, None).and_then(|own| match own {
        Some(image) => Ok((image.width, image.height)),
        None => Stored::write(&TempDir::new()?, "source", &source, source_url).map(|stored| stored.size),
    }).map_err(reading("source image"))?;
    if u64::from(w) * u64::from(h) > u64::from(MAX_IMAGE_DIM).pow(2) {
        return Err(media_failed(format!("the source image is too large ({w}×{h})")));
    }
    if let Some(mask) = own_pixels(&mask, Some((w, h))).map_err(reading("mask"))? {
        let mut canvas = Canvas::new((w, h), [0; 4]);
        canvas.draw(&mask, Place { x: 0.0, y: 0.0, w: w.into(), h: h.into() }, true, &stop::current())?;
        return Ok(on_black(canvas.0));
    }
    let dir = TempDir::new()?;
    let mask = Stored::write(&dir, "mask", &mask, mask_url).map_err(reading("mask"))?;
    let out = dir.path("out.png");
    let (kept, format) = if mask.alpha { ("format=gbrap16le,unpremultiply=inplace=1,format=rgba", "rgba") } else { ("format=rgb24", "rgb24") };
    let png = ffmpeg(Args::new("-i").arg(&mask.file).opts("-vf")
        .arg(format!("{}{ON_BLACK}scale={w}:{h}:flags=bilinear,{kept}", mask.turn))
        .opts(&format!("-frames:v 1 -pix_fmt {format} -pred none")).arg(&out))
        .and_then(|_| read_output(&out)).map_err(reading("mask"))?;
    if mask.alpha { Ok(on_black(decode_png(&png).map_err(reading("mask"))?)) } else { Ok(bytes_to_data_url(&png, Some(PNG))) }
}

// ---------------------------------------------------------------- composite

/// Canvas size and one place per picture. A stack scales every picture to
/// the widest width and a row to the tallest height. A grid is near square
/// and centres each picture in a cell that holds the largest.
fn composite_plan(sizes: &[(f64, f64)], layout: &str, gap: f64) -> ((f64, f64), Vec<Place>) {
    let widest = sizes.iter().map(|size| size.0).fold(0.0, f64::max);
    let tallest = sizes.iter().map(|size| size.1).fold(0.0, f64::max);
    let side = |length: f64| js_round(length).max(1.0);
    if layout == "grid" {
        let columns = (sizes.len() as f64).sqrt().ceil();
        let rows = (sizes.len() as f64 / columns).ceil();
        let places = sizes.iter().enumerate().map(|(index, &(sw, sh))| {
            let scale = (widest / sw).min(tallest / sh);
            let (w, h) = (side(sw * scale), side(sh * scale));
            let (column, row) = (index as f64 % columns, (index as f64 / columns).floor());
            Place { x: column * (widest + gap) + js_round((widest - w) / 2.0), y: row * (tallest + gap) + js_round((tallest - h) / 2.0), w, h }
        }).collect();
        return ((columns * widest + (columns - 1.0) * gap, rows * tallest + (rows - 1.0) * gap), places);
    }
    let mut end = 0.0;
    let places = sizes.iter().map(|&(sw, sh)| {
        if layout == "row" {
            let place = Place { x: end, y: 0.0, w: side(sw * tallest / sh), h: tallest };
            end += place.w + gap;
            place
        } else {
            let place = Place { x: 0.0, y: end, w: widest, h: side(sh * widest / sw) };
            end += place.h + gap;
            place
        }
    }).collect();
    (if layout == "row" { (end - gap, tallest) } else { (widest, end - gap) }, places)
}

/// Where a picture lies on the first one. `scale` is in percent of the largest
/// size that fits, `x` and `y` in percent of the room that is left. The order
/// of the sums is that of the website: 45 pixels at 70 % are 31.499…, not 31.5.
fn layer_place((width, height): (f64, f64), (w, h): (f64, f64), [scale, x, y]: [f64; 3]) -> Place {
    let fit = (width / w).min(height / h) * (scale.clamp(1.0, 1000.0) / 100.0);
    let (w, h) = (js_round(w * fit).max(1.0), js_round(h * fit).max(1.0));
    Place { x: js_round((width - w) * (x / 100.0)), y: js_round((height - h) * (y / 100.0)), w, h }
}

/// Lay pictures on the first one. That is the canvas, so one after the other
/// can be drawn and let go.
pub(super) fn layer(node: &Node, layers: &[(u32, f64, &str)], background: &str) -> Result<String> {
    let mut canvas: Option<Canvas> = None;
    for &(slot, _, url) in layers {
        let place = ["scale", "x", "y"].map(|field| super::field_number(node, &format!("{field}{slot}"))
            .or_else(|| super::field_number(node, field)).unwrap_or(50.0));
        let image = load_pixels(url)?;
        let size = |image: &PngImage| (f64::from(image.width), f64::from(image.height));
        let (w, h) = size(&image);
        let at = canvas.as_ref().map_or(Place { x: 0.0, y: 0.0, w, h }, |canvas| layer_place(size(&canvas.0), (w, h), place));
        canvas.get_or_insert_with(|| Canvas::new((image.width, image.height), background_colour(background)))
            .draw(&image, at, false, &stop::current())?;
    }
    Ok(canvas.map(Canvas::into_url).unwrap_or_default())
}

/// Transparent, unless it is a colour we know or #rrggbb.
fn background_colour(name: &str) -> [u8; 4] {
    let hex = name.trim();
    let hex = hex.strip_prefix('#').unwrap_or(hex);
    match name {
        "dark" => [24, 26, 32, 255],
        "light" => [242, 243, 245, 255],
        _ if hex.len() == 6 && hex.bytes().all(|c| c.is_ascii_hexdigit()) => {
            let [_, r, g, b] = u32::from_str_radix(hex, 16).expect("six hex digits").to_be_bytes();
            [r, g, b, 255]
        }
        _ => [0; 4],
    }
}

/// Lay out two or more pictures on one PNG.
pub(super) fn composite(urls: &[&str], layout: &str, gap: f64, background: &str) -> Result<String> {
    let too_large = || media_failed("composite: result would exceed the max image dimension");
    let limit = f64::from(MAX_IMAGE_DIM);
    let mut images = Vec::with_capacity(urls.len());
    let mut pixels = 0.0;
    for url in urls {
        let image = load_pixels(url)?;
        // No picture is made smaller, so this many cannot fit. Say so before
        // holding them all.
        pixels += f64::from(image.width) * f64::from(image.height);
        if pixels > limit * limit {
            return Err(too_large());
        }
        images.push(image);
    }
    let sizes: Vec<_> = images.iter().map(|image| (f64::from(image.width), f64::from(image.height))).collect();
    let ((width, height), places) = composite_plan(&sizes, layout, js_round(gap).max(0.0));
    if width.max(height) > limit {
        return Err(too_large());
    }
    let mut canvas = Canvas::new((width as u32, height as u32), background_colour(background));
    let stop = stop::current();
    for (image, place) in images.iter().zip(places) {
        canvas.draw(image, place, false, &stop)?;
    }
    Ok(canvas.into_url())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resizing_rounds_halves_up_and_never_returns_an_empty_side() {
        let plan = |source, mode, target| resize_plan(source, mode, target).map(|(size, _)| size);
        // 5 × 0.5 = 2.5 → 3, where rounding to even would give 2.
        assert_eq!(plan((10, 5), "fit", (5, 0)).unwrap(), (5, 3));
        assert_eq!(plan((10, 5), "fit", (500, 500)).unwrap(), (10, 5));
        assert_eq!(plan((1000, 1), "fit", (10, 0)).unwrap(), (10, 1));
        assert_eq!(plan((10, 5), "exact", (0, 9)).unwrap(), (18, 9));
        assert_eq!(resize_plan((10, 5), "fill", (4, 4)).unwrap(), ((4, 4), Place { x: -2.0, y: 0.0, w: 8.0, h: 4.0 }));
        let at = |size, mode, focus| crop_plan(size, mode, (50, 50), focus).unwrap().1;
        assert_eq!(at((200, 100), "fill", [0.125, 0.5]).x, -6.25);
        assert_eq!(at((100, 200), "fill", [0.5, 0.125]).y, -6.25);
        assert_eq!(at((200, 100), "exact", [0.9, 0.5]).x, 0.0);
        let error = plan((2, 100), "exact", (2000, 0)).unwrap_err();
        assert_eq!(error.message, "the resized image would be 2000×100000 — at most 8192 pixels a side");
        assert_eq!(error.code, Some(ErrorCode::InvalidSetting));
    }

    #[test]
    fn the_fourth_byte_of_an_old_bmp_is_no_opacity() {
        if !crate::local_media::tests::has_ffmpeg() {
            return;
        }
        let word = |value: u32| value.to_le_bytes();
        // 16 × 8 pixels of 32 bits: blue, green, red, and a byte that means nothing.
        let mut bmp = [&b"BM"[..], &word(566), &word(0), &word(54), &word(40), &word(16), &word(8), &[1, 0, 32, 0], &[0; 24]].concat();
        bmp.extend([20, 90, 200, 0].repeat(16 * 8));
        let url = bytes_to_data_url(&bmp, Some("image/bmp"));
        let small = resize(&url, "exact", (8, 4), [0.5; 2]).unwrap();
        assert!(small.starts_with("data:image/jpeg;"), "it has no see-through parts");
        for made in [&url, &small] {
            let pixels = load_pixels(made).unwrap();
            assert!(pixels.rgba.chunks_exact(4).all(|pixel| pixel.iter().zip([200, 90, 20, 255]).all(|(is, was)| is.abs_diff(was) <= 6)), "{:?}", &pixels.rgba[..4]);
        }
    }

    #[test]
    fn white_in_a_mask_stays_white_whatever_the_version_of_ffmpeg() {
        if !crate::local_media::tests::has_ffmpeg() {
            return;
        }
        // A GIF is left to ffmpeg. The right half is clear, so it is laid on black.
        let mut gif = b"GIF89a\x04\0\x01\0\x80\0\0\xff\xff\xff\0\0\0\x21\xf9\x04\x01\0\0\x01\0\x2c\0\0\0\0\x04\0\x01\0\0\x02\x03".to_vec();
        // Codes of 3 bits: clear, 0, 0, clear, 1, 1, end.
        let codes = [4_u32, 0, 0, 4, 1, 1, 5].iter().enumerate().fold(0, |bits, (at, code)| bits | code << (3 * at));
        gif.extend([&codes.to_le_bytes()[..3], b"\0;"].concat());
        let mask = mask_to_source(&bytes_to_data_url(&gif, Some("image/gif")), &Canvas::new((4, 1), [9; 4]).into_url()).unwrap();
        let bytes = data_url_bytes(&mask).unwrap().0;
        assert_eq!(decode_png(&bytes).unwrap().rgba, [[255; 4], [255; 4], [0, 0, 0, 255], [0, 0, 0, 255]].concat());
    }

    #[test]
    fn composites_share_a_side_or_a_cell() {
        let sizes = [(10.0, 20.0), (20.0, 10.0), (5.0, 5.0)];
        let place = |x, y, w, h| Place { x, y, w, h };
        assert_eq!(composite_plan(&sizes, "over", 2.0), ((20.0, 74.0), vec![place(0., 0., 20., 40.), place(0., 42., 20., 10.), place(0., 54., 20., 20.)]));
        assert_eq!(composite_plan(&sizes, "row", 0.0), ((70.0, 20.0), vec![place(0., 0., 10., 20.), place(10., 0., 40., 20.), place(50., 0., 20., 20.)]));
        assert_eq!(composite_plan(&sizes, "grid", 1.0), ((41.0, 41.0), vec![place(5., 0., 10., 20.), place(21., 5., 20., 10.), place(0., 21., 20., 20.)]));
    }

    #[test]
    fn a_layer_keeps_its_shape_and_can_stick_out() {
        let place = |x, y, w, h| Place { x, y, w, h };
        assert_eq!(layer_place((40.0, 20.0), (30.0, 30.0), [50.0; 3]), place(15., 5., 10., 10.));
        assert_eq!(layer_place((40.0, 20.0), (30.0, 30.0), [2000.0, 100.0, 100.0]), place(-160., -180., 200., 200.));
        assert_eq!(layer_place((45.0, 45.0), (45.0, 45.0), [70.0, 0.0, 0.0]), place(0., 0., 31., 31.));
        assert_eq!(layer_place((10.0, 10.0), (1000.0, 1.0), [-5.0, 150.0, -50.0]), place(14., -4., 1., 1.));
    }

    #[test]
    fn a_half_clear_pixel_blends_with_what_is_under_it() {
        let mut pixel = [0, 0, 0, 255];
        over(&mut pixel, [255, 255, 255, 128]);
        assert_eq!(pixel, [128, 128, 128, 255]);
        let mut pixel = [0; 4];
        over(&mut pixel, [9, 8, 7, 6]);
        assert_eq!(pixel, [9, 8, 7, 6]);
        let mut pixel = [0; 4];
        over(&mut pixel, [9, 8, 7, 0]);
        assert_eq!(pixel, [0; 4]);
        // Math.round: 1 for a half, 0 for the number just below.
        assert_eq!([0.5_f64.next_down(), 0.5, 1.5, 254.5, 255.0].map(rounded), [0, 1, 2, 255, 255]);
        assert_eq!(background_colour("#0a0B0c"), [10, 11, 12, 255]);
        assert_eq!(background_colour("+12345"), [0; 4]);
    }
}
