#!/usr/bin/env node
// Writes nodes.json, the shared node table, from the JavaScript tables in ../src.
//   node conformance/gen-nodes.mjs           write it
//   node conformance/gen-nodes.mjs --check   exit 1 if it is out of date
// Runs in nanoodle-js only. The other repos read the finished nodes.json.
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const at = (p) => new URL(p, import.meta.url);
if (!existsSync(at("../src/graph.mjs"))) {
  console.error("gen-nodes.mjs needs the nanoodle-js source. Run it there, then copy nodes.json with sync.mjs.");
  process.exit(2);
}
const { RUN_IF } = await import("../src/branches.mjs");
const { NODE_TYPES, MAX_FRAMES, isInputPort, materialize, wireIssue } = await import("../src/graph.mjs");
const { IMAGE_TRANSITIONS, INK_DEFAULTS, INPUT_SPECS, SETTING_SPECS } = await import("../src/io-specs.mjs");
const { SPLIT_MAX, SPLIT_NAMES } = await import("../src/split-text.mjs");
const { MODEL3D_IMAGE_DEFAULT } = await import("../src/catalog.mjs");
const { CLEANVOICE_DEFAULT_MODEL } = await import("../src/cleanvoice.mjs");
const { SONG_SPLITTER, VIDEO_SOUND_MODEL } = await import("../src/linked-sound.mjs");
const { CHARACTER_SLICE_DEFAULTS } = await import("../src/sprite-slices.mjs");

/* ---------- facts the JS tables do not hold ---------- */

// What a step must be given before it can run. Each entry is one requirement:
//   ports    any of these input ports, wired (a name ending in * is a numbered family)
//   fields   or any of these stored fields
//   count    how many of them (default 1)
//   when     only in this case
// "no wire and no field" for a requirement is a certain failure, so it is refused before any request.
const REQUIRED = {
  skeleton: [{ ports: ["mesh"] }],
  localskeleton: [{ ports: ["mesh"] }],
  moveset: [{ ports: ["mesh"] }],
  upload: [{ ports: ["image"], fields: ["image", "url", "texture"], unless: "optional" }],
  aupload: [{ ports: ["audio"], fields: ["audio", "url"], unless: "optional" }],
  vupload: [{ ports: ["video"], fields: ["video", "url"], unless: "optional" }],
  mupload: [{ ports: ["model"], fields: ["model", "url"], unless: "optional" }],
  dupload: [{ ports: ["document"], fields: ["document"], unless: "optional" }],
  split: [{ ports: ["text"], when: "missing is stop" }],
  compare: [{ ports: ["text"] }, { ports: ["value"], fields: ["value"] }],
  resize: [{ ports: ["image"] }],
  mask: [{ ports: ["image"] }],
  vision: [{ ports: ["image"] }],
  edit: [{ ports: ["image*"] }],
  inpaint: [{ ports: ["image"], fields: ["image"] }, { ports: ["mask"], fields: ["mask"] }],
  composite: [{ ports: ["image*"], count: 2 }],
  case: [{ ports: ["circuit"] }], program: [{ ports: ["circuit"] }],
  decide: [{ ports: ["img*"], count: 2, when: "mode is pick" }],
  ivideo: [{ ports: ["image"] }],
  vedit: [{ ports: ["video"] }, { ports: ["audio"], when: "the catalog says the model needs a sound: a lip-sync model does" }],
  lipsync: [
    { ports: ["audio"] },
    { ports: ["image"], when: "the catalog does not say the model works without a portrait" },
    { ports: ["audio2"], when: "the catalog lists left_audio and right_audio, and the options do not ask for a single speaker" },
  ],
  model3d: [
    { ports: ["model"], when: "the model needs a mesh. A wire from a text port picks the model and does not count" },
    { ports: ["image"], fields: ["image"], when: "the model takes only an image" },
  ],
  remix: [{ ports: ["audio"] }],
  tts: [{ ports: ["audio"], when: "the model has no voices of its own, and extraJson holds no sample" }],
  transcribe: [{ ports: ["audio", "url"], fields: ["url"] }],
  cleanvoice: [{ ports: ["audio", "video", "url"], fields: ["url"] }],
  splitsong: [{ ports: ["audio"] }],
  videosound: [{ ports: ["video"] }, { ports: ["prompt"], fields: ["prompt"] }],
  trim: [{ ports: ["audio"] }],
  extractaudio: [{ ports: ["video"] }],
  vframes: [{ ports: ["video"] }],
  combine: [{ ports: ["vid*", "clip*"], count: 2 }],
  soundtrack: [{ ports: ["video"] }, { ports: ["audio"] }],
  mixaudio: [{ ports: ["audio*"] }],
  trimvideo: [{ ports: ["video"] }],
  transitionvideo: [{ ports: ["video"] }, { ports: ["video2"] }],
  overlayvideo: [{ ports: ["video"] }, { ports: ["top"] }],
  depthshift: [{ ports: ["image"] }, { ports: ["depth"] }],
  render3d: [{ ports: ["model"] }],
  artdirector: [{ ports: ["prompt"], fields: ["prompt"] }],
  facerig: [{ ports: ["mesh"] }],
  lipsync3d: [{ ports: ["mesh"] }, { ports: ["audio"], when: "mode is recording (default)" }],
  animated: [{ ports: ["mesh"] }, { ports: ["prompt"], fields: ["prompt"] }],
  lettering: [{ ports: ["text"], fields: ["text"] }],
  vlettering: [{ ports: ["text"], fields: ["text"] }],
  qr: [{ ports: ["text"], fields: ["text"] }],
  "slice-3d": [{ ports: ["model"] }],
  "sprite-stack-render": [{ ports: ["sheet"] }],
  endpoint: [{ ports: ["text", "image", "audio", "video"], fields: ["prompt"] }],
};

// Programs a step cannot do without, whatever its input. Other local steps need ffmpeg only for some formats.
const NEEDS = {
  vframes: ["ffmpeg"], extractaudio: ["ffmpeg"], soundtrack: ["ffmpeg"], mixaudio: ["ffmpeg"], trimvideo: ["ffmpeg"], overlayvideo: ["ffmpeg"], transitionvideo: ["ffmpeg"], depthshift: ["ffmpeg"],
  artdirector: ["chrome"], spellforge: ["chrome"], livingworlds: ["chrome"],
  render3d: ["chrome"], game: ["chrome"], draw2d: ["chrome"], skeleton: ["chrome"], localskeleton: ["chrome"], moveset: ["chrome"], build3d: ["chrome"], trainnet: ["chrome"], animated: ["chrome"], facerig: ["chrome"], lipsync3d: ["chrome"], circuit: ["circuit-kit"], case: ["circuit-kit"], lettering: ["chrome"], vlettering: ["chrome", "ffmpeg"],
  particles: ["chrome", "ffmpeg"], animate2d: ["chrome", "ffmpeg"],
  transitionimage: ["chrome", "ffmpeg"],
};

// The same, but only in one case.
const SVG = [{ program: "chrome", when: "a picture is an SVG" }];
const NEEDS_WHEN = {
  combine: [{ program: "ffmpeg", when: "dedup is on, which is the default" }],
  upload: [{ program: "chrome", when: "its picture is drawn from a Texture maker recipe, the texture field" }],
  qr: [{ program: "chrome", when: "look is not plain, a side has a texture, a color or a picture of its own, or the picture is an SVG. The default look is not plain" }],
  transcribe: [{ program: "ffmpeg", when: "the recording goes in parts and is no WAV" }],
  videosound: [{ program: "ffmpeg", when: "its audio output is wired. Without ffmpeg the step gives only the video" }],
  tts: [{ program: "ffmpeg", when: "the voice sample is a file of another kind than WAV, for a model that gets the file" }],
  resize: SVG, mask: SVG, composite: SVG, inpaint: SVG, depthshift: SVG, decide: SVG,
};

// Steps whose output ports are called like the lines of a field, max at most. SPEC-engine "Split text" has the rules.
const OUTPUT_NAMES = { split: { field: "names", default: SPLIT_NAMES, max: SPLIT_MAX } };

// Settings of the run itself, which never take a wire. A wire to one is refused with unsupported-target-port.
const NEVER_WIRED = ["onError", "branch", "target"];

// Used when the model field is blank. Every other paid step without a model is refused (no-model).
const DEFAULT_MODEL = { model3d: MODEL3D_IMAGE_DEFAULT, cleanvoice: CLEANVOICE_DEFAULT_MODEL, splitsong: SONG_SPLITTER, videosound: VIDEO_SOUND_MODEL };

const ALIASES = {
  voicenet: [{ type: "voicenetwork" }],
  tts: [{ type: "audio" }], decide: [{ type: "decide-branch", sets: { branch: true } }],
  transitionimage: IMAGE_TRANSITIONS.map((type) => ({ type, sets: { effect: type } })),
};
const PORT_ALIASES = { tts: { text: "prompt" }, music: { text: "prompt" } };

// Places where the contract (docs/SPEC-*.md) differs from the JS tables. Each one prints a
// notice when JS has caught up, so it can be removed.
const OVERRIDES = [
  {
    why: "The JS runner uses an image stored on a 3D step, but its input list hides that field for models that also take text. The key nodeId.image is accepted either way.",
    path: ["model3d", "inputs"],
    value: [
      { field: "prompt", label: "3D prompt", kind: "textarea", optional: true },
      { field: "image", label: "Image", kind: "image", optional: true, listed: "when the model takes images and no text, or a catalog or stored image is present" },
    ],
  },
  {
    why: "The JS input list builds these in code, not in INPUT_SPECS.",
    path: ["inpaint", "inputs"],
    value: [
      { field: "prompt", label: "What to paint in", kind: "textarea" },
      { field: "image", label: "Image — the picture to repaint", labelWhenMaskWired: "Image", kind: "image" },
      { field: "mask", label: "Mask (white = repaint)", kind: "image" },
    ],
  },
  {
    why: "The JS input list builds this in code, not in INPUT_SPECS.",
    path: ["choice", "inputs"],
    value: [{ field: "selected", label: "Choice", kind: "choice", default: "the first option" }],
  },
  {
    why: "Composite images can position and reorder each overlay independently. The star is its original picture port number.",
    path: ["composite", "conditionalSettings"],
    value: [
      { field: "scale*", label: "Image * · Size (%)", kind: "number", default: "50", when: "the overlay has a separate size" },
      { field: "x*", label: "Image * · Left to right (%)", kind: "number", default: "50", when: "the overlay has a separate horizontal position" },
      { field: "y*", label: "Image * · Top to bottom (%)", kind: "number", default: "50", when: "the overlay has a separate vertical position" },
      { field: "z*", label: "Image * · Stack order", kind: "number", when: "there are multiple overlay ports" },
    ],
  },
  {
    why: "The JS setting list adds this in code, not in SETTING_SPECS.",
    path: ["image", "conditionalSettings"],
    value: [{ field: "customCivitaiAir", label: "CivitAI model", kind: "text", default: "", when: "model is custom-civitai" }],
  },
  {
    why: "The JS setting list adds these in code, for each port that has a sound. volume belongs to audio and volume2 to audio2, and the star in the label is the number, 1 for audio.",
    path: ["mixaudio", "conditionalSettings"],
    value: [
      { field: "volume*", label: "Volume * (%)", kind: "number", default: "100", when: "the audio port with that number is wired" },
      { field: "start*", label: "Start * (s)", kind: "number", default: "0", when: "the audio port with that number is wired, and listed with when: [mode, together]" },
    ],
  },
  {
    why: "The JS setting list adds this in code, for each wired keyframe. The star is the number as in the settings of mixaudio.",
    path: ["vedit", "conditionalSettings"],
    value: [{ field: "keyframeTime*", label: "Keyframe * at (s)", kind: "number", default: "0", when: "the keyframe port with that number is wired. Only the first one has the default" }],
  },
];

/* ---------- reading the JS tables ---------- */

const FAMILIES = [
  (b) => ({ pattern: `^${b}\\d*$` }),
  (b) => ({ pattern: `^${b}(?:[2-9]|[1-9]\\d+)$` }),
  (b) => ({ pattern: `^${b}[1-9]\\d*$` }),
  (b) => ({ pattern: `^${b}[1-9]\\d?$` }),
  (b) => ({ pattern: `^${b}[1-9]\\d*$`, max: MAX_FRAMES }), // the table gives maxFrames once, at the top
];
const SUFFIXES = ["", "0", "1", "2", "9", "10", "19", "20", "01", "48", "49", "123"];

/** Split the names a check accepts into plain names and numbered families. A lone second port (audio2) is a plain name. */
function namesAndFamilies(candidates, accepts, type) {
  const bases = new Set([...candidates].map((c) => c.replace(/\d+$/, "")).filter(Boolean)), names = [], families = [];
  for (const b of bases) {
    const taken = SUFFIXES.filter((s) => accepts(b + s));
    if (!taken.some((s) => Number(s) > 2)) { names.push(...taken.map((s) => b + s)); continue; }
    const plain = taken.includes("") ? [b] : [];
    const family = FAMILIES.map((f) => f(b)).find((f) => SUFFIXES.every((s) => ((new RegExp(f.pattern).test(b + s) && Number(s) <= (f.max ?? Infinity)) || (s === "" && plain.length > 0)) === taken.includes(s)));
    if (!family) throw new Error(`${type}: cannot describe the ports ${taken.map((s) => b + s).join(", ")}`);
    if (plain.length && !new RegExp(family.pattern).test(b)) names.push(b);
    families.push(family.pattern);
  }
  return { names: names.sort(), families: families.sort() };
}

// Every quoted word in the port code is a possible port name, so new ones are found without a list here.
const words = new Set(["graph.mjs", "io-specs.mjs", "picture-sets.mjs", "setting-ports.mjs"].flatMap((f) =>
  [...readFileSync(at(`../src/${f}`), "utf8").matchAll(/"([A-Za-z_][\w]*)"|\/\^([a-z]+)/g)].map((m) => m[1] ?? m[2])));

// Include computed inputs such as the roles registered by Game networks.
for (const { inputs = [] } of Object.values(NODE_TYPES)) for (const name of inputs) words.add(name);

const wire = (from, fromPort, to, toPort) => wireIssue(
  { from: { node: "s", port: fromPort }, to: { node: "t", port: toPort } },
  new Map([["s", { id: "s", type: from, fields: {} }], ["t", { id: "t", type: to, fields: {} }]]))?.code;

// A wire into one option of the model. No list holds those names, because they come from the catalog.
const OPTION_PORTS = "^modelOpts\\.[0-9A-Za-z_][0-9A-Za-z_-]*$";
function optionPorts(type) {
  const taken = ["modelOpts.quality", "modelOpts.2x-fast"].map((p) => wire("text", "text", type, p) !== "invalid-target-port");
  const odd = ["modelOpts.", "modelOpts.-a", "modelOpts.a.b", "modelOpts.a b", "modelOpts.é", "modelopts.a"].filter((p) => wire("text", "text", type, p) !== "invalid-target-port");
  if (odd.length || new Set(taken).size > 1) throw new Error(`${type}: cannot describe the ports ${odd}`);
  return taken[0] ? [OPTION_PORTS] : [];
}

const spec = ({ f, def, ...rest }) => ({ field: f, ...rest, ...(def !== undefined ? { default: def } : {}) });

function describe(type) {
  const t = NODE_TYPES[type], node = { type };
  const inputs = namesAndFamilies(words, (p) => !!isInputPort(node, p), type);
  const target = namesAndFamilies(words, (p) => !NEVER_WIRED.includes(p) && wire("text", "text", type, p) !== "invalid-target-port", type);
  const sources = namesAndFamilies(words, (p) => !OUTPUT_NAMES[type] && wire(type, p, "join", "a") !== "invalid-source-port", type);
  const main = (t.outputs || []).map((o) => ({ ...o }));
  return {
    title: t.title,
    runs: t.note ? "never" : t.network ? "network" : type === "endpoint" ? "endpoint" : "local",
    aliases: ALIASES[type] ?? [],
    portAliases: PORT_ALIASES[type] ?? {},
    inputPorts: inputs.names,
    inputPortFamilies: inputs.families,
    unsupportedInputPorts: inputs.names.filter((p) => wire("text", "text", type, p) === "unsupported-target-port"),
    wireableFields: target.names.filter((p) => !inputs.names.includes(p)),
    ...(optionPorts(type).length ? { wireableFieldFamilies: optionPorts(type) } : {}),
    runIf: !wire("text", "text", type, RUN_IF),
    outputs: main,
    extraOutputPorts: sources.names.filter((p) => !main.some((o) => o.name === p) && !sources.families.some((f) => new RegExp(f).test(p))),
    outputPortFamilies: sources.families,
    ...(OUTPUT_NAMES[type] ? { outputNames: OUTPUT_NAMES[type] } : {}),
    required: REQUIRED[type] ?? [],
    needs: NEEDS[type] ?? [],
    ...(NEEDS_WHEN[type] ? { needsWhen: NEEDS_WHEN[type] } : {}),
    ...(DEFAULT_MODEL[type] ? { defaultModel: DEFAULT_MODEL[type] } : {}),
    inputs: (INPUT_SPECS[type] ?? []).map(spec),
    settings: (SETTING_SPECS[type] ?? []).map(spec),
  };
}

// The hand-written facts must name real types and ports.
function verify(nodes) {
  for (const [table, name] of [[REQUIRED, "REQUIRED"], [NEEDS, "NEEDS"], [NEEDS_WHEN, "NEEDS_WHEN"], [ALIASES, "ALIASES"], [PORT_ALIASES, "PORT_ALIASES"]]) {
    for (const type of Object.keys(table)) if (!nodes[type]) throw new Error(`${name} names an unknown type: ${type}`);
  }
  for (const [type, list] of Object.entries(REQUIRED)) for (const r of list) for (const p of r.ports) {
    const n = nodes[type], sample = p.endsWith("*") ? p.slice(0, -1) + "2" : p;
    const ok = [...n.inputPorts, ...n.wireableFields].includes(sample) || n.inputPortFamilies.some((f) => new RegExp(f).test(sample));
    if (!ok) throw new Error(`REQUIRED.${type}: no port ${p}`);
  }
  for (const [type, list] of Object.entries(ALIASES)) for (const a of list) {
    const [n] = materialize({ nodes: [{ id: "x", type: a.type, fields: {} }], links: [] }).nodes;
    if (n.type !== type || Object.entries(a.sets ?? {}).some(([k, v]) => n.fields[k] !== v)) throw new Error(`alias ${a.type} no longer loads as ${type}`);
  }
  for (const [type, ports] of Object.entries(PORT_ALIASES)) for (const [old, now] of Object.entries(ports)) {
    const g = materialize({ nodes: [{ id: "s", type: "text", fields: {} }, { id: "t", type, fields: {} }], links: [{ from: { node: "s", port: "text" }, to: { node: "t", port: old } }] });
    if (g.links[0].to.port !== now) throw new Error(`port ${type}.${old} no longer loads as ${now}`);
  }
}

const nodes = Object.fromEntries(Object.keys(NODE_TYPES).sort().map((t) => [t, describe(t)]));
nodes["slice-3d"].presetDefaults = { character: CHARACTER_SLICE_DEFAULTS };
nodes.transitionimage.presetDefaults = { inktransition: INK_DEFAULTS };
for (const o of OVERRIDES) {
  const [type, key] = o.path;
  if (JSON.stringify(nodes[type][key]) === JSON.stringify(o.value)) console.error(`override ${o.path.join(".")} is no longer needed`);
  nodes[type][key] = o.value;
}
verify(nodes);

const text = JSON.stringify({
  about: "Node types shared by the JavaScript, Python and Rust executors. Written by conformance/gen-nodes.mjs in nanoodle-js. Do not edit.",
  commonFields: ["name", "optional", "locked", "timeoutMs", "onError"],
  neverWired: NEVER_WIRED,
  maxFrames: MAX_FRAMES,
  nodes,
}, null, 1) + "\n";
const file = at("nodes.json");
if (process.argv.includes("--check")) {
  const now = existsSync(file) ? readFileSync(file, "utf8").replaceAll("\r\n", "\n") : "";
  if (now !== text) { console.error("nodes.json is out of date. Run: node conformance/gen-nodes.mjs"); process.exitCode = 1; }
  else console.log("nodes.json is up to date");
} else { writeFileSync(file, text); console.log(`wrote ${fileURLToPath(file)}`); }
