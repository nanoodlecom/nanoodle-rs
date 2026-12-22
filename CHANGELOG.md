# Changelog

## 0.4.0 (2026-12-22)

This lists what changed since 0.3.0 on crates.io, including work that was on `main` under the same number.

### Changes you may notice in the command line
- **`--json` prints the same report as the JavaScript and Python command lines.** With it, media is saved under `--out` (default `./noodle-out`) and the report lists paths. Without `--json`, `run` keeps the report it had: media as `data:` URLs, and the same keys.
- **A run that is certain to fail stops before anything is billed.** Examples are a missing API key, a step with no model, missing media, a Choice without options, a missing `ffmpeg` or Chromium and a folder that cannot be written. Steps behind a Decide, or with `onError: "skip"`, are checked when they run.
- **A catalog that is missing or not usable exits with 1 and a JSON report.** It was 2 without a report. A command that is typed wrong still exits with 2.
- **The key is also read from `NANOGPT_API_KEY`**, and the provider's address from `NANOGPT_BASE_URL`. A blank value counts as none.
- **Ctrl-C, SIGTERM, SIGQUIT and a closed terminal stop the run, print the report and exit with 130.** Before, the process ended at once, and finished outputs, their cost and job ids were lost. Finished files may take five more seconds to download; the report gives the link of one that does not make it. A second signal quits at once. A program started with `nohup` still ignores a closed terminal.
- A log on stderr that is full or that nobody reads no longer ends the run.
- `run` prints one line per step on stderr. `--json` turns these lines off. Job ids are always printed.

### Changes you may notice in a run
- **Video, 3D and audio jobs are waited for**: a video up to an hour, a 3D model 25 minutes, audio 5 minutes, checked every 5 or 3 seconds. Jobs used to be given up after two minutes, although they were billed.
- An empty setting goes out the same way as a missing one, so a video length of `0` asks for the model's default.
- Wires that lead from or to a port that does not exist, and two wires into one input, stop the run before it starts.
- **The API key never follows a redirect to another host.** Neither does a paid request.
- Requests to the API carry the key as `x-api-key` too, next to `Authorization`, and name the runner in `User-Agent`. Downloads of finished files carry `Authorization` only.
- Space around the key and the address is ignored. A key with a line break or another character that no header can hold (code `auth`), and an address that is not http(s) (`invalid-setting`), stop the run before it starts.
- **A lipsync job goes out a second time, with its audio as a file, only after a refusal that is certain to be free**: status 400, 413, 415 or 422 without a price. A gateway's 504 could bill twice.
- **A step that ran out of time or was cancelled sends nothing any more.** It could still send its paid request after a slow connection or a redirect.
- `costExact` stays true when nothing was sent, because the host was not found or not reached, or because TLS or a proxy refused.
- A download ends when nothing arrives for five minutes.
- When a picture of a batch or a file beside the main result cannot be downloaded, the step goes on with the rest and a warning. The first picture that is there stands in for a chosen one that is not. The links of paid results that could not be downloaded are in the JSON report, as `unfetched` of the step and `url` of the error.
- **`fields.timeoutMs` limits a step.** It was ignored.
- **A model that cannot see or hear is refused before it is paid** to look at a picture or listen to a recording, when a catalog is given.
- **Links from a custom endpoint stay with that endpoint** and are never read with your NanoGPT key. What an endpoint charges is not part of the cost.
- Settings outside their limits, `extraJson` that is not a JSON object and unusable LoRA links are refused with a reason.
- A saved number that cannot be read, such as `"5s"`, counts as not set. The same on a wire is an error.
- With a catalog, settings and pictures that a model does not take are left out, with a warning for pictures. Prompts are cut to the length a model accepts.
- A finished result is delivered at any size. Only requests have a limit.

### Changes for Rust code that uses the library
- `NanoodleError` is a struct with `message`, `code` and `node_id`. It and `RunFailure` implement `Error`, so `?` and `unwrap` work.
- `NodeRecord::status` is the enum `Status`, `RunResult::errors` holds `StepError` and `Graph::warnings` holds `Warning`. All three can be displayed as text.
- `NodeRecord::out` is shared (`Arc`) instead of copied.
- The modules `audio`, `endpoint`, `local_media`, `render3d` and `video` are private. So are the helpers for writing step types, such as `NodeOutcome`, `NodeError`, `input_text` and `prompt_of`. `NODE_TYPE_NAMES` is now `node_type_names()`.
- The crate names its oldest supported compiler, Rust 1.95.
- **It turns on `preserve_order` and `unbounded_depth` of `serde_json`.** Cargo shares features, so `serde_json::Map` keeps the order of insertion in your whole program. Before, it sorted keys. Check code that signs, hashes or compares JSON text.
- `RunResult::outputs` is an `Outputs`, which reads like a map. It has no `remove` or `into_iter`, and `Value::Object(outputs)` does not compile.
- `RunResult` and `NodeRecord` are `non_exhaustive`: other crates cannot build them or match all their fields. `RunFailure` and `Ctx` have new fields. `RunFailure::result` is boxed.
- `Ctx::post_bytes`, `model_of` and `mdl` are gone.
- `?` turns a `RunFailure` into a `NanoodleError`, without the partial result.
- The library prints nothing. Job ids arrive as `Event::NodeRunId`, and the command line prints them.
- The package no longer contains the tests and their files.
- New dependencies are `flate2`, `libc`, `serde` and, for the command only, `signal-hook`. The default feature `cli` can be turned off. Building still needs a C compiler.

### Added
- Command line: `--help`, `--version`, `--input`, `--set`, `--out`, `--save-step`, `--json`, `--key`, `--env-file`, `--video-models`, `--timeout-ms`, `--submit-timeout-ms`, `--max-concurrency` and `--poll-interval-ms`. `--input` and `--set` read a file with `@path`, and every option can be written as `--name=value`.
- `nanoodle-rs inspect` lists inputs, outputs, settings and steps, as text or with `--json`.
- `run` and `inspect` open share links.
- `Workflow` loads a graph, lists what it takes and makes, and runs it with `RunOptions`: inputs, settings, a time limit, a `CancelToken`, `max_concurrency` and progress events.
- `Workflow::find_input` and `find_setting` look up a name before a run. `media_from_file`, `MediaRef::read` and `save` turn files into inputs and outputs into files. `Workflow::from_file` takes a `Path`, and `MediaRef::read_until` stops with a `CancelToken`.
- Results say whether the cost is exact (`cost_exact`), why a step was skipped, which prompts were cut and what was left out.
- Errors and warnings have codes with the same spelling in all three languages.
- The steps Render 3D, Composite and Depth shift.
- All public items are documented.
- Documentation in the crate, under `docs/`: the specs that the three languages share, a JSON Schema of the report, and `DESIGN.md` with all library options, a whole program and how the crate works inside. `AGENTS.md` is for people and agents who change it. The last line of `--help` names the folder.
- The examples `greeting` and `embed`.

### Fixed
- Answers and media over 10 MB no longer get lost after they were paid for.
- A Choice whose options arrive on a wire can be answered.
- Combine and Soundtrack work with `ffmpeg` builds that have no libx264.
- Photos are used the way the camera held them.
- Joining MP4 clips no longer delays the picture against the sound.
- 64-bit float WAV files are read as sound instead of noise.
- Taking many frames from a clip reads it once instead of once per frame.
- Chromium is found where Playwright and the usual installers put it, also on Windows and macOS.
- Helpers of `ffmpeg` and Chromium end with their step, also when the main program ended first.
- Runs that were cancelled close their connections at once.
- A finished result is fetched again after a passing error. If that fails, the message names the paid job.

Older versions are described in the Git history only.
