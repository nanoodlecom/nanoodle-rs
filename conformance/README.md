# Conformance kit

nanoodle-js, nanoodle-py and nanoodle-rs run the same saved graphs. This folder checks that they do it the same way: the same requests, step statuses, outputs, cost and error codes. It drives a command line, so it works for an executor in any language.

The originals live in nanoodle-js. The other repos hold byte-identical copies.

| File | What it is |
| --- | --- |
| `run.mjs` | The runner. Node 22 or newer, no packages. |
| `lib/schema.mjs` | Checks the full JSON report of each run and inspection against `docs/report.schema.json`, including nested outputs. |
| `cases/**/*.json` | The cases. |
| `estimates/*.json` | Prices that a cost estimate has to give. The command line does not print one, so each repo with an estimate has a small test that reads them. |
| `nodes.json` | Every node type with its ports, wireable fields, defaults, limits, required inputs and the programs it needs. |
| `gen-nodes.mjs` | Writes `nodes.json` from the JavaScript source (nanoodle-js only). `--check` says if it is out of date. |
| `sync.mjs` | Writes `MANIFEST.sha256`, copies the shared files to another repo, checks copies. |
| `run.test.mjs` | Tests of the runner itself (`node --test`). |

## Run it

```sh
node conformance/run.mjs --cmd "node -- bin/nanoodle.mjs"
node conformance/run.mjs --cmd "PYTHONPATH=./src python -m nanoodle"
node conformance/run.mjs --cmd "target/release/nanoodle-rs" --lacks x402,estimate
```

Give several commands to get a table:

```sh
node conformance/run.mjs --cmd "node -- ../nanoodle-js/bin/nanoodle.mjs" --name js --cmd "target/release/nanoodle-rs" --name rs
```

| Option | Meaning |
| --- | --- |
| `--cmd "..."` | Command to test, without `run` or `inspect`. Repeat to compare. Paths in it that hold a `/` are made absolute, and leading `NAME=value` words set its environment. No shell is used. |
| `--name NAME` | Short name for the `--cmd` before it. |
| `--lacks a,b` | What the `--cmd` before it cannot do. Placed before any `--cmd`, it applies to all. Those cases are reported as skipped. |
| `--filter TEXT` | Only cases whose id contains TEXT. Repeat for more. |
| `--jobs N`, `--cases DIR` | Cases at a time, and another case folder. |
| `--coverage` | Fail unless every runnable type in `nodes.json` finished with `done` in a passing run of each command. Counts successful graph and graphFile cases. Use with a complete kit and all media tools. With `--json`, each type maps to a case id or null. |
| `--slow` | Also run the cases marked `slow`, which take minutes. |
| `--list`, `--json` | List the cases, or print one JSON object. |
| `--show` | Print each report and every request. Useful when writing a case. |
| `--keep` | Keep the temporary folders. |

Exit code: 0 all passed or skipped, 1 something failed or no case matched, 2 wrong options.

Game, Draw 2D, Build 3D and the browser rendering cases need Chromium. The kit looks for `NANOODLE_CHROME`, then `CHROME_PATH`, installed Chrome on Linux and Chromium on PATH. An explicit `NANOODLE_CHROME` must be an executable file. The kit skips browser cases if it cannot find a browser. With `--coverage`, missing node types still fail the check. To check ffmpeg builds that have no libx264, run `--filter media/` once with such a build first on PATH.

No provider is called. Each case gets its own mock on 127.0.0.1, an empty home and working folder, and an environment without your keys. Proxy variables point at a trap that reports requests to real addresses. A program that ignores proxy variables gets past the trap, but it only ever has the key `test-key`.

Use `--cmd "node -- bin/nanoodle.mjs"` for the JavaScript source or
`--cmd "nanoodle --"` for the installed CLI from version 0.34.1.
The separator stops Node from handling `--env-file` before Nanoodle starts.
Without it two file error cases can exit 9 without a JSON report.

When using `runAll` from JavaScript, pass `show: "contract"` to compare a
small set of cases across executors. This keeps full reports, the request
content type, authorization scheme and names of custom headers. It omits
credential values. The command line's `--show` shortens long reports for display.

## A new executor

It needs this command line:

```
<cmd> run GRAPH --json --base-url URL --api-key KEY --out DIR [--input k=v]... [--set k=v]... [--save-step ID]...
      [--timeout-ms N] [--submit-timeout-ms N] [--max-concurrency N] [--poll-interval-ms N] [--catalog FILE]
<cmd> inspect GRAPH --json
```

It prints exactly one JSON object on stdout and exits with 0 (success), 1 (failed), 2 (wrong usage) or 130 (interrupted). The report is described in `docs/SPEC-report.md`. Start with `--filter smoke/`.

## A case

```json
{
  "note": "a wired prompt reaches the model, and the picture is saved",
  "graph": {
    "nodes": [
      { "id": "t", "type": "text", "name": "Topic", "fields": { "text": "a fox" } },
      { "id": "i", "type": "image", "name": "Poster", "fields": { "model": "m1" } }
    ],
    "links": [{ "id": "1", "from": { "node": "t", "port": "text" }, "to": { "node": "i", "port": "prompt" } }]
  },
  "inputs": { "Topic": "a cat" },
  "assets": { "pic": { "png": [8, 6, "#ff0000"] } },
  "routes": [
    { "method": "POST", "path": "^/v1/images/generations$", "json": { "data": [{ "b64_json": "{{b64:pic}}" }], "cost": 0.02 } }
  ],
  "expect": {
    "statuses": { "t": "done", "i": "done" },
    "outputs": { "Poster": { "$media": "image/png", "width": 8, "height": 6 } },
    "costUsd": 0.02,
    "costExact": true,
    "requests": [{ "method": "POST", "auth": true, "body": { "model": "m1", "prompt": "a cat" } }]
  }
}
```

A file holds one case, or a list of cases that each have a `name`. The id is the path without `.json`, plus `#name` in a list. An unknown key is an error.

### Input

| Key | Meaning |
| --- | --- |
| `name`, `note` | Name in a list. What the case is about. |
| `command` | `"run"` (default) or `"inspect"`. |
| `graph` | The graph. Or one of `graphFile` (path beside the case), `graphText` (raw file text, for broken JSON), `graphArg` (used as the GRAPH argument, for share links and missing files). A file is written with JavaScript number spelling, so use `graphText` when `1.0` must stay `1.0`. An item `{ "$repeat": [1, 100], "id": "n{{n}}", ... }` in `nodes` or `links` stands for many; `{{n}}` is the number and `{{n-1}}` the one before. |
| `inputs`, `settings` | Become `--input k=v` and `--set k=v`. Use `"@{{file:pic}}"` for a file. |
| `catalog` | Model catalog object, passed as a file with `--catalog`. |
| `timeoutMs`, `submitTimeoutMs`, `maxConcurrency`, `pollIntervalMs` | The matching flags. Polling defaults to 20 ms. `null` leaves the flag out. |
| `saveSteps` | List of ids for `--save-step`. |
| `apiKey` | Default `"test-key"`. `null` leaves the flag out. |
| `baseUrl` | Default `"{{base}}"`. `null` leaves the flag out. `"http://provider.example"` plays a provider that is not on this computer: its routes and requests have the `origin` `"provider.example"`. |
| `env` | Extra environment variables. |
| `longTemp` | `true` gives the executor a temporary directory too long for a Chromium socket on Unix. |
| `args` | Extra arguments at the end. |
| `argv` | All arguments after the command, replacing everything above. `{{graph}}` is the graph file. |
| `requires` | What the case needs: `ffmpeg`, `h264` and `chrome` are looked for on this computer. `h264-fallback` is an H.264 encoder besides libx264. Any other word is a feature a command can opt out of with `--lacks`. The words are `x402` (paying an invoice), `estimate` (cost estimates), `short-links` (following a short share link), `streams` (asking a chat model for a streamed answer) and `circuit-kit` (the steps `circuit` and `case`, with the stand-in kit from `cases/media/fixtures`, and `program`, which needs no kit). `estimate` has no case so far. |
| `hide` | Programs to take off PATH: `["ffmpeg"]` (also hides ffprobe), `["chrome"]`. |
| `programs` | `{ "ffmpeg": "#!/bin/sh\n..." }`: shell scripts put first on PATH, to act as a stuck or limited program. `{{real:ffmpeg}}` is the path of the real one. Skipped on Windows. |
| `interrupt` | `{ "requests": 1, "delayMs": 100, "signal": "SIGINT" }`: send the signal this long after that many requests. With `"file"` instead of `requests`, after that file appears (a stand-in program can make it). A list sends several, one after the other. |
| `ignoreHangup` | `true` starts the command from a shell that ignores SIGHUP, so it inherits that as it would from `nohup`. |
| `stdio` | `{ "stderr": "closed" }`: the reader of that stream goes away at the start. `"full"`: every write to it fails, as on a full disk (Linux). With `stdout`, use `"stdout": "any"` in `expect`. |
| `killAfterMs` | Default 60000. |
| `serial` | `true` runs the case alone, for tests of timing. |
| `again` | `true` runs the command a second time, with `--out` in another folder. It has to end with the same exit code and send exactly the same requests, byte for byte. Everything else is checked for the first run only. A route's `times` counts both. |
| `then` | The expectations of a second run of the same command, with the same `--out`. It is not interrupted, and its requests are checked on their own. A route's `times` and `turns` go on from the first run. |
| `slow` | `true` for a case that takes minutes. Skipped without `--slow`. |

### Tokens

These work in every string of the graph, inputs, settings, catalog, arguments, environment, responses and expectations:

`{{base}}` the provider, `{{other}}` a second origin, `{{closed}}` an address where nothing listens, `{{basePort}}`, `{{otherPort}}`, `{{out}}` the output folder, `{{files}}` the folder with the case's files, `{{graph}}` the graph file. For an asset called `pic`: `{{data:pic}}` a data URL, `{{b64:pic}}` plain base64, `{{text:pic}}` its text, `{{file:pic}}` a path.

### Assets

`"assets": { "name": { ... } }` with one of:

| Content | |
| --- | --- |
| `"png": [width, height, color]` | Color `#rrggbb`, `#rrggbbaa` or, for large files that do not compress, `"noise"` (some of it see-through) or `"opaque-noise"`. |
| `"wav": { "seconds", "rate", "channels", "hz" }` | Defaults 1, 8000, 1, 440. `"level": [8000, -4000]` in place of a tone holds one 16-bit sample for each channel all the way. |
| `"mp4": { "width", "height", "fps", "seconds", "color", "audio" }` | Defaults 64, 64, 10, 1, a test pattern, false. Adds `h264` to the requirements. |
| `"ffmpeg": [arguments], "ext": "mp3"` | Made by ffmpeg. The output file is added for you. |
| `"bytes": N`, `"text"`, `"json"`, `"base64"` | N filler bytes, or the content itself. `"repeat": N` repeats the text. |
| `"fixture": "../fixtures/x.glb"` | A file, relative to the case file. `"swap": { "old": "new" }` replaces the first `old` in it. It must be there. |

`mime` and `ext` override the type and extension.

### Routes

The first route that fits answers. Without one the answer is 404 and the case fails.

| Key | Meaning |
| --- | --- |
| `path` | Required. Regular expression on path and query. |
| `method`, `origin` | `origin` is `"base"` or `"other"`. Left out, both fit. A host name such as `"files.example"` plays that host for requests to `http://files.example/`, which arrive through the proxy variables. |
| `match` | Regular expression on the raw body. |
| `body` | A matcher on the JSON body, for what a regular expression cannot see, such as the size of a picture. |
| `header` | `{ "range": "^bytes" }`: regular expressions on request headers. |
| `times` | Use the route this many times, then go on to the next one that fits. |
| `status`, `headers` | A header set to `null` is removed. |
| `json`, `text`, `base64`, `asset` | The body. `asset` is an asset name and sets its content type. |
| `say` | A chat model's answer with this text. `cost` is its price, 0.01 unless set, or `null` for none, and `reasoning` its thinking. With `"stream": 900`, a request with `"stream": true` gets it in pieces of 900 characters, as server-sent events with the price in the last one. Others get it whole. |
| `turns` | A list of answers, one for each use of the route: a model that answers differently from turn to turn. An item is the text for `say`, or an object with any of these keys, which go before those of the route. After the last item the route is used up, so one request too many fails the case. |
| `events` | A list of server-sent events, objects or text such as `"[DONE]"`. For a stream that goes wrong. |
| `slice` | `[from, to]`: only these bytes of the body. |
| `redirect` | Location, with status 302 unless `status` is set. |
| `holdFor` | Do not answer until this many requests have arrived in all (15 s at most). |
| `delayMs` | Wait before answering, after `holdFor`. |
| `hang`, `reset` | Never answer. Drop the connection. |
| `truncate` | Send this many bytes of the body, then drop the connection. |
| `drip` | Send the body one byte at a time, this many ms apart. Something always arrives, so only a limit on the whole answer ends it. |
| `stall` | Send this many bytes of the body, then nothing more. The connection stays open. |
| `record` | `false` leaves these requests out of the request checks and of `maxInFlight`. Use it for downloads of finished media. |

### Expectations

All are optional. Values are compared as described under Matching.

| Key | Meaning |
| --- | --- |
| `exit` | Default 0. A case that should fail must say so. `"any"`: any code, as long as no signal or crash ended it. |
| `statuses` | `{ "id": "done" }`: `done`, `error`, `skipped` or `gated`. |
| `nodes` | Parts of the node records, such as `{ "a": { "costUsd": 0.01, "runId": "r1", "gatedBy": "d" } }`. |
| `outputs` | By output name. Names left out are not checked. |
| `outputKeys` | The complete list of output names, in any order. |
| `costUsd`, `costTolerance`, `costExact` | Give the total as a nonnegative number in `costUsd`. Set its tolerance separately in `costTolerance` (default 1e-9). Both numbers must be finite. |
| `errors` | The complete list, in order: `[{ "nodeId": "a", "code": "http" }]`. Compare codes, not messages. |
| `runError` | `null`, a code, or an object. |
| `refused` | The run is refused before it starts: no step records, no cost, `costExact` true and no request. Give the id of the step to blame, and `errors` must hold just that step with the code of `runError`, and the message must name the id. Give `true` when it is not about one step. Needs `exit` and `runError`. |
| `gated`, `promptTrims` | The complete list, as ids or objects. |
| `warnings` | A count, or the complete list of codes in any order. To look for one among others: `"report": { "warnings": { "$contains": { "code": "input-dropped", "nodeId": "v" } } }`. |
| `report` | Part of the whole report. Use it for `inspect` and for the remaining keys. |
| `files` | The complete list of files saved under `--out`, in any order, as media matchers. |
| `requests` | The complete list of requests, in any order. `"ordered": true` checks the order of arrival too. |
| `requestCount` | A number or `{ "min", "max" }`. |
| `forbidden` | Requests that must not appear. |
| `maxInFlight` | Most requests open at once: a number or `{ "min", "max" }`. |
| `connections` | Connections opened to `{{base}}`. |
| `noCredentialsAtOther` | `true`: no authorization header, key header or cookie of any kind reaches `{{other}}`. |
| `outside` | Real hosts it tried to reach, such as `["nano-gpt.com:443"]`. Default none. |
| `allowUnrouted` | `true`: requests without a route do not fail the case. |
| `stdout` | `"json"` (default), `"optional"` (empty or JSON, the default for exit 2), `"empty"` or `"any"`. When a case says `"optional"`, the checks of the report apply only if there is one. |
| `stdoutText`, `stderr` | A matcher on the text. With `stdoutText`, stdout need not be JSON. |
| `clean` | `true`: nothing is left in the temporary folder and no program keeps running (found on Linux; elsewhere only in the same process group). |
| `elapsedMs` | A number range for the whole command, start included. |

Counts and their bounds must be nonnegative safe integers. This covers `requestCount`, `connections`, `maxInFlight` and `times`. An unordered request can use `"times": { "min": 1 }` for one or more matches or `"times": { "max": 2 }` for zero to two. Ordered requests and routes take an exact count. Omit `times` on forbidden requests and individual turns.

A request expectation has `method`, `path` (exact text with the query, or a matcher), `origin` (default `"base"`), `headers` (lowercase names), `auth` (whether any key header was sent), `times` (one by default) and one body check.

- `body`: these keys must match and others are ignored.
- `bodyExact`: no other keys at any depth.
- `bodyText`: the raw text, for number spelling and key order.
- `form`: multipart fields. A file field takes a `$media` matcher. A field that is sent more than once is a list.

Every case also checks, without asking: the report has the agreed shape, warnings are `{ code, message, nodeId?, url? }`, there is no `unfetched` key, the query of a lost link (`url` of an error or warning) is in no message and not on stderr, codes are lowercase words with dashes, a skipped step that is no comment has the `skipReason` `branch`, `gated` or `error`, a failed `inspect` has empty lists and a `runError`, `runError` is null exactly when the exit code is 0 and has the code of the first cause in `errors` (never `upstream-failed`), `costUsd` is the sum of the steps, every failed step is in `errors`, `test-key` never reaches `{{other}}` and is never printed, whole numbers in request bodies have no `.0`, and nothing outside the mock is contacted.

### Error status and cost

Many cases turn on one rule. A request that fails after it was sent makes `costExact` false, unless its answer names a price in the headers, which is counted, or its status is 401, 402, 403 or 404, which the provider refuses before any work. A request that never left (connection refused) changes nothing.

### Matching

A plain value must be equal. Numbers compare by value, and `1` is not `"1"`. An object lists the keys to check. A list must have the same length and order. An object with a `$` key is a rule:

| Rule | Meaning |
| --- | --- |
| `{ "$re": "^a" }` | Text that fits the regular expression. |
| `{ "$near": 0.3, "$tol": 0.01 }`, `{ "$min": 1, "$max": 5 }` | Numeric matchers. `$near` takes a number and `$tol` takes a nonnegative tolerance. |
| `{ "$any": true }`, `{ "$absent": true }`, `{ "$none": true }` | Present. No such key. Null or no such key. |
| `{ "$type": "string" }` | `string`, `number`, `boolean`, `object`, `array`, `null`. |
| `{ "$len": 3 }` | Length of text, list or object. Also `{ "min", "max" }`. |
| `{ "$contains": x }` | A list with an item like x, or text that includes x. A list of x means all of them. |
| `{ "$unordered": [...] }` | The same items in any order. |
| `{ "$oneOf": [...] }`, `{ "$not": x }` | |
| `{ "$json": x }` | Text that holds JSON like x. |
| `{ "$exact": x }` | No keys beyond those in x, at any depth. |
| `{ "$media": "image/png", ... }` | A media file: a data URL, a saved path, `{ "file" }` or an uploaded form file. |

For range fields such as `elapsedMs`, `requestCount`, `$len` and media measurements, give an inclusive `min`, `max` or both. For example, `"elapsedMs": { "max": 8000 }` permits up to eight seconds and `"lag": { "min": 0.44, "max": 0.56 }` permits half a second with a margin of 0.06 seconds. Range keys have no `$` prefix. All bounds and tolerances must be finite.

Rules in one object must all hold. `$media` takes a type, `"image/*"`, `"*"` or a list, plus any of `width`, `height`, `seconds` (with `tol`, default 0.1), `frames`, `codec`, `audio` (true or false), `rate`, `channels`, `bytes` (size), `same` (`"{{data:pic}}"`, identical bytes), `filename` and `pixels` (`[[x, y, "#rrggbbaa", tolerance, picture]]`, tolerance 2 and picture 0 by default), `samples` (`[[second, channel, level, tolerance]]`: the 16-bit sample there, tolerance 2 by default), `pixfmt` (of a PNG `rgba` when it has alpha), `peak` (loudest sample in dB, give or take 1), `lag` (seconds the picture starts after the sound) and `qr` (a [QR code](#qr-codes) in it). Sizes accept `{ "min", "max" }`. Video, and audio other than WAV, need ffprobe, so add `"requires": ["ffmpeg"]`.

An output that does not exist is null in one executor and missing in another. Use `{ "$none": true }`.

Use `"glb": { "animations": { "$contains": { "name": "Speech" } } }` in a `$media` matcher to check the first JSON chunk of a glTF 2.0 binary with the same rules. This reads neither external buffers nor images.

#### QR codes

`"qr": { "text": "https://nanoodle.com", "at": [121, 121], "cell": 27, "size": 29 }` reads the code back, by the standard and not by how the step draws it. `at` is the corner of its first square, `cell` the pixels of a square and `size` the squares of a side, all without the empty border. It reads bytes in sizes of up to 97 squares.

`version`, `level` (`"H"`), and `mask` (0 to 7) are compared when they are given. `flaws` counts the wrong squares in the fixed parts and the wrong bytes that the code could repair. It has to be 0 unless the case says otherwise, such as `{ "max": 20 }` for a code that is drawn in a material.

## Prices

A file in `estimates/` is named after a list of the catalog: `video`, `image`, `model3d`, `audio` or `chat`. Each entry has a `name`, a `note`, the catalog row in `model`, and `steps`:

```json
{ "type": "vedit", "fields": { "model": "m1", "prompt": "p", "duration": "6" }, "wires": { "video": "vupload" }, "usd": 1.2, "basis": "catalog" }
{ "note": "ten minutes", "type": "transcribe", "fields": { "model": "m" }, "wires": { "audio": { "type": "aupload", "fields": { "duration": 600 } } }, "usd": 0.1, "basis": "catalog" }
```

`wires` gives, for each port, the step to connect to it: the type of an upload step (`upload`, `vupload`, `aupload` or `mupload`), or an object with its type and `fields`. For a setting that is a `text` or a `choice`. With only the type the step is empty and has `optional: true`, and still counts as filled. A picture is a PNG that ends after its header, which has the size. An `image` step gives the `output` that is named beside its `fields`, and `row` is the catalog row of its model in the list `image`. Such a step can have `wires` of its own. `usd` and `basis` are what the estimate says for the step when the catalog has only these rows, the one in `model` in the list that the file is named after. `tests/estimate-cases.test.mjs` runs them for JavaScript.

## Add a case

1. Write the graph, the routes and `"expect": {}` in a file under `cases/<topic>/`.
2. Run it with `--filter <id> --show` and read the report and the requests.
3. Write down what the contract says should happen, not what the executor happened to do.
4. Break an expectation on purpose once and see it fail.
5. Run it against all three executors, then run `node conformance/sync.mjs`.

Keep a case to one point. Computers are sometimes ten times slower than yours, so do not count on speed: use `holdFor` to line requests up, `hang` for an answer that must not arrive, and time limits of 2 seconds or more when the request has to be sent first. A case about the submit limit sets `submitTimeoutMs` and answers later than that; it does not wait minutes. Check codes, not wording; check a message only for a fact it must hold, such as the job id.

## Keep the copies equal

```sh
node conformance/sync.mjs --to ../nanoodle-py --to ../nanoodle-rs   # write the manifest and copy
node conformance/sync.mjs --check                                   # in any repo
```

This covers this folder except hidden folders inside it, `docs/SPEC-*.md`, `docs/report.schema.json` and the pages that steps draw with: `src/page-assets` and `src/render3d-assets`, which the Python package has as `src/nanoodle/page_assets` and `src/nanoodle/render3d_assets`. The manifest has the paths of nanoodle-js. Hashes cover exact bytes, so git must not convert line endings on Windows. The `.gitattributes` in this folder does that for the folder itself. Each repo also needs these lines in its own `.gitattributes`, with its own paths:

```
docs/SPEC-*.md -text
docs/report.schema.json -text
src/page-assets/** -text
src/render3d-assets/** -text
```
