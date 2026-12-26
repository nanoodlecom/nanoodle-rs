// A private pretend provider for one case: {{base}}, a second origin {{other}}, and a
// trap proxy that notices requests to the real internet and can play a host of it.
import { createServer } from "node:http";
import { setTimeout as sleep } from "node:timers/promises";
import { match } from "./match.mjs";

// {{closed}}: a port the system never hands out to a program and that no known service uses. A port that was
// free a moment ago would not do: a case running at the same time may get it.
const CLOSED_PORT = 4;
const HOLD_MS = 15_000;

const listen = (server) => new Promise((resolve, reject) => {
  server.once("error", reject);
  server.listen({ port: 0, host: "127.0.0.1", backlog: 4096 }, () => resolve(server.address().port));
});

/** Form fields: text as strings, files as { formFile, filename, mime, bytes }. A name that is sent more than once has a list. */
function parseForm(raw, type) {
  const boundary = /boundary="?([^";]+)"?/i.exec(type)?.[1];
  if (!boundary) return null;
  const form = {}, mark = Buffer.from("--" + boundary);
  for (let at = raw.indexOf(mark); at >= 0;) {
    const next = raw.indexOf(mark, at + mark.length);
    if (next < 0) break;
    const part = raw.subarray(at + mark.length + 2, next - 2), gap = part.indexOf("\r\n\r\n");
    const head = part.subarray(0, gap).toString(), bytes = part.subarray(gap + 4);
    const name = /[; ]name="([^"]*)"/i.exec(head)?.[1], filename = /filename="([^"]*)"/i.exec(head)?.[1];
    const mime = /content-type:\s*([^\s;]+)/i.exec(head)?.[1]?.toLowerCase();
    const value = filename == null ? bytes.toString() : { formFile: true, filename, mime: mime || "", bytes };
    if (name != null) form[name] = Object.hasOwn(form, name) ? [form[name], value].flat() : value;
    at = next;
  }
  return form;
}

const events = (list) => Buffer.from(list.map((piece) => `data: ${typeof piece === "string" ? piece : JSON.stringify(piece)}\n\n`).join(""));

/** A chat model's answer. In pieces of `stream` characters, when the request asks for a stream and the route can. */
function chatAnswer({ say, reasoning, stream, cost = 0.01 }, request) {
  const price = cost === null ? {} : { cost };
  if (!stream || !request?.stream) return { json: { choices: [{ message: { content: say, ...(reasoning && { reasoning }) } }], ...price } };
  const pieces = Array.from({ length: Math.ceil(say.length / stream) }, (_, i) => say.slice(i * stream, (i + 1) * stream));
  return { events: [...(reasoning ? [{ choices: [{ delta: { reasoning } }] }] : []), ...pieces.map((content) => ({ choices: [{ delta: { content } }] })),
    { choices: [{ delta: {}, finish_reason: "stop" }] }, { choices: [], usage: { completion_tokens: 9 }, ...price }, "[DONE]"] };
}

export async function startMock() {
  const state = { requests: [], outside: [], unrouted: [], live: 0, maxLive: 0, seen: 0, connections: 0 };
  let routes = [], expand = (v) => v, assets = {};
  const uses = new Map();

  const handle = (origin) => async (req, res) => {
    const chunks = [];
    const entry = { origin, method: req.method, path: req.url, headers: req.headers, record: true };
    let live = false;
    const leave = () => { if (live) { live = false; state.live--; } };
    state.requests.push(entry);
    res.on("close", leave);
    try { for await (const c of req) chunks.push(c); } catch { entry.aborted = true; return leave(); }
    const raw = Buffer.concat(chunks), type = req.headers["content-type"] || "";
    entry.text = raw.toString("utf8");
    if (/^multipart\/form-data/i.test(type)) entry.form = parseForm(raw, type);
    else if (raw.length) try { entry.body = JSON.parse(entry.text); } catch { /* text only */ }

    const fits = (r) => (!r.method || r.method === req.method) && (!r.origin || r.origin === origin)
      && new RegExp(r.path).test(req.url) && (!r.match || new RegExp(r.match, "s").test(entry.text))
      && Object.entries(r.header || {}).every(([k, v]) => new RegExp(v).test(req.headers[k.toLowerCase()] ?? ""));
    let route;
    for (const r of routes) {
      if (!fits(r) || ("body" in r && (await match(entry.body, expand(r.body), "body")).length)) continue;
      if ((uses.get(r) || 0) < (r.times ?? r.turns?.length ?? Infinity)) { route = r; break; }
    }
    if (route) uses.set(route, (uses.get(route) || 0) + 1);
    else state.unrouted.push(entry);
    // Media downloads and the like are left out of the lists and of the limit under test.
    if (route?.record === false) entry.record = false;
    else {
      state.live++; live = true;
      state.maxLive = Math.max(state.maxLive, state.live);
      state.seen++;
    }
    let r = route || { status: 404, json: { error: { message: "no mock route" } } };
    if (r.turns) { const turn = r.turns[uses.get(r) - 1]; r = { ...r, ...(typeof turn === "string" ? { say: turn } : turn) }; }
    if (r.say != null) r = { ...r, ...chatAnswer(expand(r), entry.body) };
    // Wait for other requests rather than for a time, so a busy computer cannot change the outcome.
    if (r.holdFor) for (const end = Date.now() + HOLD_MS; state.seen < r.holdFor && Date.now() < end && !res.destroyed;) await sleep(5);
    if (r.delayMs) await sleep(r.delayMs);
    if (r.hang || res.destroyed) return;
    if (r.reset) { leave(); req.socket.resetAndDestroy(); return; }

    const headers = {};
    let data;
    if (r.asset) { const a = assets[r.asset]; data = a.bytes; headers["content-type"] = a.mime; }
    else if (r.base64 != null) { data = Buffer.from(r.base64, "base64"); headers["content-type"] = "application/octet-stream"; }
    else if (r.text != null) { data = Buffer.from(expand(r.text)); headers["content-type"] = "text/plain; charset=utf-8"; }
    else if (r.events) { data = events(expand(r.events)); headers["content-type"] = "text/event-stream"; }
    else if (r.redirect) { data = Buffer.alloc(0); headers.location = expand(r.redirect); }
    else { data = Buffer.from(JSON.stringify(expand("json" in r ? r.json : {}))); headers["content-type"] = "application/json"; }
    if (r.slice) data = data.subarray(...r.slice);
    for (const [k, v] of Object.entries(r.headers || {})) {
      if (v === null) delete headers[k.toLowerCase()]; else headers[k.toLowerCase()] = expand(String(v));
    }
    headers["content-length"] ??= data.length;
    leave();
    res.writeHead(r.status ?? (r.redirect ? 302 : 200), headers);
    if (r.drip != null) { // one byte at a time: something always arrives, but it takes long
      for (let i = 0; i < data.length && !res.destroyed; i++) { res.write(data.subarray(i, i + 1)); await sleep(r.drip); }
      res.end();
      return;
    }
    if (r.stall != null) { res.flushHeaders(); res.write(data.subarray(0, r.stall)); return; }
    if (r.truncate != null) { res.write(data.subarray(0, r.truncate), () => req.socket.destroy()); return; }
    res.end(req.method === "HEAD" ? undefined : data);
  };

  const make = (origin) => {
    const server = createServer(handle(origin));
    if (origin === "base") server.on("connection", () => state.connections++);
    server.keepAliveTimeout = 60_000; server.requestTimeout = 0; server.headersTimeout = 0;
    return server;
  };
  const base = make("base"), other = make("other");
  // A route whose origin is a host name plays that host for plain http requests, which come here through the proxy variables.
  const played = (host) => routes.some((r) => r.origin === host), stages = [];
  const trap = createServer((req, res) => {
    if (!URL.canParse(req.url)) { res.writeHead(400).end(); return; } // not through a proxy: another program tried this port
    const { host, pathname, search } = new URL(req.url);
    if (!played(host)) { state.outside.push(host); res.writeHead(403).end(); return; }
    req.url = pathname + search;
    handle(host)(req, res);
  }).on("connect", (req, socket) => {
    const host = req.url.replace(/:80$/, "");
    socket.on("error", () => {});
    if (played(host)) {
      const stage = make(host);
      stages.push(stage);
      socket.write("HTTP/1.1 200 Connection established\r\n\r\n");
      stage.emit("connection", socket);
      return;
    }
    state.outside.push(host); // some versions of Node open a tunnel for plain http too
    socket.end("HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
  });
  const [basePort, otherPort, trapPort] = await Promise.all([base, other, trap].map(listen));

  return {
    state,
    vars: { base: `http://127.0.0.1:${basePort}`, other: `http://127.0.0.1:${otherPort}`, closed: `http://127.0.0.1:${CLOSED_PORT}`, basePort, otherPort },
    trapUrl: `http://127.0.0.1:${trapPort}`,
    serve(list, expandFn, assetMap) { routes = list; expand = expandFn; assets = assetMap; },
    close() { for (const s of [base, other, trap, ...stages]) { s.close(); s.closeAllConnections(); } },
  };
}
