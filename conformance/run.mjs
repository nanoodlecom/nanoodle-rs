#!/usr/bin/env node
// Runs the shared cases against any nanoodle command line and says where it differs from the contract.
// Needs Node 22 or newer and nothing else. See README.md in this folder.
import { spawn } from "node:child_process";
import { accessSync, closeSync, constants, existsSync, openSync, readFileSync, readdirSync, statSync } from "node:fs";
import { chmod, mkdir, mkdtemp, readFile, readdir, realpath, rm, symlink, writeFile } from "node:fs/promises";
import { availableParallelism, tmpdir } from "node:os";
import { basename, delimiter, dirname, join, relative, resolve, sep } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath, pathToFileURL } from "node:url";
import { EXT, h264Encoder, makeMp4, makePng, makeWav, makeWithFfmpeg, sniff } from "./lib/media.mjs";
import { assign, checkMatcher, inRange, match, nonnegative, validRange } from "./lib/match.mjs";
import { violations } from "./lib/schema.mjs";
import { startMock } from "./lib/mock.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));
const WINDOWS = process.platform === "win32";
const CHROME = ["chromium", "chromium-browser", "google-chrome", "google-chrome-stable", "chrome"];

const HELP = `usage: node conformance/run.mjs --cmd "<executor command>" [options]

  --cmd "..."      command to test, without "run" or "inspect". Repeat to compare several
  --name NAME      short name for the --cmd before it
  --lacks a,b      things the --cmd before it cannot do (before any --cmd: all of them)
  --filter TEXT    only cases whose id contains TEXT. Repeat for more
  --cases DIR      case folder (default: cases next to this file)
  --jobs N         cases at a time
  --slow           also run the cases that take minutes
  --coverage       require a successful run of every executable node type for each command
  --json           print one JSON object instead of text
  --list           print the case ids and stop
  --show           print the report and requests of every case (for writing cases)
  --keep           keep the temporary folders and print where they are`;

/* ---------- command line ---------- */

/** Split a command into words. Quotes group, and a backslash only escapes a quote or a space. */
export function splitCommand(text) {
  const words = [];
  let word = null, quote = null;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (c === "\\" && quote !== "'" && /["' ]/.test(text[i + 1] ?? "")) word = (word ?? "") + text[++i];
    else if (quote) { if (c === quote) quote = null; else word += c; }
    else if (c === '"' || c === "'") { quote = c; word ??= ""; }
    else if (/\s/.test(c)) { if (word !== null) words.push(word); word = null; }
    else word = (word ?? "") + c;
  }
  if (quote) throw new Error(`unclosed ${quote} in --cmd ${text}`);
  if (word !== null) words.push(word);
  return words;
}

/** Cases run in their own folder, so make paths in the command absolute first. */
export function parseCommand(text) {
  const absolute = (w) => /[\\/.]/.test(w) && !w.startsWith("-") && existsSync(w) ? resolve(w) : w;
  const words = splitCommand(text), env = {};
  while (/^[A-Za-z_]\w*=/.test(words[0] ?? "")) {
    const w = words.shift(), eq = w.indexOf("=");
    env[w.slice(0, eq)] = w.slice(eq + 1).split(delimiter).map(absolute).join(delimiter);
  }
  if (!words.length) throw new Error("--cmd is empty");
  const argv = words.map(absolute);
  return { text, argv, env, name: basename(argv.findLast((w) => /[\\/]/.test(w)) ?? argv[0]), lacks: new Set() };
}

function parseArgs(argv) {
  const o = { cmds: [], filters: [], cases: join(HERE, "cases"), jobs: Math.max(1, Math.min(8, Math.floor(availableParallelism() / 2))) };
  const lackAll = [];
  const args = argv.flatMap((a) => /^--\w+=/.test(a) ? [a.slice(0, a.indexOf("=")), a.slice(a.indexOf("=") + 1)] : [a]);
  for (let i = 0; i < args.length; i++) {
    const a = args[i], last = o.cmds.at(-1);
    const value = () => { if (args[i + 1] === undefined) throw new Error(`${a} needs a value`); return args[++i]; };
    if (a === "--cmd") o.cmds.push(parseCommand(value()));
    else if (a === "--name") { if (!last) throw new Error("--name goes after a --cmd"); last.name = value(); }
    else if (a === "--lacks") for (const w of value().split(",").map((s) => s.trim()).filter(Boolean)) last ? last.lacks.add(w) : lackAll.push(w);
    else if (a === "--filter") o.filters.push(value());
    else if (a === "--cases") o.cases = resolve(value());
    else if (a === "--jobs") { o.jobs = Number(value()); if (!(Number.isInteger(o.jobs) && o.jobs > 0)) throw new Error("--jobs needs a whole number above 0"); }
    else if (["--json", "--list", "--show", "--keep", "--slow", "--coverage", "--help"].includes(a)) o[a.slice(2)] = true;
    else throw new Error(`unknown option ${a}`);
  }
  const seen = new Map();
  for (const c of o.cmds) {
    for (const w of lackAll) c.lacks.add(w);
    const n = (seen.get(c.name) || 0) + 1;
    seen.set(c.name, n);
    if (n > 1) c.name += `#${n}`;
  }
  return o;
}

/* ---------- cases ---------- */

const CASE_KEYS = ["name", "note", "command", "graph", "graphFile", "graphText", "graphArg", "inputs", "settings", "timeoutMs", "submitTimeoutMs",
  "maxConcurrency", "pollIntervalMs", "catalog", "saveSteps", "apiKey", "baseUrl", "args", "argv", "env", "assets", "routes",
  "requires", "hide", "programs", "interrupt", "ignoreHangup", "stdio", "killAfterMs", "serial", "longTemp", "slow", "again", "then", "expect"];
const ROUTE_KEYS = ["note", "path", "method", "origin", "match", "body", "header", "times", "holdFor", "delayMs", "hang", "reset", "status", "headers",
  "json", "text", "base64", "asset", "redirect", "slice", "truncate", "stall", "drip", "record", "turns", "say", "reasoning", "cost", "stream", "events"];
const EXPECT_KEYS = ["exit", "stdout", "stdoutText", "stderr", "clean", "statuses", "nodes", "outputs", "outputKeys", "costUsd", "costTolerance", "costExact",
  "errors", "runError", "refused", "gated", "promptTrims", "warnings", "report", "files", "requests", "ordered", "requestCount", "forbidden",
  "maxInFlight", "connections", "noCredentialsAtOther", "outside", "allowUnrouted", "elapsedMs"];
const REQUEST_KEYS = ["note", "method", "path", "origin", "headers", "auth", "body", "bodyExact", "bodyText", "form", "times"];
const ASSET_KEYS = ["png", "wav", "mp4", "bytes", "text", "repeat", "json", "base64", "fixture", "swap", "ffmpeg", "ext", "mime"];
const INTERRUPT_KEYS = ["requests", "file", "delayMs", "signal"];
const STDIO_KEYS = ["stdout", "stderr"], FULL_DEVICE = "/dev/full";
// Expectations that need a report. Without one they would pass unseen.
const REPORT_KEYS = ["statuses", "nodes", "outputs", "outputKeys", "costUsd", "costExact", "errors", "runError", "refused", "gated", "promptTrims", "warnings", "report"];
const KILL_MS = 60_000;
const isCount = n => Number.isSafeInteger(n) && n >= 0;

/** Mistakes in a case file. A misspelled key must never look like a passing check. */
export function checkCase(c) {
  const bad = [];
  const keys = (o, known, at) => {
    if (o === null || typeof o !== "object" || Array.isArray(o)) { bad.push(`${at}: expected an object`); return false; }
    for (const k of Object.keys(o)) if (!known.includes(k)) bad.push(`${at}: unknown key "${k}"`);
    return true;
  };
  const regex = (s, at) => { try { new RegExp(s); } catch (e) { bad.push(`${at}: ${e.message}`); } };
  if (!keys(c, CASE_KEYS, "case")) return bad;
  if ("longTemp" in c && typeof c.longTemp !== "boolean") bad.push("longTemp: expected a boolean");
  if (c.command && !["run", "inspect"].includes(c.command)) bad.push('command: use "run" or "inspect"');
  const sources = ["graph", "graphFile", "graphText", "graphArg"].filter((k) => k in c);
  if (sources.length !== 1 && !(c.argv && !sources.length)) bad.push("give exactly one of graph, graphFile, graphText, graphArg");
  for (const [name, a] of Object.entries(c.assets || {})) keys(a, ASSET_KEYS, `assets.${name}`);
  for (const [i, r] of (c.routes || []).entries()) {
    if (!keys(r, ROUTE_KEYS, `routes[${i}]`)) continue;
    if ("times" in r && !isCount(r.times)) bad.push(`routes[${i}].times: expected a nonnegative safe integer`);
    if (!r.path) bad.push(`routes[${i}]: path is required`); else regex(r.path, `routes[${i}].path`);
    if (r.match) regex(r.match, `routes[${i}].match`);
    if ("body" in r) bad.push(...checkMatcher(r.body, `routes[${i}].body`));
    if (r.asset && !c.assets?.[r.asset]) bad.push(`routes[${i}]: no asset "${r.asset}"`);
    for (const [j, turn] of (r.turns ?? []).entries()) if (typeof turn !== "string") {
      const at = `routes[${i}].turns[${j}]`;
      if (keys(turn, ROUTE_KEYS, at) && "times" in turn) bad.push(`${at}.times: set times on the route`);
    }
  }
  for (const step of [c.interrupt ?? []].flat()) keys(step, INTERRUPT_KEYS, "interrupt");
  if (c.stdio && keys(c.stdio, STDIO_KEYS, "stdio")) {
    for (const [k, v] of Object.entries(c.stdio)) if (!["closed", "full"].includes(v)) bad.push(`stdio.${k}: use "closed" or "full"`);
    if (c.stdio.stdout && c.expect?.stdout !== "any") bad.push('stdio.stdout: nothing can be read, so expect.stdout must be "any"');
  }
  if (c.expect && "refused" in c.expect) {
    if (c.expect.refused !== true && (typeof c.expect.refused !== "string" || !c.expect.refused)) bad.push("expect.refused: use true or the id of the step");
    if (!c.expect.exit || !c.expect.runError) bad.push("expect.refused: give exit and runError too");
  }
  for (const [run, e] of Object.entries({ expect: c.expect ?? null, ...("then" in c ? { then: c.then } : {}) })) {
    if (!keys(e, EXPECT_KEYS, run)) return bad;
    if ("costUsd" in e && !nonnegative(e.costUsd)) bad.push(`${run}.costUsd: expected a nonnegative number`);
    if ("costTolerance" in e && (!("costUsd" in e) || !nonnegative(e.costTolerance))) {
      bad.push(`${run}.costTolerance: expected a nonnegative tolerance for costUsd`);
    }
    if ("elapsedMs" in e && !validRange(e.elapsedMs)) bad.push(`${run}.elapsedMs: expected a number or min/max range`);
    for (const k of ["requestCount", "connections", "maxInFlight"]) {
      if (k in e && !validRange(e[k], isCount)) bad.push(`${run}.${k}: expected a nonnegative safe integer or count range`);
    }
    for (const list of ["requests", "forbidden"]) for (const [i, r] of (e[list] || []).entries()) {
      const at = `${run}.${list}[${i}]`;
      if (!keys(r, REQUEST_KEYS, at)) continue;
      for (const k of ["path", "headers", "body", "bodyExact", "bodyText", "form"]) if (k in r) bad.push(...checkMatcher(r[k], `${at}.${k}`));
      if ("times" in r) {
        if (list === "forbidden") bad.push(`${at}.times: a forbidden request must never occur`);
        else if (!validRange(r.times, isCount)) bad.push(`${at}.times: expected a nonnegative safe integer or count range`);
        else if (e.ordered && typeof r.times === "object") bad.push(`${at}.times: a range needs an unordered list`);
      }
    }
    for (const k of ["nodes", "statuses", "outputs", "report", "stderr", "stdoutText", "runError", "errors", "warnings", "gated", "promptTrims", "files"]) {
      if (k in e) bad.push(...checkMatcher(e[k], `${run}.${k}`));
    }
  }
  for (const m of JSON.stringify(c).matchAll(/\{\{(data|b64|file|text):([^}]*)\}\}/g)) if (!c.assets?.[m[2]]) bad.push(`no asset "${m[2]}" for ${m[0]}`);
  return bad;
}

/** Every .json file under dir. A file holds one case, or a list of cases with names. */
export function loadCases(dir) {
  const out = [];
  for (const file of readdirSync(dir, { recursive: true }).filter((f) => f.endsWith(".json")).sort()) {
    const path = join(dir, file), id = file.slice(0, -5).split(sep).join("/");
    let data;
    try { data = JSON.parse(readFileSync(path, "utf8")); } catch (e) { out.push({ id, path, problems: [e.message] }); continue; }
    if (!Array.isArray(data)) { out.push({ id, path, case: data, problems: checkCase(data) }); continue; }
    const names = new Set();
    for (const [i, c] of data.entries()) {
      const problems = checkCase(c);
      if (!c?.name) problems.push("a case in a list needs a name");
      else if (names.has(c.name)) problems.push(`two cases are named "${c.name}"`);
      names.add(c?.name);
      out.push({ id: `${id}#${c?.name ?? i}`, path, case: c, problems });
    }
  }
  return out;
}

/* ---------- what this computer can do ---------- */

const pathDirs = () => (process.env.PATH || "").split(delimiter).filter(Boolean);
function isProgram(file) {
  if (!file) return false;
  try { accessSync(file, constants.X_OK); return statSync(file).isFile(); } catch { return false; }
}
function onPath(name, dirs = pathDirs()) {
  for (const d of dirs) for (const ext of WINDOWS ? [".exe", ".cmd", ""] : [""]) {
    if (isProgram(join(d, name + ext))) return join(d, name + ext);
  }
  return null;
}

// Each command can name its own browser. The empty test home has no Playwright cache.
function missingChrome(env) {
  const named = env?.NANOODLE_CHROME ?? process.env.NANOODLE_CHROME;
  if (named) return isProgram(named) ? null : "NANOODLE_CHROME does not point to an executable file";
  if (isProgram(env?.CHROME_PATH ?? process.env.CHROME_PATH)) return null;
  if (process.platform === "linux" && ["/opt/google/chrome/chrome", "/usr/bin/google-chrome", "/usr/bin/google-chrome-stable"].some(isProgram)) return null;
  const dirs = env?.PATH?.split(delimiter).filter(Boolean);
  return CHROME.some(n => onPath(n, dirs)) ? null : "no installed Chromium found. Set NANOODLE_CHROME";
}

const probes = {
  ffmpeg: async () => onPath("ffmpeg") && onPath("ffprobe") ? null : "ffmpeg and ffprobe are not on PATH",
  h264: async () => await h264Encoder() ? null : "no working H.264 encoder in ffmpeg",
  "h264-fallback": async () => await h264Encoder("libx264") ? null : "no working H.264 encoder besides libx264",
};
const probed = new Map();

/** Why this command cannot run this case here, or null. */
async function skipReason(c, cmd, slow) {
  if (c.slow && !slow) return "takes minutes; add --slow";
  const needs = new Set(c.requires || []);
  for (const a of Object.values(c.assets || {})) { if (a.ffmpeg || a.mp4) needs.add("ffmpeg"); if (a.mp4) needs.add("h264"); }
  for (const n of needs) {
    if (cmd.lacks.has(n)) return `this command lacks ${n}`;
    if (n === "chrome") {
      const why = missingChrome(cmd.env);
      if (why) return why;
      continue;
    }
    if (!probes[n]) continue;
    if (!probed.has(n)) probed.set(n, probes[n]());
    const why = await probed.get(n);
    if (why) return why;
  }
  if ((c.interrupt || c.ignoreHangup) && WINDOWS) return "signals cannot be sent on Windows";
  if (Object.values(c.stdio || {}).includes("full") && !existsSync(FULL_DEVICE)) return `there is no ${FULL_DEVICE}`;
  if (c.programs && WINDOWS) return "stand-in programs are shell scripts";
  return null;
}

/** PATH without the named programs. A folder that holds one is replaced by links to everything else in it. */
async function pathWithout(names, root, shadows) {
  const hidden = new Set(names.flatMap((n) => n === "ffmpeg" ? ["ffmpeg", "ffprobe"] : n === "chrome" ? CHROME : [n]));
  const key = [...hidden].sort().join();
  if (!shadows.has(key)) shadows.set(key, (async () => {
    const dirs = [], number = shadows.size; // read before anything is awaited: another list may be on its way
    for (const [i, d] of pathDirs().entries()) {
      if (![...hidden].some((n) => onPath(n, [d]))) { dirs.push(d); continue; }
      if (WINDOWS) continue;
      const copy = join(root, `path-${number}-${i}`);
      await mkdir(copy);
      for (const f of await readdir(d)) if (!hidden.has(f)) await symlink(join(d, f), join(copy, f));
      dirs.push(copy);
    }
    return dirs.join(delimiter);
  })());
  return shadows.get(key);
}

/* ---------- one run ---------- */

async function makeAsset(a, name, casePath, text) {
  let bytes, mime = a.mime, ext = a.ext;
  if (a.png) { bytes = makePng(...a.png); mime ??= "image/png"; }
  else if (a.wav) { bytes = makeWav(a.wav); mime ??= "audio/wav"; }
  else if (a.mp4) { bytes = await makeMp4(a.mp4); mime ??= "video/mp4"; }
  else if (a.ffmpeg) bytes = await makeWithFfmpeg(a.ffmpeg, ext ??= "bin");
  else if (a.bytes != null) { bytes = Buffer.alloc(a.bytes, "x"); mime ??= "application/octet-stream"; }
  else if (a.text != null) { bytes = Buffer.from(text(a.text).repeat(a.repeat ?? 1)); mime ??= "text/plain"; }
  else if ("json" in a) { bytes = Buffer.from(JSON.stringify(text(a.json))); mime ??= "application/json"; }
  else if (a.base64 != null) bytes = Buffer.from(a.base64, "base64");
  else if (a.fixture) {
    bytes = await readFile(resolve(dirname(casePath), a.fixture)); ext ??= a.fixture.split(".").at(-1);
    for (const [old, now] of Object.entries(a.swap ?? {})) {
      if (!bytes.includes(old)) throw new Error(`asset "${name}": ${a.fixture} does not hold ${old}`);
      bytes = Buffer.from(bytes.toString().replace(old, () => now));
    }
  }
  else throw new Error(`asset "${name}" has no content`);
  mime ??= sniff(bytes) || Object.keys(EXT).find((k) => EXT[k] === ext) || "application/octet-stream";
  return { bytes, mime, ext: ext ?? EXT[mime] ?? "bin" };
}

/** Replace {{name}} tokens in every string of a JSON value. */
function expander(vars, assets, dir) {
  const token = (all, name) => {
    if (Object.hasOwn(vars, name)) return String(vars[name]);
    if (name.startsWith("real:")) return onPath(name.slice(5)) ?? all;
    const [kind, ref] = [name.slice(0, name.indexOf(":")), name.slice(name.indexOf(":") + 1)];
    const a = Object.hasOwn(assets, ref) ? assets[ref] : null;
    if (!a) return all;
    if (kind === "data") return `data:${a.mime};base64,${a.bytes.toString("base64")}`;
    if (kind === "b64") return a.bytes.toString("base64");
    if (kind === "text") return a.bytes.toString();
    return kind === "file" ? join(dir, `${ref}.${a.ext}`) : all;
  };
  const go = (v) => typeof v === "string" ? v.replace(/\{\{([\w-]+(?::[^{}]+)?)\}\}/g, token)
    : Array.isArray(v) ? v.map(go)
    : v && typeof v === "object" ? Object.fromEntries(Object.entries(v).map(([k, x]) => [k, go(x)])) : v;
  return go;
}

/** Write out { "$repeat": [from, to], ... } items of a graph's lists. {{n}} is the number and {{n-1}} the one before. */
export function unroll(v) {
  if (Array.isArray(v)) return v.flatMap((x) => {
    if (!x?.$repeat) return [unroll(x)];
    const { $repeat: [from, to], ...item } = x, text = JSON.stringify(item);
    return Array.from({ length: to - from + 1 }, (_, i) => JSON.parse(text.replaceAll("{{n}}", from + i).replaceAll("{{n-1}}", from + i - 1)));
  });
  return v && typeof v === "object" ? Object.fromEntries(Object.entries(v).map(([k, x]) => [k, unroll(x)])) : v;
}

/** Processes that still run with this case's temporary folder, or one inside it, in their environment (Linux), or in the command's group. */
async function strays(child, temp) {
  if (process.platform !== "linux") { try { process.kill(-child.pid, 0); return [child.pid]; } catch { return []; } }
  const found = [];
  for (const pid of await readdir("/proc")) if (/^\d+$/.test(pid)) {
    try {
      const environ = await readFile(`/proc/${pid}/environ`, "latin1");
      if (["\0", "/"].some((end) => environ.includes(`TMPDIR=${temp}${end}`))) found.push(Number(pid));
    } catch { /* gone, or not ours */ }
  }
  return found;
}

function killTree(child, signal) {
  try { if (WINDOWS) child.kill(signal); else process.kill(-child.pid, signal); } catch { /* already gone */ }
}

async function execute(argv, { cwd, env, killAfterMs, interrupt, ignoreHangup, stdio = {}, requests, lookForStrays }) {
  // A shell can hand on an ignored signal, and this program cannot. The shell stays, because some
  // runtimes reset their own signals at startup and can only see what their parent ignores.
  if (ignoreHangup) argv = ["/bin/sh", "-c", 'trap "" HUP; "$@"; exit $?', "sh", ...argv];
  const full = Object.values(stdio).includes("full") ? openSync(FULL_DEVICE, "w") : null;
  const started = performance.now();
  const child = spawn(argv[0], argv.slice(1), { cwd, env, detached: !WINDOWS, windowsHide: true,
    stdio: ["ignore", ...STDIO_KEYS.map((k) => stdio[k] === "full" ? full : "pipe")] });
  if (full !== null) closeSync(full);
  const out = [], err = [];
  for (const [k, list] of [["stdout", out], ["stderr", err]]) {
    if (stdio[k] === "closed") child[k].destroy(); // the reader goes away before the first line
    else child[k]?.on("data", (d) => list.push(d));
  }
  let timedOut = false, ended = false;
  const timer = setTimeout(() => { timedOut = true; killTree(child, "SIGKILL"); }, killAfterMs);
  if (interrupt) (async () => {
    for (const step of [interrupt].flat()) {
      const ready = () => step.file ? existsSync(step.file) : requests.filter((r) => r.record).length >= (step.requests ?? 1);
      while (!ended && !ready()) await sleep(5);
      await sleep(step.delayMs ?? 100);
      if (!ended) killTree(child, step.signal ?? "SIGINT");
    }
  })();
  const result = await new Promise((done) => {
    child.on("error", (e) => done({ failed: e.message }));
    // A leftover grandchild may hold the pipes open, so do not wait for them for ever.
    child.on("exit", (code, signal) => {
      const ms = performance.now() - started;
      const finish = () => done({ code, signal, ms });
      child.on("close", finish);
      setTimeout(finish, 2000).unref();
    });
  });
  ended = true;
  clearTimeout(timer);
  let left = [];
  if (lookForStrays && !result.failed) for (let i = 0; i < 30; i++) { // a helper that was told to stop gets a moment to do so
    left = await strays(child, env.TMPDIR);
    if (!left.length) break;
    await sleep(100);
  }
  killTree(child, "SIGKILL");
  for (const pid of left) try { process.kill(pid, "SIGKILL"); } catch { /* already gone */ }
  return { ...result, timedOut, left: left.length, stdout: Buffer.concat(out).toString("utf8"), stderr: Buffer.concat(err).toString("utf8") };
}

async function runCase(entry, cmd, { root, keep, shadows }, coverage) {
  const c = entry.case, dir = await mkdtemp(join(root, "case-"));
  const mock = await startMock();
  try {
    const cwd = join(dir, "work"), home = join(dir, "home"), files = join(dir, "files"), outDir = join(cwd, "out");
    const temp = join(dir, c.longTemp ? "tmp-" + "deep-".repeat(15) : "tmp");
    await Promise.all([cwd, home, files, temp].map((d) => mkdir(d)));
    const vars = { ...mock.vars, out: outDir, graph: join(files, "graph.json"), files, cwd };
    const assets = {};
    for (const [name, a] of Object.entries(c.assets || {})) {
      assets[name] = await makeAsset(a, name, entry.path, expander(vars, assets, files));
      await writeFile(join(files, `${name}.${assets[name].ext}`), assets[name].bytes);
    }
    const expand = expander(vars, assets, files);
    mock.serve(c.routes || [], expand, assets);

    let graph = vars.graph, steps;
    if (c.graphArg != null) graph = expand(c.graphArg);
    else if (c.graphText != null) await writeFile(graph, expand(c.graphText));
    else if (c.graph !== undefined || c.graphFile) {
      const data = c.graphFile ? JSON.parse(await readFile(resolve(dirname(entry.path), c.graphFile), "utf8")) : c.graph;
      const expanded = expand(unroll(data));
      if (coverage && !c.argv && Array.isArray(expanded?.nodes)) steps = expanded.nodes;
      await writeFile(graph, JSON.stringify(expanded));
    }

    const command = c.command || "run", key = c.apiKey === undefined ? "test-key" : c.apiKey;
    const args = c.argv ? expand(c.argv) : [command, graph, "--json"];
    if (!c.argv) {
      const flag = (name, v) => { if (v != null) args.push(name, String(expand(v))); };
      if (command === "run") {
        flag("--base-url", c.baseUrl === undefined ? mock.vars.base : c.baseUrl);
        flag("--api-key", key);
        flag("--out", outDir);
        for (const [k, v] of Object.entries(c.inputs || {})) flag("--input", `${k}=${v}`);
        for (const [k, v] of Object.entries(c.settings || {})) flag("--set", `${k}=${v}`);
        for (const id of c.saveSteps || []) flag("--save-step", id);
        flag("--timeout-ms", c.timeoutMs);
        flag("--submit-timeout-ms", c.submitTimeoutMs);
        flag("--max-concurrency", c.maxConcurrency);
        flag("--poll-interval-ms", c.pollIntervalMs === undefined ? 20 : c.pollIntervalMs);
      }
      if (c.catalog) {
        await writeFile(join(files, "catalog.json"), JSON.stringify(expand(c.catalog)));
        flag("--catalog", join(files, "catalog.json"));
      }
      args.push(...expand(c.args || []));
    }

    // A clean environment: only what a program needs to start. The trap proxy catches real addresses.
    const env = {};
    for (const k of ["PATH", "Path", "PATHEXT", "SystemRoot", "windir", "ComSpec", "LD_LIBRARY_PATH", "DYLD_LIBRARY_PATH"]) if (process.env[k] != null) env[k] = process.env[k];
    for (const k of ["NANOODLE_CHROME", "CHROME_PATH"]) if (process.env[k]) env[k] = resolve(process.env[k]);
    if (c.hide) {
      delete env.Path;
      env.PATH = await pathWithout(c.hide, root, shadows);
    }
    if (c.programs) {
      const bin = join(dir, "bin");
      await mkdir(bin);
      for (const [name, script] of Object.entries(c.programs)) {
        await writeFile(join(bin, name), expand(script));
        await chmod(join(bin, name), 0o755);
      }
      env.PATH = bin + delimiter + env.PATH;
    }
    Object.assign(env, { HOME: home, USERPROFILE: home, APPDATA: home, LOCALAPPDATA: home, TMPDIR: temp, TEMP: temp, TMP: temp, LANG: "C.UTF-8", LC_ALL: "C.UTF-8",
      HTTP_PROXY: mock.trapUrl, HTTPS_PROXY: mock.trapUrl, http_proxy: mock.trapUrl, https_proxy: mock.trapUrl,
      NO_PROXY: "127.0.0.1,localhost", no_proxy: "127.0.0.1,localhost", NODE_USE_ENV_PROXY: "1" }, cmd.env);
    // An installed browser can live outside PATH and the empty test home.
    if (c.hide?.includes("chrome")) {
      delete env.CHROME_PATH;
      env.NANOODLE_CHROME = join(dir, "no-browser");
    }
    Object.assign(env, expand(c.env || {}));

    // Resolve the program first: a hidden PATH must not hide the executor itself.
    const program = /[\\/]/.test(cmd.argv[0]) ? cmd.argv[0] : onPath(cmd.argv[0]) ?? cmd.argv[0];
    const start = (given, own) => execute([program, ...cmd.argv.slice(1), ...given],
      { cwd, env, killAfterMs: c.killAfterMs ?? KILL_MS, interrupt: c.interrupt && expand(c.interrupt), ignoreHangup: c.ignoreHangup, stdio: c.stdio, requests: mock.state.requests, lookForStrays: c.expect.clean, ...own });
    const run = await start(args);
    const tempLeft = c.expect.clean ? await readdir(temp) : [];
    const requests = mock.state.requests.filter((r) => r.record);
    const second = c.again ? await start(args.map((a) => a === outDir ? `${outDir}-again` : a)) : null;
    const { failures, report } = await judge({ c, command, run, mock, requests, expect: expand(c.expect), cwd, outDir, key, tempLeft });

    if (second) {
      const sent = (list) => list.map((r) => `${r.method} ${r.origin} ${r.path} ${r.text ?? ""}`).sort();
      const repeated = sent(mock.state.requests.filter((r) => r.record && !requests.includes(r))), first = sent(requests);
      if (second.code !== run.code) failures.push({ at: "again.exit", expected: run.code, actual: second.code ?? second.signal, note: second.stderr.trim().slice(-300) });
      const odd = Array.from({ length: Math.max(first.length, repeated.length) }, (_, i) => i).find((i) => first[i] !== repeated[i]);
      if (odd !== undefined) failures.push({ at: "again.requests", expected: first[odd], actual: repeated[odd], note: "the second run has to send the same bytes" });
    }

    if (c.then) {
      const seen = mock.state.requests.length, next = await start(args, { interrupt: undefined });
      const later = await judge({ c, command, run: next, mock, requests: mock.state.requests.slice(seen).filter((r) => r.record), expect: expand(c.then), cwd, outDir, key, tempLeft: [] });
      failures.push(...later.failures.map((f) => ({ ...f, at: `then.${f.at}` })));
    }

    // A registry entry, an inspect result or a skipped branch is not proof of execution.
    if (steps && command === "run" && !failures.length && run.code === 0) {
      for (const n of steps) if (n && Object.hasOwn(coverage, n.type) && report?.nodes?.[n.id]?.status === "done") {
        if (!coverage[n.type] || entry.id < coverage[n.type]) coverage[n.type] = entry.id;
      }
    }
    const hideNames = (text) => text.replaceAll(mock.vars.base, "{{base}}").replaceAll(mock.vars.other, "{{other}}")
      .replaceAll(mock.vars.closed, "{{closed}}").replaceAll(outDir, "{{out}}").replaceAll(files, "{{files}}");
    const show = (v) => v === undefined ? "nothing" : hideNames(clip(v));
    return {
      status: failures.length ? "fail" : "pass", ms: Math.round(run.ms ?? 0),
      failures: failures.map((f) => ({ at: f.at, expected: show(f.expected), actual: show(f.actual), ...(f.note ? { note: f.note } : {}) })),
      ...(keep ? { dir } : {}),
      detail: (complete) => ({
        exit: run.code, report: JSON.parse(hideNames(JSON.stringify(complete ? report ?? run.stdout : shorten(report ?? run.stdout)))),
        stderr: hideNames(run.stderr.slice(-1500)), maxInFlight: mock.state.maxLive,
        requests: JSON.parse(hideNames(JSON.stringify(mock.state.requests.map(complete ? protocolView : view)))),
      }),
    };
  } finally {
    mock.close();
    if (!keep) await rm(dir, { recursive: true, force: true, maxRetries: 3 });
  }
}

/** Cut long strings (mostly inline media) for display. */
function shorten(v, max = 160) {
  if (typeof v === "string") return v.length <= max ? v : `${v.slice(0, max * 0.6)}…(${v.length} characters)`;
  if (Buffer.isBuffer(v)) return `<${v.length} bytes>`;
  if (Array.isArray(v)) return v.length > 40 ? [...v.slice(0, 40).map((x) => shorten(x, max)), `…(${v.length} items)`] : v.map((x) => shorten(x, max));
  if (v && typeof v === "object") return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, shorten(x, max)]));
  return v;
}
function clip(v) {
  const s = JSON.stringify(shorten(v)) ?? "nothing";
  return s.length > 700 ? s.slice(0, 700) + "…" : s;
}
const view = (r) => ({
  method: r.method, path: r.path, ...(r.origin === "base" ? {} : { origin: r.origin }), auth: hasAuth(r), ...(r.record ? {} : { record: false }),
  ...(r.body !== undefined ? { body: r.body } : r.form ? { form: r.form } : r.text ? { bodyText: r.text } : {}),
});
const hasAuth = (r) => !!(r.headers.authorization || r.headers["x-api-key"]);

// Keep header semantics without recording keys, multipart boundaries or HTTP client defaults.
function protocolView(r) {
  const headers = {};
  const mime = r.headers["content-type"];
  if (mime) headers["content-type"] = mime.split(";")[0].toLowerCase().trim();
  if (r.headers.authorization) headers.authorization = /^Bearer\s/i.test(r.headers.authorization) ? "Bearer" : "present";
  for (const key of Object.keys(r.headers)) if (key.startsWith("x-")) headers[key] = true;
  return { ...view(r), headers };
}

/* ---------- judging ---------- */

const STATUSES = ["done", "error", "skipped", "gated"];
const nullOr = (type) => ({ $oneOf: [null, { $type: type }] });
const RUN_SHAPE = {
  contract: 1, outputs: { $type: "object" }, costUsd: { $type: "number" }, costExact: { $type: "boolean" }, remainingBalance: nullOr("number"),
  errors: { $type: "array" }, gated: { $type: "array" }, promptTrims: { $type: "array" }, payments: { $type: "array" },
  warnings: { $type: "array" }, nodes: { $type: "object" },
};
const NODE_SHAPE = { status: { $oneOf: STATUSES }, ms: nullOr("number"), costUsd: nullOr("number"), error: nullOr("string"), runId: nullOr("string") };
// Codes are lowercase words with dashes. Older names must not come back: an EISDIR or bad-response in a report has a shared code now.
const CODE = { $re: "^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$", $not: { $oneOf: ["aborted", "bad-response"] } };
const ERROR_SHAPE = { nodeId: nullOr("string"), name: nullOr("string"), code: CODE, message: { $re: "." } };
const RUN_ERROR_SHAPE = { code: CODE, message: { $re: "." } };
const WARNING_SHAPE = { code: CODE, message: { $re: "." }, nodeId: { $oneOf: [{ $none: true }, { $type: "string" }] }, url: { $oneOf: [{ $none: true }, { $type: "string" }] } };
const SKIP_REASONS = ["branch", "gated", "error"];
const INSPECT_SHAPE = Object.fromEntries([["contract", 1], ...["inputs", "outputs", "settings", "nodes", "warnings"].map((k) => [k, { $type: "array" }])]);

export function reportViolations(report, command) {
  return violations(report, { $ref: command === "inspect" ? "#/$defs/inspect" : "#/$defs/run" });
}

/** Parts of the report that every run must get right, whatever the case is about. */
async function checkShape(report, command, exit, graph) {
  const out = await match(report, command === "inspect" ? INSPECT_SHAPE : RUN_SHAPE, "report");
  for (const problem of reportViolations(report, command).slice(0, 10)) {
    out.push({ at: "report schema", expected: "docs/report.schema.json", actual: problem });
  }
  for (const [i, w] of (Array.isArray(report.warnings) ? report.warnings : []).entries()) out.push(...await match(w, WARNING_SHAPE, `warnings[${i}]`));
  if (command === "inspect") {
    if (exit === 0) return out;
    // A graph that cannot be read has the same keys, all empty, and the reason.
    for (const k of ["inputs", "outputs", "settings", "nodes", "warnings"]) if (report[k]?.length) out.push({ at: k, expected: [], actual: report[k] });
    return [...out, ...await match(report.runError, RUN_ERROR_SHAPE, "runError")];
  }
  for (const [i, e] of (Array.isArray(report.errors) ? report.errors : []).entries()) out.push(...await match(e, ERROR_SHAPE, `errors[${i}]`));
  for (const [id, n] of Object.entries(report.nodes || {})) out.push(...await match(n, NODE_SHAPE, `nodes.${id}`));
  if (exit === 0) out.push(...await match(report.runError, null, "runError"));
  else out.push(...await match(report.runError, RUN_ERROR_SHAPE, "runError"));
  if ("unfetched" in report) out.push({ at: "unfetched", expected: "no such key: a lost link is the url of its error or warning", actual: report.unfetched });
  if (out.length) return out;
  // The parts have to agree with each other.
  const nodes = Object.entries(report.nodes), sum = nodes.reduce((t, [, n]) => t + (n.costUsd ?? 0), 0);
  if (Math.abs(sum - report.costUsd) > 1e-9) out.push({ at: "costUsd", expected: `the sum of the steps, ${sum}`, actual: report.costUsd });
  const listed = new Set(report.errors.map((e) => e.nodeId));
  for (const [id, n] of nodes) if (n.status === "error" && !listed.has(id)) out.push({ at: "errors", expected: `an entry for the failed step ${id}`, actual: report.errors });
  // A comment never runs, so it has no reason.
  const type = (id) => graph?.nodes?.find?.((n) => String(n?.id) === id)?.type;
  for (const [id, n] of nodes) if (n.skipReason == null ? n.status === "skipped" && type(id) && type(id) !== "comment" : !SKIP_REASONS.includes(n.skipReason)) out.push({ at: `nodes.${id}.skipReason`, expected: { $oneOf: SKIP_REASONS }, actual: n.skipReason });
  // The run error has the code of the first root cause. With skipped steps the first error may be a tolerated one, so such cases name the code themselves.
  const code = report.runError?.code, causes = report.errors.filter((e) => e.code !== "upstream-failed");
  if (code === "upstream-failed") out.push({ at: "runError.code", expected: "the code of the root cause", actual: code });
  else if (exit === 1 && nodes.length && causes.length && !["timeout", "output-save-failed"].includes(code)
    && nodes.every(([, n]) => n.status === "done" || n.status === "error") && code !== causes[0].code) {
    out.push({ at: "runError.code", expected: causes[0].code, actual: code, note: "the first root cause in errors" });
  }
  return out;
}

async function compareRequest(r, want) {
  const out = [];
  if (want.method && want.method !== r.method) out.push({ at: "method", expected: want.method, actual: r.method });
  if ((want.origin ?? "base") !== r.origin) out.push({ at: "origin", expected: want.origin ?? "base", actual: r.origin });
  if ("path" in want) out.push(...await match(r.path, want.path, "path"));
  for (const [k, v] of Object.entries(want.headers || {})) out.push(...await match(r.headers[k.toLowerCase()], v, `headers.${k}`));
  if ("auth" in want && want.auth !== hasAuth(r)) out.push({ at: "auth", expected: want.auth, actual: hasAuth(r) });
  if ("body" in want) out.push(...await match(r.body, want.body, "body"));
  if ("bodyExact" in want) out.push(...await match(r.body, want.bodyExact, "body", {}, true));
  if ("bodyText" in want) out.push(...await match(r.text, want.bodyText, "bodyText"));
  if ("form" in want) out.push(...await match(r.form, want.form, "form"));
  return out;
}

async function checkRequests(actual, expect) {
  const out = [];
  if (expect.requests) {
    const slots = expect.requests.flatMap((want) => {
      const times = want.times ?? 1;
      const { min = 0, max = actual.length } = typeof times === "number" ? { min: times, max: times } : times;
      // Even a huge minimum only needs one more slot than the observed
      // requests to prove that at least one request was missing.
      const length = min > actual.length ? actual.length + 1 : Math.min(max, actual.length);
      return Array.from({ length }, (_, i) => ({ want, optional: i >= min }));
    });
    if (expect.ordered) {
      for (let i = 0; i < Math.max(slots.length, actual.length); i++) {
        if (!slots[i]) out.push({ at: `requests[${i}]`, expected: "no more requests", actual: view(actual[i]) });
        else if (!actual[i]) out.push({ at: `requests[${i}]`, expected: slots[i].want, actual: "no request" });
        else out.push(...(await compareRequest(actual[i], slots[i].want)).map((d) => ({ ...d, at: `requests[${i}].${d.at}` })));
      }
    } else {
      const { missing, extra } = await assign(slots, actual, compareRequest);
      for (const m of missing) {
        const at = `requests[${expect.requests.indexOf(m.want)}]`;
        if (!m.nearest) out.push({ at, expected: m.want, actual: "no such request" });
        else for (const d of m.nearest.diffs) out.push({ ...d, at: `${at}.${d.at}`, note: `nearest: ${m.nearest.actual.method} ${m.nearest.actual.path}` });
      }
      if (extra.length > missing.length) for (const r of extra.slice(0, 5)) out.push({ at: "requests", expected: "no other request", actual: view(r) });
    }
  }
  if ("requestCount" in expect && !inRange(actual.length, expect.requestCount)) out.push({ at: "requestCount", expected: expect.requestCount, actual: actual.length });
  for (const want of expect.forbidden || []) for (const r of actual) {
    if (!(await compareRequest(r, { origin: r.origin, ...want })).length) out.push({ at: "forbidden", expected: want, actual: view(r), note: "this request must not be sent" });
  }
  return out;
}

async function judge({ c, command, run, mock, requests, expect: e, cwd, outDir, key, tempLeft }) {
  const failures = [], add = (at, expected, actual, note) => failures.push({ at, expected, actual, ...(note ? { note } : {}) });
  const { state } = mock;
  if (run.failed) { add("start", "the command starts", run.failed); return { failures }; }
  if (run.timedOut) add("time", `finishes within ${c.killAfterMs ?? KILL_MS} ms`, "killed", run.stderr.slice(-300));

  const exit = e.exit ?? 0;
  if (!run.timedOut && (exit === "any" ? run.code === null : run.code !== exit)) add("exit", exit, run.code ?? run.signal, run.stderr.trim().slice(-300));

  // A usage error (exit 2) has no run to report, so an empty stdout is fine there.
  const wantOut = e.stdout ?? ("stdoutText" in e ? "any" : exit === 2 ? "optional" : "json");
  let report;
  if (wantOut !== "any" && !(run.timedOut && !run.stdout)) {
    const text = run.stdout.trim();
    if (text === "") { if (wantOut === "json") add("stdout", "one JSON object", "empty", run.stderr.trim().slice(-300)); }
    else if (wantOut === "empty") add("stdout", "empty", run.stdout);
    else {
      try { report = JSON.parse(text); } catch (err) { add("stdout", "exactly one JSON object", run.stdout, err.message); }
      if (report !== undefined && (report === null || typeof report !== "object" || Array.isArray(report))) { add("stdout", "a JSON object", report); report = undefined; }
    }
  }
  const unseen = REPORT_KEYS.filter((k) => k in e);
  if (!report && unseen.length && !failures.length && e.stdout !== "optional") add("stdout", `a report, to check ${unseen.join(", ")}`, run.stdout);
  if ("stdoutText" in e) failures.push(...await match(run.stdout, e.stdoutText, "stdoutText"));
  if (e.clean) {
    if (run.left) add("clean", "no program left running", `${run.left} still running`);
    if (tempLeft.length) add("clean", "an empty temporary folder", tempLeft);
  }
  if ("stderr" in e) failures.push(...await match(run.stderr, e.stderr, "stderr"));

  if (report) {
    const ctx = { cwd }, check = async (at, got, want) => failures.push(...await match(got, want, at, ctx));
    if (exit !== 2) failures.push(...await checkShape(report, command, run.code, c.graph));
    for (const [id, s] of Object.entries(e.statuses || {})) await check(`nodes.${id}.status`, report.nodes?.[id]?.status, s);
    if (e.nodes) await check("nodes", report.nodes, e.nodes);
    for (const [k, w] of Object.entries(e.outputs || {})) await check(`outputs.${k}`, Object.hasOwn(report.outputs || {}, k) ? report.outputs[k] : undefined, w);
    if (e.outputKeys) await check("output names", Object.keys(report.outputs || {}).sort(), [...e.outputKeys].sort());
    if ("costUsd" in e) await check("costUsd", report.costUsd, { $near: e.costUsd, $tol: e.costTolerance ?? 1e-9 });
    if ("costExact" in e) await check("costExact", report.costExact, e.costExact);
    if (e.errors) await check("errors", report.errors, e.errors);
    if ("runError" in e) await check("runError", report.runError, typeof e.runError === "string" ? { code: e.runError } : e.runError);
    if (e.refused) {
      // Nothing was started, so there are no step records, no cost and no requests.
      await check("nodes", report.nodes, { $len: 0 });
      await check("costUsd", report.costUsd, 0);
      await check("costExact", report.costExact, true);
      if (requests.length) add("requests", "none, because the run is refused first", view(requests[0]));
      const id = e.refused === true ? null : e.refused, code = report.runError?.code;
      if (id !== null) {
        await check("errors", report.errors, [{ nodeId: id, code }]);
        const word = new RegExp(`(?:^|[^\\w-])${id.replace(/[^\w-]/g, "\\$&")}(?:$|[^\\w-])`);
        if (!word.test(report.runError?.message ?? "")) add("runError.message", `names the step ${id}`, report.runError?.message);
      }
    }
    const byNode = (list) => list.map((g) => typeof g === "string" ? { nodeId: g } : g);
    if (e.gated) await check("gated", report.gated, byNode(e.gated));
    if (e.promptTrims) await check("promptTrims", report.promptTrims, byNode(e.promptTrims));
    if (typeof e.warnings === "number") { if (report.warnings?.length !== e.warnings) add("warnings", `${e.warnings} warnings`, report.warnings); }
    else if (e.warnings) await check("warnings", report.warnings, { $unordered: e.warnings.map((w) => typeof w === "string" ? { code: w } : w) });
    if (e.report) await check("report", report, e.report);
  }

  if (e.files) {
    const saved = existsSync(outDir) ? (await readdir(outDir, { recursive: true, withFileTypes: true })).filter((f) => f.isFile()).map((f) => join(f.parentPath, f.name)) : [];
    const { missing, extra } = await assign(e.files.map((want) => ({ want })), saved, (f, want) => match(f, want, "files", { cwd }));
    for (const m of missing) if (m.nearest) failures.push(...m.nearest.diffs.map((d) => ({ ...d, note: relative(outDir, m.nearest.actual) }))); else add("files", m.want, "no such file");
    if (extra.length > missing.length) add("files", "no other files", extra.map((f) => relative(outDir, f)));
  }

  failures.push(...await checkRequests(requests, e));
  if ("maxInFlight" in e && !inRange(state.maxLive, e.maxInFlight)) add("maxInFlight", e.maxInFlight, state.maxLive);
  if ("connections" in e && !inRange(state.connections, e.connections)) add("connections", e.connections, state.connections);
  if ("elapsedMs" in e && !inRange(run.ms, e.elapsedMs)) add("elapsedMs", e.elapsedMs, Math.round(run.ms));
  if (!e.allowUnrouted) for (const r of state.unrouted.slice(0, 5)) add("requests", "only requests the case has a route for", view(r));
  await match([...new Set(state.outside)].sort(), [...(e.outside || [])].sort(), "requests outside the mock").then((f) => failures.push(...f));

  // The link of something lost may be signed. It is in its url and nowhere people read.
  if (report && command === "run") {
    const lost = [...report.errors ?? [], ...report.warnings ?? []];
    const texts = [run.stderr, report.runError?.message, ...lost.map((x) => x?.message), ...Object.values(report.nodes ?? {}).map((n) => n?.error)];
    for (const { url } of lost) {
      const query = typeof url === "string" && /^https?:/i.test(url) ? /\?.+/s.exec(url)?.[0] : null;
      const text = query && texts.find((t) => typeof t === "string" && t.includes(query));
      if (text) add("lost link", "a url whose query is in no message and not on stderr", text.slice(0, 300));
    }
  }

  // These hold for every case. The key goes to the base URL only and is never printed.
  if (key && key.trim().length > 5) {
    const secret = key.trim(), home = /^http:\/\/([^/]+)/.exec(c.baseUrl ?? "")?.[1]; // a host that the case plays
    for (const r of state.requests) if (r.origin !== "base" && r.origin !== home && [r.path, r.text, JSON.stringify(r.headers)].some((s) => s.includes(secret))) {
      add("credentials", "the API key never reaches {{other}}", `${r.method} ${r.path}`, "the provider key was sent to another origin");
    }
    if (run.stdout.includes(secret) || run.stderr.includes(secret)) add("credentials", "the API key is not printed", run.stdout.includes(secret) ? "found on stdout" : "found on stderr");
  }
  if (e.noCredentialsAtOther) for (const r of state.requests) if (r.origin !== "base" && (hasAuth(r) || r.headers.cookie || r.headers["proxy-authorization"])) {
    add("credentials", "no credential of any kind reaches {{other}}", `${r.method} ${r.path}`);
  }
  for (const r of state.requests) if (r.body !== undefined) {
    const whole = /[:[,]\s*-?\d+\.0+(?=\s*[,}\]])/.exec(r.text.replace(/"[^"\\]*(?:\\.[^"\\]*)*"/g, '""'));
    if (whole) add("numbers", "whole numbers without .0", whole[0].slice(1).trim(), `${r.method} ${r.path}`);
  }
  return { failures, report };
}

/* ---------- running everything ---------- */

async function pool(tasks, size) {
  let next = 0;
  await Promise.all(Array.from({ length: Math.min(size, tasks.length) }, async () => { while (next < tasks.length) await tasks[next++](); }));
}

// The first passing example for each type, kept separately for each executor.
function coverageFor(cmds) {
  const { nodes } = JSON.parse(readFileSync(join(HERE, "nodes.json"), "utf8"));
  const runnable = Object.keys(nodes).filter(type => nodes[type].runs !== "never");
  return Object.fromEntries(cmds.map(cmd => [cmd.name, Object.fromEntries(runnable.map(type => [type, null]))]));
}

/** Run every case against every command. Returns the object that --json prints. */
export async function runAll({ cmds, filters = [], cases: dir, jobs = 4, keep = false, show = false, slow = false, coverage = false }, onResult = () => {}) {
  const cases = loadCases(dir).filter((c) => !filters.length || filters.some((f) => c.id.includes(f)));
  const examples = coverage ? coverageFor(cmds) : null;
  const root = await realpath(await mkdtemp(join(tmpdir(), "noodle-kit-")));
  // Filtered PATH directories live under this root and disappear with it.
  // Other runAll calls, including concurrent ones, need their own copies.
  const workspace = { root, keep, shadows: new Map() };
  const rows = cases.map((c) => ({ id: c.id, note: c.case?.note, results: {} }));
  try {
    const tasks = [], alone = [];
    for (const [i, entry] of cases.entries()) for (const cmd of cmds) {
      (entry.case?.serial ? alone : tasks).push(async () => {
        let r;
        try {
          const why = entry.problems.length ? null : await skipReason(entry.case, cmd, slow);
          if (entry.problems.length) r = { status: "fail", ms: 0, failures: entry.problems.map((p) => ({ at: "case file", expected: "a valid case", actual: p })) };
          else if (why) r = { status: "skip", ms: 0, reason: why, failures: [] };
          else r = await runCase(entry, cmd, workspace, examples?.[cmd.name]);
        } catch (e) { r = { status: "fail", ms: 0, failures: [{ at: "runner", expected: "the case can be run", actual: e.message }] }; }
        const { detail, ...plain } = r;
        rows[i].results[cmd.name] = show && detail ? { ...plain, detail: detail(show === "contract") } : plain;
        onResult(entry.id, cmd, rows[i].results[cmd.name]);
      });
    }
    await pool(tasks, jobs);
    await pool(alone, 1); // timing-sensitive cases get the computer to themselves
  } finally { if (!keep) await rm(root, { recursive: true, force: true, maxRetries: 3 }); }
  const summary = {};
  for (const cmd of cmds) {
    const s = summary[cmd.name] = { pass: 0, fail: 0, skip: 0 };
    for (const row of rows) s[row.results[cmd.name].status]++;
  }
  const complete = !examples || Object.values(examples).every(types => Object.values(types).every(Boolean));
  return { ok: complete && rows.length > 0 && Object.values(summary).every((s) => !s.fail), ...(coverage && { coverage: examples }), commands: cmds.map((c) => ({ name: c.name, cmd: c.text, lacks: [...c.lacks] })), summary, cases: rows };
}

function printText(result, cmds, show) {
  const line = (s) => console.log(s), several = cmds.length > 1;
  if (several) {
    const wide = Math.max(4, ...result.cases.map((c) => c.id.length)), cols = cmds.map((c) => Math.max(4, c.name.length));
    line(["case".padEnd(wide), ...cmds.map((c, i) => c.name.padEnd(cols[i]))].join("  "));
    for (const row of result.cases) line([row.id.padEnd(wide), ...cmds.map((c, i) => ({ pass: "ok", fail: "FAIL", skip: "skip" })[row.results[c.name].status].padEnd(cols[i]))].join("  "));
    line("");
  }
  for (const row of result.cases) for (const cmd of cmds) {
    const r = row.results[cmd.name], who = several ? `${row.id} [${cmd.name}]` : row.id;
    if (r.status === "pass" && !several) line(`ok    ${who} (${r.ms} ms)`);
    if (r.status === "skip") line(`skip  ${who}: ${r.reason}`);
    if (r.status === "fail") {
      line(`FAIL  ${who}${row.note ? ` - ${row.note}` : ""}`);
      for (const f of r.failures) line(`        ${f.at}\n          expected ${f.expected}\n          got      ${f.actual}${f.note ? `\n          note     ${f.note.replace(/\s*\n\s*/g, " | ")}` : ""}`);
    }
    if (show && r.detail) line(JSON.stringify(r.detail, null, 2).replace(/^/gm, "        "));
    if (r.dir) line(`        files: ${r.dir}`);
  }
  line("");
  for (const cmd of cmds) { const s = result.summary[cmd.name]; line(`${cmd.name}: ${s.pass} passed, ${s.fail} failed, ${s.skip} skipped`); }
  for (const [name, runs] of Object.entries(result.coverage ?? {})) {
    const types = Object.keys(runs), missing = types.filter(type => !runs[type]);
    line(`${name}: executed ${types.length - missing.length}/${types.length} node types` + (missing.length ? ` (missing: ${missing.join(", ")})` : ""));
  }
  if (!result.cases.length) line("no case matched");
}

async function main() {
  let o;
  try {
    o = parseArgs(process.argv.slice(2));
    if (!o.help && !o.list && !o.cmds.length) throw new Error("give at least one --cmd");
  } catch (e) { console.error(`${e.message}\n\n${HELP}`); process.exitCode = 2; return; }
  if (o.help) { console.log(HELP); return; }
  if (o.list) {
    const cases = loadCases(o.cases).filter((c) => !o.filters.length || o.filters.some((f) => c.id.includes(f)));
    if (o.json) console.log(JSON.stringify(cases.map((c) => ({ id: c.id, note: c.case?.note, requires: c.case?.requires, problems: c.problems })), null, 2));
    else for (const c of cases) console.log(`${c.id}${c.case?.note ? `  ${c.case.note}` : ""}${c.problems.length ? `  BAD CASE: ${c.problems.join("; ")}` : ""}`);
    process.exitCode = cases.some((c) => c.problems.length) ? 1 : 0;
    return;
  }
  const result = await runAll(o);
  if (o.json) console.log(JSON.stringify(result, null, 2)); else printText(result, o.cmds, o.show);
  process.exitCode = result.ok ? 0 : 1;
}

if (process.argv[1] && import.meta.url === pathToFileURL(await realpath(process.argv[1]).catch(() => process.argv[1])).href) await main();
