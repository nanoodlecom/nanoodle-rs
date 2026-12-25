// Test media: make small files, and read back what an executor produced.
// Pure JavaScript for PNG, JPEG, GIF, WebP and WAV. Video and other audio go through ffmpeg/ffprobe.
import { spawn } from "node:child_process";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { crc32, deflateSync, inflateSync } from "node:zlib";

export const EXT = {
  "image/png": "png", "image/jpeg": "jpg", "image/gif": "gif", "image/webp": "webp", "image/svg+xml": "svg", "image/avif": "avif",
  "audio/wav": "wav", "audio/mpeg": "mp3", "audio/flac": "flac", "audio/ogg": "ogg", "audio/opus": "opus", "audio/aac": "aac", "audio/mp4": "m4a",
  "video/mp4": "mp4", "video/webm": "webm",
  "model/gltf-binary": "glb", "application/json": "json", "text/plain": "txt", "text/html": "html",
  "application/pdf": "pdf", "text/markdown": "md", "text/csv": "csv",
};

/** Run a program and collect its output. Rejects when it is missing or exits non-zero. */
export function exec(bin, args) {
  return new Promise((resolve, reject) => {
    const child = spawn(bin, args, { stdio: ["ignore", "pipe", "pipe"] });
    const out = [], err = [];
    child.stdout.on("data", (d) => out.push(d));
    child.stderr.on("data", (d) => err.push(d));
    child.on("error", reject);
    child.on("close", (code) => code === 0 ? resolve(Buffer.concat(out))
      : reject(new Error(`${bin} exited ${code}: ${Buffer.concat(err).toString().slice(-300)}`)));
  });
}

function rgba(color) {
  const m = /^#?([0-9a-f]{6})([0-9a-f]{2})?$/i.exec(color);
  if (!m) throw new Error(`bad color "${color}" (use #rrggbb or #rrggbbaa)`);
  return Buffer.from(m[1] + (m[2] || "ff"), "hex");
}

function chunk(type, data) {
  const body = Buffer.concat([Buffer.from(type, "latin1"), data]);
  const out = Buffer.alloc(body.length + 8);
  out.writeUInt32BE(data.length, 0);
  body.copy(out, 4);
  out.writeUInt32BE(crc32(body), out.length - 4);
  return out;
}

// Repeatable noise, so a case that needs a file that does not compress gets the same one each time.
function noise(n) {
  const out = Buffer.alloc(n);
  let s = 0x9e3779b9;
  for (let i = 0; i < n; i++) { s ^= s << 13; s ^= s >>> 17; s ^= s << 5; out[i] = s & 255; }
  return out;
}

/** An 8-bit RGBA PNG in one color, or in noise ("noise", also in the alpha channel, or "opaque-noise") when it has to be large. */
export function makePng(width, height, color = "#ff0000") {
  const row = width * 4;
  const raw = Buffer.alloc((row + 1) * height);
  const pixels = color === "noise" || color === "opaque-noise" ? noise(row * height) : null;
  if (color === "opaque-noise") for (let i = 3; i < pixels.length; i += 4) pixels[i] = 255;
  const px = pixels ? null : rgba(color);
  for (let y = 0; y < height; y++) {
    const at = y * (row + 1) + 1;
    if (pixels) pixels.copy(raw, at, y * row, (y + 1) * row);
    else for (let x = 0; x < width; x++) px.copy(raw, at + x * 4);
  }
  const head = Buffer.alloc(13);
  head.writeUInt32BE(width, 0); head.writeUInt32BE(height, 4); head[8] = 8; head[9] = 6;
  return Buffer.concat([Buffer.from("89504e470d0a1a0a", "hex"), chunk("IHDR", head),
    chunk("IDAT", deflateSync(raw)), chunk("IEND", Buffer.alloc(0))]);
}

/** 16-bit PCM WAV with a sine tone, or with one level for each channel all the way. */
export function makeWav({ seconds = 1, rate = 8000, level, channels = level?.length ?? 1, hz = 440 } = {}) {
  const frames = Math.round(seconds * rate), size = frames * channels * 2;
  const b = Buffer.alloc(44 + size);
  b.write("RIFF", 0); b.writeUInt32LE(36 + size, 4); b.write("WAVEfmt ", 8);
  b.writeUInt32LE(16, 16); b.writeUInt16LE(1, 20); b.writeUInt16LE(channels, 22);
  b.writeUInt32LE(rate, 24); b.writeUInt32LE(rate * channels * 2, 28);
  b.writeUInt16LE(channels * 2, 32); b.writeUInt16LE(16, 34); b.write("data", 36); b.writeUInt32LE(size, 40);
  for (let i = 0; i < frames; i++) {
    const v = Math.round(Math.sin(i / rate * hz * 2 * Math.PI) * 12000);
    for (let c = 0; c < channels; c++) b.writeInt16LE(level?.[c] ?? v, 44 + (i * channels + c) * 2);
  }
  return b;
}

const made = new Map();
/** Run ffmpeg with the given arguments plus an output file, and return the file. Cached. */
export function makeWithFfmpeg(args, ext) {
  const key = JSON.stringify([args, ext]);
  if (!made.has(key)) made.set(key, (async () => {
    const dir = await mkdtemp(join(tmpdir(), "noodle-media-"));
    try {
      const out = join(dir, "out." + ext);
      await exec("ffmpeg", ["-v", "error", "-y", ...args, out]);
      return await readFile(out);
    } finally { await rm(dir, { recursive: true, force: true }); }
  })());
  return made.get(key);
}

const encoders = new Map();
/** The first H.264 encoder that passes a test encode, or null. One encoder can be left out. */
export function h264Encoder(without = "") {
  if (!encoders.has(without)) encoders.set(without, (async () => {
    let list;
    try { list = (await exec("ffmpeg", ["-hide_banner", "-encoders"])).toString(); } catch { return null; }
    const all = [...list.matchAll(/^\s*V\S*\s+(\S*(?:264)\S*)/gm)].map((m) => m[1]).filter((n) => n !== "libx264rgb" && n !== without);
    const names = ["libx264", "libopenh264", ...all].filter((n, i, a) => all.includes(n) && a.indexOf(n) === i);
    for (const name of names) {
      try {
        await exec("ffmpeg", ["-v", "error", "-f", "lavfi", "-i", "color=red:s=64x64:r=5:d=0.4", "-c:v", name, "-f", "null", "-"]);
        return name;
      } catch { /* try the next one */ }
    }
    return null;
  })());
  return encoders.get(without);
}

export async function makeMp4({ width = 64, height = 64, fps = 10, seconds = 1, color, audio = false } = {}) {
  const src = color ? `color=${color.replace("#", "0x")}` : "testsrc";
  return makeWithFfmpeg(["-f", "lavfi", "-i", `${src}${color ? ":" : "="}s=${width}x${height}:r=${fps}:d=${seconds}`,
    ...(audio ? ["-f", "lavfi", "-i", `sine=440:d=${seconds}`, "-c:a", "aac", "-shortest"] : []),
    "-c:v", await h264Encoder(), "-pix_fmt", "yuv420p"], "mp4");
}

/** MIME type from the first bytes, or null. */
export function sniff(b) {
  const hex = b.subarray(0, 12).toString("hex"), s = b.subarray(0, 12).toString("latin1");
  if (hex.startsWith("89504e47")) return "image/png";
  if (hex.startsWith("ffd8ff")) return "image/jpeg";
  if (s.startsWith("GIF8")) return "image/gif";
  if (s.startsWith("RIFF") && s.slice(8) === "WEBP") return "image/webp";
  if (s.startsWith("RIFF") && s.slice(8) === "WAVE") return "audio/wav";
  if (s.startsWith("ID3") || /^ff(f[23ab]|e[23])/.test(hex)) return "audio/mpeg";
  if (/^fff[0189]/.test(hex)) return "audio/aac";
  if (s.startsWith("fLaC")) return "audio/flac";
  if (s.startsWith("OggS")) return "audio/ogg";
  if (s.slice(4, 8) === "ftyp") return /avi[fs]/.test(s.slice(8)) ? "image/avif" : s.slice(8, 11) === "M4A" ? "audio/mp4" : "video/mp4";
  if (hex.startsWith("1a45dfa3")) return "video/webm";
  if (s.startsWith("glTF")) return "model/gltf-binary";
  return null;
}

function imageSize(b, mime) {
  if (mime === "image/png") return [b.readUInt32BE(16), b.readUInt32BE(20)];
  if (mime === "image/gif") return [b.readUInt16LE(6), b.readUInt16LE(8)];
  if (mime === "image/webp") {
    const kind = b.toString("latin1", 12, 16);
    if (kind === "VP8X") return [b.readUIntLE(24, 3) + 1, b.readUIntLE(27, 3) + 1];
    if (kind === "VP8L") { const n = b.readUInt32LE(21); return [(n & 0x3fff) + 1, ((n >>> 14) & 0x3fff) + 1]; }
    return [b.readUInt16LE(26) & 0x3fff, b.readUInt16LE(28) & 0x3fff];
  }
  if (mime === "image/jpeg") {
    for (let i = 2; i + 9 < b.length;) {
      if (b[i] !== 0xff) { i++; continue; }
      const m = b[i + 1];
      if (m >= 0xc0 && m <= 0xcf && ![0xc4, 0xc8, 0xcc].includes(m)) return [b.readUInt16BE(i + 7), b.readUInt16BE(i + 5)];
      i += m === 0xff ? 1 : 2 + b.readUInt16BE(i + 2);
    }
  }
  return null;
}

function wavInfo(b) {
  let rate = 0, channels = 0, bytesPerSecond = 0;
  for (let i = 12; i + 8 <= b.length;) {
    const id = b.toString("latin1", i, i + 4), size = b.readUInt32LE(i + 4);
    if (id === "fmt ") { channels = b.readUInt16LE(i + 10); rate = b.readUInt32LE(i + 12); bytesPerSecond = b.readUInt32LE(i + 16); }
    if (id === "data") return { rate, channels, seconds: Math.min(size, b.length - i - 8) / bytesPerSecond, data: i + 8 };
    i += 8 + size + (size & 1);
  }
  return { rate, channels, seconds: 0 };
}

async function withFile(bytes, ext, fn) {
  const dir = await mkdtemp(join(tmpdir(), "noodle-media-"));
  try {
    const file = join(dir, "in." + ext);
    await writeFile(file, bytes);
    return await fn(file);
  } finally { await rm(dir, { recursive: true, force: true }); }
}

/** The loudest sample in dB: 0 is full scale, silence is about -91. */
async function peakLevel(bytes, kind) {
  const raw = await withFile(bytes, EXT[kind] || "bin", (file) => exec("ffmpeg", ["-v", "error", "-i", file, "-vn", "-f", "s16le", "-"]));
  let top = 0;
  for (let i = 0; i + 1 < raw.length; i += 2) top = Math.max(top, Math.abs(raw.readInt16LE(i)));
  return 20 * Math.log10(Math.max(top, 1) / 32768);
}

/** A function (second, channel) => the 16-bit sample there, or NaN past the end. */
export async function sampleReader(bytes) {
  const kind = sniff(bytes), direct = kind === "audio/wav" && bytes.readUInt16LE(34) === 16;
  const { rate, channels } = await mediaInfo(bytes, kind);
  const raw = direct ? bytes.subarray(wavInfo(bytes).data) : await withFile(bytes, EXT[kind] || "bin", (file) => exec("ffmpeg", ["-v", "error", "-i", file, "-vn", "-f", "s16le", "-"]));
  return (second, channel) => {
    const at = (Math.round(second * rate) * channels + channel) * 2;
    return channel < channels && at + 2 <= raw.length ? raw.readInt16LE(at) : NaN;
  };
}

// What ffprobe calls the color types of an 8-bit PNG. "rgba" and "ya8" have an alpha channel.
const PNG_COLORS = { 0: "gray", 2: "rgb24", 3: "pal8", 4: "ya8", 6: "rgba" };

/** Size, length and tracks. ffprobe is used only for what cannot be read here, ffmpeg only for the peak level. */
export async function mediaInfo(bytes, mime, level = false) {
  const kind = sniff(bytes) || mime;
  if (level) return { ...await mediaInfo(bytes, mime), peak: await peakLevel(bytes, kind) };
  if (kind === "audio/wav") { const { rate, channels, seconds } = wavInfo(bytes); return { rate, channels, seconds }; }
  const size = /^image\//.test(kind) ? imageSize(bytes, kind) : null;
  if (size) return { width: size[0], height: size[1], ...(kind === "image/png" ? { pixfmt: PNG_COLORS[bytes[25]] } : {}) };
  const probe = JSON.parse(await withFile(bytes, EXT[kind] || "bin", (file) => exec("ffprobe",
    ["-v", "error", "-count_frames", "-show_streams", "-show_format", "-of", "json", file])));
  const v = probe.streams.find((s) => s.codec_type === "video"), a = probe.streams.find((s) => s.codec_type === "audio");
  return {
    ...(v ? { width: v.width, height: v.height, frames: Number(v.nb_read_frames), codec: v.codec_name, pixfmt: v.pix_fmt } : {}),
    ...(a ? { rate: Number(a.sample_rate), channels: a.channels } : {}),
    ...(v && a ? { lag: Number(v.start_time) - Number(a.start_time) } : {}),
    audio: !!a, seconds: Number(v?.duration ?? a?.duration ?? probe.format?.duration),
  };
}

function decodePng(b) {
  const [width, height] = imageSize(b, "image/png"), depth = b[24], type = b[25], interlaced = b[28];
  if (depth !== 8 || interlaced) return null;
  const idat = []; let palette, alpha;
  for (let i = 8; i < b.length;) {
    const n = b.readUInt32BE(i), id = b.toString("latin1", i + 4, i + 8), data = b.subarray(i + 8, i + 8 + n);
    if (id === "IDAT") idat.push(data); else if (id === "PLTE") palette = data; else if (id === "tRNS") alpha = data;
    i += 12 + n;
  }
  const raw = inflateSync(Buffer.concat(idat)), bpp = { 0: 1, 2: 3, 3: 1, 4: 2, 6: 4 }[type], row = width * bpp;
  const px = Buffer.alloc(row * height);
  for (let y = 0; y < height; y++) {
    const filter = raw[y * (row + 1)];
    for (let x = 0; x < row; x++) {
      const at = y * row + x, left = x >= bpp ? px[at - bpp] : 0, up = y ? px[at - row] : 0, corner = y && x >= bpp ? px[at - row - bpp] : 0;
      let add = 0;
      if (filter === 1) add = left; else if (filter === 2) add = up; else if (filter === 3) add = (left + up) >> 1;
      else if (filter === 4) {
        const p = left + up - corner, dl = Math.abs(p - left), du = Math.abs(p - up), dc = Math.abs(p - corner);
        add = dl <= du && dl <= dc ? left : du <= dc ? up : corner;
      }
      px[at] = raw[y * (row + 1) + 1 + x] + add;
    }
  }
  return (x, y) => {
    const p = px.subarray((y * width + x) * bpp);
    if (type === 6) return [p[0], p[1], p[2], p[3]];
    if (type === 2) return [p[0], p[1], p[2], 255];
    if (type === 3) return [...palette.subarray(p[0] * 3, p[0] * 3 + 3), alpha?.[p[0]] ?? 255];
    return [p[0], p[0], p[0], type === 4 ? p[1] : 255];
  };
}

/** A function (x, y) => [r, g, b, a] over an image, or over one picture of a video (0 is the first). */
export async function pixelReader(bytes, picture = 0) {
  const direct = sniff(bytes) === "image/png" ? decodePng(bytes) : null;
  if (direct) return direct;
  const { width } = await mediaInfo(bytes);
  const raw = await withFile(bytes, EXT[sniff(bytes)] || "bin", (file) => exec("ffmpeg",
    ["-v", "error", "-i", file, "-vf", `select=eq(n\\,${picture})`, "-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgba", "-"]));
  if (!raw.length) throw new Error(`no picture ${picture}`);
  return (x, y) => [...raw.subarray((y * width + x) * 4, (y * width + x) * 4 + 4)];
}
