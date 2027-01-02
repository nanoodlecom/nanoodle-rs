# Working on nanoodle-rs

This crate runs workflows that people draw at [nanoodle.com](https://nanoodle.com) and save as JSON. It is a library and the command `nanoodle-rs`, published on crates.io as `nanoodle`. Using it is explained in [README.md](README.md). This file is for people and agents who change it.

Three executors run the same files and must behave the same:

| Repo | Command | Role |
| --- | --- | --- |
| [nanoodle-js](https://github.com/nanoodlecom/nanoodle-js) | `nanoodle` | Holds the originals of the specs and the conformance kit |
| [nanoodle-py](https://github.com/nanoodlecom/nanoodle-py) | `nanoodle-py` | Python port |
| [nanoodle-rs](https://github.com/nanoodlecom/nanoodle-rs) (this one) | `nanoodle-rs` | Rust port |

What may differ is only what [this table](docs/SPEC-report.md#known-differences) lists.

## Hard rules

- **Running a workflow can spend real money.** Never run a model step against the real provider, and never use a real key, unless the person you work for asked for that run.
- Tests use a mock on `127.0.0.1` (`tests/common/provider.rs`) and made-up keys. Start the command with `common::cli()`, which drops your own key and address.
- Never send a request that can bill twice. Only status checks and downloads may be repeated.
- Never lose something that was paid for: job ids, finished outputs and prices stay in the result, also after a failure.
- When a price is unknown, `cost_exact` is `false`. Never guess a bill.
- Refuse what is certain to fail before the first paid request.
- A key goes to the provider's address only: not to a redirect, a custom endpoint, a log or an error message.
- `inspect` and loading a graph never contact the provider. Only a short link needs a lookup. No telemetry.
- Add no dependency without asking.

## Set up and test

Rust 1.95 or newer and a C compiler, for the image decoders. For all tests also `ffmpeg` and `ffprobe` with an H.264 encoder, and Chromium on `PATH` or in `NANOODLE_CHROME`. Where its sandbox cannot start, set `NANOODLE_CHROME_NO_SANDBOX=1`: the pages in the tests are ours. The conformance kit needs Node.js 22 or newer.

```sh
cargo test --locked
cargo test --locked --test cli                # one file
cargo build --release --locked
node conformance/run.mjs --cmd "target/release/nanoodle-rs" --lacks x402,estimate,circuit-kit
node conformance/run.mjs --cmd "target/release/nanoodle-rs" --lacks x402,estimate,circuit-kit --filter smoke/
node conformance/sync.mjs --check             # are the shared copies unchanged
```

Free commands to try a change by hand:

```sh
cargo run --locked -- --help
cargo run --locked -- inspect examples/greeting.json --json
cargo run --locked -- run examples/greeting.json --json
```

## Where things are

| Path | What |
| --- | --- |
| `src/workflow.rs`, `src/preflight.rs`, `src/engine.rs` | Prepare a run, refuse what must fail, schedule steps |
| `src/spec.rs` | Step types: ports, fields, defaults. Reads `conformance/nodes.json` at compile time |
| `src/requirements.rs` | What a step must have before anything is paid for |
| `src/nodes/`, `src/audio.rs`, `src/transcribe.rs`, `src/video.rs`, `src/video_reference.rs`, `src/video_jobs.rs`, `src/model3d.rs`, `src/model3d_request.rs`, `src/endpoint.rs` | What each step sends |
| `src/setting_ports.rs`, `src/wired_settings.rs`, `src/planned_settings.rs`, `src/more_image_settings.rs` | Text wires into settings |
| `src/local_media/`, `src/render3d.rs`, `src/page_drawing.rs` | Steps that work on this computer |
| `src/makers.rs`, `src/makers/` | Game, Draw 2D and Build 3D: answers the page that holds their loop |
| `src/motion_director.rs`, `src/motion_diff.rs`, `src/motion_plan.rs` | Motion director, in-memory edits and plan validation |
| `src/motion.rs`, `src/local_media/film.rs` | Checks and local rendering for Animate 2D, Particle backdrop, Particle morph and Ink transition |
| `src/step.rs`, `src/client.rs` | Billed requests, polling, prices, redirects |
| `src/cli/` | The command line. `src/cli/plain.rs` is the older report without `--json` |
| `docs/DESIGN.md` | How this crate works, all modules, library options |
| `src/render3d-assets/`, `src/page-assets/` | What runs in Chromium. Copies, checked like the specs |
| `docs/SPEC-*.md`, `docs/report.schema.json`, `conformance/` | Copies of the shared specs and cases. [How to use the kit](conformance/README.md) |

## Add a step type

- [ ] In nanoodle-js first: specs, code, `conformance/nodes.json`, conformance cases. Then sync
- [ ] `src/requirements.rs`, the runner, and its line in `dispatch` in `src/nodes/mod.rs`
- [ ] A test, a changelog line, the kit

[Each step in detail](docs/DESIGN.md#add-a-step-type).

## Change shared behaviour

The originals of `docs/SPEC-*.md`, `docs/report.schema.json`, `conformance/`, `src/render3d-assets/` and `src/page-assets/` are in nanoodle-js. **Never edit the copies here.** The next sync overwrites them, and the check fails.

1. In nanoodle-js: change the spec, add a case, fix JavaScript, run `node conformance/sync.mjs`.
2. Also there: `node conformance/sync.mjs --to ../nanoodle-rs`.
3. Fix this repo until the kit passes.
4. If Rust cannot do it, add a row to [known differences](docs/SPEC-report.md#known-differences), in nanoodle-js.

## What depends on this repo

- **The website's checks** build this repo's `main` with Rust 1.95 and read the report of `run` without `--json`: `cost`, `errors` as texts, `loadWarnings`, `outputs` also by step id. Do not change these keys.
- **The website's guide** uses `materialize`, `run`, `Ctx::new`, `failure.message` and `nanoodle-rs load`. It links to `#try-a-saved-example`, `#watch-a-fox-walk` and `#look-at-four-stills` in the README. Keep them.
- **README headings.** `llms-full.txt` on the website copies the README sections "At a glance", "Install", "Quickstart (library)", "Quickstart (CLI)" and "Supported nodes" of the JavaScript package. They have the same names here, and the table has the header `| runs | node types |` and five rows, so that Rust can be added there.
- The crate does not compile without `conformance/nodes.json`. The `include` list in `Cargo.toml` says what is packaged.

## Release

1. Raise the version in `Cargo.toml`, run `cargo build` to update `Cargo.lock`, and describe the change in `CHANGELOG.md`. Every change of shipped code needs a new version; CI checks.
2. Run the tests and the conformance kit.
3. Merge to `main`. CI publishes to crates.io. Never publish by hand.
