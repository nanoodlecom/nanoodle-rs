# The command line and its report

The three executors have the same command line and print the same report. A program that reads the report of one can read the report of the others. [`report.schema.json`](report.schema.json) describes it for programs.

| Language | Command | Install |
| --- | --- | --- |
| JavaScript | `nanoodle`, or `npx nanoodle` | `npm install nanoodle` |
| Python | `nanoodle-py`, or `python -m nanoodle` | `pip install nanoodle` |
| Rust | `nanoodle-rs` | `cargo install nanoodle --locked` |

```sh
nanoodle    run greeting.json --input "n2.text=reader!" --json
nanoodle-py run greeting.json --input "n2.text=reader!" --json
nanoodle-rs run greeting.json --input "n2.text=reader!" --json
```

Small differences are listed under [known differences](#known-differences).

## Commands

| Command | What it does | Costs money |
| --- | --- | --- |
| `run GRAPH` | Runs the workflow, saves files, prints a report. | Only steps that call a model. Local steps are free. |
| `inspect GRAPH` | Lists inputs, outputs, settings, steps and warnings. | No. It needs no key. |
| `--help`, `--version` | Print help or the version. | No |

`GRAPH` is a saved file or a [share link](SPEC-format.md#share-links). Quote links, because of the `#`.

## Flags

A flag can stand before or after the graph, as `--flag value` or `--flag=value`. Flags cannot be shortened.

### What to run

| Flag | Meaning |
| --- | --- |
| `--input KEY=VALUE` | Set an [input](SPEC-io.md#input-names). Repeat for more. `@PATH` reads a file, `@@text` is the text `@text`. |
| `--set KEY=VALUE` | Change a [setting](SPEC-io.md#setting-names) for this run. Repeat for more. `@` works here too. |
| `--catalog FILE` | A saved [model list](SPEC-engine.md#catalogs). Also for `inspect`. `--video-models` is another name. |

### Results

| Flag | Meaning |
| --- | --- |
| `--json` | Print exactly one JSON object on stdout, also when the run fails. No progress on stderr. |
| `--out DIR` | Folder for files. Default `./noodle-out`. |
| `--save-step ID` | Also save the result of this step. Repeat for more. The ids are in `inspect`. |

### Account

| Flag | Meaning |
| --- | --- |
| `--api-key KEY`, `--key KEY` | Provider key. Other users of the computer may see it in the process list. |
| `--env-file FILE` | Read `NANOGPT_API_KEY` from a `.env` file. |
| `--base-url URL` | Provider address. |

- The key is the first of: the flag, `--env-file`, the variable `NANOGPT_API_KEY`. A blank one does not count. When the file and the variable differ, the file wins and a warning goes to stderr. A file without the entry is an error, not a reason to use the variable.
- The address is the first of: the flag, the variable `NANOGPT_BASE_URL`, `https://nano-gpt.com`.

### Limits

| Flag | Meaning | Default |
| --- | --- | --- |
| `--timeout-ms N` | Longest time for the whole run, with its downloads | `0`, no limit |
| `--submit-timeout-ms N` | Longest wait for the answer to one request that can bill | `1800000`. `0` is no limit |
| `--max-concurrency N` | Steps that work at the same time | `32` |
| `--poll-interval-ms N` | Wait between two status checks of a job | `5000`, for audio `3000` |

Milliseconds go up to 2147483647.

## Exit codes

| Code | Meaning | Report on stdout with `--json` |
| --- | --- | --- |
| 0 | Success. A closed gate is a success. | yes |
| 1 | The run failed, was refused, or a file could not be read or saved. | yes |
| 2 | The command was typed wrong. Nothing ran. | no. The reason is on stderr. |
| 130 | Stopped with Ctrl-C, SIGTERM, SIGHUP or SIGQUIT. | yes, with everything that finished. A second signal may leave none. |

## The run report

These keys are always there, also when the run was refused. The report is valid JSON: a number that is not finite is `null`.

| Key | Meaning |
| --- | --- |
| `contract` | `1`, the version of this format. |
| `outputs` | [Results](SPEC-io.md#outputs) by output key: text, or a [saved file](#files). `null` when the output was not made. |
| `costUsd` | What the provider said the run cost, in US dollars. |
| `costExact` | `false` when a price is missing, so that `costUsd` is a minimum. [Exact rules](SPEC-engine.md#cost). |
| `remainingBalance` | The last balance that the provider reported, or `null`. |
| `errors` | One entry per failed step: `nodeId`, `name`, `code`, `message`. The order follows the graph. `nodeId` and `name` are `null` when no single step is to blame. A lost link is in `url`. |
| `gated` | Closed Decide gates: `nodeId`, `name`, `yes` (0 to 1), `message`, and `skipped`, the ids of the steps that did not run. |
| `promptTrims` | Prompts that were shortened: `nodeId`, `name`, `from`, `to`, `cap`, all in characters. |
| `payments` | x402 payments that were asked for. Check these before you pay again. |
| `warnings` | `code`, `message` and, when a step is concerned, `nodeId`. The link of a file that was left out is in `url`. |
| `runError` | `null` on success, otherwise `code` and `message`. |
| `nodes` | Every step by id. Empty when the run was refused. |

These keys appear only when there is something in them:

| Key | Meaning |
| --- | --- |
| `extraOutputs` | What an output step returned beside its main output, by step id and port. [Which ports](#all-results-of-a-step). Example: `extraOutputs.render.video`. |
| `frameFiles` | All pictures of a final `vframes` step, by output key, in order. `outputs` has the first. |
| `stepFiles` | All results of the `--save-step` steps as files, by step id and port. Example: `stepFiles.n2.text`. |

Other keys may be added. Ignore the ones you do not know.

Every Game Network (`collisionnet`, `effectsnet`, `steeringnet` or `voicenet`) has one `network` output of type `text`. Its value is a compact JSON string in `outputs`. `--save-step` saves the recipe as JSON. The `network` of `trainnet` is text in JSON too, about 120,000 characters with the trained weights. Its `preview` is an HTML page.

### A step in `nodes`

| Key | Meaning |
| --- | --- |
| `status` | `done`, `error`, `skipped` or `gated`. See [statuses](SPEC-engine.md#step-statuses). |
| `ms` | Working time, or `null` when it never started. |
| `costUsd` | Its price, or `null` when none was reported. Local steps have `null`. |
| `error` | Message or `null`. |
| `runId` | Id of its job at the provider, or `null`. Keep it: the job goes on after the run has stopped. |
| `skipReason` | Only on skipped steps: `branch`, `gated` or `error`. See [statuses](SPEC-engine.md#step-statuses). |
| `gatedBy` | Only behind a closed gate: the id of the gate. |
| `gate` | Only on a closed gate: `yes` and `message`. |
| `thinking` | Only on an `llm` step with `showThinking` whose model told its thoughts. |

### All results of a step

A step can return more than its main output, and all of it was paid for. So every port that was filled is reported, and saved when it is a file. The main output of an output step is in `outputs`, the rest in `extraOutputs`. For a `--save-step` step, all of them are in `stepFiles`, the main one too. A step that is both has the same paths in both places: nothing is downloaded or saved twice.

| Step | Ports beside the main output |
| --- | --- |
| `image`, `edit`, `inpaint`, `endpoint` | With several pictures: `image2`, `image3`, … are those that are not the main one, in the order they came. `edit` and `inpaint` also have `layers` when the model sent notes about its layers: the first note belongs to `image`, the second to `image2`, and so on. |
| `tvideo`, `ivideo`, `vedit` | `matte`, `cutout`, `assets` |
| `model3d` | `depth`, `normals`, `mask`, `points`, `model2`, `model3`, …, `text`, `assets` |
| `slice-3d` | `image`, `layout` |
| `sprite-stack-render` | `video`, when something moves |
| `decide` | `decision`, and in the mode `pick` the picture it picked as `image` |
| `compare` | `decision` |
| `game` | `image`, `map`, `cast`, `report` |
| `draw2d` | `sheet`, `layout`, `report` |
| `spellforge` | `sheet`, `layout`, `plan`, `report` |
| `livingworlds` | `image`, `sheet`, `map`, `plan`, `report` |
| `facerig` | `image`, `sheet`, `controls`, `report` |
| `lipsync3d` | `image`, `sheet`, `controls`, `report`, plus `audio` and `cues` in recording mode |
| `trainnet` | `preview`, `image`, `sheet`, `guide`, `report` |
| `build3d`, `animated`, `skeleton`, `localskeleton`, `moveset` | `image`, `sheet`, `report` |
| `circuit` | `schematic`, `model`, `files`, `parts`, `netlist`, `circuit`, `report`. `files` is missing when a check failed |
| `case` | `image`, `files`, `report`. `files` is missing when a check failed |
| `program` | `simulation`, `report` |
| `dupload` | `text`. A PDF has none. |
| `split` | its other [names](SPEC-format.md#split-text), also those with an empty text |
| `vframes` | `frame2`, `frame3`, … For an output step they are in `frameFiles` instead. |

- The main output is the first port of the step. For `endpoint`, `render3d` and `compare` it is the port that was filled, and for `model3d` the first one that was: a job need not return a mesh.
- A port that only repeats something is left out: `images`, whose pictures are listed one by one, the `yes` and `no` of `decide`, and the `image` of `decide` in the other modes, which is a picture it was asked about.
- The `network` output of a [Game network](SPEC-engine.md#game-networks) is JSON text. `--save-step` writes a `.json` file.
- `plan` and the `map` of Living Worlds are JSON text. `--save-step` saves them as `.json` files, including the main plan of Art Director. The `map` of Game remains a picture.
- `layout`, `layers`, `assets` and `decision` are text in JSON. In `extraOutputs` they are the text itself. From `--save-step` they are `.json` files. The `text` of `model3d` and `dupload`, the `report` of `game`, `draw2d`, `build3d` and `trainnet`, the `guide` of `trainnet`, and all results of `split`, whatever they are called, are `.txt` files.
- The `circuit` of `circuit` is JSON text. `--save-step` writes a `.json` file, and `.txt` files for `parts`, `netlist` and `report`.
- `assets` lists all companion files with their links, also those without a port of their own. The links can be signed, so keep the report private.
- An empty port is not listed, except for `split`. The main output of an optional upload that was left out is empty text, and there is no file.
- A result beside the main one counts like any other. When it cannot be saved it is `null`, its link is in `errors`, and the run ends with `output-save-failed`.
- In a failed or stopped run this holds for every step that finished.

### Files

- Pictures, sound, video, 3D files and documents are saved under `--out`. The report has the path as given, such as `renders/Poster.png`. Text outputs are in the report itself.
- The name is the output key with every run of characters outside `A-Z a-z 0-9 _ . -` replaced by one `_`. Files from `--save-step` are called `step-ID`. A result beside the main one adds `_` and its port, with the same characters replaced and cut to 100: `Poster_image2.png`, `step-n2_layout.json`.
- The main results of all output steps are saved first, then the results beside them, then the steps from `--save-step`. So the name of an output is never taken by something else in the run.
- A name is cut to 100 characters and 180 bytes, never within a character. A name that Windows keeps for a device, such as `CON` or `nul.txt`, gets a leading `_` on every system and counts it. What tells files apart, such as `_2` or `_image2`, is added after that.
- A file is never replaced. If `Poster.png` exists, the new one is `Poster_2.png`. Use the path in the report.
- The folder is made when there is something to save. One that cannot be written is reported before anything is paid for.
- A result that cannot be saved is `null`, with an `output-save-failed` entry in `errors`. That entry has the result itself as `url` or `text`. Such a link can be signed, so keep it private. The step stays `done` and its cost counts.
- Files of a failed or stopped run are saved too.

### File endings

The ending of a file follows from its type. A result of a 3D step is not always a `.glb` file.

| Kind | Endings and their types |
| --- | --- |
| Pictures | `png`, `gif`, `webp`, `avif`, `bmp`, `apng` for `image/` and the same word. `jpg`: `image/jpeg`, `image/jpg`. `svg`: `image/svg+xml`. `ico`: `image/vnd.microsoft.icon`, `image/x-icon`. `cur`: `image/x-win-bitmap` |
| Sound | `mp3`: `audio/mpeg`, `audio/mp3`. `wav`: `audio/wav`, `audio/x-wav`, `audio/wave`, `audio/vnd.wave`. `ogg`: `audio/ogg`, `audio/opus`. `flac`: `audio/flac`, `audio/x-flac`. `m4a`: `audio/mp4`, `audio/m4a`, `audio/x-m4a`. `aac`: `audio/aac`. `aiff`: `audio/aiff`, `audio/x-aiff`. `webm`: `audio/webm` |
| Video | `mp4`: `video/mp4`. `webm`: `video/webm`. `mov`: `video/quicktime`. `mkv`: `video/x-matroska` |
| 3D | `glb`: `model/gltf-binary`. `gltf`: `model/gltf+json`. `ply`: `model/ply`, `application/ply`, `application/x-ply`. `fbx`, `obj`, `stl`, `3mf` for `model/` and the same word. `usdz`: `model/vnd.usdz+zip` |
| Text | `txt`: `text/plain`. `md`: `text/markdown`. `csv`: `text/csv`. `pdf`: `application/pdf`. `json`: `application/json`. `html`: `text/html` |

The type is the first of these:

1. the one that the server or the `data:` URL states, when it is in the table and is not `text/plain`. A web page or a JSON answer always keeps its type, and so does a `data:` URL with a [file name](SPEC-format.md#documents) in it.
2. when it states none, `application/octet-stream`, `binary/octet-stream` or `text/plain`: what the first bytes show. Known are PNG, JPEG, GIF, WebP, AVIF (`avif` or `avis` among the brands of the file), BMP, WAV, MP3, Ogg, FLAC, M4A (brand `M4A `), AIFF, MP4, MOV (brand `qt  `), WebM, GLB, binary FBX, PLY and [SVG](SPEC-engine.md#svg).
3. the ending of the link's path, without the query, when it names a picture, sound, video or 3D type. Besides those in the table these are `jpeg`, `opus` and `aif`.
4. the stated type. Without an ending in the table the file is a `.bin`.

A picture that comes as bare base64 is typed by its first bytes, and is a PNG when they show nothing.

### Which code the run has

`runError.code` is, in this order:

1. `cancelled` or `timeout` when the whole run was stopped
2. the code of the refusal when the run never started
3. the code of the first step that broke. It is never `upstream-failed`.
4. `output-save-failed` when only saving failed

### Examples

A successful run:

```json
{
  "contract": 1,
  "outputs": { "Answer": "Green tea." },
  "costUsd": 0.0021,
  "costExact": true,
  "remainingBalance": 4.98,
  "errors": [],
  "gated": [],
  "promptTrims": [],
  "payments": [],
  "warnings": [],
  "runError": null,
  "nodes": {
    "n1": { "status": "done", "ms": 1, "costUsd": null, "error": null, "runId": null },
    "n2": { "status": "done", "ms": 97, "costUsd": 0.0021, "error": null, "runId": null }
  }
}
```

A failed run. `n2` broke, `n3` depended on it, and `n4` still finished. A 503 without a price may have been billed, so the total is not exact:

```json
{
  "contract": 1,
  "outputs": { "Copy": "tea", "Page": null },
  "costUsd": 0,
  "costExact": false,
  "remainingBalance": null,
  "errors": [
    { "nodeId": "n2", "name": "Answer", "code": "http", "message": "503: {\"error\":\"busy\"}" },
    { "nodeId": "n3", "name": "Page", "code": "upstream-failed", "message": "upstream failed: Answer" }
  ],
  "gated": [],
  "promptTrims": [],
  "payments": [],
  "warnings": [],
  "runError": {
    "code": "http",
    "message": "run failed — \"Page\": upstream failed: Answer (root cause — \"Answer\": 503: {\"error\":\"busy\"})"
  },
  "nodes": {
    "n1": { "status": "done", "ms": 1, "costUsd": null, "error": null, "runId": null },
    "n2": { "status": "error", "ms": 79, "costUsd": null, "error": "503: {\"error\":\"busy\"}", "runId": null },
    "n3": { "status": "error", "ms": null, "costUsd": null, "error": "upstream failed: Answer", "runId": null },
    "n4": { "status": "done", "ms": 57, "costUsd": null, "error": null, "runId": null }
  }
}
```

A refused run. Nothing was sent and nothing was billed:

```json
{
  "contract": 1,
  "outputs": {},
  "costUsd": 0,
  "costExact": true,
  "remainingBalance": null,
  "errors": [{ "nodeId": "n2", "name": "Answer", "code": "no-model", "message": "pick a model first (node n2)" }],
  "gated": [],
  "promptTrims": [],
  "payments": [],
  "warnings": [],
  "runError": { "code": "no-model", "message": "pick a model first (node n2)" },
  "nodes": {}
}
```

A closed gate. The run succeeded:

```json
{
  "contract": 1,
  "outputs": { "Reply": null },
  "costUsd": 0.002,
  "costExact": true,
  "remainingBalance": null,
  "errors": [],
  "gated": [
    {
      "nodeId": "d",
      "name": "Check",
      "yes": 0.1,
      "message": "gate closed — the answer was no (yes 10%), so nothing downstream ran",
      "skipped": ["a"]
    }
  ],
  "promptTrims": [],
  "payments": [],
  "warnings": [],
  "runError": null,
  "nodes": {
    "t": { "status": "done", "ms": 0, "costUsd": null, "error": null, "runId": null },
    "d": {
      "status": "gated",
      "ms": 124,
      "costUsd": 0.002,
      "error": null,
      "runId": null,
      "gate": { "yes": 0.1, "message": "gate closed — the answer was no (yes 10%), so nothing downstream ran" }
    },
    "a": {
      "status": "skipped",
      "ms": null,
      "costUsd": null,
      "error": null,
      "runId": null,
      "skipReason": "gated",
      "gatedBy": "d"
    }
  }
}
```

A run stopped with Ctrl-C while a video was rendering. `runId` finds the job at the provider:

```json
{
  "contract": 1,
  "outputs": { "Note": "tea", "Film": null },
  "costUsd": 0.4,
  "costExact": true,
  "remainingBalance": null,
  "errors": [{ "nodeId": "n2", "name": "Film", "code": "cancelled", "message": "run cancelled (SIGINT)" }],
  "gated": [],
  "promptTrims": [],
  "payments": [],
  "warnings": [],
  "runError": { "code": "cancelled", "message": "run cancelled (SIGINT)" },
  "nodes": {
    "n1": { "status": "done", "ms": 81, "costUsd": null, "error": null, "runId": null },
    "n2": { "status": "error", "ms": 2307, "costUsd": 0.4, "error": "run cancelled (SIGINT)", "runId": "job-1" }
  }
}
```

## The inspect report

`inspect --json` prints one object:

| Key | Entries |
| --- | --- |
| `contract` | `1` |
| `inputs` | `key`, `nodeId`, `field`, `kind`, `label`, `optional`, `title`, and when there are any `def` and `options` |
| `outputs` | `key`, `nodeId`, `type` (of the step), `ports` with `name` and `type`. The first port is the output's value. |
| `settings` | `key`, `nodeId`, `field`, `kind`, `label`, `title`, and when there are any `def`, `options`, `open`, `min`, `max`, `when`, `locked` |
| `nodes` | `id`, `type`, `name` (`null` when the author gave none), in file order |
| `warnings` | as in the run report |

- `when` is a field of the same step and a value, such as `["layout", "layer"]` or `["keepSound", true]`. The setting does something only while that field has that value. It is listed and can be set in any case.
- `kind` of an input is `text`, `textarea`, `choice`, `image`, `audio`, `video`, `model3d` or `document`. `kind` of a setting is `model`, `number`, `select`, `boolean`, `textarea`, `text` or `color`.
- `def` is the saved value or the default. For an `upload` with a [Texture maker recipe](SPEC-format.md#texture-maker-recipes) in place of a picture it is the recipe: an object with the keys `v`, `a`, `b`, `mix`, `seed` and `size`, or `v`, `a`, `b`, `pattern`, `surface`, `wear`, `seed` and `size`. For `codeTexture` and `backTexture` of a `qr` that hold a recipe it is the object as it was saved. `inspect` draws nothing.
- With `open: true` the options are suggestions.

```json
{
  "contract": 1,
  "inputs": [
    {
      "nodeId": "n1",
      "field": "text",
      "label": "Text",
      "kind": "textarea",
      "optional": false,
      "def": "Hello",
      "title": "Text",
      "key": "Text"
    },
    {
      "nodeId": "n2",
      "field": "text",
      "label": "Text",
      "kind": "textarea",
      "optional": false,
      "def": "world!",
      "title": "Text",
      "key": "Text 2"
    }
  ],
  "outputs": [{ "key": "Greeting", "nodeId": "n3", "type": "join", "ports": [{ "name": "text", "type": "text" }] }],
  "settings": [
    {
      "key": "n3.sep",
      "nodeId": "n3",
      "field": "sep",
      "kind": "text",
      "label": "Separator (use \\n for a line break)",
      "def": ", ",
      "title": "Greeting"
    }
  ],
  "nodes": [
    { "id": "n1", "type": "text", "name": null },
    { "id": "n2", "type": "text", "name": null },
    { "id": "n3", "type": "join", "name": "Greeting" }
  ],
  "warnings": []
}
```

A graph that cannot be read gives the same keys with empty lists, plus `runError`, and exit code 1:

```json
{
  "contract": 1,
  "inputs": [],
  "outputs": [],
  "settings": [],
  "nodes": [],
  "warnings": [],
  "runError": { "code": "file-not-found", "message": "graph not found: missing.json (ENOENT)" }
}
```

Without `--json`, `inspect` prints a list for people.

## Error codes

The same words are in `errors`, in `runError`, in the library's exceptions and in progress events. "Cost" says whether the failing step may have cost money. "Again" says what to do before you run it again.

An entry of `circuit`, `case` or `program` in `errors` has the key `text` whenever the model had already written something, be it only the list of what is asked for, also after `timeout` and `cancelled`. It was paid for.

### Before anything is sent

These cost nothing when they stop the run before it starts. A step behind a gate, on a route or with a wired value can also fail with them later. It then sends nothing, but steps before it may have cost money.

| Code | Meaning | Again |
| --- | --- | --- |
| `file-not-found` | The graph, or a file named with `@`, `--env-file` or `--catalog`, does not exist. | Fix the path. |
| `file-unreadable` | It is a folder, or may not be read. | Fix the path or the permission. |
| `invalid-json` | The graph or the catalog is not JSON. | Fix the file. |
| `invalid-graph` | JSON, but not a workflow. Or a damaged share link. | Save or copy it again. |
| `invalid-node-record` | A step has no usable `id`, `type` or `fields`. | Fix the step that the message names. |
| `unknown-node-type` | This version does not know the type. | Update the executor. |
| `cycle` | The wires form a loop. | Remove a wire. |
| `missing-wire-node` | A wire names a step that does not exist. | Fix the wire. |
| `invalid-source-port` | A wire leaves a port that the step does not have. | Fix the wire. |
| `invalid-target-port` | A wire enters a port that the step does not have, or a [document, a picture or a text](SPEC-format.md#what-the-loader-refuses) goes where none belongs. | Fix the wire. |
| `unsupported-target-port` | A wire enters `onError`, `branch` of a Decide or `target` of a Motion director or Art Director, which decide how the run is planned. | Remove the wire and set the field on the step. |
| `competing-input-wires` | Two wires supply one input. | Remove one. |
| `unknown-input` | No input has that name. | Use a name from the message. |
| `unknown-setting` | No setting has that name. | Use a name from the message. |
| `ambiguous-name` | The name fits several. | Use `nodeId.field`. |
| `wired` | A wire supplies that input or setting. | Change the step before it. |
| `locked` | The author locked the step. | Edit the file. |
| `missing-input` | Text, media, options or pictures that a step needs are not there. | Supply them. |
| `invalid-input` | An input value of the wrong kind, or a text that lacks what a `split` takes out of it. | Fix the value. |
| `invalid-setting` | A setting that cannot be read, is out of range or cannot work. | Fix the value. |
| `invalid-timeout` | A time limit that is not a number of milliseconds in range. | Fix the value. |
| `no-model` | A step has no model. | Choose one. |
| `unsupported-model-input` | The model cannot take what is wired to it. | Choose another model or remove the wire. |
| `no-key` | The workflow calls the provider and there is no key. | Supply a key. |
| `missing-tool` | ffmpeg, an H.264 encoder or Chromium is missing. | Install it. |
| `body-too-large` | The request would be over the size limit. It was not sent. | Use smaller files or links. For `lipsync` the message says how many seconds of sound fit. |
| `short-link` | The caller of the library forbade short links, and this is one. | Use the full link. |

### While a step works

| Code | Meaning | Cost | Again |
| --- | --- | --- | --- |
| `auth` | The provider rejected the key (401 or 403). | no | Fix the key. |
| `funds` | Not enough balance. | no with status 402, otherwise see `costExact` | Top up. |
| `blocked` | A traffic check in front of the provider refused the request. | no | Wait, or use another network. |
| `http` | Another error status. The message has the status and the provider's words. | see `costExact` | Read the message. After a 5xx the work may have been billed. |
| `network` | No answer, or the connection broke. | no when nothing was sent, otherwise maybe | Check `costExact`. |
| `redirect` | The request was sent on to another host. It was not followed. | maybe | Check the base URL. |
| `timeout` | A time limit ended the wait. | maybe | Look for the job in `runId` first. |
| `cancelled` | Ctrl-C, another signal or the caller stopped the run. | maybe | Look for the job in `runId` first. |
| `job-failed` | The provider's job failed. | maybe | Read the reason. |
| `poll-timeout` | 60 status checks in a row gave no usable answer. Transcriptions have only the time limit. The job may still finish. | yes | Look for the job first. |
| `download` | A file or a finished result could not be fetched. The message names the address and the job. `url` has the whole link. | maybe | The result may still be at that address. |
| `empty-result` | The answer had nothing usable in it. For `circuit`, `case` and `program` what the model wrote is in `text`. | yes | Costs again. |
| `media-failed` | A local step could not read or process a file. For `circuit` and `case` the circuit kit ended, and the code that was paid for is in `text`. | no, except for `circuit` and `case` | Use another file. |
| `decide-branch` | A branching Decide got no clear answer, or `yes`/`no` wires leave a Decide that does not branch. | maybe | Set `branch`, or ask again. |
| `x402` | A payment did not go through, the invoice was not usable, or the answer after a deposit was an error. | maybe | Check `payments` before you pay again. |
| `x402-expired` | The invoice ran out before a deposit was seen. | no, unless one was sent | Check `payments`, then run again for a new invoice. |
| `output-save-failed` | A result could not be written, or `--out` cannot be used. | the steps before it | Free the folder. The result is in the error as `url` or `text`. |

### Because of another step

| Code | Meaning |
| --- | --- |
| `upstream-failed` | A step it depends on failed. It sent nothing. |
| `inputs-skipped` | Every step it depends on failed with `onError: "skip"`. It sent nothing. |
| `gated` | Library only: you asked for an output that a closed gate held back. |

`error` stands for a failure without a more exact code. New codes can be added.

`aborted` exists in the JavaScript library only: the caller's own signal stopped the run. The command line reports `cancelled`.

## Warning codes

A warning does not stop `inspect`. The codes in the first row refuse a run.

| Code | Meaning |
| --- | --- |
| `unknown-node-type`, `cycle`, `missing-wire-node`, `invalid-source-port`, `invalid-target-port`, `unsupported-target-port`, `competing-input-wires` | The graph has this problem. |
| `media-placeholder` | A file field held something that is not a file. It counts as empty. |
| `share-link-recovered` | The link was damaged. The steps and wires could be read. Copy it again to be sure. |
| `input-dropped` | A wired file was left out because the model does not take it. Most files like that [stop the run](SPEC-engine.md#media-that-a-model-does-not-take) instead. |
| `setting-dropped` | A chosen setting did not go out as it is. It was left out, or it gave way to a value that the model offers, that the step itself holds or that the next step can open. The message names the setting and says what to do. See [which settings go out](SPEC-engine.md#settings-that-only-some-models-take). |
| `file-not-opened` | A `model3d` step makes a kind of file that the next step cannot open. It runs all the same, because the file can be saved. The message says what to change. See [the format](SPEC-engine.md#what-a-3d-model-is-given). |
| `output-missing` | The paid answer lacks what the step was set to give, such as times, speakers or a 3D file. The rest of it is handed on. |
| `image-resized` | A picture was too large to send, or larger than the model takes, so a copy with fewer pixels went out. The message has both sizes. |
| `qr-colors` | The colors of a [`qr`](SPEC-engine.md#qr-codes) were too close to scan and were moved apart, or the code is light on dark, which some scanners cannot read. |
| `audio-trimmed` | Only the first part of a sound went out, because the provider takes no more for this model, or because it is enough to copy a voice. The message has the seconds that were used. |
| `sound-reduced` | A sound was too large, so a [smaller copy](SPEC-engine.md#sounds-that-share-a-request) in mono went out, or was made. The message has the rates. |
| `text-cut` | The parts of a [long text](SPEC-engine.md#a-long-text-to-speak) could not be joined, so only the first ones are read out. The message says how many characters that is. |
| `parts-kept` | The run ended with [paid parts](SPEC-engine.md#paid-parts) of an unfinished step. The message names the folder. The same command with the same `--out` uses them. Only the command line has this one. |
| `not-finished` | A `circuit`, `case` or `program` is done, but a check failed or could not be made, something that was asked for is missing or could not be judged, or nobody compared it with the request. The message is the first line of its report. See [what that means](SPEC-engine.md#a-circuit-board-and-its-case), also [for a program](SPEC-engine.md#the-program-of-a-board). |
| `download` | A file beside the main result, or one of several pictures, could not be collected. Its link is in `url`. The step still counts as done. |
| `graph` | Another remark about the graph. |

## Progress events

The libraries call your function while a run works. Each event has a type, the step's id and its name.

| Type | When | More fields |
| --- | --- | --- |
| `node-start` | A step begins. | — |
| `node-progress` | A remark, such as a picture made smaller. Every warning of a step is one too. | `message` |
| `node-live` | A step in which a model writes code is coming along. It may come several times a second. Optional: an executor that does not stream answers sends none. | `stage`: `write`, `look`, `repair`, `again` or `change`, and for `circuit` and `case` also `plan` (the list of what is asked for) and `compare`. When known: `usual` (seconds of the whole step, from and to), `round`, `rounds`, `passed`, `checks`, `thinking` (words), `lines`, `code` (the last few lines), `picture` with `label` |
| `node-run-id` | The provider accepted a job, or the step waits for one that an earlier run paid for. Store the id. | `runId` |
| `poll` | A status check was answered. | `runId`, `status`, `elapsedMs`, `queuePosition` when known |
| `prompt-trimmed` | A prompt was shortened. | `from`, `to`, `cap` |
| `node-done` | A step finished. | `ms`, `costUsd` |
| `node-gated` | A gate answered no. | `message`, `yes`, `costUsd` |
| `node-skipped` | A step was left out, or failed with `onError: "skip"`. | `reason`, and `gatedBy`, `error`, `code` when they apply. `byRunIf: true` when [`runIf`](SPEC-engine.md#run-only-if) said no, and not the route |
| `node-error` | A step failed. | `error`, `code` |

JavaScript writes the fields as above. Python uses the same words with underscores (`node_id`, `cost_usd`), and names the remark `node-note`. Rust has an `Event` type with these names.

## Known differences

This is the only list. Anything else that differs is a bug.

| Topic | JavaScript | Python | Rust |
| --- | --- | --- | --- |
| Without `--json`, `run` prints on stdout | the same JSON report | text for people | its older JSON report, with files as `data:` URLs |
| A saved file in the report | path | `{"url", "mime", "file"}` | path |
| A result in `outputs` that cannot be saved | `null` | the same object, with `file` and `mime` as `null` | `null` |
| `--json` without `--out` | saves to `./noodle-out` | saves nothing and gives the file in `url` | saves to `./noodle-out` |
| Stderr with `--json` | no progress | no progress | the id of each job once it is submitted, so that a paid job can be found when the program is killed |
| A `data:` URL whose base64 text is cut off or has characters that do not belong in it | what can be read of it counts | cut off: refused, other characters: skipped | refused |
| Lists and objects inside each other in a graph file | at most 512 deep, else `invalid-json` | at most 300 deep, else `invalid-json` | as in JavaScript |
| The wording of a message | that of this specification, where it quotes one | the same where a quote stands here. Elsewhere the words can differ, never the code, the step or the exit code | as in Python |
| Extra keys in the report | `nodeType` in the error about a step type that it does not know | `node_id` and `payment_id` beside `nodeId` and `paymentId` | — |
| The steps `circuit`, `case` and `program` | yes. A page brings the circuit kit for the first two as a function | no, `unknown-node-type` | no, `unknown-node-type` |
| `outputs` of a refused run | empty | every key with `null` | empty |
| `--timeout N` | milliseconds, the same as `--timeout-ms` | seconds. `0` starts no work | not there. Use `--timeout-ms` |
| `--env-file` | Use `nanoodle -- run`, `nanoodle -- inspect` or `node -- bin/nanoodle.mjs`. Without the separator Node.js also reads the file and can exit 9 before the CLI prints a report. | the other variables of the file are used as well | — |
| Pay per run without an account (x402, `--pay`) | yes, with a QR code | yes | no |
| SIGHUP that was ignored at the start | Node.js forgets it. It is noticed when the parent process ignores SIGHUP, and for `nohup` started from bash, zsh or ksh. | stays ignored | stays ignored |
| Cost estimate before a run | yes, `estimateGraphCost` | yes, `estimate_graph_cost` | no |
| The estimate for a video model whose price in the catalog is only a minimum or a part of the real one | the price in the catalog, with a guess that says so when it is a minimum | for nine of them the price per second that was measured | — |
| Pixels after a picture was decoded or resized, except by [the rule for PNG](SPEC-engine.md#how-pictures-are-drawn) | those of ffmpeg, libvips and libavif | Pillow's. A few levels apart, more at the edges between colors of a JPEG | its own. A few levels apart, more at the edges between colors of a JPEG |
| A picture near the [limit of a request](SPEC-engine.md#size) that is encoded again | each encoder makes another size of the same picture. So one executor can send it as it is where another makes it smaller, or refuses it with `body-too-large` | the same | the same |
| The sound of `soundtrack` with `keepSound`, and of `overlayvideo` with `sound` “both” | — | a sample may differ by one step before it is encoded, and the encoder makes more of it | the same |
| A Motion director answer in one of [these rare forms](SPEC-motion-diff.md#what-may-differ) | as Patchling reads it | it can be refused where JavaScript applies it, or the other way | the same |
| The pictures of `depthshift` | — | a color value may differ by one before the film is encoded, and the encoder makes more of it | the same |
| Slice 3D: the last digits of the sizes in the `layout`, and single points on the edge of a layer in the sheet, mostly for a model that moves | — | may differ | may differ |
| `--input` with a value that is no picture, for the `image` of a `model3d` whose model takes no picture, which the list of inputs leaves out | `unknown-input` | `invalid-input` | `unknown-input` |
| The `image` of a `model3d` that the list of inputs leaves out, named without its step, as in `--input image=@a.png` | `unknown-input` | taken, when no input in the list has that name | `unknown-input` |
| A local step with a good link on one port, and on another a link that cannot be one, such as `http://` | it may download the first before it fails | it may fail at once | it may fail at once |
| A picture without see-through pixels that is made smaller to fit into a request | a JPEG. A PNG stays one when the optional package `sharp` is missing | a JPEG | a JPEG |
| A video wired where a picture belongs, in a local step other than `lettering`, `vlettering`, `particles`, `animate2d`, `transitionimage`, a `qr` that Chromium draws and the `sheet` of `sprite-stack-render`, and for the `mask` of `inpaint` | its first picture is used | `media-failed` | its first picture is used |
| Line breaks inside an uploaded form field | sent as CRLF | sent as they are | sent as they are |
| A Slice 3D step with two problems, such as a bad model and a bad palette | either problem may be named first | either problem may be named first | either problem may be named first |
| A picture count that is far too large to be real, such as 1e300 | sent as it is | sent as it is | sent as the largest whole number it can hold |
| A number too large to be one, such as 1e400, in the JSON that Split text reads | `Infinity` | `Infinity` | `null`, so the name counts as missing |
| Half of an emoji in an answer | stays half | stays half | becomes U+FFFD |
| White space around a saved link in `inspect` | shown | shown | left out |
| An object that a step hands on as JSON text | keys that are whole numbers come first. Numbers beyond 2^53 are rounded | its own order. Numbers beyond 2^53 are rounded | its own order. Whole numbers up to 2^64 stay exact |
| Longest wait for a video job | none | none | 60 minutes |
| Extra commands | `init` writes a starter workflow | none | `load` counts steps and lists problems |
| Names in the library | `costUsd` | `cost_usd` | `cost_usd` |
| Runs in a browser | yes, `nanoodle/browser` | no | no |
