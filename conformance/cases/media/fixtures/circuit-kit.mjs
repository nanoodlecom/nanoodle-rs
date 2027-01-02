#!/usr/bin/env node
/**
 * A stand-in for the circuit kit, for the Circuit and Case steps: the same questions and answers without an engine. It
 * runs nothing of the code it gets. A comment in the code says how a check ends:
 *
 *   // leds: false D1 has no resistor        // voltages: null the range of U1 is not known        // no board
 *
 * It counts the parts of a board by their tags, and takes its size from them. A case says its own: // size: 90 90 30
 * With "// too much for the kit" it ends without an answer, as with KIT_MODE "crash".
 *
 * KIT_MODE: "offline" does not reach the parts search, "no-parts" ends when it is asked for parts, "old" speaks another version, "broken" cannot start a browser, "flat" has one that cannot draw a case, "crash" ends without an answer to a design,
 * "slow" never answers one. KIT_LOG: a file that gets a line for every job.
 */
import { appendFileSync } from "node:fs";
import { crc32, deflateRawSync, deflateSync } from "node:zlib";

const { KIT_MODE: mode, KIT_LOG: log } = process.env;
const chunk = (type, body) => { const b = Buffer.concat([Buffer.from(type), body]), out = Buffer.alloc(b.length + 8); out.writeUInt32BE(body.length); b.copy(out, 4); out.writeUInt32BE(crc32(b), b.length + 4); return out; };
/** A picture of one color, so that a test can tell them apart. */
function png(width, height, color) {
  const head = Buffer.alloc(13); head.writeUInt32BE(width); head.writeUInt32BE(height, 4); head.set([8, 2, 0, 0, 0], 8);
  const row = Buffer.concat([Buffer.from([0]), Buffer.alloc(width * 3, Buffer.from(color, "hex"))]);
  return "data:image/png;base64," + Buffer.concat([Buffer.from("\x89PNG\r\n\x1a\n", "latin1"), chunk("IHDR", head), chunk("IDAT", deflateSync(Buffer.concat(Array(height).fill(row)))), chunk("IEND", Buffer.alloc(0))]).toString("base64");
}
function glb(name) {
  const json = Buffer.from(JSON.stringify({ asset: { version: "2.0", generator: name } }).padEnd(64)), head = Buffer.alloc(20);
  head.write("glTF", "latin1"); head.writeUInt32LE(2, 4); head.writeUInt32LE(20 + json.length, 8); head.writeUInt32LE(json.length, 12); head.write("JSON", 16, "latin1");
  return "data:model/gltf-binary;base64," + Buffer.concat([head, json]).toString("base64");
}
/** An archive as the kit makes it: what to do with the files, its own report and the code, all of them packed. */
function zip(files) {
  const all = Object.entries(files).map(([name, text]) => { const body = Buffer.from(text), packed = deflateRawSync(body), head = Buffer.alloc(26); head.writeUInt16LE(20); head.writeUInt16LE(8, 4); head.writeUInt16LE(0x5c21, 8); head.writeUInt32LE(crc32(body), 10); head.writeUInt32LE(packed.length, 14); head.writeUInt32LE(body.length, 18); head.writeUInt16LE(name.length, 22); return { name: Buffer.from(name), head, packed }; });
  const parts = [], list = []; let at = 0;
  for (const { name, head, packed } of all) {
    const local = Buffer.concat([Buffer.from("PK\x03\x04", "latin1"), head, name, packed]), more = Buffer.alloc(14); more.writeUInt32LE(at, 10);
    list.push(Buffer.concat([Buffer.from("PK\x01\x02\x14\0", "latin1"), head, more, name])); parts.push(local); at += local.length;
  }
  const end = Buffer.alloc(22), size = list.reduce((sum, b) => sum + b.length, 0); end.write("PK\x05\x06", "latin1"); end.writeUInt16LE(all.length, 8); end.writeUInt16LE(all.length, 10); end.writeUInt32LE(size, 12); end.writeUInt32LE(at, 16);
  return "data:application/zip;base64," + Buffer.concat([...parts, ...list, end]).toString("base64");
}
const filesOf = (name, code, report) => zip({ "READ ME.txt": "What to do with these files: ü\n", "report.txt": report, [name]: code });

function judge(code, names) {
  const checks = Object.fromEntries(names.map((name) => [name, { ok: true, why: "fine" }]));
  for (const [, name, ok, why] of code.matchAll(/\/\/ (\w+): (false|null) ?(.*)/g)) checks[name] = { ok: JSON.parse(ok), why };
  return checks;
}
const reportOf = (checks) => Object.entries(checks).map(([name, { ok, why }]) => `${ok ? "ok" : ok === false ? "FAILED" : "NOT CHECKED"} ${name}: ${why}`).join("\n") + "\n";

/** How many parts of each kind are on the board: { LED: 12, resistor: 12 }. */
function countsOf(code) {
  const counts = {};
  for (const [, tag] of code.matchAll(/<([a-z]+) name=/g)) { const kind = { led: "LED", pushbutton: "button" }[tag] ?? tag; counts[kind] = (counts[kind] ?? 0) + 1; }
  return counts;
}

/** What stands in the circuit's text for a Case: a light on a wire called RING, behind its resistor, and a button. */
const PARTS = [{ ref: "D1", what: "LED", value: "red" }, { ref: "R1", what: "resistor", value: "330Ω" }, { ref: "SW1", what: "push button", value: "" }];
const NETS = [{ name: "V5", pins: ["D1.anode"] }, { name: "D1_cathode", pins: ["D1.cathode", "R1.1"] }, { name: "RING", pins: ["R1.2"] }, { name: "GND", pins: ["SW1.B1"] }];

const JOBS = {
  hello: () => ({}),
  parts: ({ queries }) => (mode === "offline" ? { text: "", note: "The parts search was not reached." }
    : { text: queries.map((query, i) => `${query}\n- C${9000 + i}, maker's name X${i}, package LGA-5, 1200 in stock, $0.50, footprint jlcpcb:C${9000 + i}, pins 1 VDD 2 GND\n`).join("") }),
  contract: ({ step, circuit }) => ({ text: step === "case" ? `CONTRACT OF A CASE, board ${JSON.parse(circuit).board.width} mm wide` : "CONTRACT OF A CIRCUIT" }),
  circuit({ code }) {
    const gone = /\/\/ no board/.test(code), checks = gone ? { compiles: { ok: false, why: "the code has no board" } } : judge(code, ["compiles", "leds", "voltages"]);
    const states = Object.values(checks).map(({ ok }) => ok), failed = states.includes(false);
    const [width, height] = /width="(\d+)mm" height="(\d+)mm"/.exec(code)?.slice(1).map(Number) ?? [20, 10], board = { width, height, thickness: 1.6, holes: [], components: PARTS.map(({ ref }, i) => ({ ref, x: [3, 6, -5][i], y: [4, 4, 0][i], rotation: 0, side: "top", w: 2, h: 1, tall: 1 })) };
    return { ok: states.every((ok) => ok === true), checks, ...(!gone && { counts: countsOf(code) }), report: reportOf(checks), outputs: gone ? {} : {
      board: png(40, 20, failed ? "aa2222" : "116644"), schematic: png(30, 20, "eeeeee"), model: glb("board"), ...(!failed && { files: filesOf("circuit.tsx", code, reportOf(checks)) }), parts: "1 x LED | D1 | 15 in stock | $0.0218 each\n", netlist: "NETS\nGND D1.cathode\n",
      circuit: JSON.stringify({ format: "nanoodle-circuit/1", status: failed ? "failed" : states.includes(null) ? "not fully checked" : "passed", failed: [], notChecked: [], code, board, parts: PARTS, nets: NETS }) } };
  },
  case({ code, circuit, mesh }) {
    const { status } = JSON.parse(circuit), checks = judge(code, ["runs", "walls"]);
    if (status !== "passed") checks.circuit = { ok: status === "failed" ? false : null, why: "the board inside is not finished" };
    const states = Object.values(checks).map(({ ok }) => ok);
    const size = /\/\/ size: (\d+) (\d+) (\d+)/.exec(code)?.slice(1).map(Number);
    return { ok: states.every((ok) => ok === true), checks, report: reportOf(checks), ...(size && { size }), outputs: { model: glb(mesh ? "case with its board" : "case with a block"), image: png(40, 30, "ddccaa"), ...(!states.includes(false) && { files: filesOf("case.js", code, reportOf(checks)) }) } };
  },
};

let text = "";
for await (const chunk of process.stdin.setEncoding("utf8")) { text += chunk; if (chunk.includes("\n")) break; }
const job = JSON.parse(text), design = ["circuit", "case"].includes(job.do);
if (log) appendFileSync(log, JSON.stringify({ do: job.do, code: job.code, queries: job.queries, pid: process.pid, env: Object.keys(process.env).filter((name) => /key|token|secret/i.test(name)) }) + "\n");
if (job.do === "parts" && mode === "no-parts") { console.error("no such job"); process.exit(3); }
if (design && (mode === "crash" || /\/\/ too much for the kit/.test(job.code))) { console.error("out of memory"); process.exit(3); }
if (design && mode === "slow") { setInterval(() => {}, 1000); await new Promise(() => {}); }
const answer = mode === "flat" && job.do === "hello" && job.step === "case" ? { error: { code: "missing-tool", message: "this Chromium cannot draw in 3D" } } : mode === "broken" ? { error: { code: "missing-tool", message: "Chromium could not start its sandbox on this computer" } } : JOBS[job.do](job);
process.stdout.write(JSON.stringify({ api: mode === "old" ? 0 : 1, version: "0.0.0", ...answer }) + "\n", () => process.exit(answer.error ? 1 : 0));
