// Checks the runner itself: a good executor passes, and each kind of mistake is caught.
// The executors here are tiny fakes, so this needs no nanoodle build and no network.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";
import { EXT, h264Encoder, makeMp4, makePng, makeWav, mediaInfo, pixelReader, sampleReader, sniff } from "./lib/media.mjs";
import { checkMatcher, inRange, match } from "./lib/match.mjs";
import { violations } from "./lib/schema.mjs";
import { checkCase, loadCases, parseCommand, runAll, splitCommand, unroll } from "./run.mjs";

const HERE = fileURLToPath(new URL(".", import.meta.url));
const dir = realpathSync(mkdtempSync(join(tmpdir(), "conformance-test-")));
after(() => rmSync(dir, { recursive: true, force: true }));

test("closed report fields, references and extra schema rules cannot be silently ignored", () => {
  const rule = { properties: { key: true, list: { items: false } }, additionalProperties: false };
  assert.deepEqual(violations({ key: "ok", list: [] }, rule), []);
  assert.deepEqual(violations({ other: 1, list: ["x"] }, rule), ["report.other: not allowed", "report.list[0]: not allowed"]);
  assert.throws(() => violations({}, { $ref: "#/$defs/missing" }), /unknown report schema reference/);
  assert.throws(() => violations({}, { futureKeyword: false }), /futureKeyword/);
});

// Sends one chat request and one download, then prints a correct report. The mode breaks one thing.
const FAKE = join(dir, "fake.mjs");
writeFileSync(FAKE, `
import { spawn, spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
const [mode, cmd, graph, ...rest] = process.argv.slice(2);
const flag = (n) => rest[rest.indexOf(n) + 1];
const base = flag("--base-url"), key = flag("--api-key"), out = flag("--out");
const auth = { authorization: "Bearer " + key, "content-type": "application/json" };
const post = (body) => fetch(base + "/chat", { method: "POST", headers: auth, body: typeof body === "string" ? body : JSON.stringify(body) }).then((r) => r.json());
if (mode === "env") { console.error(JSON.stringify(process.env)); }
if (mode === "--version") { console.log("tool 1.2.3"); process.exit(0); }
if (mode === "silent") process.exit(0);
if (mode === "stray") spawn("sleep", ["300"], { stdio: "ignore", detached: true }).unref();
if (mode === "stray-below") spawn("sleep", ["300"], { stdio: "ignore", detached: true, env: { ...process.env, TMPDIR: process.env.TMPDIR + "/its-own" } }).unref();
if (mode === "litter") writeFileSync(process.env.TMPDIR + "/left.txt", "x");
if (mode === "helper") console.error("helper says " + spawnSync("helper", ["a"], { encoding: "utf8" }).stdout + JSON.parse(readFileSync(graph)).nodes.length);
if (mode === "raw") console.error("raw answer: " + await (await fetch(base + "/raw")).text());
if (mode === "closed") await fetch(flag("--input").slice(2)).catch((e) => console.error(e.cause.code));
if (mode === "newsockets") for (let i = 0; i < 3; i++) await fetch(base + "/chat", { method: "POST", headers: { ...auth, connection: "close" }, body: '{"model":"m","n":1}' }).then((r) => r.text());
if (mode === "chats") {
  const said = [];
  for (let i = 0; i < 5; i++) {
    const r = await fetch(base + "/chat", { method: "POST", headers: auth, body: JSON.stringify({ model: "m", stream: true }) });
    said.push(r.ok ? r.headers.get("content-type") + " " + await r.text() : String(r.status));
  }
  console.error(JSON.stringify(said));
}
if (mode === "hang") await new Promise((r) => setTimeout(r, 60000));
// Node lets go of its signals as it ends, so a last one that comes then would kill it.
let signals = { wait: 1, "wait-twice": 2 }[mode];
const waits = !!signals;
if (waits) await new Promise((r) => { const t = setTimeout(r, 20000); process.on("SIGINT", () => { if (--signals === 0) { clearTimeout(t); r(); } }); post({ model: "m", n: 1 }); });
const reply = waits ? { text: "hi", file: null } : await post(mode === "changing" ? { model: "m", n: 1, run: out.endsWith("again") } : mode === "float" ? '{"model":"m","n":1.0}' : { model: mode === "body" ? "wrong" : "m", n: 1, ...(mode === "extrakey" ? { more: true } : {}) });
if (mode === "extra") await post({ model: "m", n: 1 });
if (mode === "unrouted") await fetch(base + "/surprise");
if (mode === "hosts") for (const host of ["a.example", "b.example"]) await fetch("http://" + host + "/x?y=1", { headers: { "x-note": key } }).then(async (r) => console.error(r.ok ? await r.text() : "refused"), () => console.error("refused"));
if (mode === "outside") await fetch("https://provider.invalid/v1").catch(() => {});
if (mode === "parallel") await Promise.all([1, 2, 3].map(() => post({ model: "m", n: 1 })));
let file = null;
if (reply.file) {
  const bytes = Buffer.from(await (await fetch(reply.file, { headers: mode === "leak" ? auth : mode === "leakurl" ? { "x-note": key } : {} })).arrayBuffer());
  mkdirSync(out, { recursive: true });
  file = out + "/pic.png"; writeFileSync(file, bytes);
}
const report = { contract: 1, outputs: { Text: reply.text, Pic: file }, costUsd: 0.01, costExact: true, remainingBalance: null, errors: [], gated: [], promptTrims: [], payments: [],
  warnings: [], runError: null, nodes: { a: { status: mode === "status" ? "skipped" : "done", ms: 1, costUsd: 0.01, error: null, runId: null } } };
if (mode === "cost") report.costUsd = 0.02;
if (mode === "shape") delete report.costExact;
if (mode === "schema") report.extraOutputs = { a: { media: { file: 42 } } };
if (mode === "error") { report.errors.push({ nodeId: "a", name: "A", code: "http", message: "boom" }); report.runError = { code: "http", message: "boom" }; process.exitCode = 1; }
if (waits) { report.runError = { code: "cancelled", message: "stopped" }; process.exitCode = 130; }
if (mode === "exit") process.exitCode = 1;
if (mode === "tired" && out.endsWith("again")) process.exitCode = 1;
if (mode === "lostcost") report.nodes.a.costUsd = null;
if (mode === "reason") { report.nodes.a.status = "skipped"; report.nodes.a.skipReason = "gated"; }
if (mode === "warning") report.warnings.push({ code: "input-dropped", message: "left out", nodeId: "a" });
if (mode === "textwarning") report.warnings.push("left out");
const failed = (code, ...errors) => { report.errors = errors.map((c, i) => ({ nodeId: "ab"[i], name: null, code: c, message: "node " + "ab"[i] + " failed" })); report.runError = { code, message: "node a failed" }; process.exitCode = 1;
  report.nodes = Object.fromEntries(errors.map((c, i) => ["ab"[i], { ...report.nodes.a, status: "error", costUsd: i ? null : 0.01 }])); };
if (mode === "cause") failed("auth", "auth", "http");
if (mode === "wrongcause") failed("http", "auth", "http");
if (mode === "upstream") failed("upstream-failed", "http", "upstream-failed");
if (mode === "oldcode") failed("EISDIR", "EISDIR");
if (mode === "refuse" || mode === "refusename") { failed("no-model", "no-model"); report.nodes = {}; report.costUsd = 0; if (mode === "refusename") report.runError.message = "no model"; }
if (mode === "unfetched") report.unfetched = [];
if (mode === "lostlink" || mode === "printlink") report.warnings.push({ code: "download", message: mode === "printlink" ? "lost /f?sig=1" : "lost /f", url: base + "/f?sig=1" });
if (mode === "chatty") { let bad = 0; process.stderr.on("error", () => bad++); process.stdout.on("error", () => {}); console.error("one"); await new Promise((r) => setTimeout(r, 100)); console.error("two"); await new Promise((r) => setTimeout(r, 100)); }
if (mode === "submit-limit") console.error("limit " + flag("--submit-timeout-ms"));
if (mode === "losterror") { report.nodes.b = { ...report.nodes.a, status: "error", costUsd: 0 }; }
if (mode === "printkey") console.error("using " + key);
if (mode === "log") console.log("starting");
console.log(mode === "text" ? "all good" : JSON.stringify(report, null, 2));
if (mode === "twice") console.log("{}");
`);

const GOOD = {
  graph: { nodes: [{ id: "a", type: "llm" }], links: [] },
  assets: { pic: { png: [4, 3, "#00ff00"] } },
  routes: [
    { method: "POST", path: "^/chat$", json: { text: "hi", file: "{{other}}/pic.png" } },
    { origin: "other", path: "^/pic.png$", asset: "pic" },
  ],
  expect: {
    statuses: { a: "done" },
    outputs: { Text: "hi", Pic: { $media: "image/png", width: 4, height: 3, pixels: [[0, 0, "#00ff00ff"]] } },
    files: [{ $media: "image/png" }],
    costUsd: 0.01, costExact: true, errors: [], runError: null, warnings: 0,
    requests: [{ method: "POST", path: "/chat", auth: true, bodyExact: { model: "m", n: 1 } }, { origin: "other", method: "GET", path: "/pic.png" }],
  },
};

let made = 0;
/** Run one case with a fake in the given mode and return its result. */
async function go(mode, change = {}, options = {}, show = false) {
  const cases = join(dir, `cases-${made++}`);
  mkdirSync(cases);
  const { expect, ...rest } = change;
  writeFileSync(join(cases, "one.json"), JSON.stringify({ ...GOOD, ...rest, expect: { ...GOOD.expect, ...expect } }));
  // Node 22 warns on stderr that its support for proxies is new.
  const cmd = { ...parseCommand(`"${process.execPath}" --no-warnings "${FAKE}" ${mode}`), name: "fake", ...options };
  const result = await runAll({ cmds: [cmd], cases, jobs: 1, show });
  return { ...result.cases[0].results.fake, ok: result.ok };
}
const places = (r) => r.failures.map((f) => f.at);

test("a correct executor passes", async () => {
  const r = await go("good");
  assert.deepEqual(r.failures, []);
  assert.equal(r.status, "pass");
  assert.equal(r.ok, true);
});

test("contract traces preserve long outputs and header semantics without credentials", async () => {
  const text = "a".repeat(1024) + "finish";
  const fixture = { routes: [{ ...GOOD.routes[0], json: { ...GOOD.routes[0].json, text } }, GOOD.routes[1]],
    expect: { outputs: { ...GOOD.expect.outputs, Text: text } }, apiKey: "test-key-only" };
  const { ok, detail } = await go("good", fixture, {}, "contract");
  assert.equal(ok, true);
  assert.equal(detail.report.outputs.Text, text);
  assert.deepEqual(detail.requests[0].headers, { "content-type": "application/json", authorization: "Bearer" });
  assert.deepEqual(detail.requests[1].headers, {});
  assert.ok(!JSON.stringify(detail).includes(fixture.apiKey));
  const shown = await go("good", fixture, {}, true);
  assert.ok(shown.detail.report.outputs.Text.length < text.length);
  assert.ok(!("headers" in shown.detail.requests[0]));
});

for (const [mode, where] of [
  ["schema", "report schema"],
  ["status", "nodes.a.status"], ["cost", "costUsd"], ["body", "requests[0].body.model"], ["extrakey", "requests[0].body.more"],
  ["extra", "requests"], ["unrouted", "requests"], ["outside", "requests outside the mock"], ["leak", "credentials"], ["leakurl", "credentials"],
  ["printkey", "credentials"], ["text", "stdout"], ["log", "stdout"], ["twice", "stdout"], ["shape", "report.costExact"],
  ["error", "errors"], ["exit", "exit"], ["float", "numbers"], ["lostcost", "costUsd"], ["losterror", "errors"], ["silent", "stdout"],
]) {
  test(`caught: ${mode}`, async () => {
    const r = await go(mode);
    assert.equal(r.status, "fail");
    assert.equal(r.ok, false);
    assert.ok(places(r).includes(where), `expected a failure at ${where}, got ${JSON.stringify(r.failures, null, 1)}`);
  });
}

test("caught: a hanging command is killed", async () => {
  const r = await go("hang", { killAfterMs: 700 });
  assert.equal(r.status, "fail");
  assert.ok(places(r).includes("time"));
  assert.ok(r.ms < 10_000);
});

test("caught: a missing request, a forbidden request and a wrong order", async () => {
  const two = [GOOD.expect.requests[1], GOOD.expect.requests[0]];
  assert.equal((await go("good", { expect: { requests: two } })).status, "pass", "order does not matter by default");
  assert.equal((await go("good", { expect: { requests: two, ordered: true } })).status, "fail");
  assert.equal((await go("good", { expect: { requests: [...two, { path: "/more" }] } })).status, "fail");
  assert.deepEqual(places(await go("good", { expect: { forbidden: [{ path: "/chat" }] } })), ["forbidden"]);
  assert.equal((await go("extra", { expect: { requests: [{ ...two[1], times: { min: 1, max: 2 } }, two[0]] } })).status, "pass");
});

test("request counts and repetition bounds must be nonnegative safe integers", async () => {
  for (const value of [-1, 0.5, Number.MAX_SAFE_INTEGER + 1, "2", null]) {
    assert.ok(checkCase({ ...GOOD, routes: [{ path: "/a", times: value }] })[0]?.startsWith("routes[0].times:"));
    for (const count of [value, { min: value }, { max: value }]) for (const run of ["expect", "then"]) {
      for (const key of ["requestCount", "connections", "maxInFlight"]) {
        assert.ok(checkCase({ ...GOOD, [run]: { [key]: count } })[0]?.startsWith(run + "." + key + ":"));
      }
      assert.ok(checkCase({ ...GOOD, [run]: { requests: [{ times: count }] } })[0]?.startsWith(run + ".requests[0].times:"));
    }
  }
  assert.deepEqual(checkCase({ ...GOOD, expect: { elapsedMs: { min: 1.5 }, connections: 0, requestCount: { max: 2 } } }), []);
  assert.ok(checkCase({ ...GOOD, expect: { forbidden: [{ times: 1 }] } })[0]?.startsWith("expect.forbidden[0].times:"));
  assert.ok(checkCase({ ...GOOD, routes: [{ path: "x", turns: [{ times: 2 }] }] })[0]?.startsWith("routes[0].turns[0].times:"));
  const requests = [...GOOD.expect.requests, { path: "/missing", times: 0.5 }];
  assert.deepEqual(places(await go("good", { expect: { requests } })), ["case file"]);
});

test("unordered repetitions honor open bounds and a huge minimum reports a missing request", async () => {
  const [chat, picture] = GOOD.expect.requests;
  const run = (times, ordered = false) => go("extra", { expect: { requests: [{ ...chat, times }, picture], ordered } });
  assert.equal((await run({ min: 1 })).status, "pass");
  assert.equal((await run({ max: Number.MAX_SAFE_INTEGER })).status, "pass");
  assert.equal((await run(2, true)).status, "pass");
  assert.equal((await run({ max: 1 })).status, "fail");
  assert.deepEqual(places(await run({ min: 2 }, true)), ["case file"]);
  for (const count of [Number.MAX_SAFE_INTEGER, { min: Number.MAX_SAFE_INTEGER }]) {
    const result = await run(count);
    assert.equal(result.status, "fail");
    assert.ok(places(result).includes("requests[0]"));
  }
});

test("requests in flight are counted", async () => {
  const slow = [{ ...GOOD.routes[0], delayMs: 150 }, GOOD.routes[1]], expect = { requests: undefined, requestCount: 5 };
  assert.equal((await go("parallel", { routes: slow, expect: { ...expect, maxInFlight: 3 } })).status, "pass");
  assert.deepEqual(places(await go("parallel", { routes: slow, expect: { ...expect, maxInFlight: { max: 2 } } })), ["maxInFlight"]);
});

test("an answer can wait for other requests, whatever the speed", async () => {
  const held = [{ ...GOOD.routes[0], holdFor: 5 }, GOOD.routes[1]], expect = { requests: undefined, requestCount: 5 };
  // One request comes first and would wait for ever, so only the three sent together are held.
  held.unshift({ ...GOOD.routes[0], times: 1 });
  const r = await go("parallel", { routes: [held[0], { ...held[1], holdFor: 4 }, held[2]], expect: { ...expect, requestCount: 5, maxInFlight: 3 } });
  assert.deepEqual(r.failures, []);
});

test("a chat model answers differently from turn to turn, whole or in pieces", async () => {
  writeFileSync(join(dir, "page.html"), "<p>one</p>");
  const turns = [{ ...GOOD.routes[0], turns: ["```html\n{{text:page}}\n```", { say: "abcdef", reasoning: "hm", stream: 4, cost: 0.03 }, { events: [{ error: { message: "busy" } }, "[DONE]"] }, { status: 500, json: { error: 1 } }] }, ...GOOD.routes];
  const assets = { ...GOOD.assets, page: { fixture: "../page.html", swap: { one: "two" } } }, expect = { requests: undefined, stderr: { $any: true } };
  assert.deepEqual((await go("chats", { routes: turns, assets, expect: { ...expect, stderr: { $json: [
    "application/json {\"choices\":[{\"message\":{\"content\":\"```html\\n<p>two</p>\\n```\"}}],\"cost\":0.01}",
    { $re: "^text/event-stream data: .*\"reasoning\":\"hm\".*\\n\\ndata: .*\"abcd\".*\\n\\ndata: .*\"ef\"[\\s\\S]*\"cost\":0\\.03[\\s\\S]*data: \\[DONE\\]\\n\\n$" },
    "text/event-stream data: {\"error\":{\"message\":\"busy\"}}\n\ndata: [DONE]\n\n", "500", { $re: "\"text\":\"hi\"" }] } } })).failures, []);
  assert.ok(places(await go("chats", { routes: [turns[0], GOOD.routes[1]], assets, expect })).includes("requests"), "one request more than there are turns has no route");
  assert.match(checkCase({ ...GOOD, routes: [{ path: "x", turns: [{ sya: "a" }] }] })[0], /unknown key "sya"/);
  const wrong = await go("good", { assets: { ...assets, page: { fixture: "../page.html", swap: { three: "four" } } } });
  assert.match(wrong.failures[0].actual, /does not hold three/);
});

test("a route can look at the request as a matcher", async () => {
  const routes = [{ ...GOOD.routes[0], body: { model: { $not: "m" } }, status: 500 }, { ...GOOD.routes[0], body: { model: "m" } }, GOOD.routes[1]];
  assert.equal((await go("good", { routes })).status, "pass");
  assert.match(checkCase({ ...GOOD, routes: [{ path: "x", body: { $bad: 1 } }] })[0], /unknown matcher key/);
});

test("a null answer is sent as null", async () => {
  const r = await go("raw", { routes: [{ path: "raw", json: null }, ...GOOD.routes], expect: { requests: undefined, stderr: { $contains: "raw answer: null" } } });
  assert.deepEqual(r.failures, []);
});

test("connections are counted", async () => {
  const expect = { requests: undefined };
  assert.equal((await go("good", { expect: { ...expect, connections: 1 } })).status, "pass");
  assert.deepEqual(places(await go("newsockets", { expect: { ...expect, connections: { max: 2 } } })), ["connections"]);
});

test("{{closed}} refuses connections", async () => {
  const r = await go("closed", { inputs: { u: "{{closed}}/x" }, expect: { stderr: { $contains: "ECONNREFUSED" } } });
  assert.deepEqual(r.failures, []);
});

test("stand-in programs come first on PATH, and lists can be generated", { skip: process.platform === "win32" }, async () => {
  const graph = { nodes: [{ id: "a", type: "llm" }, { $repeat: [2, 4], id: "n{{n}}" }], links: [] };
  const r = await go("helper", { graph, programs: { helper: "#!/bin/sh\nprintf 'hello %s %s ' \"$1\" \"{{real:sh}}\"\n" }, expect: { stderr: { $re: "helper says hello a /\\S*sh 4" } } });
  assert.deepEqual(r.failures, []);
  assert.deepEqual(unroll([{ $repeat: [2, 3], id: "n{{n}}", from: "n{{n-1}}" }]), [{ id: "n2", from: "n1" }, { id: "n3", from: "n2" }]);
});

test("caught: programs and temporary files left behind", { skip: process.platform !== "linux" }, async () => {
  assert.deepEqual((await go("good", { expect: { clean: true } })).failures, []);
  assert.deepEqual(places(await go("stray", { expect: { clean: true } })), ["clean"]);
  assert.deepEqual(places(await go("stray-below", { expect: { clean: true } })), ["clean"]);
  assert.deepEqual(places(await go("litter", { expect: { clean: true } })), ["clean"]);
});

test("a second run has to send the same bytes and end the same way", async () => {
  assert.deepEqual((await go("good", { again: true })).failures, []);
  const expect = { requests: [{ method: "POST" }, { origin: "other" }] };
  assert.deepEqual((await go("changing", { expect })).failures, []);
  assert.deepEqual(places(await go("changing", { again: true, expect })), ["again.requests"]);
  assert.deepEqual(places(await go("tired", { again: true })), ["again.exit"]);
});

test("a second run in the same folder has expectations of its own", async () => {
  const then = { requests: [{ method: "POST" }, { origin: "other" }] };
  assert.deepEqual((await go("good", { then })).failures, []);
  assert.deepEqual(places(await go("good", { then: { ...then, exit: 1 } })), ["then.exit"]);
  assert.deepEqual(places(await go("good", { then: { requestCount: 1 } })), ["then.requestCount"]);
  assert.deepEqual(checkCase({ ...GOOD, then: { request: [] } }), ['then: unknown key "request"']);
});

test("text on stdout", async () => {
  const text = (stdoutText) => go("--version", { argv: [], expect: { ...Object.fromEntries(Object.keys(GOOD.expect).map((k) => [k, undefined])), stdoutText } });
  assert.deepEqual((await text({ $re: "1\\.2\\.3" })).failures, []);
  assert.deepEqual(places(await text({ $contains: "9.9" })), ["stdoutText"]);
});

test("a check of the report fails when there is no report", async () => {
  const r = await go("silent", { expect: { stdout: "any", requests: [], files: [] } });
  assert.deepEqual(places(r), ["stdout"]);
});

const FAILS = { exit: 1, statuses: undefined, outputs: undefined, files: undefined, errors: undefined, runError: undefined };
test("the run error has the code of the first cause", async () => {
  assert.deepEqual((await go("cause", { expect: FAILS })).failures, []);
  for (const mode of ["wrongcause", "upstream"]) assert.deepEqual(places(await go(mode, { expect: FAILS })), ["runError.code"], mode);
  assert.ok(places(await go("oldcode", { expect: FAILS })).includes("runError.code"));
});

test("a refused run started nothing and names the step", async () => {
  // The fake always sends a request, so that is the only complaint about a good refusal.
  const refused = (mode, who) => go(mode, { expect: { ...FAILS, costUsd: undefined, requests: undefined, runError: "no-model", refused: who } }).then(places);
  assert.deepEqual([...new Set(await refused("refuse", "a"))], ["requests"]);
  assert.deepEqual([...new Set(await refused("refuse", true))], ["requests"]);
  assert.ok((await refused("refuse", "b")).includes("errors[0].nodeId"));
  assert.ok((await refused("refusename", "a")).includes("runError.message"));
  assert.ok((await refused("cause", true)).includes("nodes"));
  assert.match(checkCase({ ...GOOD, expect: { refused: true } })[0], /give exit and runError/);
});

test("warnings and skip reasons have the agreed form", async () => {
  assert.deepEqual((await go("warning", { expect: { warnings: ["input-dropped"] } })).failures, []);
  assert.ok(places(await go("textwarning", { expect: { warnings: undefined } })).includes("warnings[0]"));
  assert.deepEqual((await go("reason", { expect: { statuses: { a: "skipped" } } })).failures, []);
  assert.deepEqual(places(await go("status", { expect: { statuses: { a: "skipped" } } })), ["nodes.a.skipReason"]);
});

test("a failed inspect has empty lists and a reason", async () => {
  const lists = { inputs: [], outputs: [], settings: [], nodes: [], warnings: [] };
  const inspect = async (report) => {
    const file = join(dir, "inspect.mjs");
    writeFileSync(file, `console.log(${JSON.stringify(JSON.stringify({ contract: 1, ...report }))}); process.exitCode = 1;`);
    const cases = join(dir, `cases-${made++}`);
    mkdirSync(cases);
    writeFileSync(join(cases, "one.json"), JSON.stringify({ command: "inspect", graphText: "{", expect: { exit: 1 } }));
    const r = await runAll({ cmds: [{ ...parseCommand(`"${process.execPath}" "${file}"`), name: "fake" }], cases });
    return places(r.cases[0].results.fake);
  };
  const runError = { code: "invalid-json", message: "not JSON" };
  assert.deepEqual(await inspect({ ...lists, runError }), []);
  assert.deepEqual(await inspect(lists), ["runError"]);
  assert.deepEqual(await inspect({ ...lists, nodes: [{ id: "a", type: "text", name: null }], runError }), ["nodes"]);
  assert.ok((await inspect({ ...lists, nodes: [{}], runError })).includes("report schema"));
  assert.ok((await inspect({ runError })).includes("report.inputs"));
});

test("the submit limit is passed on", async () => {
  const r = await go("submit-limit", { submitTimeoutMs: 1234, expect: { stderr: { $contains: "limit 1234" } } });
  assert.deepEqual(r.failures, []);
});

test("an interrupted run still has to report", { skip: process.platform === "win32" }, async () => {
  const r = await go("wait", { interrupt: { requests: 1 }, expect: { exit: 130, runError: "cancelled", outputs: {}, files: [], requests: [{ path: "/chat" }] } });
  assert.deepEqual(r.failures, []);
});

const ONLY_REPORT = { requests: undefined, files: undefined };
const posix = { skip: process.platform === "win32" };

test("repeated runs hide a tool without losing the interpreter beside it", posix, async () => {
  const bin = join(dir, "neighbors"), previous = process.env.PATH;
  mkdirSync(bin);
  symlinkSync(process.execPath, join(bin, "node"));
  symlinkSync(process.execPath, join(bin, "ffmpeg"));
  const argv = ["/bin/sh", "-c", 'command -v ffmpeg >/dev/null && exit 2; exec node --no-warnings "$@"', "cli", FAKE, "good"];
  try {
    process.env.PATH = bin;
    for (let i = 0; i < 2; i++) {
      const result = await go("good", { hide: ["ffmpeg"] }, { argv });
      assert.deepEqual(result.failures, []);
    }
  } finally {
    if (previous === undefined) delete process.env.PATH;
    else process.env.PATH = previous;
  }
});

test("several signals can be sent, and a command that quits need not report", posix, async () => {
  const twice = await go("wait-twice", { interrupt: [{ requests: 1 }, { delayMs: 50 }], expect: { exit: 130, stdout: "optional", statuses: {}, outputs: { Text: "hi" }, runError: "cancelled", files: [], requests: [{ body: { model: "m" } }] } });
  assert.deepEqual(twice.failures, []);
  const silent = await go("silent", { expect: { ...ONLY_REPORT, stdout: "optional" } });
  assert.deepEqual(silent.failures, []);
});

test("a command can be started with hangups ignored", posix, async () => {
  // A shell keeps what it inherits. This one hangs up on itself before it starts the fake.
  const script = join(dir, "hangup.sh");
  writeFileSync(script, `kill -HUP $$\nexec "${process.execPath}" "${FAKE}" "$@"\n`);
  const argv = ["/bin/sh", script, "good"];
  assert.deepEqual((await go("good", { ignoreHangup: true }, { argv })).failures, []);
  assert.equal((await go("good", {}, { argv })).failures[0].at, "exit");
});

test("a stream can be closed or full", posix, async () => {
  assert.deepEqual((await go("chatty", { stdio: { stderr: "closed" } })).failures, []);
  assert.deepEqual((await go("chatty", { stdio: { stdout: "closed" }, expect: { exit: "any", stdout: "any", statuses: undefined, outputs: undefined, costUsd: undefined, costExact: undefined, errors: undefined, runError: undefined, warnings: undefined } })).failures, []);
  const full = await go("chatty", { stdio: { stderr: "full" } });
  assert.ok(full.status === "pass" || full.reason, JSON.stringify(full.failures));
});

test("a body can trickle in", async () => {
  const r = await go("raw", { routes: [{ path: "^/raw$", text: "abcdef", drip: 50, record: false }, ...GOOD.routes], expect: { stderr: { $contains: "raw answer: abcdef" }, elapsedMs: { min: 300 } } });
  assert.deepEqual(r.failures, []);
});

test("a lost link is kept in url only", async () => {
  assert.deepEqual((await go("lostlink", { expect: { warnings: ["download"] } })).failures, []);
  assert.deepEqual(places(await go("printlink", { expect: { warnings: ["download"] } })), ["lost link"]);
  assert.deepEqual(places(await go("unfetched")), ["unfetched"]);
});

test("a host on the internet can be played", async () => {
  const routes = [...GOOD.routes, { origin: "a.example", path: "^/x\\?y=1$", text: "played" }];
  const r = await go("hosts", { routes, expect: { requests: [...GOOD.expect.requests, { origin: "a.example", path: "/x?y=1" }], outside: ["b.example"], stderr: { $re: "played\nrefused" } } });
  assert.deepEqual(places(r), ["credentials"], JSON.stringify(r.failures)); // a key is as wrong there as at {{other}}
});

test("the environment is clean", async () => {
  process.env.NANOGPT_API_KEY = "real-key-from-the-shell";
  try {
    const r = await go("env", { env: { EXTRA: "yes" }, expect: { stderr: { $contains: '"EXTRA":"yes"', $not: { $re: "NANOGPT_|real-key" } } } });
    assert.deepEqual(r.failures, []);
  } finally { delete process.env.NANOGPT_API_KEY; }
});

test("skips give a reason", async () => {
  const r = await go("good", { requires: ["x402"] }, { lacks: new Set(["x402"]) });
  assert.equal(r.status, "skip");
  assert.match(r.reason, /x402/);
  assert.equal((await go("good", { requires: ["x402"] })).status, "pass");
  assert.match((await go("good", { slow: true })).reason, /--slow/);
});

test("a mistake in a case file is an error, not a pass", async () => {
  const wrong = (c) => checkCase({ ...GOOD, ...c });
  assert.deepEqual(checkCase(GOOD), []);
  assert.deepEqual(wrong({ longTemp: "yes" }), ["longTemp: expected a boolean"]);
  assert.match(wrong({ expcet: {} })[0], /unknown key "expcet"/);
  assert.match(wrong({ expect: { status: {} } })[0], /unknown key "status"/);
  assert.match(wrong({ routes: [{ path: "x", delay: 5 }] })[0], /unknown key "delay"/);
  assert.match(wrong({ routes: [{ path: "(" }] })[0], /routes\[0\]\.path/);
  assert.match(wrong({ expect: { outputs: { a: { $regex: "x" } } } })[0], /unknown matcher key/);
  assert.match(wrong({ inputs: { a: "{{data:nope}}" } })[0], /no asset "nope"/);
  assert.match(wrong({ stdio: { stderr: "gone" } })[0], /closed/);
  assert.match(wrong({ stdio: { stdout: "closed" } })[0], /must be "any"/);
  assert.match(wrong({ interrupt: [{ signal: "SIGINT" }, { singal: "x" }] })[0], /unknown key "singal"/);
  assert.equal((await go("good", { typo: 1 })).status, "fail");
});

test("bad cost assertions fail before the executor starts, including on a second run", async () => {
  const nested = { $near: 0.03, $tol: 1e-8 };
  assert.notDeepEqual(await match(99, { $near: nested, $tol: 1e-9 }, "costUsd"), []);
  for (const run of ["expect", "then"]) {
    const bad = await go("good", { [run]: { costUsd: nested } });
    assert.equal(bad.status, "fail");
    assert.equal(bad.ms, 0);
    assert.deepEqual(places(bad), ["case file"]);
    assert.ok(bad.failures[0].actual.startsWith(run + ".costUsd:"));
    for (const field of ["costUsd", "costTolerance"]) for (const value of [null, false, "0.03", -1, Infinity, {}]) {
      const errors = checkCase({ ...GOOD, [run]: { costUsd: 0, [field]: value } });
      assert.ok(errors[0]?.startsWith(run + "." + field + ":"), JSON.stringify(errors));
    }
  }
  assert.deepEqual(checkCase({ ...GOOD, expect: { costUsd: 0, costTolerance: 0, nodes: { a: { costUsd: nested } } } }), []);
  assert.ok(checkCase({ ...GOOD, expect: { costTolerance: 1 } })[0]?.startsWith("expect.costTolerance:"));
  assert.deepEqual(places(await go("good", { expect: { costUsd: 0.02 } })), ["costUsd"]);
});

test("numeric rules reject typos and invalid bounds without losing one-sided ranges", async () => {
  for (const range of [{}, { $max: 8 }, { min: 1, mx: 2 }, { min: "0" }, { max: null }, { min: 2, max: 1 }, { max: Infinity }]) {
    assert.equal(inRange(5, range), false);
    assert.ok(checkMatcher({ $len: range }, "list")[0]?.startsWith("list.$len:"));
    for (const key of ["elapsedMs", "requestCount", "maxInFlight", "connections"]) {
      assert.ok(checkCase({ ...GOOD, expect: { [key]: range } })[0]?.startsWith("expect." + key + ":"));
    }
  }
  for (const rule of [{ $min: "0" }, { $max: null }, { $near: "1" }, { $near: 1, $tol: null }, { $tol: 2 },
    { $near: 0, $tol: "2" }, { $near: 1, $tol: -1 }, { $near: 1, $tol: Infinity }, { $len: {} }]) {
    assert.ok(checkMatcher(rule, "x").length);
    assert.ok((await match(1, rule, "x")).length);
  }
  for (const [field, media] of [["tol", { tol: null }], ["samples[0][3]", { samples: [[0, 0, 0, "2"]] }],
    ["pixels[0][3]", { pixels: [[0, 0, "#000000ff", -1]] }], ["qr.flaws", { qr: { flaws: {} } }]]) {
    const bad = checkMatcher({ $media: "*", ...media }, "file");
    assert.ok(bad[0]?.startsWith("file." + field + ":"));
  }
  assert.ok(checkCase({ ...GOOD, then: { requests: [{ times: {} }] } })[0]?.startsWith("then.requests[0].times:"));
  assert.deepEqual(await match(1, { $min: 0, $max: 1 }, "x"), []);
  assert.deepEqual(await match(1, { $near: 1, $tol: 0 }, "x"), []);
  assert.ok(inRange(9, { min: 8 }));
  assert.ok(inRange(-1, { max: 0 }));
  assert.equal(inRange(0, { max: -1 }), false);
  assert.equal(inRange(0, { min: 1 }), false);
});

test("picture lookup and soundtrack fixtures enforce the intended time windows", () => {
  const get = (file, name) => JSON.parse(readFileSync(join(HERE, "cases", file + ".json"))).find(c => c.name === name).expect;
  const slow = get("provider/picture-shape", "slow-link").elapsedMs;
  const stop = get("provider/picture-shape", "stop-while-looking").elapsedMs;
  const lag = get("media/soundtrack-keep-sound", "pictures-start-late").outputs.Out.lag;
  assert.ok(inRange(9500, slow) && inRange(25000, slow) && !inRange(9499, slow) && !inRange(25001, slow));
  assert.ok(inRange(8000, stop) && !inRange(8001, stop));
  assert.ok(inRange(0.44, lag) && inRange(0.56, lag) && !inRange(0.43, lag) && !inRange(0.57, lag));
  const outputs = { Out: { $media: "video/mp4", lag: { $near: 0.5, $tol: 0.06 } } };
  assert.ok(checkCase({ ...GOOD, then: { outputs } })[0]?.startsWith("then.outputs.Out.lag:"));
});

test("every case in this folder is well formed", () => {
  for (const c of loadCases(join(HERE, "cases"))) assert.deepEqual(c.problems, [], c.id);
});

test("matchers", async () => {
  const ok = async (a, w) => assert.deepEqual(await match(a, w, "x"), []), no = async (a, w) => assert.notDeepEqual(await match(a, w, "x"), []);
  await ok({ a: 1, b: 2 }, { a: 1.0 });
  await no({ a: "1" }, { a: 1 });
  await no({ a: 1, b: 2 }, { $exact: { a: 1 } });
  await no([1, 2], [1]);
  await ok([1, { a: 1, b: 2 }], { $contains: { a: 1 } });
  await ok([3, 1], { $unordered: [1, 3] });
  await no([3, 1, 1], { $unordered: [1, 3] });
  await ok({}, { a: { $absent: true } });
  await no({ a: null }, { a: { $absent: true } });
  await ok({ a: null }, { a: { $none: true } });
  await ok("a1", { $re: "^a\\d$", $not: "a2" });
  await ok(0.1 + 0.2, { $near: 0.3 });
  await ok('{"a":1}', { $json: { a: 1 } });
  await ok("b", { $oneOf: ["a", "b"] });
  await ok([1, 2], { $len: { min: 2 } });
  // An expectation that fits both items must not take the only one that fits the other.
  await ok([{ a: 1, b: 1 }, { a: 1 }], { $unordered: [{ a: 1 }, { a: 1, b: 1 }] });
});

test("match the JSON chunk of a binary glTF output", async () => {
  const glb = readFileSync(join(HERE, "cases/media/fixtures/jaw.glb"));
  const url = (b) => "data:model/gltf-binary;base64," + b.toString("base64");
  const check = (bytes, version) => match(url(bytes), { $media: "model/gltf-binary", glb: { asset: { version } } }, "m");
  assert.deepEqual(await check(glb, "2.0"), []);
  assert.equal((await check(glb, "1.0"))[0].at, "m.glb.asset.version");
  assert.equal((await check(glb.subarray(0, 16), "2.0")).length, 1);
  glb.writeUInt32LE(glb.length, 12);
  assert.equal((await check(glb, "2.0")).length, 1);
});

test("test media", async () => {
  assert.deepEqual(await mediaInfo(makePng(5, 7)), { width: 5, height: 7, pixfmt: "rgba" });
  assert.deepEqual((await pixelReader(makePng(2, 2, "#01020304")))(1, 1), [1, 2, 3, 4]);
  assert.deepEqual(await mediaInfo(makeWav({ seconds: 0.5, rate: 16000 })), { rate: 16000, channels: 1, seconds: 0.5 });
  const stereo = makeWav({ seconds: 0.5, rate: 100, level: [500, -7] }), sample = await sampleReader(stereo);
  assert.deepEqual(await mediaInfo(stereo), { rate: 100, channels: 2, seconds: 0.5 });
  assert.deepEqual([sample(0, 0), sample(0.49, 1), sample(0.5, 0), sample(0, 2)], [500, -7, NaN, NaN]);
  const wav = "data:audio/wav;base64," + stereo.toString("base64");
  assert.deepEqual(await match(wav, { $media: "audio/wav", samples: [[0.2, 0, 502], [0.2, 1, 0, 7]] }, "x"), []);
  assert.deepEqual((await match(wav, { $media: "audio/wav", samples: [[0.2, 0, 503], [0.5, 1, -7]] }, "x")).map((f) => f.actual), [500, NaN]);
  assert.ok(makePng(200, 200, "noise").length > 150_000);
  assert.ok(makePng(200, 200, "opaque-noise").length > 110_000);
  const solid = await pixelReader(makePng(200, 200, "opaque-noise"));
  assert.ok([0, 57, 199].every((x) => solid(x, x)[3] === 255));
  for (const [bytes, mime] of [["fLaC", "audio/flac"], ["OggS", "audio/ogg"], ["\xff\xf1P", "audio/aac"], ["\0\0\0 ftypM4A ", "audio/mp4"], ["\0\0\0 ftypisom", "video/mp4"], ["\xff\xfb\x90", "audio/mpeg"]]) {
    assert.equal(sniff(Buffer.from(bytes, "latin1")), mime);
    assert.ok(EXT[mime]);
  }
  assert.match(checkMatcher({ $absent: false }, "x")[0], /only true/);
});

test("video facts", async t => {
  if (!await h264Encoder()) return t.skip("needs ffmpeg");
  const info = await mediaInfo(await makeMp4({ audio: true }), "video/mp4");
  assert.equal(info.pixfmt, "yuv420p");
  assert.ok(Math.abs(info.lag) < 0.05);
  assert.ok(Math.abs((await mediaInfo(makeWav(), "audio/wav", true)).peak + 8.7) < 0.1);
  const a = (await pixelReader(await makeMp4(), 0))(40, 60), b = (await pixelReader(await makeMp4(), 9))(40, 60);
  assert.equal(a.length, 4);
  await assert.rejects(pixelReader(await makeMp4(), 99), /no picture 99/);
  assert.equal(b.length, 4);
});

test("command text", () => {
  assert.deepEqual(splitCommand(`node "a b" 'c d' e\\ f C:\\x\\y`), ["node", "a b", "c d", "e f", "C:\\x\\y"]);
  const c = parseCommand(`PYTHONPATH="${dir}" python -m thing`);
  assert.deepEqual([c.env, c.argv], [{ PYTHONPATH: dir }, ["python", "-m", "thing"]]);
});

const cli = (...args) => spawnSync(process.execPath, [join(HERE, "run.mjs"), ...args], { encoding: "utf8" });

test("browser cases can use CHROME_PATH outside PATH, unless NANOODLE_CHROME overrides it", () => {
  const cases = join(dir, "browser-cases");
  mkdirSync(cases);
  // The fake only checks the environment, so any executable can stand in for Chrome.
  const expect = { ...GOOD.expect, stderr: { $contains: '"CHROME_PATH":' + JSON.stringify(process.execPath) } };
  writeFileSync(join(cases, "one.json"), JSON.stringify({ ...GOOD, requires: ["chrome"], expect }));
  const env = { ...process.env, PATH: "", NANOODLE_CHROME: "", CHROME_PATH: process.execPath };
  const fake = `"${process.execPath}" --no-warnings "${FAKE}" env`;
  const { status, stdout, stderr } = spawnSync(process.execPath, [
    join(HERE, "run.mjs"), "--cases", cases, "--cmd", fake, "--name", "inherited",
    "--cmd", `NANOODLE_CHROME="${dir}" ${fake}`, "--name", "overridden", "--json",
  ], { encoding: "utf8", env });
  assert.equal(status, 0, stderr || stdout);
  const { inherited, overridden } = JSON.parse(stdout).cases[0].results;
  assert.equal(inherited.status, "pass");
  assert.match(overridden.reason, /NANOODLE_CHROME/);
});

test("command line: matrix, JSON, list and exit codes", () => {
  const cases = join(dir, "cli-cases");
  mkdirSync(cases);
  writeFileSync(join(cases, "list.json"), JSON.stringify([{ name: "one", ...GOOD }, { name: "two", ...GOOD, requires: ["special"] }]));
  const cmd = (mode) => `"${process.execPath}" "${FAKE}" ${mode}`;
  const text = cli("--cases", cases, "--cmd", cmd("good"), "--name", "A", "--cmd", cmd("status"), "--name", "B", "--lacks", "special");
  assert.equal(text.status, 1, text.stderr);
  assert.match(text.stdout, /list#one\s+ok\s+FAIL/);
  assert.match(text.stdout, /list#two\s+ok\s+skip/);
  assert.match(text.stdout, /skip {2}list#two \[B\]: this command lacks special/);
  assert.match(text.stdout, /B: 0 passed, 1 failed, 1 skipped/);
  const json = cli("--cases", cases, "--cmd", cmd("good"), "--name=A", "--json", "--filter", "one");
  assert.equal(json.status, 0, json.stderr);
  assert.deepEqual(JSON.parse(json.stdout).summary, { A: { pass: 1, fail: 0, skip: 0 } });
  const coverage = cli("--cases", cases, "--cmd", cmd("good"), "--name", "A", "--cmd", cmd("status"), "--name", "B", "--coverage", "--json");
  assert.equal(coverage.status, 1, "one model does not cover every type");
  const { A, B } = JSON.parse(coverage.stdout).coverage;
  assert.equal(A.llm, "list#one");
  assert.equal(B.llm, null, "failed cases do not count");
  assert.equal(A.game, null);
  assert.ok(!Object.hasOwn(A, "comment"));
  assert.match(cli("--cases", cases, "--list").stdout, /list#one\n.*list#two/s);
  assert.equal(cli("--cases", cases).status, 2);
  assert.equal(cli("--cases", cases, "--cmd", cmd("good"), "--filter", "nothing-like-this").status, 1);
});

test("sync writes, copies, removes and checks", () => {
  const from = join(dir, "js"), to = join(dir, "py");
  mkdirSync(join(from, "docs"), { recursive: true });
  mkdirSync(join(to, "conformance"), { recursive: true });
  cpSync(HERE, join(from, "conformance"), { recursive: true });
  writeFileSync(join(from, "docs", "SPEC-x.md"), "one\ntwo\n");
  writeFileSync(join(from, "docs", "other.md"), "not shared");
  mkdirSync(join(from, "src", "page-assets", "fonts"), { recursive: true });
  writeFileSync(join(from, "src", "page-assets", "fonts", "a.woff2"), "a\nb\n");
  writeFileSync(join(from, "src", "other.mjs"), "not shared");
  mkdirSync(join(to, "src", "nanoodle"), { recursive: true });
  writeFileSync(join(from, "conformance", "old.txt"), "x");
  mkdirSync(join(from, "conformance", ".tool"));
  writeFileSync(join(from, "conformance", ".tool", "lock"), "");
  const sync = (...a) => spawnSync(process.execPath, [join(from, "conformance", "sync.mjs"), ...a], { encoding: "utf8" });
  assert.equal(sync("--to", to).status, 0);
  assert.deepEqual(readFileSync(join(to, "docs", "SPEC-x.md")), readFileSync(join(from, "docs", "SPEC-x.md")));
  assert.deepEqual(readdirSync(join(to, "docs")), ["SPEC-x.md"]);
  assert.equal(existsSync(join(to, "conformance", ".tool")), false, "folders that tools leave are not shared");
  assert.equal(sync("--check", "--to", to).status, 0);
  chmodSync(join(from, "conformance", "MANIFEST.sha256"), 0o444);
  assert.equal(sync("--to", to).status, 0, "a copy that nobody may write to can be copied on");
  chmodSync(join(from, "conformance", "MANIFEST.sha256"), 0o644);
  const font = join(to, "src", "nanoodle", "page_assets", "fonts", "a.woff2");
  assert.equal(readFileSync(font, "utf8"), "a\nb\n", "Python keeps the pages under another path");
  assert.deepEqual(readdirSync(join(to, "src")), ["nanoodle"]);
  const own = spawnSync(process.execPath, [join(to, "conformance", "sync.mjs"), "--check"], { encoding: "utf8" });
  assert.equal(own.status, 0, own.stderr);
  writeFileSync(font, "a\r\nb\r\n");
  assert.match(sync("--check", "--to", to).stderr, /line endings: src\/page-assets\/fonts\/a\.woff2[\s\S]*src\/nanoodle\/page_assets\/\*\* -text/);
  writeFileSync(font, "changed");
  assert.match(sync("--check", "--to", to).stderr, /changed: src\/page-assets\/fonts\/a\.woff2/);
  assert.equal(sync("--to", to).status, 0);
  writeFileSync(join(to, "docs", "SPEC-x.md"), "one\r\ntwo\r\n");
  const crlf = sync("--check", "--to", to);
  assert.equal(crlf.status, 1);
  assert.match(crlf.stderr, /line endings: docs\/SPEC-x\.md[\s\S]*docs\/SPEC-\*\.md -text/);
  rmSync(join(from, "conformance", "old.txt"));
  rmSync(join(from, "src", "page-assets", "fonts", "a.woff2"));
  assert.equal(sync("--check").status, 1);
  assert.equal(sync("--to", to).status, 0);
  assert.equal(existsSync(join(to, "conformance", "old.txt")), false);
  assert.equal(existsSync(font), false);
});
