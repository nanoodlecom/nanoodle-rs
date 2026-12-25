//! QR codes in byte mode, versions 3 to 20, levels M, Q and H. The same code
//! for a text as the website's `page-assets/qr/qr.mjs` writes.
//!
//! Derived from the "QR Code generator library" by Project Nayuki, rewritten
//! and trimmed.
//!
//! Copyright (c) Project Nayuki. (MIT License)
//! <https://www.nayuki.io/page/qr-code-generator-library>
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy
//! of this software and associated documentation files (the "Software"), to deal
//! in the Software without restriction, including without limitation the rights
//! to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//! copies of the Software, and to permit persons to whom the Software is
//! furnished to do so, subject to the following conditions: The above copyright
//! notice and this permission notice shall be included in all copies or
//! substantial portions of the Software. The Software is provided "as is",
//! without warranty of any kind, express or implied, including but not limited
//! to the warranties of merchantability, fitness for a particular purpose and
//! noninfringement. In no event shall the authors or copyright holders be liable
//! for any claim, damages or other liability, whether in an action of contract,
//! tort or otherwise, arising from, out of or in connection with the Software or
//! the use or other dealings in the Software.

/// The empty border that scanners need, in squares.
const QUIET: usize = 4;

/// How much of a code can be repaired.
struct Level {
    /// Its two format bits.
    bits: u32,
    /// For versions 1 to 20, the repair bytes in a block.
    repair: [usize; 20],
    /// The number of blocks.
    blocks: [usize; 20],
}

const M: Level = Level {
    bits: 0,
    repair: [10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26],
    blocks: [1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16],
};
const Q: Level = Level {
    bits: 3,
    repair: [13, 22, 18, 26, 18, 24, 18, 22, 20, 24, 28, 26, 24, 20, 30, 24, 28, 28, 26, 30],
    blocks: [1, 1, 2, 2, 4, 4, 6, 6, 8, 8, 8, 10, 12, 16, 12, 17, 16, 18, 21, 20],
};
const H: Level = Level {
    bits: 2,
    repair: [17, 28, 22, 16, 22, 28, 26, 26, 24, 28, 24, 28, 22, 24, 24, 30, 28, 28, 26, 28],
    blocks: [1, 1, 2, 4, 4, 4, 5, 6, 8, 8, 11, 11, 16, 16, 18, 16, 19, 21, 25, 25],
};

/// The code of a text of at most 666 bytes, with its border: how many squares
/// a side has, and for each whether it is dark.
pub(crate) fn squares(text: &str) -> (usize, Vec<bool>) {
    let code = write(text.as_bytes());
    let side = code.size + 2 * QUIET;
    let mut dark = vec![false; side * side];
    for (y, row) in code.dark.chunks_exact(code.size).enumerate() {
        dark[(y + QUIET) * side + QUIET..][..code.size].copy_from_slice(row);
    }
    (side, dark)
}

/// The middles of the small targets along one side.
fn targets(version: usize) -> Vec<usize> {
    let count = version / 7 + 2;
    let step = (version * 4 + 4).div_ceil(count * 2 - 2) * 2;
    let last = version * 4 + 10;
    std::iter::once(6).chain((0..count - 1).rev().map(|back| last - back * step)).collect()
}

/// The bytes that a code has room for, repair bytes included.
fn all_bytes(version: usize) -> usize {
    let count = version / 7 + 2;
    let bits = (16 * version + 128) * version + 64 - ((25 * count - 10) * count - 55);
    (if version > 6 { bits - 36 } else { bits }) / 8
}

fn data_bytes(version: usize, level: &Level) -> usize {
    all_bytes(version) - level.repair[version - 1] * level.blocks[version - 1]
}

/// Large squares first: the smallest size that fits with level M, but not
/// under version 3. Then as much repair as fits.
fn write(text: &[u8]) -> Code {
    // The mode takes half a byte, the length one or two, and the end the rest.
    let long = |version| version >= 10;
    let fits = |version, level: &Level| text.len() + 2 + usize::from(long(version)) <= data_bytes(version, level);
    let version = (3..=20).find(|&version| fits(version, &M)).expect("a text of at most 666 bytes");
    let level = [H, Q, M].into_iter().find(|level| fits(version, level)).expect("level M fits");

    let length = text.len() as u16;
    let mut head = vec![0x40]; // byte mode
    if long(version) {
        head.push((length >> 8) as u8);
    }
    head.push(length as u8);
    // Everything after the mode is half a byte late.
    let nibbles: Vec<u8> = std::iter::once(4).chain(head[1..].iter().chain(text).flat_map(|byte| [byte >> 4, byte & 15])).chain([0]).collect();
    let mut data: Vec<u8> = nibbles.chunks(2).map(|pair| pair[0] << 4 | pair[1]).collect();
    let padding = [0xec, 0x11].into_iter().cycle().take(data_bytes(version, &level) - data.len());
    data.extend(padding);

    let mut code = Code::new(version);
    code.place(&with_repair(&data, version, &level));
    code.choose_pattern(level.bits);
    code
}

/// Multiply in the field of 256 elements that the repair bytes are made in.
fn multiply(x: u8, y: u8) -> u8 {
    (0..8).rev().fold(0, |product, bit| (product << 1) ^ if product & 0x80 > 0 { 0x1d } else { 0 } ^ if y >> bit & 1 > 0 { x } else { 0 })
}

/// The data in blocks with their repair bytes, one byte of each in turn.
fn with_repair(data: &[u8], version: usize, level: &Level) -> Vec<u8> {
    let (repair, blocks) = (level.repair[version - 1], level.blocks[version - 1]);
    let mut divisor = vec![0; repair];
    divisor[repair - 1] = 1;
    let mut root = 1;
    for _ in 0..repair {
        for at in 0..repair {
            divisor[at] = multiply(divisor[at], root) ^ divisor.get(at + 1).copied().unwrap_or(0);
        }
        root = multiply(root, 2);
    }
    let all = all_bytes(version);
    // The last blocks have one byte more.
    let (short, length) = (blocks - all % blocks, all / blocks - repair);
    let mut rest = data;
    let parts: Vec<(&[u8], Vec<u8>)> = (0..blocks).map(|block| {
        let (part, after) = rest.split_at(length + usize::from(block >= short));
        rest = after;
        let mut remainder = vec![0; repair];
        for byte in part {
            let factor = byte ^ remainder.remove(0);
            remainder.push(0);
            remainder.iter_mut().zip(&divisor).for_each(|(out, by)| *out ^= multiply(*by, factor));
        }
        (part, remainder)
    }).collect();
    let data = (0..=length).flat_map(|at| parts.iter().filter_map(move |(part, _)| part.get(at)));
    data.chain((0..repair).flat_map(|at| parts.iter().map(move |(_, repair)| &repair[at]))).copied().collect()
}

struct Code {
    size: usize,
    dark: Vec<bool>,
    /// Squares that are not for data.
    fixed: Vec<bool>,
}

impl Code {
    /// Everything but the data and the format.
    fn new(version: usize) -> Code {
        let size = version * 4 + 17;
        let mut code = Code { size, dark: vec![false; size * size], fixed: vec![false; size * size] };
        for at in 0..size {
            code.set(6, at, at % 2 == 0);
            code.set(at, 6, at % 2 == 0);
        }
        for (x, y) in [(3, 3), (size - 4, 3), (3, size - 4)] {
            code.ring(x, y, 4, &[2, 4]);
        }
        let middles = targets(version);
        let (first, last) = (middles[0], middles[middles.len() - 1]);
        for &x in &middles {
            for &y in &middles {
                if ![(first, first), (first, last), (last, first)].contains(&(x, y)) {
                    code.ring(x, y, 2, &[1]);
                }
            }
        }
        code.format(0);
        if version > 6 {
            let rest = (0..12).fold(version, |rest, _| (rest << 1) ^ ((rest >> 11) * 0x1f25));
            let bits = version << 12 | rest;
            for bit in 0..18 {
                let (far, near) = (size - 11 + bit % 3, bit / 3);
                code.set(far, near, bits >> bit & 1 > 0);
                code.set(near, far, bits >> bit & 1 > 0);
            }
        }
        code
    }

    fn set(&mut self, x: usize, y: usize, dark: bool) {
        self.dark[y * self.size + x] = dark;
        self.fixed[y * self.size + x] = true;
    }

    /// Dark squares around a middle, but for the rings at these distances.
    fn ring(&mut self, middle_x: usize, middle_y: usize, reach: usize, light: &[usize]) {
        for y in middle_y.saturating_sub(reach)..=(middle_y + reach).min(self.size - 1) {
            for x in middle_x.saturating_sub(reach)..=(middle_x + reach).min(self.size - 1) {
                self.set(x, y, !light.contains(&x.abs_diff(middle_x).max(y.abs_diff(middle_y))));
            }
        }
    }

    /// Both copies of the level and the pattern. `format` has the two bits of
    /// the level and the three of the pattern.
    fn format(&mut self, format: u32) {
        let rest = (0..10).fold(format, |rest, _| (rest << 1) ^ ((rest >> 9) * 0x537));
        let bits = (format << 10 | rest) ^ 0x5412;
        let last = self.size - 1;
        for bit in 0..15 {
            let dark = bits >> bit & 1 > 0;
            let (x, y) = match bit {
                0..=5 => (8, bit),
                6 | 7 => (8, bit + 1),
                8 => (7, 8),
                _ => (14 - bit, 8),
            };
            self.set(x, y, dark);
            let (x, y) = if bit < 8 { (last - bit, 8) } else { (8, last + bit - 14) };
            self.set(x, y, dark);
        }
        self.set(8, last - 7, true);
    }

    /// The data, in pairs of columns from the right, up and down in turn.
    fn place(&mut self, data: &[u8]) {
        let mut bits = data.iter().flat_map(|byte| (0..8).rev().map(move |bit| byte >> bit & 1 > 0));
        // The upright line between the finders is in no pair.
        for right in (1..self.size).rev().step_by(2).map(|right| if right < 7 { right - 1 } else { right }).filter(|right| *right > 0) {
            for step in 0..self.size {
                for x in [right, right - 1] {
                    let y = if (right + 1) & 2 == 0 { self.size - 1 - step } else { step };
                    if !self.fixed[y * self.size + x] {
                        self.dark[y * self.size + x] = bits.next().unwrap_or(false);
                    }
                }
            }
        }
    }

    fn flip(&mut self, pattern: u32) {
        for (at, dark) in self.dark.iter_mut().enumerate().filter(|(at, _)| !self.fixed[*at]) {
            let (x, y) = (at % self.size, at / self.size);
            let light = match pattern {
                0 => (x + y) % 2,
                1 => y % 2,
                2 => x % 3,
                3 => (x + y) % 3,
                4 => (x / 3 + y / 2) % 2,
                5 => x * y % 2 + x * y % 3,
                6 => (x * y % 2 + x * y % 3) % 2,
                _ => ((x + y) % 2 + x * y % 3) % 2,
            };
            *dark ^= light == 0;
        }
    }

    /// Of the eight patterns, the first that is easiest to scan.
    fn choose_pattern(&mut self, level: u32) {
        let mut cost = |pattern| {
            self.format(level << 3 | pattern);
            self.flip(pattern);
            let cost = self.cost();
            self.flip(pattern);
            cost
        };
        let costs: Vec<usize> = (0..8).map(&mut cost).collect();
        let best = (0..8).min_by_key(|pattern| costs[*pattern as usize]).expect("eight patterns");
        self.format(level << 3 | best);
        self.flip(best);
    }

    /// The standard's four penalties.
    fn cost(&self) -> usize {
        let size = self.size;
        let mut cost = 0;
        let mut line = Vec::with_capacity(size + 8);
        for across in [true, false] {
            for a in 0..size {
                line.clear();
                line.extend([false; 4]);
                line.extend((0..size).map(|b| self.dark[if across { a * size + b } else { b * size + a }]));
                line.extend([false; 4]);
                // Long runs of one color, and what looks like a finder.
                cost += line[4..size + 4].chunk_by(PartialEq::eq).filter(|run| run.len() > 4).map(|run| run.len() - 2).sum::<usize>();
                let finder = [true, false, true, true, true, false, true, false, false, false, false];
                let is_finder = |part: &&[bool]| **part == finder || part.iter().rev().eq(&finder);
                cost += 40 * line.windows(finder.len()).filter(is_finder).count();
            }
        }
        let same = |at: &usize| [1, size, size + 1].iter().all(|by| self.dark[at + by] == self.dark[*at]);
        cost += 3 * (0..size * (size - 1)).filter(|at| at % size < size - 1).filter(same).count();
        let all = size * size;
        let dark = self.dark.iter().filter(|dark| **dark).count();
        cost + (dark * 20).abs_diff(all * 10) / all * 10
    }
}
