#!/usr/bin/env node
// Keeps the shared files identical in the three repos.
//   node conformance/sync.mjs                    write MANIFEST.sha256 for this repo
//   node conformance/sync.mjs --to ../nanoodle-py  the same, then copy everything there (repeatable)
//   node conformance/sync.mjs --check            exit 1 if a shared file differs from the manifest
//   node conformance/sync.mjs --check --to DIR   check DIR against this repo as well
// Shared: this whole folder without its hidden subfolders (tools leave those), docs/SPEC-*.md, docs/report.schema.json and the
// pages that steps draw with. nanoodle-js holds the originals.
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const MANIFEST = "conformance/MANIFEST.sha256";
const PAGES = ["src/page-assets", "src/render3d-assets"];

const sha = (b) => createHash("sha256").update(b).digest("hex");
// The manifest has nanoodle-js's paths in every repo. A Python package keeps its files in src/nanoodle, and no "-" in their folder.
const place = (root, p) => join(root, existsSync(join(root, "src/nanoodle")) ? p.replace(/^src\/(\w+)-assets/, "src/nanoodle/$1_assets") : p);
const read = (root, p) => readFileSync(place(root, p));
const lineEndings = (root) => `git changed the line endings. Add these lines to the repo's .gitattributes, then check the files out again:
    ${["conformance/**", "docs/SPEC-*.md", "docs/report.schema.json", ...PAGES.map((p) => place(root, p).slice(root.length + 1).split(sep).join("/") + "/**")].join(" -text\n    ")} -text`;

function filesIn(root, folder) {
  const at = place(root, folder);
  if (!existsSync(at)) return [];
  return readdirSync(at, { recursive: true, withFileTypes: true })
    .filter((f) => f.isFile()).map((f) => folder + join(f.parentPath, f.name).slice(at.length).split(sep).join("/"));
}

function sharedFiles(root) {
  const inside = filesIn(root, "conformance");
  const docs = existsSync(join(root, "docs")) ? readdirSync(join(root, "docs")) : [];
  return [...inside.filter((p) => p !== MANIFEST && !/^conformance\/\.[^/]+\//.test(p)), ...docs.filter((f) => /^SPEC-.*\.md$/.test(f) || f === "report.schema.json").map((f) => `docs/${f}`),
    ...PAGES.flatMap((folder) => filesIn(root, folder))].sort();
}

const listing = (root) => sharedFiles(root).map((p) => `${sha(read(root, p))}  ${p}\n`).join("");

function readManifest(root) {
  if (!existsSync(join(root, MANIFEST))) return null;
  return new Map(read(root, MANIFEST).toString().split(/\r?\n/).filter(Boolean).map((l) => [l.slice(66), l.slice(0, 64)]));
}

/** What is wrong with a repo's shared files, compared with a manifest. */
export function problems(root, manifest) {
  if (!manifest) return [`${MANIFEST} is missing`];
  const out = [];
  let endings = false;
  for (const [p, hash] of manifest) {
    if (!existsSync(place(root, p))) { out.push(`missing: ${p}`); continue; }
    const bytes = read(root, p);
    if (sha(bytes) === hash) continue;
    const unix = sha(Buffer.from(bytes.toString("latin1").replaceAll("\r\n", "\n"), "latin1")) === hash;
    endings ||= unix;
    out.push(`${unix ? "line endings" : "changed"}: ${p}`);
  }
  for (const p of sharedFiles(root)) if (!manifest.has(p)) out.push(`not in the manifest: ${p}`);
  if (endings) out.push(lineEndings(root));
  return out;
}

function copyTo(target) {
  if (!existsSync(target)) throw new Error(`no such folder: ${target}`);
  if (resolve(target) === ROOT) throw new Error("--to must name another repo");
  const before = readManifest(target), now = readManifest(ROOT);
  for (const p of [...now.keys(), MANIFEST]) {
    mkdirSync(dirname(place(target, p)), { recursive: true });
    writeFileSync(place(target, p), read(ROOT, p));
  }
  // Remove only files an earlier sync put there.
  for (const p of before?.keys() ?? []) if (!now.has(p) && /^(conformance|docs|src\/(page|render3d)-assets)\/(?!.*\.\.)/.test(p)) rmSync(place(target, p), { force: true });
  return problems(target, now);
}

function main(argv) {
  const targets = [];
  let check = false;
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === "--check") check = true;
    else if (argv[i] === "--to" && argv[i + 1]) targets.push(resolve(argv[++i]));
    else throw new Error(`unknown option ${argv[i]} (use --check and --to DIR)`);
  }
  let bad = 0;
  const say = (where, list) => { if (list.length) { bad++; console.error(`${where}:\n  ${list.join("\n  ")}`); } else console.log(`${where}: ok`); };
  if (!check) {
    // Not when nothing changed: a copy that nobody may write to can be copied on.
    const now = listing(ROOT), isNew = !existsSync(join(ROOT, MANIFEST)) || read(ROOT, MANIFEST).toString() !== now;
    if (isNew) writeFileSync(join(ROOT, MANIFEST), now);
    console.log(`${isNew ? "wrote" : "kept"} ${MANIFEST}: ${readManifest(ROOT).size} files`);
    for (const t of targets) say(`copied to ${t}`, copyTo(t));
  } else {
    say(ROOT, problems(ROOT, readManifest(ROOT)));
    for (const t of targets) say(t, problems(t, readManifest(ROOT)));
  }
  process.exitCode = bad ? 1 : 0;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try { main(process.argv.slice(2)); } catch (e) { console.error(e.message); process.exitCode = 2; }
}
