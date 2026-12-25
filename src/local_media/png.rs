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
    encode(img, Compression::default())
}

/// For a file that is read once and thrown away: larger, and much sooner done.
pub(super) fn encode_png_fast(img: &PngImage) -> Vec<u8> {
    encode(img, Compression::fast())
}

fn encode(img: &PngImage, level: Compression) -> Vec<u8> {
    let mut rows = Vec::with_capacity(img.rgba.len() + img.height as usize);
    for row in img.rgba.chunks_exact(img.width as usize * 4) {
        rows.push(0); // no filter
        rows.extend(row);
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = [img.width.to_be_bytes(), img.height.to_be_bytes()].concat();
    header.extend([8, 6, 0, 0, 0]);
    png_chunk(&mut out, b"IHDR", &header);
    png_chunk(&mut out, b"IDAT", &compress(&rows, level));
    png_chunk(&mut out, b"IEND", &[]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inflating_stops_at_the_size_the_header_gives() {
        let packed = zlib_deflate(&vec![7; 100_000]);
        assert_eq!(zlib_inflate(&packed, 100_000).unwrap().len(), 100_000);
        assert_eq!(zlib_inflate(&packed, 99_999).unwrap_err().message, "deflate output exceeds image dimensions");
        assert_eq!(zlib_inflate(&packed[..packed.len() - 9], 100_000).unwrap_err().message, "bad zlib stream");
    }
}
