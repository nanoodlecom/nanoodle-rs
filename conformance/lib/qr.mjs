// Reads a QR code in a picture whose place is known, by the standard (ISO/IEC 18004), without looking at how it was made.
// Byte mode, versions 1 to 20. It repairs what the code's own repair bytes can.

const LEVELS = ["M", "L", "H", "Q"]; // by their two format bits
// Per level, for versions 1 to 20: the repair bytes in a block, and the number of blocks.
const BLOCKS = {
  L: [[7, 10, 15, 20, 26, 18, 20, 24, 30, 18, 20, 24, 26, 30, 22, 24, 28, 30, 28, 28], [1, 1, 1, 1, 1, 2, 2, 2, 2, 4, 4, 4, 4, 4, 6, 6, 6, 6, 7, 8]],
  M: [[10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26], [1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16]],
  Q: [[13, 22, 18, 26, 18, 24, 18, 22, 20, 24, 28, 26, 24, 20, 30, 24, 28, 28, 26, 30], [1, 1, 2, 2, 4, 4, 6, 6, 8, 8, 8, 10, 12, 16, 12, 17, 16, 18, 21, 20]],
  H: [[17, 28, 22, 16, 22, 28, 26, 26, 24, 28, 24, 28, 22, 24, 24, 30, 28, 28, 26, 28], [1, 1, 2, 4, 4, 4, 5, 6, 8, 8, 11, 11, 16, 16, 18, 16, 19, 21, 25, 25]],
};
const MASKS = [(x, y) => (x + y) % 2, (x, y) => y % 2, (x) => x % 3, (x, y) => (x + y) % 3, (x, y) => (Math.floor(x / 3) + Math.floor(y / 2)) % 2,
  (x, y) => (x * y) % 2 + (x * y) % 3, (x, y) => ((x * y) % 2 + (x * y) % 3) % 2, (x, y) => ((x + y) % 2 + (x * y) % 3) % 2];

const EXP = new Uint8Array(510), LOG = new Uint8Array(256);
for (let i = 0, x = 1; i < 255; i++) { EXP[i] = EXP[i + 255] = x; LOG[x] = i; x = x << 1 ^ (x >> 7) * 0x11d; }
const mul = (a, b) => (a && b ? EXP[LOG[a] + LOG[b]] : 0);
const inverse = (a) => EXP[255 - LOG[a]];
const valueAt = (poly, x) => poly.reduceRight((sum, c) => mul(sum, x) ^ c, 0); // the constant comes first

/** Repair one block of data and `ec` repair bytes in place. Returns how many bytes were wrong. */
function repair(block, ec) {
  const checks = Array.from({ length: ec }, (_, i) => block.reduce((sum, c) => mul(sum, EXP[i]) ^ c, 0));
  if (checks.every((s) => !s)) return 0;
  let wrong = [1], before = [1], size = 0, shift = 1, last = 1; // Berlekamp-Massey
  for (let i = 0; i < ec; i++) {
    let d = checks[i];
    for (let k = 1; k <= size; k++) d ^= mul(wrong[k] ?? 0, checks[i - k]);
    if (!d) { shift++; continue; }
    const next = wrong.slice(), f = mul(d, inverse(last));
    before.forEach((c, k) => { next[k + shift] = (next[k + shift] ?? 0) ^ mul(f, c); });
    for (let k = 0; k < next.length; k++) next[k] ??= 0;
    if (2 * size <= i) { before = wrong; size = i + 1 - size; last = d; shift = 1; } else shift++;
    wrong = next;
  }
  const amounts = Array.from({ length: ec }, (_, i) => wrong.reduce((sum, c, k) => (k > i ? sum : sum ^ mul(c, checks[i - k])), 0));
  const slope = wrong.map((c, k) => (k % 2 ? c : 0)); // the derivative times x
  let found = 0;
  for (let i = 0; i < block.length; i++) {
    const place = block.length - 1 - i, x = EXP[(255 - place % 255) % 255];
    if (valueAt(wrong, x)) continue;
    block[i] ^= mul(valueAt(amounts, x), inverse(valueAt(slope, x)));
    found++;
  }
  if (found !== size || Array.from({ length: ec }, (_, i) => block.reduce((sum, c) => mul(sum, EXP[i]) ^ c, 0)).some((s) => s)) throw new Error("QR code: too many bytes are wrong");
  return found;
}

/** Which squares are dark. Each is compared with the lightest and the darkest one around it, up to four squares away. */
function squaresIn(pixel, [left, top], cell, size) {
  const n = size + 8, trim = Math.round(cell * 0.2), tone = new Float64Array(n * n);
  for (let j = 0; j < n; j++) for (let i = 0; i < n; i++) {
    let sum = 0;
    for (let y = trim; y < cell - trim; y++) for (let x = trim; x < cell - trim; x++) {
      const [r, g, b] = pixel(left + (i - 4) * cell + x, top + (j - 4) * cell + y);
      sum += 0.299 * r + 0.587 * g + 0.114 * b;
    }
    tone[j * n + i] = sum / (cell - 2 * trim) ** 2;
  }
  return (x, y) => {
    let low = 255, high = 0;
    for (let j = y; j <= y + 8; j++) for (let i = x; i <= x + 8; i++) { const v = tone[j * n + i]; if (v < low) low = v; if (v > high) high = v; }
    return tone[(y + 4) * n + x + 4] < (low + high) / 2 ? 1 : 0;
  };
}

/** The squares that say nothing about the text, as [x, y, dark]: finders with their border, the lines between them, the small targets. */
function* fixedSquares(size, version) {
  const ring = function* (cx, cy, r, light) {
    for (let y = -r; y <= r; y++) for (let x = -r; x <= r; x++) {
      if (cx + x >= 0 && cy + y >= 0 && cx + x < size && cy + y < size) yield [cx + x, cy + y, light.includes(Math.max(Math.abs(x), Math.abs(y))) ? 0 : 1];
    }
  };
  yield* ring(3, 3, 4, [2, 4]); yield* ring(size - 4, 3, 4, [2, 4]); yield* ring(3, size - 4, 4, [2, 4]);
  for (let i = 8; i < size - 8; i++) { yield [i, 6, 1 - i % 2]; yield [6, i, 1 - i % 2]; }
  yield [8, size - 8, 1];
  if (version === 1) return;
  const count = Math.floor(version / 7) + 2, step = Math.ceil((version * 4 + 4) / (count * 2 - 2)) * 2;
  const middles = [6, ...Array.from({ length: count - 1 }, (_, i) => size - 7 - (count - 2 - i) * step)];
  for (const x of middles) for (const y of middles) {
    if ((x === 6 && y === 6) || (x === 6 && y === size - 7) || (x === size - 7 && y === 6)) continue;
    yield* ring(x, y, 2, [1]);
  }
}

const bits = (squares) => squares.reduce((sum, on) => sum << 1 | on, 0);
const differ = (a, b) => { let n = 0; for (let v = a ^ b; v; v >>>= 1) n += v & 1; return n; };
const withCheck = (value, length, divisor, top) => { let r = value; for (let i = 0; i < length; i++) r = r << 1 ^ (r >>> top) * divisor; return value << length | r; };

/**
 * @param {(x: number, y: number) => number[]} pixel
 * @param {{ at: [number, number], cell: number, size: number }} where the corner of the first square, the pixels of a
 *   square, and the squares of a side, all without the empty border
 * @returns {{ text: string, version: number, level: string, mask: number, flaws: number }} flaws: squares of the fixed
 *   parts and bytes of the text that were wrong
 */
export function readQr(pixel, { at, cell, size }) {
  const version = (size - 17) / 4;
  if (!Number.isInteger(version) || version < 1 || version > 20) throw new Error(`a QR code of ${size} squares cannot be read here`);
  const dark = squaresIn(pixel, at, cell, size), taken = new Set(), take = (x, y) => { taken.add(y * size + x); return dark(x, y); };
  let flaws = 0;
  for (const [x, y, on] of fixedSquares(size, version)) if (take(x, y) !== on) flaws++;

  const near = Array.from({ length: 6 }, (_, i) => take(8, i)).reverse(), first = bits([ // from bit 14 down to bit 0
    ...Array.from({ length: 6 }, (_, i) => take(i, 8)), take(7, 8), take(8, 8), take(8, 7), ...near]);
  const second = bits([...Array.from({ length: 7 }, (_, i) => take(8, size - 1 - i)), ...Array.from({ length: 8 }, (_, i) => take(size - 8 + i, 8))]);
  const formats = Array.from({ length: 32 }, (_, f) => [f, withCheck(f, 10, 0x537, 9) ^ 0x5412]).map(([f, all]) => [f, differ(all, first) + differ(all, second)]);
  const [format, formatFlaws] = formats.sort((a, b) => a[1] - b[1])[0];
  if (formatFlaws > 6) throw new Error("QR code: its level cannot be read");
  const level = LEVELS[format >> 3], mask = format & 7;
  flaws += formatFlaws;
  if (version > 6) {
    const want = withCheck(version, 12, 0x1f25, 11);
    for (let i = 0; i < 18; i++) for (const [x, y] of [[size - 11 + i % 3, Math.floor(i / 3)], [Math.floor(i / 3), size - 11 + i % 3]]) if (take(x, y) !== (want >> i & 1)) flaws++;
  }

  const stream = [];
  for (let right = size - 1, up = true; right > 0; right -= 2, up = !up) {
    if (right === 6) right = 5;
    for (let k = 0; k < size; k++) for (const x of [right, right - 1]) {
      const y = up ? size - 1 - k : k;
      if (!taken.has(y * size + x)) stream.push(dark(x, y) ^ (MASKS[mask](x, y) === 0 ? 1 : 0));
    }
  }
  const all = stream.length >> 3, bytes = Array.from({ length: all }, (_, i) => bits(stream.slice(i * 8, i * 8 + 8)));
  const ec = BLOCKS[level][0][version - 1], count = BLOCKS[level][1][version - 1], short = count - all % count, data = Math.floor(all / count) - ec;
  const blocks = Array.from({ length: count }, () => []);
  let next = 0;
  for (let i = 0; i <= data; i++) blocks.forEach((b, k) => { if (i < data || k >= short) b.push(bytes[next++]); });
  for (let i = 0; i < ec; i++) for (const b of blocks) b.push(bytes[next++]);
  for (const b of blocks) flaws += repair(b, ec);

  const held = blocks.flatMap((b) => b.slice(0, -ec)), at4 = (i) => (held[i] & 15) << 4 | (held[i + 1] ?? 0) >> 4; // the text starts after 4 bits
  if (held[0] >> 4 !== 4) throw new Error("QR code: it does not hold bytes");
  const wide = version > 9, length = wide ? at4(0) << 8 | at4(1) : at4(0), from = wide ? 2 : 1;
  return { text: Buffer.from(Array.from({ length }, (_, i) => at4(from + i))).toString("utf8"), version, level, mask, flaws };
}
