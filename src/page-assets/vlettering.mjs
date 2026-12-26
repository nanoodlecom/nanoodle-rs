// Makes the film of the editor's Video lettering for the executors. In the editor film.mjs reads a clip and writes a film with the
// browser's video tools. Here stand-ins take their place, so that Chromium needs no video codec: the executor does that work with
// ffmpeg, behind a few addresses on this page's own server. README.md describes them.
import * as lettering from "./lettering/lettering.mjs";
import * as film from "./lettering/film.mjs";
import * as card from "./lettering/card.mjs";

const send = async (path, body, more) => {
  const answer = await fetch(path, { method: "POST", body, ...more });
  if (!answer.ok) throw new Error(`the executor answered ${path} with ${answer.status}`);
  return answer;
};

/* ---------- the film ---------- */

/** Send one picture. On a busy computer Chromium now and then drops a request before its body is out, so that one is sent again. */
async function hand(path, picture) {
  try { return await send(path, picture); }
  catch (e) {
    if (!(e instanceof TypeError)) throw e; // the executor has answered
    return send(path, picture);
  }
}

// film.mjs only says that the browser can't save the video.
let broke;

/** Hands every finished picture over as raw RGBA, in order. film.mjs waits while more than four are on their way. */
class Pictures {
  // Yes to the first kind of file that film.mjs asks for. After a failure it would start again with another kind.
  static async isConfigSupported(config) { return { supported: config.codec.startsWith("avc1.64"), config }; }
  encodeQueueSize = 0;
  count = 0;
  sent = Promise.resolve();
  constructor({ output, error }) { Object.assign(this, { output, error }); }
  configure({ width, height, framerate }) { this.path = `film?width=${width}&height=${height}&fps=${framerate}`; }
  encode(frame, { keyFrame }) {
    const { timestamp } = frame, copy = frame.clone(), path = `${this.path}&picture=${this.count++}`;
    this.encodeQueueSize++;
    this.sent = this.sent.then(async () => {
      const pixels = new Uint8Array(copy.allocationSize({ format: "RGBA" }));
      await copy.copyTo(pixels, { format: "RGBA" });
      copy.close();
      // As a Blob, because Playwright takes a copy of any other body.
      await hand(path, new Blob([pixels]));
      this.encodeQueueSize--;
      this.output({ timestamp, type: keyFrame ? "key" : "delta", byteLength: 0, copyTo() {} }, { decoderConfig: { description: new ArrayBuffer(1) } });
      this.ondequeue?.();
    });
    this.sent.catch((e) => { broke ??= e; this.error(e); });
  }
  flush() { return this.sent; }
  close() { this.state = "closed"; }
}

/** Hands a wired song over once film.mjs has cut and faded it: 48000 Hz, float32, left and right in turn. */
class Song {
  static async isConfigSupported(config) { return { supported: true, config }; }
  encodeQueueSize = 0;
  pieces = [];
  constructor({ output }) { this.output = output; }
  configure() {}
  encode(piece) {
    const n = piece.numberOfFrames, side = new Float32Array(n), both = new Float32Array(2 * n);
    for (let c = 0; c < 2; c++) {
      piece.copyTo(side, { planeIndex: c });
      for (let i = 0; i < n; i++) both[2 * i + c] = side[i];
    }
    this.pieces.push(both);
    this.output({ byteLength: 0, copyTo() {} }, { decoderConfig: { description: new ArrayBuffer(12) } });
  }
  async flush() { await send("sound", new Blob(this.pieces)); }
  close() { this.state = "closed"; }
}

/* ---------- a clip behind the words ---------- */

/** Raw pictures of the clip, one after the other from the start. After the last one that one stays. */
class Reader {
  stop = new AbortController();
  constructor({ width, height, fps }) {
    this.path = `clip?fps=${fps}`;
    this.size = width * height + 2 * Math.ceil(width / 2) * Math.ceil(height / 2);
  }
  async next() {
    this.body ??= (await send(this.path, null, { signal: this.stop.signal })).body.getReader({ mode: "byob" });
    let bytes = new Uint8Array(this.size), at = 0;
    while (at < this.size) {
      const { done, value } = await this.body.read(bytes.subarray(at));
      if (value) { bytes = new Uint8Array(value.buffer); at += value.byteLength; }
      if (done) break;
    }
    if (at === this.size) this.last = bytes;
    if (!this.last) throw new Error("the clip has no picture");
    return this.last;
  }
}

const videoDecoder = (clip) => class {
  static async isConfigSupported(config) { return { supported: true, config }; }
  decodeQueueSize = 0;
  read = Promise.resolve();
  pictures = new Reader(clip);
  constructor({ output, error }) { Object.assign(this, { output, error }); }
  configure() {}
  decode({ timestamp }) {
    this.decodeQueueSize++;
    this.read = this.read.then(async () => {
      if (this.state) return;
      const data = await this.pictures.next();
      if (this.state) return;
      this.decodeQueueSize--;
      this.output(new VideoFrame(data, { format: "I420", codedWidth: clip.width, codedHeight: clip.height, timestamp, colorSpace: clip.colorSpace }));
      this.ondequeue?.();
    });
    this.read.catch((e) => this.state || this.error(e));
  }
  flush() { return this.read; }
  close() { this.state = "closed"; this.pictures.stop.abort(); }
};

// The names ffprobe has for the colours of a clip, and the browser's. Chromium shows a clip that says nothing as BT.709 at any size.
const same = (...names) => Object.fromEntries(names.map((name) => [name, name]));
const COLORS = {
  matrix: { ...same("bt709", "smpte170m", "bt470bg"), bt2020nc: "bt2020-ncl" },
  primaries: same("bt709", "smpte170m", "bt470bg", "bt2020", "smpte432"),
  transfer: { ...same("bt709", "smpte170m", "iec61966-2-1", "linear"), smpte2084: "pq", "arib-std-b67": "hlg" },
};

/** The clip as film.mjs will ask for it: at the rate of the film, which film.mjs works out in the same way. */
function clipFor({ width, height, seconds, fps, sound, colors }) {
  const own = Math.max(1, Math.round(fps));
  return {
    width, height, seconds, sound, fps: Math.min(30, own < 20 ? own * Math.ceil(24 / own) : own),
    colorSpace: { fullRange: false, ...Object.fromEntries(Object.entries(COLORS).map(([kind, names]) => [kind, names[colors?.[kind]] ?? "bt709"])) },
  };
}

const nothing = () => new Uint8Array(1);
const text = (s) => Uint8Array.from(s, (c) => c.charCodeAt(0));

/** Stands in for nanoodle's reader and writer of MP4 files: gives film.mjs the tables of a clip that the executor reads. */
const engineFor = (clip) => ({ MP4CAT: {
  writer: { box: nothing, fullbox: nothing, u16: nothing, u32: nothing, writeMp4: nothing },
  parseMp4() {
    const { width, height, seconds, fps, sound } = clip, dur = 1e6 / fps;
    const samples = Array.from({ length: Math.max(1, Math.ceil(seconds * fps - 1e-3)) }, () => ({ dur, cts: 0, sync: true, offset: 0, size: 0 }));
    return { tracks: [
      { kind: "video", codecCfg: text("\0\0\0\0avcC\0\0\0\0"), timescale: 1e6, width, height, samples, edit: { start: 0, end: seconds * 1e6 } },
      // film.mjs copies this one as it is. The executor puts the real sound of the clip there.
      ...(sound ? [{ kind: "audio", stsdRaw: text("\0".repeat(20) + "mp4a"), timescale: 1e6, samples: [] }] : []),
    ] };
  },
} });

/* ---------- drawing without a graphics chip ---------- */

// For every pixel of a glowing letter film.mjs compares four points of a map with each other. Chromium runs here without a graphics
// chip, and loops over arrays are very slow there. These are the same sums written out, and pixels at the border of a letter that
// come out empty are skipped. The pictures are the same to the bit, in a third of the time. When the website changes one of the lines
// that are replaced here, the film is still right, and only slower.
export const QUICKER = [[`\
  vec4 t[4];
  float w[4], most = -1., d = 0.;
  vec2 best = vec2(0);
  for (int k = 0; k < 4; k++) {
    ivec2 o = ivec2(k & 1, k >> 1);
    t[k] = texelFetch(uInk, clamp(i + o, ivec2(0), last), 0);
    t[k].z += t[k].w;
    vec2 q = mix(1. - f, f, vec2(o));
    w[k] = q.x * q.y;
    d += t[k].x * w[k];
  }
  for (int k = 0; k < 4; k++) {
    vec3 sum = vec3(0);
    for (int j = 0; j < 4; j++) if (kin(t[k], t[j])) sum += vec3(t[j].yz, 1) * w[j];
    if (sum.z > most) { most = sum.z; best = sum.xy / max(sum.z, 1e-5); }
  }
  return vec4(d, best, -1.);`, `\
  vec4 a = texelFetch(uInk, clamp(i, ivec2(0), last), 0), b = texelFetch(uInk, clamp(i + ivec2(1, 0), ivec2(0), last), 0);
  vec4 c = texelFetch(uInk, clamp(i + ivec2(0, 1), ivec2(0), last), 0), e = texelFetch(uInk, clamp(i + 1, ivec2(0), last), 0);
  vec4 y = vec4(a.y, b.y, c.y, e.y), z = vec4(a.z + a.w, b.z + b.w, c.z + c.w, e.z + e.w);
  vec4 w = vec4(1. - f.x, f.x, 1. - f.x, f.x) * vec4(1. - f.yy, f.yy);
  #define KIN(k) (w * vec4(lessThan(abs(y - y.k), vec4(.3))) * vec4(lessThan(abs(z - z.k), vec4(.05))))
  vec4 A = KIN(x), B = KIN(y), C = KIN(z), E = KIN(w), best = A;
  vec4 all = vec4(dot(A, vec4(1)), dot(B, vec4(1)), dot(C, vec4(1)), dot(E, vec4(1)));
  float most = all.x;
  if (all.y > most) { most = all.y; best = B; }
  if (all.z > most) { most = all.z; best = C; }
  if (all.w > most) { most = all.w; best = E; }
  return vec4(dot(vec4(a.x, b.x, c.x, e.x), w), vec2(dot(best, y), dot(best, z)) / max(most, 1e-5), -1.);`],
[`\
  if (uPass > 1.5) {
`, `\
  if (fade <= 0.) { outColor = vec4(0); return; }
  if (uPass > 1.5) {
`]];

function drawQuicker() {
  const { shaderSource } = WebGL2RenderingContext.prototype;
  WebGL2RenderingContext.prototype.shaderSource = function (shader, source) {
    shaderSource.call(this, shader, QUICKER.reduce((s, [slow, quick]) => s.replace(slow, () => quick), source));
  };
}

/* ---------- jobs ---------- */

const CODES = [
  [/^Type some words/, "missing-input"],
  [/^This finish isn’t known/, "invalid-setting"],
  [/^The words start after|longer than 3 minutes/, "invalid-input"],
];
// In the words of film.mjs, with a code that is the same in every executor.
const coded = (message) => Object.assign(new Error(message), { code: CODES.find(([words]) => words.test(message))?.[1] ?? "media-failed" });

function setUp(clip) {
  Object.assign(globalThis, { VideoEncoder: Pictures, AudioEncoder: Song, MediaRecorder: undefined, VideoDecoder: clip && videoDecoder(clip) });
  HTMLMediaElement.prototype.canPlayType = () => "probably";
  // film.mjs looks again after a while without a picture, and gives up after half a minute. That is up to the executor here.
  const { setTimeout } = globalThis;
  globalThis.setTimeout = (done, ms) => (ms >= 200 ? 0 : setTimeout(done, ms));
  drawQuicker();
}

let told = -Infinity, percent = 0;
/** The executor gives up after two quiet minutes. This tells it that work goes on: at most once a second, and at every tenth of the film. */
function alive(done) {
  const more = done >= percent + 10;
  if (!more && performance.now() < told + 1000) return;
  told = performance.now();
  if (more) percent = done;
  send(more ? `alive?percent=${percent}` : "alive").catch(() => {});
}

/** An SVG with HTML inside makes everything unreadable that film.mjs draws it on. A canvas that shows its data: URL stays readable. */
async function localize(src) {
  const image = Object.assign(new Image(), { src });
  if (!src.startsWith("data:image/svg") || !(await image.decode().then(() => image.naturalWidth && image.naturalHeight, () => 0))) return { src };
  const canvas = Object.assign(document.createElement("canvas"), { width: image.naturalWidth, height: image.naturalHeight });
  canvas.getContext("2d").drawImage(image, 0, 0);
  return { src: canvas.toDataURL() };
}

/** The film of a card. Its pictures and the wired song go to the executor on the way, so there is no value. */
export async function makeFilm({ fields, clip: facts, background, audio, material }) {
  const clip = facts && clipFor(facts), { signal } = new AbortController();
  setUp(clip);
  signal.throwIfAborted = () => alive(); // film.mjs asks this before every piece of work but one:
  const tools = { film, engine: engineFor(clip), lettering: { ...lettering, cutout(o) { alive(); return lettering.cutout(o); } } };
  try {
    await card.run({ fields }, { video: clip && "data:,clip", background, audio, material },
      { localize, signal, progress: (done) => alive(parseInt(done, 10)) }, tools);
  } catch (e) { throw coded(broke ? `the film broke off: ${broke.message}` : e.message); }
}

/** What the editor would say before the run about a card with these fields and these wired ports. It stops the run with an error. */
export async function checkCard({ fields, wired }) {
  setUp();
  // No film is longer than 3 minutes. A song doesn't change the length that `duration` gives, and a clip does.
  const duration = parseFloat(fields.duration) > 0 && !wired.includes("video") ? fields.duration : 180;
  const links = wired.filter((port) => !["video", "audio", "duration"].includes(port)).map((port) => ({ from: {}, to: { node: "card", port } }));
  const graph = { nodes: [{ id: "card", type: "vlettering", fields: { ...fields, duration } }], links };
  const problem = await card.blocked(graph, new Set(["card"]), async () => ({ lettering, film }));
  if (problem) throw coded(problem.message);
}
