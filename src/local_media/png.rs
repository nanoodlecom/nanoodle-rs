//! Pixels, and the PNG and zlib code that every picture step shares.

use super::{media_failed, sprite_codecs};
use crate::Result;
use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression, Crc};
use std::io::{Read, Write};

/// Straight-alpha 8-bit RGBA, `width * height * 4` bytes.
#[derive(Clone)]
pub(crate) struct PngImage {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(crate) rgba: Vec<u8>,
}

/// The pixels of a PNG as they are stored, up to 8192 on each side.
pub(crate) fn decode_png(bytes: &[u8]) -> Result<PngImage> {
    sprite_codecs::read_png(bytes, false)
}

/// The size that the header of a PNG states.
pub(super) fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let side = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    Some((side(16)?, side(20)?))
}

/// Inflate no more than the picture's header asks for.
pub(super) fn zlib_inflate(data: &[u8], limit: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    ZlibDecoder::new(data).take(limit as u64 + 1).read_to_end(&mut out).map_err(|_| media_failed("bad zlib stream"))?;
    if out.len() > limit {
        return Err(media_failed("deflate output exceeds image dimensions"));
    }
    Ok(out)
}

pub(super) fn zlib_deflate(data: &[u8]) -> Vec<u8> {
    compress(data, Compression::default())
}

fn compress(data: &[u8], level: Compression) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), level);
    encoder.write_all(data).and_then(|()| encoder.finish()).expect("writing to memory")
}

pub(super) fn crc32(data: &[u8]) -> u32 {
    let mut crc = Crc::new();
    crc.update(data);
    crc.sum()
}

pub(super) fn png_chunk(out: &mut Vec<u8>, ty: &[u8; 4], data: &[u8]) {
    out.extend((data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend(ty);
    out.extend(data);
    out.extend(crc32(&out[start..]).to_be_bytes());
}

pub(super) fn encode_png_rgba(img: &PngImage) -> Vec<u8> {
    encode(img, &filtered(img), Compression::default())
}

/// For a file that is read once and thrown away: larger, and much sooner done.
pub(super) fn encode_png_fast(img: &PngImage) -> Vec<u8> {
    encode(img, &unfiltered(img), Compression::fast())
}

/// For each row the filter with the smallest sum of absolute differences.
/// Without them a photo is half as large again.
fn filtered(img: &PngImage) -> Vec<u8> {
    let stride = img.width as usize * 4;
    let mut rows = Vec::with_capacity(img.rgba.len() + img.height as usize);
    let mut above = &*vec![0; stride];
    let mut tries = [(); 5].map(|()| vec![0; stride]);
    for row in img.rgba.chunks_exact(stride) {
        // What a byte is less its neighbours a (left), b (above) and c (above left).
        let mut attempt = |filter: usize, guess: fn(u8, u8, u8) -> u8| {
            let out = &mut tries[filter];
            for i in 0..4 {
                out[i] = row[i].wrapping_sub(guess(0, above[i], 0));
            }
            for (((out, now), a), (b, c)) in out[4..].iter_mut().zip(&row[4..]).zip(row).zip(above[4..].iter().zip(above)) {
                *out = now.wrapping_sub(guess(*a, *b, *c));
            }
            out.iter().map(|byte| u64::from((*byte as i8).unsigned_abs())).sum::<u64>()
        };
        let sums = [
            attempt(0, |_, _, _| 0), attempt(1, |a, _, _| a), attempt(2, |_, b, _| b),
            attempt(3, |a, b, _| ((u16::from(a) + u16::from(b)) / 2) as u8), attempt(4, paeth),
        ];
        let best = (0..5).min_by_key(|filter| sums[*filter]).expect("five filters");
        rows.push(best as u8);
        rows.extend(&tries[best]);
        above = row;
    }
    rows
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let [left, up, corner] = [a, b, c].map(i16::from);
    let (to_a, to_b, to_c) = ((up - corner).abs(), (left - corner).abs(), (left + up - 2 * corner).abs());
    if to_a <= to_b && to_a <= to_c { a } else if to_b <= to_c { b } else { c }
}

fn unfiltered(img: &PngImage) -> Vec<u8> {
    img.rgba.chunks_exact(img.width as usize * 4).flat_map(|row| [0].iter().chain(row)).copied().collect()
}

fn encode(img: &PngImage, rows: &[u8], level: Compression) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = [img.width.to_be_bytes(), img.height.to_be_bytes()].concat();
    header.extend([8, 6, 0, 0, 0]);
    png_chunk(&mut out, b"IHDR", &header);
    png_chunk(&mut out, b"IDAT", &compress(rows, level));
    png_chunk(&mut out, b"IEND", &[]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each row of this one asks for another filter: a flat one, one like its
    /// left, its upper, both and its corner neighbour.
    #[test]
    fn rows_are_filtered_and_come_back_whole() {
        let mut seed = 5_u32;
        let mut noise = |most: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % most
        };
        let (width, height) = (64_usize, 40_usize);
        let mut rgba = vec![0_u8; width * height * 4];
        for at in 0..rgba.len() {
            let (x, y) = (at / 4 % width, at / 4 / width);
            let near = |back: usize| if at >= back { u32::from(rgba[at - back]) } else { 0 };
            let (left, above, corner) = (near(4), near(width * 4), near(width * 4 + 4));
            rgba[at] = match y % 5 {
                _ if x == 0 || y == 0 => noise(256),
                0 => noise(3),
                1 => left + noise(3),
                2 => above + noise(3),
                3 => (left + above) / 2 + noise(3),
                _ => if noise(2) == 0 { left } else { above + left - corner.min(above + left) },
            } as u8;
        }
        let image = PngImage { width: width as u32, height: height as u32, rgba };
        let rows = filtered(&image);
        let used: std::collections::BTreeSet<_> = rows.iter().step_by(width * 4 + 1).collect();
        assert_eq!(used.len(), 5, "{used:?}");
        assert!(decode_png(&encode_png_rgba(&image)).unwrap().rgba == image.rgba);
        assert!(decode_png(&encode_png_fast(&image)).unwrap().rgba == image.rgba);
    }

    #[test]
    fn inflating_stops_at_the_size_the_header_gives() {
        let packed = zlib_deflate(&vec![7; 100_000]);
        assert_eq!(zlib_inflate(&packed, 100_000).unwrap().len(), 100_000);
        assert_eq!(zlib_inflate(&packed, 99_999).unwrap_err().message, "deflate output exceeds image dimensions");
        assert_eq!(zlib_inflate(&packed[..packed.len() - 9], 100_000).unwrap_err().message, "bad zlib stream");
    }
}
