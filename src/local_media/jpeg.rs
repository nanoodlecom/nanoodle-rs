//! Writing a JPEG (ITU-T T.81, baseline): color at half the resolution, and
//! codes made for the picture. Reading one is in `sprite_jpeg`.

use super::png::PngImage;
use super::sprite_jpeg::ZIG;
use std::cmp::Reverse;

/// How coarse each frequency may be, for luma and for color: tables K.1 and
/// K.2 of the standard, row by row. A quality scales them, as in libjpeg.
const COARSENESS: [[u32; 64]; 2] = [
    [
        16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56, 14, 17, 22, 29, 51, 87, 80, 62,
        18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113, 92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
    ],
    [
        17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99, 47, 66, 99, 99, 99, 99, 99, 99,
        99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    ],
];
/// Which part of the picture the blocks of one 16 × 16 square hold: four of
/// luma, one of each color.
const PARTS: [usize; 6] = [0, 0, 0, 0, 1, 2];
/// Not a symbol of any table. It takes the code of only ones, which must stay
/// unused.
const RESERVED: usize = 256;

/// 64 quantized frequencies, lowest first.
type Block = [i16; 64];

fn quantizers(quality: u32) -> [[u8; 64]; 2] {
    let quality = quality.clamp(50, 100);
    COARSENESS.map(|table| ZIG.map(|at| ((table[at] * (200 - 2 * quality) + 50) / 100).clamp(1, 255) as u8))
}

/// The frequencies in 8 × 8 samples.
fn transform(samples: &[f32; 64], waves: &[[f32; 8]; 8]) -> [f32; 64] {
    let turn = |from: &[f32; 64]| {
        // One direction, with the result on its side. Twice is both.
        let mut out = [0.0; 64];
        for (row, values) in from.chunks_exact(8).enumerate() {
            for (frequency, wave) in waves.iter().enumerate() {
                out[frequency * 8 + row] = values.iter().zip(wave).map(|(value, wave)| value * wave).sum();
            }
        }
        out
    };
    turn(&turn(samples))
}

/// The picture as blocks, square by square. What is see-through is ignored.
fn blocks(image: &PngImage, quantizers: &[[u8; 64]; 2]) -> Vec<Block> {
    let waves: [[f32; 8]; 8] = std::array::from_fn(|frequency| std::array::from_fn(|at| {
        let scale = if frequency == 0 { 0.125_f64.sqrt() } else { 0.5 };
        (scale * ((2 * at + 1) as f64 * frequency as f64 * std::f64::consts::PI / 16.0).cos()) as f32
    }));
    let (width, height) = (image.width as usize, image.height as usize);
    let mut out = Vec::with_capacity(width.div_ceil(16) * height.div_ceil(16) * PARTS.len());
    for top in (0..height).step_by(16) {
        for left in (0..width).step_by(16) {
            let mut parts = [[0.0_f32; 64]; 6];
            for y in 0..16 {
                // Past the edge, its last pixel goes on.
                let row = &image.rgba[(top + y).min(height - 1) * width * 4..][..width * 4];
                for x in 0..16 {
                    let pixel = &row[(left + x).min(width - 1) * 4..][..3];
                    let [r, g, b] = [pixel[0], pixel[1], pixel[2]].map(f32::from);
                    parts[y / 8 * 2 + x / 8][y % 8 * 8 + x % 8] = 0.299 * r + 0.587 * g + 0.114 * b - 128.0;
                    let color = y / 2 * 8 + x / 2;
                    parts[4][color] += (-0.168_736 * r - 0.331_264 * g + 0.5 * b) / 4.0;
                    parts[5][color] += (0.5 * r - 0.418_688 * g - 0.081_312 * b) / 4.0;
                }
            }
            for (samples, part) in parts.iter().zip(PARTS) {
                let found = transform(samples, &waves);
                let quantizer = &quantizers[part.min(1)];
                out.push(std::array::from_fn(|at| (found[ZIG[at]] / f32::from(quantizer[at])).round().clamp(-1023.0, 1023.0) as i16));
            }
        }
    }
    out
}

/// Everything that is written for the blocks, in order: the table, the symbol
/// and the value that follows it. Tables 0 and 2 are for the first value of a
/// block, 1 and 3 for the others. The last four bits of a symbol are the
/// length of the value.
fn each_symbol(blocks: &[Block], mut write: impl FnMut(usize, u8, i16)) {
    let length = |value: i16| (16 - value.unsigned_abs().leading_zeros()) as u8;
    let mut before = [0; 3];
    for (block, part) in blocks.iter().zip(PARTS.into_iter().cycle()) {
        let table = part.min(1) * 2;
        let change = block[0] - before[part];
        before[part] = block[0];
        write(table, length(change), change);
        let mut zeros = 0;
        for &value in &block[1..] {
            if value == 0 {
                zeros += 1;
                continue;
            }
            while zeros > 15 {
                write(table + 1, 0xf0, 0);
                zeros -= 16;
            }
            write(table + 1, zeros << 4 | length(value), value);
            zeros = 0;
        }
        if zeros > 0 {
            write(table + 1, 0, 0); // only zeros from here
        }
    }
}

/// The codes of one table.
struct Codes {
    /// The code of each symbol, and how many bits it has.
    of: [(u32, u32); 257],
    /// How many codes have 1, 2, … 16 bits.
    counts: [u8; 16],
    /// The symbols, shortest code first.
    symbols: Vec<u8>,
}

/// Short codes for what is used often. None has more than 16 bits.
fn codes(mut uses: [u32; 257]) -> Codes {
    uses[RESERVED] = 1;
    let mut lengths = loop {
        // Join the two rarest groups until one is left. Each join makes the
        // codes in both one bit longer.
        let mut lengths = [0_u32; 257];
        let mut groups: Vec<_> = (0..257).filter(|symbol| uses[*symbol] > 0).map(|symbol| (u64::from(uses[symbol]), vec![symbol])).collect();
        while groups.len() > 1 {
            groups.sort_by_key(|(uses, _)| Reverse(*uses));
            let ((one, mut symbols), (other, more)) = (groups.pop().expect("two"), groups.pop().expect("two"));
            symbols.extend(more);
            symbols.iter().for_each(|symbol| lengths[*symbol] += 1);
            groups.push((one + other, symbols));
        }
        if lengths.iter().all(|length| *length <= 16) {
            break lengths;
        }
        uses = uses.map(|uses| uses.div_ceil(2));
    };
    // The last code of the longest ones is the one of only ones.
    let longest = (0..257).max_by_key(|symbol| lengths[*symbol]).expect("some");
    lengths.swap(longest, RESERVED);

    let mut order: Vec<usize> = (0..257).filter(|symbol| lengths[*symbol] > 0).collect();
    order.sort_by_key(|symbol| (lengths[*symbol], *symbol));
    order.pop();
    let mut codes = Codes { of: [(0, 0); 257], counts: [0; 16], symbols: order.iter().map(|symbol| *symbol as u8).collect() };
    let (mut next, mut bits) = (0, 0);
    for symbol in order {
        next <<= lengths[symbol] - bits;
        bits = lengths[symbol];
        codes.of[symbol] = (next, bits);
        codes.counts[bits as usize - 1] += 1;
        next += 1;
    }
    codes
}

#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    pending: u32,
    count: u32,
}

impl Bits {
    /// Write the last `count` bits of `value`, up to 16.
    fn put(&mut self, value: u32, count: u32) {
        self.pending = self.pending << count | value & ((1 << count) - 1);
        self.count += count;
        while self.count >= 8 {
            self.count -= 8;
            let byte = (self.pending >> self.count) as u8;
            self.out.push(byte);
            if byte == 0xff {
                self.out.push(0); // so that it is not taken for a marker
            }
        }
    }
}

fn segment(out: &mut Vec<u8>, marker: u8, content: &[u8]) {
    out.extend([0xff, marker]);
    out.extend((content.len() as u16 + 2).to_be_bytes());
    out.extend(content);
}

/// `quality` goes from 50 to 100, with the meaning it has in libjpeg.
pub(super) fn encode_jpeg(image: &PngImage, quality: u32) -> Vec<u8> {
    let quantizers = quantizers(quality);
    let blocks = blocks(image, &quantizers);
    let mut uses = [[0; 257]; 4];
    each_symbol(&blocks, |table, symbol, _| uses[table][usize::from(symbol)] += 1);
    let tables = uses.map(codes);

    let mut out = vec![0xff, 0xd8];
    segment(&mut out, 0xe0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
    for (id, table) in (0..).zip(&quantizers) {
        segment(&mut out, 0xdb, &[&[id], &table[..]].concat());
    }
    let ([h0, h1], [w0, w1]) = ((image.height as u16).to_be_bytes(), (image.width as u16).to_be_bytes());
    segment(&mut out, 0xc0, &[8, h0, h1, w0, w1, 3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
    for (id, table) in [0x00, 0x10, 0x01, 0x11].into_iter().zip(&tables) {
        segment(&mut out, 0xc4, &[&[id], &table.counts[..], &table.symbols].concat());
    }
    segment(&mut out, 0xda, &[3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]);
    let mut bits = Bits { out, ..Bits::default() };
    each_symbol(&blocks, |table, symbol, value| {
        let (code, length) = tables[table].of[usize::from(symbol)];
        bits.put(code, length);
        // A negative value is written as one less.
        bits.put((value - i16::from(value < 0)) as u32, u32::from(symbol & 15));
    });
    bits.put(0x7f, 7); // fill the last byte
    bits.out.extend([0xff, 0xd9]);
    bits.out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_media::sprite_jpeg::decode_jpeg;

    fn picture(width: u32, height: u32, color: impl Fn(u32, u32) -> [u8; 3]) -> PngImage {
        let at = |index: u32| (index % width, index / width);
        let rgba = (0..width * height).map(at).flat_map(|(x, y)| { let [r, g, b] = color(x, y); [r, g, b, 255] }).collect();
        PngImage { width, height, rgba }
    }

    /// The largest and the mean difference between a picture and its JPEG.
    fn differences(image: &PngImage, quality: u32) -> (u8, f64) {
        let again = decode_jpeg(&encode_jpeg(image, quality), 1 << 24).unwrap();
        assert_eq!((again.width, again.height, again.rgba.len()), (image.width, image.height, image.rgba.len()));
        let found = || image.rgba.iter().zip(&again.rgba).map(|(a, b)| a.abs_diff(*b));
        (found().max().unwrap(), found().map(f64::from).sum::<f64>() / image.rgba.len() as f64)
    }

    #[test]
    fn a_jpeg_shows_the_picture_it_was_made_from() {
        // No side is a multiple of 16, and one picture is a single pixel.
        for (width, height) in [(1, 1), (7, 40), (33, 17), (150, 90)] {
            let smooth = picture(width, height, |x, y| [(x * 255 / width) as u8, (y * 255 / height) as u8, 90]);
            let (most, mean) = differences(&smooth, 92);
            assert!(most <= 16 && mean < 2.5, "{width}×{height}: {most} {mean}");
        }
        for color in [[0, 0, 0], [255, 255, 255], [255, 0, 0], [0, 0, 255], [12, 200, 99]] {
            let (most, _) = differences(&picture(20, 20, |_, _| color), 80);
            assert!(most <= 3, "{color:?}: {most}");
        }
    }

    #[test]
    fn noise_takes_every_kind_of_code_and_more_room_at_a_higher_quality() {
        let noise = picture(200, 120, |x, y| {
            let mixed = (x + y * 200).wrapping_mul(2_654_435_761);
            (mixed ^ mixed >> 15).wrapping_mul(2_246_822_519).to_be_bytes()[..3].try_into().unwrap()
        });
        assert!(differences(&noise, 100).1 < 60.0);
        assert!(encode_jpeg(&noise, 92).len() > encode_jpeg(&noise, 80).len());
    }

    #[test]
    fn no_code_is_longer_than_sixteen_bits_or_only_ones() {
        // Each symbol is used as often as the two before it together. Without
        // a limit, that makes codes of 40 bits.
        let mut uses = [0; 257];
        let (mut one, mut next) = (1_u32, 1);
        for uses in uses.iter_mut().take(40) {
            *uses = one;
            (one, next) = (next, one + next);
        }
        for uses in [uses, std::array::from_fn(|symbol| u32::from(symbol == 9)), [1; 257]] {
            let codes = codes(uses);
            let used: Vec<_> = codes.of.iter().filter(|(_, bits)| *bits > 0).collect();
            assert_eq!((used.len(), codes.symbols.len()), (uses[..256].iter().filter(|uses| **uses > 0).count(), used.len()));
            for (index, (code, bits)) in used.iter().enumerate() {
                assert!(*bits <= 16 && *code != (1 << bits) - 1);
                let starts = |other: &(u32, u32)| other.1 >= *bits && other.0 >> (other.1 - bits) == *code;
                assert!(used.iter().enumerate().all(|(at, other)| at == index || !starts(other)));
            }
        }
    }
}
