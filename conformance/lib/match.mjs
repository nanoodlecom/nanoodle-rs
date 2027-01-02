// Compare a value with an expectation. The rules are listed in ../README.md.
import { readFile } from "node:fs/promises";
import { extname, resolve } from "node:path";
import { EXT, mediaInfo, pixelReader, sampleReader, sniff } from "./media.mjs";
import { readQr } from "./qr.mjs";

const OPERATORS = new Set(["$re", "$not", "$any", "$absent", "$none", "$type", "$near", "$tol", "$len", "$min", "$max",
  "$contains", "$unordered", "$oneOf", "$json", "$exact", "$media"]);
const MEDIA_KEYS = new Set(["$media", "width", "height", "seconds", "tol", "frames", "codec", "audio", "rate", "channels",
  "bytes", "same", "pixels", "samples", "filename", "pixfmt", "peak", "lag", "qr", "glb"]);
const QR_KEYS = new Set(["text", "at", "cell", "size", "version", "level", "mask", "flaws"]);

const isObject = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
export const typeOf = (v) => v === null ? "null" : Array.isArray(v) ? "array" : typeof v;
const isOperator = (v) => isObject(v) && Object.keys(v).some((k) => k.startsWith("$"));

// A range must actually constrain the value. A misspelled bound used to
// default to infinity, so even { $near: 0.03 } could match any price.
export function validRange(want, valid = Number.isFinite) {
  if (valid(want)) return true;
  if (!isObject(want)) return false;
  const keys = Object.keys(want);
  return keys.length > 0 && keys.every(k => (k === "min" || k === "max") && valid(want[k])) &&
    (want.min ?? -Infinity) <= (want.max ?? Infinity);
}

export const nonnegative = v => Number.isFinite(v) && v >= 0;

export function inRange(n, want, tol = 0) {
  if (!Number.isFinite(n) || !validRange(want) || !nonnegative(tol)) return false;
  if (isObject(want)) return n >= (want.min ?? -Infinity) && n <= (want.max ?? Infinity);
  return Math.abs(n - want) <= tol;
}

function numericProblems(want, at) {
  const bad = [];
  const media = "$media" in want;
  const ranges = media ? ["bytes", "width", "height", "seconds", "frames", "rate", "channels", "peak", "lag"] : ["$len"];
  for (const k of ranges) if (k in want && !validRange(want[k])) bad.push(`${at}.${k}: expected a number or min/max range`);
  for (const k of ["$near", "$min", "$max"]) if (k in want && !Number.isFinite(want[k])) bad.push(`${at}.${k}: expected a number`);
  if (Number.isFinite(want.$min) && Number.isFinite(want.$max) && want.$min > want.$max) bad.push(`${at}.$max: below $min`);
  if ("$tol" in want && (!("$near" in want) || !nonnegative(want.$tol))) bad.push(`${at}.$tol: expected a nonnegative tolerance for $near`);
  if (!media) return bad;
  if ("tol" in want && !nonnegative(want.tol)) bad.push(`${at}.tol: expected a nonnegative tolerance`);
  for (const k of ["pixels", "samples"]) if (Array.isArray(want[k])) {
    want[k].forEach((row, i) => {
      if (row?.length > 3 && !nonnegative(row[3])) bad.push(`${at}.${k}[${i}][3]: expected a nonnegative tolerance`);
    });
  }
  if (isObject(want.qr)) for (const k of ["version", "mask", "flaws"]) {
    if (k in want.qr && !validRange(want.qr[k])) bad.push(`${at}.qr.${k}: expected a number or min/max range`);
  }
  return bad;
}

/** Find mistakes in an expectation before anything runs, so a typo cannot pass silently. */
export function checkMatcher(want, at) {
  if (Array.isArray(want)) return want.flatMap((v, i) => checkMatcher(v, `${at}[${i}]`));
  if (!isObject(want)) return [];
  const op = isOperator(want), known = "$media" in want ? MEDIA_KEYS : OPERATORS, bad = op ? numericProblems(want, at) : [];
  for (const [k, v] of Object.entries(want)) {
    if (op && !known.has(k)) bad.push(`${at}: unknown matcher key "${k}"`);
    if (k === "$re") try { new RegExp(v, "s"); } catch (e) { bad.push(`${at}: ${e.message}`); }
    if (op && ["$any", "$absent", "$none"].includes(k) && v !== true) bad.push(`${at}: ${k} takes only true`);
    if (op && ["$type", "$media", "$re", "$near", "pixels", "samples"].includes(k)) continue;
    if (op && k === "qr") for (const key of Object.keys(v)) if (!QR_KEYS.has(key)) bad.push(`${at}.qr: unknown key "${key}"`);
    bad.push(...checkMatcher(v, `${at}.${k}`));
  }
  return bad;
}

/**
 * Returns a list of { at, expected, actual }. Empty means it matched.
 * ctx.cwd is where relative output paths are looked up.
 */
export async function match(actual, want, at, ctx = {}, exact = false) {
  const fail = (expected = want, got = actual, where = at) => [{ at: where, expected, actual: got }];
  if (isOperator(want)) return operator(actual, want, at, ctx, exact);
  if (Array.isArray(want)) {
    if (!Array.isArray(actual)) return fail();
    if (actual.length !== want.length) return fail(`${want.length} items: ${JSON.stringify(want)}`, actual);
    return (await Promise.all(want.map((w, i) => match(actual[i], w, `${at}[${i}]`, ctx, exact)))).flat();
  }
  if (isObject(want)) {
    if (!isObject(actual)) return fail();
    const out = [];
    for (const [k, w] of Object.entries(want)) out.push(...await match(Object.hasOwn(actual, k) ? actual[k] : undefined, w, `${at}.${k}`, ctx, exact));
    if (exact) for (const k of Object.keys(actual)) if (!Object.hasOwn(want, k)) out.push({ at: `${at}.${k}`, expected: "no such key", actual: actual[k] });
    return out;
  }
  return actual === want ? [] : fail();
}

async function operator(actual, want, at, ctx, exact) {
  if (numericProblems(want, at).length) return [{ at, expected: want, actual }];
  if ("$media" in want) return media(actual, want, at, ctx);
  const out = [];
  const need = (ok, expected) => { if (!ok) out.push({ at, expected, actual }); };
  for (const [op, v] of Object.entries(want)) {
    if (op === "$re") need(typeof actual === "string" && new RegExp(v, "s").test(actual), want);
    else if (op === "$not") need((await match(actual, v, at, ctx)).length > 0, want);
    else if (op === "$any") need(actual !== undefined, "any value");
    else if (op === "$absent") need(actual === undefined, "no such key");
    else if (op === "$none") need(actual === undefined || actual === null, "null or no such key");
    else if (op === "$type") need(typeOf(actual) === v, want);
    else if (op === "$near") need(inRange(actual, v, want.$tol ?? 1e-9), want);
    else if (op === "$min") need(typeof actual === "number" && actual >= v, want);
    else if (op === "$max") need(typeof actual === "number" && actual <= v, want);
    else if (op === "$len") need(actual != null && inRange(isObject(actual) ? Object.keys(actual).length : actual.length, v), want);
    else if (op === "$oneOf") {
      const tries = await Promise.all(v.map((w) => match(actual, w, at, ctx)));
      need(tries.some((t) => !t.length), want);
    } else if (op === "$contains") {
      if (typeof actual === "string") for (const s of [v].flat()) need(actual.includes(s), { $contains: s });
      else if (!Array.isArray(actual)) need(false, want);
      else for (const w of [v].flat()) {
        const tries = await Promise.all(actual.map((a) => match(a, w, at, ctx)));
        need(tries.some((t) => !t.length), { $contains: w });
      }
    } else if (op === "$unordered") {
      if (!Array.isArray(actual)) need(false, want);
      else {
        const { missing, extra } = await assign(v.map((w) => ({ want: w })), actual, (a, w) => match(a, w, at, ctx));
        for (const m of missing) out.push({ at, expected: m.want, actual: m.nearest ? m.nearest.actual : "nothing like it" });
        for (const a of extra) out.push({ at, expected: "no such item", actual: a });
      }
    } else if (op === "$json") {
      let parsed;
      try { parsed = JSON.parse(actual); } catch { need(false, "JSON text"); continue; }
      out.push(...await match(parsed, v, `${at}(json)`, ctx, exact));
    } else if (op === "$exact") out.push(...await match(actual, v, at, ctx, true));
  }
  return out;
}

/**
 * Pair each slot { want, optional } with a different item. Largest pairing wins, so
 * overlapping partial expectations cannot steal each other's items.
 */
export async function assign(slots, items, compare) {
  const diffs = await Promise.all(slots.map((s) => Promise.all(items.map((it) => compare(it, s.want)))));
  const slotOf = new Array(items.length).fill(-1);
  const place = (s, seen) => {
    for (let i = 0; i < items.length; i++) {
      if (diffs[s][i].length || seen.has(i)) continue;
      seen.add(i);
      if (slotOf[i] < 0 || place(slotOf[i], seen)) { slotOf[i] = s; return true; }
    }
    return false;
  };
  const missing = [], order = slots.map((_, s) => s).sort((a, b) => !!slots[a].optional - !!slots[b].optional);
  const lost = order.filter((s) => !place(s, new Set()) && !slots[s].optional);
  for (const s of lost) {
    const free = items.map((_, i) => i).filter((i) => slotOf[i] < 0).sort((a, b) => diffs[s][a].length - diffs[s][b].length);
    missing.push({ want: slots[s].want, nearest: free.length ? { actual: items[free[0]], diffs: diffs[s][free[0]] } : null });
  }
  return { missing, extra: items.filter((_, i) => slotOf[i] < 0) };
}

/** Bytes behind a media value: a data: URL, a saved path, {file|path|url}, or an uploaded form file. */
async function loadMedia(value, ctx) {
  if (value?.formFile) return value;
  if (isObject(value)) {
    const inner = value.file ?? value.path ?? value.url;
    return { ...await loadMedia(inner, ctx), ...(value.mime ? { mime: value.mime } : {}) };
  }
  if (typeof value !== "string" || !value) throw new Error("not a media value");
  const m = /^data:([^;,]*)[^,]*?(;base64)?,/i.exec(value);
  if (m) {
    const body = value.slice(m[0].length);
    return { mime: m[1].toLowerCase(), bytes: m[2] ? Buffer.from(body, "base64") : Buffer.from(decodeURIComponent(body)) };
  }
  if (/^https?:/i.test(value)) throw new Error("a link, not saved media");
  const bytes = await readFile(resolve(ctx.cwd || ".", value)).catch(() => { throw new Error("no such file"); });
  const ext = extname(value).slice(1).toLowerCase();
  return { bytes, filename: value, mime: sniff(bytes) || Object.keys(EXT).find((k) => EXT[k] === ext) || "" };
}

async function media(actual, want, at, ctx) {
  let m;
  try { m = await loadMedia(actual, ctx); }
  catch (e) { return [{ at, expected: want, actual, note: e.message }]; }
  const out = [], need = (key, ok, got) => { if (!ok) out.push({ at: `${at}.${key}`, expected: want[key], actual: got }); };
  const types = [want.$media].flat();
  need("$media", types.some((t) => t === "*" || (t.endsWith("/*") ? m.mime.startsWith(t.slice(0, -1)) : t === m.mime)), m.mime || "unknown type");
  if ("bytes" in want) need("bytes", inRange(m.bytes.length, want.bytes), m.bytes.length);
  if ("filename" in want) out.push(...await match(m.filename, want.filename, `${at}.filename`, ctx));
  if ("same" in want) {
    const other = await loadMedia(want.same, ctx);
    if (!other.bytes.equals(m.bytes)) out.push({ at: `${at}.same`, expected: `the same ${other.bytes.length} bytes`, actual: `${m.bytes.length} different bytes` });
  }
  const facts = ["width", "height", "seconds", "frames", "codec", "audio", "rate", "channels", "pixfmt", "peak", "lag"].filter((k) => k in want);
  try {
    if ("glb" in want) {
      const b = m.bytes;
      if (b.length < 20 || b.readUInt32LE(0) !== 0x46546c67 || b.readUInt32LE(4) !== 2 || b.readUInt32LE(8) !== b.length
        || b.readUInt32LE(16) !== 0x4e4f534a) throw new Error("expected a GLB 2.0 JSON chunk");
      const size = b.readUInt32LE(12);
      if (size % 4 || size > b.length - 20) throw new Error("invalid GLB JSON length");
      const doc = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(b.subarray(20, 20 + size)));
      out.push(...await match(doc, want.glb, `${at}.glb`, ctx));
    }
    const info = facts.length ? await mediaInfo(m.bytes, m.mime, "peak" in want) : {};
    for (const k of facts) {
      const tol = k === "seconds" ? want.tol ?? 0.1 : k === "peak" ? 1 : k === "lag" ? 0.03 : 0;
      need(k, typeof want[k] === "number" || isObject(want[k]) ? inRange(info[k], want[k], tol) : info[k] === want[k], info[k]);
    }
    if (want.samples) {
      const read = await sampleReader(m.bytes);
      for (const [second, channel, level, tol = 2] of want.samples) {
        const got = read(second, channel);
        if (!(Math.abs(got - level) <= tol)) out.push({ at: `${at}.samples(${second} s, channel ${channel})`, expected: `${level} ± ${tol}`, actual: got });
      }
    }
    if (want.pixels) {
      const readers = new Map();
      for (const [x, y, color, tol = 2, picture = 0] of want.pixels) {
        if (!readers.has(picture)) readers.set(picture, await pixelReader(m.bytes, picture));
        const read = readers.get(picture);
        const got = read(x, y), exp = [...Buffer.from(color.replace("#", ""), "hex")];
        if (exp.some((c, i) => !(Math.abs(c - got[i]) <= tol))) {
          out.push({ at: `${at}.pixels(${x},${y}${picture ? ` in picture ${picture}` : ""})`, expected: color, actual: "#" + Buffer.from(got.map((n) => n ?? 0)).toString("hex") });
        }
      }
    }
    if (want.qr) {
      const { at: corner, cell, size, ...said } = want.qr, read = readQr(await pixelReader(m.bytes), { at: corner, cell, size });
      for (const [k, v] of Object.entries({ flaws: 0, ...said })) {
        if (!(typeof v === "number" || isObject(v) ? inRange(read[k], v) : read[k] === v)) out.push({ at: `${at}.qr.${k}`, expected: v, actual: read[k] });
      }
    }
  } catch (e) { out.push({ at, expected: want, actual: `unreadable media: ${e.message}` }); }
  return out;
}
