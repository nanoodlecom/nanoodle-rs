# How a run works

The JavaScript, Python and Rust executors run a workflow in the same way: the same requests, step statuses, outputs, cost and error codes. This page says what that way is. The [conformance kit](../conformance/README.md) checks it with more than 2,500 cases. The [known differences](SPEC-report.md#known-differences) are listed in one place.

Three rules come before all others:

1. **Money.** A run that is sure to fail sends nothing. A request that can bill is sent once. A result, a price or a job id that was paid for is never dropped.
2. **Keys.** Your provider key goes to the provider address you set, and nowhere else.
3. **Honest totals.** When a price is unknown, the report says so.

## Order

1. **Load.** Read the file or link, apply [older spellings](SPEC-format.md#older-files), collect warnings.
2. **Check.** Look for everything that is sure to fail. See [checks](#checks-before-a-run).
3. **Run.** A step starts when all its wires have settled. It does not wait for unrelated steps.
4. **Collect.** Steps without an outgoing wire are the outputs.
5. **Save.** The command line writes files and prints the report.

At most 32 steps work at the same time (`--max-concurrency`). A step that waits for another one does not count. A step that waits for a job at the provider does. When more steps are ready than may work, nothing says which goes first.

Lists in the report follow the graph, not the clock. The order is topological: a step comes after the steps it depends on. Ties go breadth first, then by position in the file.

## Checks before a run

These stop the run with exit code 1, no request and a cost of 0. When one step is to blame, the error has its id. A run with several of these problems tells one of them. Which one is up to the executor.

| Problem | Code |
| --- | --- |
| A load problem such as an unknown type, a loop or a bad wire | [the load codes](SPEC-format.md#what-the-loader-refuses) |
| A name that fits no input or setting, or several | `unknown-input`, `unknown-setting`, `ambiguous-name` |
| An input or setting that a wire supplies, or that belongs to a locked step | `wired`, `locked` |
| A list or object where text belongs, or something that is not a file | `invalid-input` |
| A setting that cannot be read or is out of range, `extraJson` that is not a JSON object, a LoRA link or CivitAI id that cannot work | `invalid-setting` |
| A time limit that is not a number of milliseconds from 0 to 2147483647 | `invalid-timeout` |
| A model step without a model | `no-model` |
| Required text or media that is neither wired, saved nor supplied | `missing-input` |
| A song model that needs [lyrics](#sound), and there are none | `missing-input` |
| A [`url`](SPEC-format.md#public-links) of an Image, Audio or Video input that is no full `https` link, or that only your own computer or network can open | `invalid-input` |
| A picture, sound, video or 3D file saved as a data URL without any content, or a saved `game` that is neither a page nor a link, unless a game is wired in | `invalid-input` |
| A [document](#documents) that cannot be read, is too large, or is a PDF whose text is wired | `invalid-input`, `body-too-large` |
| A `split` without names, or one whose [text is known](#split-text) and lacks what it takes | `invalid-setting`, `missing-input`, `invalid-input` |
| A picture that is [known](#pictures-that-are-known-before-the-run) to have no see-through parts for a `mask` that goes by transparency, or to be too small for a [`qr`](#qr-codes) | `media-failed` |
| Words for `lettering` that are [too many](#lettering-and-texture-maker-recipes), or a text that is too long for a [`qr`](#qr-codes) | `invalid-input` |
| Words for `vlettering` that all [start after the film ends](#video-lettering) | `invalid-input` |
| A `finish` of `vlettering` that does not exist | `invalid-setting` |
| A Choice without options, a pick with fewer than two pictures, fewer than two labels or levels | `missing-input` |
| A picture, sound, clip or document wired to a model that the [catalog](#catalogs) says cannot take it | `unsupported-model-input` |
| Media in the graph that is [too large](#size) for `llm`, `remix`, `transcribe` or `inpaint` | `body-too-large` |
| A sound or clip in the graph for `llm` whose [type](#sounds-and-clips-for-a-chat-model) is unknown | `invalid-input` |
| Wires of a video step that its model cannot work with, or a model that needs a price quote | [the codes for video steps](#the-extra-inputs-of-a-video-step) |
| A [text wire into a setting](#text-wires-into-settings) that cannot work | `invalid-setting` |
| A [voice sample](#a-voice-sample) that the model of a `tts` step cannot use | `unsupported-model-input` |
| No voice sample for a `tts` model that has no other voice | `missing-input` |
| No API key, and a step calls the provider | `no-key` |
| A program that a step always needs is not installed, or Chromium when an [SVG](#svg) is sure to come | `missing-tool` |
| `--out` cannot be written | `output-save-failed` |

A wire decides, also when it brings a blank. So an `upload` without a file that is marked `optional` leaves the port it is wired to empty: `image` and `mask` of `inpaint` and `image` of `model3d` are then missing, although the step holds a picture of its own. That is known before the run, and the run is refused before an earlier step is paid.

**What a wire brings** is known when it comes from a `text`, a `choice` or the `text` of a `dupload` without a wire of its own, and is the only wire into its port. The `document` of such a `dupload` is known too. That counts for the `model` of every step, which is then checked as if it was saved there, [fitted](#settings-when-a-wire-names-the-model), for the [settings of a model](#text-wires-into-settings), and for [`vlettering`](#video-lettering), [`dupload`](#documents) and [`split`](#split-text). A text that leaves the field [alone](#wires-that-leave-a-field-alone) does not count as a wire.

Not checked in advance, because the step may never run or the value is not known yet:

- a step with `onError: "skip"`
- a step behind a gate or on a route
- a field that any other wire supplies

Such a step is checked when its turn comes. A missing key is an exception: it always stops the run.

## Step statuses

| Status | Meaning |
| --- | --- |
| `done` | It worked. |
| `error` | It failed, or a step it depends on failed. |
| `gated` | A Decide gate that answered no. It ran and may have cost money. |
| `skipped` | It did not run, or it failed with `onError: "skip"`. `skipReason` says why: `gated`, `branch` (also for [another kind of result](#custom-endpoints) of a custom endpoint) or `error`. A comment is always `skipped`, without a reason. |

### Failures

- A failed step also fails the steps that depend on it, with the code `upstream-failed`. They send nothing.
- Other lanes go on. A step that is already running is not stopped, so its result and price are kept.
- The run fails when an output failed. A failure that no output depends on is only listed in `errors`.
- The code of the run is the code of the first step that broke, not `upstream-failed`.

With `onError: "skip"` on a step:

- Its failure is listed in `errors`, but its status is `skipped`. Its price and job id are kept.
- Its wires deliver nothing. Steps after it use their other inputs or their saved values.
- A step whose every wire comes from such failures fails with `inputs-skipped`.
- A run in which every output was lost this way fails. The run then has the code of the original failure.
- It does not hide a time limit of the whole run, or Ctrl-C.
- It does nothing on a Decide with `branch`, because both routes would be lost.

Any other value of `onError` means nothing.

### Gates and routes

A `decide` step in yes/no mode can control what follows.

| Switch | Answer yes (0.5 or more) | Answer no |
| --- | --- | --- |
| `gate: true` | Steps after it run. | The step is `gated`. Everything after it is `skipped` and costs nothing. |
| `branch: true` | Steps wired to `yes` run. | Steps wired to `no` run. |

- A closed gate is a result, not a failure. The run succeeds. The output it held back is `null`.
- On a route, the chosen port passes on the text that was judged. When there was none, it has only the answer, `yes` or `no`, which [leaves a filled-in field alone](#wires-that-leave-a-field-alone). Steps on the other route are `skipped` with the reason `branch`.
- A step after both routes runs with the one that was taken. Wires from both sides may lead into one input, because only one side runs.
- When two wires bring a value into one input for every set of answers with which a step runs, the graph is refused with `competing-input-wires` before anything is paid. Every set is tried for up to 8 branching Decides. With more of them, or for a step that a gate can switch off, the step fails when the run gets there.
- With `branch`, an answer that is not a probability between 0 and 1 fails the step with `decide-branch`. Neither route opens.
- Only `true` and `"true"` switch `gate` on. `yes` and `no` ports need `branch: true`.
- When both a real failure and a closed gate reach a step, it is an `error`.

### Wires that leave a field alone

A wire into a field replaces what is saved there. Two kinds do not:

- One from the `text` of a `text` or `dupload` step with `optional` on that was left empty. Spaces count as empty. The step then runs as if this wire were not there, whatever is saved in the field.
- One from the `yes` or `no` of a branching `decide` whose `text` input was missing or blank. It decides whether the step runs. The saved text stays, and the answer goes in only where the field is blank or not text, and never into a [setting that reads texts](#text-wires-into-settings). The answer never becomes the `text` that another `decide` judges, so that one passes on only its answer too.

The input ports of a step have no saved value, so `join.a` gets the empty text or the answer. The `text` input of an `endpoint` counts as its field `prompt` here, except in json mode. The mode is worked out first, from the wired `url` and `mode` as well as the saved ones.

## Time limits

| Limit | Default | Set with | Code |
| --- | --- | --- | --- |
| Whole run, with the download of results | none | `--timeout-ms` | `timeout` |
| One step | none | the field `timeoutMs` | `timeout` |
| Answer to one request that can bill, and to a custom endpoint | 30 minutes | `--submit-timeout-ms` | `timeout` |
| Waiting for an audio job | 5 minutes | library option | `timeout` |
| Waiting for a 3D job | 25 minutes | library option | `timeout` |
| Waiting for a transcription job | 30 minutes | library option | `timeout` |
| Waiting for a video job | see [known differences](SPEC-report.md#known-differences) | library option | `timeout` |

`0` means no limit. The nearest limit counts. A step's own clock starts when the step gets its turn. The time to open its wired files counts.

A limit ends the waiting, not the work at the provider. What was sent may still be billed. Its job id stays in the report as `runId`.

The limit for one request covers the whole answer, from connecting to its last byte. A step that has ended, for whatever reason, sends nothing more. It does not follow a redirect that arrives later either.

A finished result or a hosted file that sends no data for five minutes is given up with `download`. As long as data arrives, a download may take any time.

### Stopping a run

Ctrl-C, SIGTERM, SIGHUP and SIGQUIT stop the run in the same way, where the system has them. A SIGHUP that was ignored when the program started, as with `nohup`, stays ignored.

- Finished outputs are saved, the report is printed and the exit code is 130.
- Hosted results that are not here yet get five more seconds. What is still missing then is an `output-save-failed` error with its `url`.
- A second signal quits at once. It prints no report, or a complete one: never one that leaves out a finished output, a price or a job id that was known.

A closed or full stdout or stderr does not stop a run. It goes on and saves its files.

## Cost

`costUsd` is the sum of the prices that the provider reported, in US dollars. `costExact` is `false` when a request that can bill was sent and no price came back for it. The total is then a minimum.

| What happened | `costExact` |
| --- | --- |
| No request was sent | stays `true` |
| Every request came back with a price. Zero is a price. | stays `true` |
| An answer without a price | `false` |
| The connection broke after sending, or the time ran out | `false` |
| No byte of the request left: the host name does not exist, the connection, TLS or a proxy failed, the port is not allowed, or the run was stopped while it was connecting | stays `true` |
| Status 401, 402, 403 or 404 without a price | stays `true`. The provider refuses these before any work. |
| The same status, or a failed connection, after a redirect | `false`. The first address may have taken the request. |
| Any other error status without a price | `false` |
| An error status with a price | the price is counted |
| A price in the headers of an answer whose body never ends | the price is counted |
| A price on a redirect, and none on the final answer | the price of the redirect is counted |
| A deposit was sent (x402) and no price came back | `false` |
| Status 402, and no wallet was asked to pay | stays `true` |
| A custom endpoint, whatever happened | stays `true`. The numbers are about NanoGPT only. |

The price of an answer is the first of these that is a finite number of zero or more:

1. `usage.cost`, for `decide` only
2. `cost` in the body, when it is above zero
3. `costUsd`, `cost` or `amount` in the object `x_nanogpt_pricing`
4. `metadata.cost`
5. `cost` in the body, when it is zero
6. the headers `x-cost`, `x-nano-cost`, and `x-nanogpt-pricing` (an object as JSON text)

`remainingBalance` is the last balance that the provider reported, in an answer that came through or in a refusal that names a price. A price or balance that is not a finite number counts as missing.

## Requests

All paths are relative to the base URL, `https://nano-gpt.com` by default.

| Steps | Request |
| --- | --- |
| `llm`, `vision`, `game`, `draw2d`, `build3d` | `POST /api/v1/chat/completions` |
| `decide` | `POST /api/v1/decisions` |
| `image`, `edit`, `inpaint` | `POST /v1/images/generations` |
| `tvideo`, `ivideo`, `vedit`, `lipsync`, `model3d` | `POST /api/generate-video`, then `GET /api/video/status` |
| `music`, `remix`, `tts`, `cleanvoice` | `POST /api/v1/audio/speech`, then `GET /api/tts/status` when the answer is a job |
| `transcribe` | `POST /api/v1/audio/transcriptions`, then `POST /api/transcribe/status` when the answer is a job |

Each carries `Authorization: Bearer KEY`, `x-api-key: KEY` and a `User-Agent` such as `nanoodle-js/0.20.0`, `nanoodle-py/0.11.0` or `nanoodle-rs/0.5.0`. The download of a finished result carries `Authorization` without `x-api-key`.

Spaces and line breaks around the key and the base URL are removed. A key with a control character or a character outside ASCII is refused with `auth`, and a base URL that is not `http` or `https` with `invalid-setting`. Both happen before the run, and the value is not printed. Half of a surrogate pair in a text goes out as an escape such as `\ud83d`.

### Sent once

A request that can bill is never sent again, whatever goes wrong. There are two exceptions. A [link to a sound](#a-sound-to-transcribe) that the provider cannot open is uploaded once. And when a `lipsync` request is rejected because its audio is too long, and the answer names the longest length, the audio is cut and the request is sent once more. The warning `audio-trimmed` says how much was used. That needs all of these:

- The answer was 400, 413, 415 or 422 without a redirect before it.
- The answer names no job, and no price above zero in its headers or its body. A refusal with a price was billed.
- Nothing was paid for it with x402.
- The answer speaks of the duration of the audio and gives a number, as in "audio duration may be up to 30 seconds". An answer that only calls something too large is final, because it does not say what would fit.

The audio is cut to its first part, 0.1 seconds shorter than the length in the answer, but at least 1 second and at most 60. It goes out as a mono WAV at 24 kHz. So after "up to 30 seconds" 29.9 are sent, and after "up to 120 seconds" 60, because 60 seconds in that form already fill most of a request. The picture goes out as before. Only when it does not fit beside the cut audio is the original made smaller for it, [as below](#size). If that is not enough, nothing is sent again and the answer of the provider is the error. A second rejection is final.

These cost nothing and are repeated after status 408, 409, 425, 429 or 5xx or a lost connection:

- a finished result and a hosted file to send: up to three tries
- a status check: until 60 in a row have failed, and for a transcription until its time limit

### Jobs

Video, 3D and some audio answers name a job. The executor reports its id at once and asks for its status every 5 seconds, or every 3 for audio (`--poll-interval-ms`).

- A check that fails, breaks off, is not JSON or is redirected to another origin counts as failed. A good one sets the count back to zero.
- After 60 failed checks in a row, or 60 in a row with a status word that nobody knows, the step fails with `poll-timeout`. The message names the job. The job may still finish.
- A check answered with another 4xx status, such as 401 or 404, ends the step at once.
- A failed job has the code `job-failed` and the provider's reason. A finished job without a usable link has `empty-result`; a 3D job only when it returned [no file and no report](#what-a-3d-job-returns). Price and job id are kept in both cases.

A transcription differs from the others:

- An answer with a `run_id` or `runId`, and without a `transcription` or `text`, is a job.
- A check is a `POST` with `runId` and, when the first answer has them, `cost`, `paymentSource`, `isApiRequest`, `fileName`, `fileSize`, `chargedDuration` and `diarize`. When it has no `diarize`, the one of the request is used.
- When an answer to a check has a number of seconds in `Retry-After`, or else in `X-Poll-After`, the next check waits that long, but at least 3 seconds (or `--poll-interval-ms`) and at most 60.
- Only the time limit of 30 minutes gives up. Checks that fail or name an unknown status are repeated until then. Another 4xx status still ends the step at once.
- The status is read at the top level and under `data`. It is finished when either says so.
- The price is the one in the first answer. When that has none, it is the one in the last. It is never both.

### What a 3D job returns

The reply is `data.output` of the last status answer, else `output`. A 3D job succeeds when the reply has a mesh, a picture, another file that is no video or sound, or a report. A print check, for example, returns only a report.

- **The mesh.** When `kind` is `3d` or `format` is `glb`: the first of `model_url`, `model.url`, `video.url` and `videoUrls[0]`. For `speridlabs/idol` it is `model_mesh.url`. A link to a picture, `.json` or `.txt` file there is not a mesh, and neither is any link of a model whose catalog entry lists `output_modalities` without `3d`. It counts as a file with the label `result`.
- **The files.** `model3d_assets` and `processing_assets`, each with `label` (else `filename`), `url` and `contentType`. When there is no mesh and neither list has a link, every link in the reply is a file, with the name of its field as label and spaces for `_`. A link starts with `https://`, `http://`, `/api/` or `/v1/`.
- **The kind of a file.** `image`, `video`, `audio`, `model3d`, `text` (JSON, `text/…`, `.json` and `.txt`) or `file`, by `contentType`, else by the ending of the link.
- **A file whose link does not tell.** Many links have no ending, the provider's own among them. A file of the kind `file` is opened before the outputs are filled, whatever kind of link it has, and [tells its kind itself](#a-file-that-has-to-be-opened).

The files go to the outputs in this order, each file to one output:

| Output | File |
| --- | --- |
| `model` | the mesh |
| `depth`, `normals`, `mask` | the first picture with `depth`, `normal` or `mask` in its label |
| one of those | the first other picture without `thumb` or `preview` in its label, when `output_modalities` has `image` and the entry's `description` names exactly one of depth, normals and mask (or validity) |
| `points` | the first 3D file with `point` in its label, or a `.ply` |
| `model2`, `model3` … | the other 3D files. Without a mesh the first of them is `model`. |
| `text` | the report, or else a `text` file: its content, not its link. A model that returns a mesh gives a file as `text` only when `output_modalities` has `json`. |
| `assets` | the list of all files as JSON |

The report is what else the reply says. It is read when `output_modalities` has `json`, or without a catalog entry when there is no file at all. The fields `kind`, `format`, `model`, `model_url`, `model_mesh`, `video`, `videoUrls` and the two lists are left out, and so are empty ones and those with a link. A single field is given by itself: a text as it is, anything else as JSON. Several fields are one JSON object. JSON is indented by two spaces.

The first of these outputs that is there is the result of the step. When there is none but `assets`, the step is done with the warning `output-missing`.

A step that is wired to an output that the job did not fill is not run, because it would be paid for without that input. It fails with `missing-input`, or with `download` and the link when the file was there but could not be downloaded. Another wire to the same port that brings something will do.

### A file that has to be opened

A content link is fetched with the key, and only once: the file that came is also the one that goes to the output. Any other link is opened without the key, and is itself what goes to the output. Its first 1024 bytes are enough. The first of these that says something decides:

1. The media type of the answer, when it is a picture, a video, a sound or a 3D file (`model/…`, or `gltf` in it).
2. The first bytes: PNG, JPEG, GIF, WebP, WAV, MP3, Ogg, FLAC, MP4, WebM, GLB, PLY, and the [other 3D files](#files-in-3d). JSON is a glTF when one of its keys is `asset`, `accessors`, `buffers`, `bufferViews`, `meshes`, `nodes`, `scene`, `scenes` or `extensionsUsed`.
3. Text, when the type is JSON or `text/…`, or when the file has no zero byte.
4. The label, with `_` read as a space. The first line with one of its words decides. Upper and lower case are the same.
   - picture: `png`, `jpg`, `jpeg`, `webp`
   - 3D file: `glb`, `gltf`, `fbx`, `obj`, `stl`, `ply`, `usdz`, `3mf`
   - text: `json`, `txt`
   - picture: `depth`, `normal`, `normals`, `mask`, `map`, `image`, `picture`, `preview`, `thumbnail`
   - 3D file: `mesh`, `model`, `point`, `points`, `splat`
   - text: `report`
5. Without a mesh, the first file that is left is the 3D file.

- A web page is no file, and no report either. JSON is one only when `output_modalities` has `json` or there is no catalog entry: otherwise it is what a server says when it has no file.
- A file that cannot be read goes by steps 4 and 5, so that the output it was for is known to be [lost](#results-that-are-lost).
- The mesh itself is not opened. When its content link answers with the file, and that is a picture, it counts as a file with the label `result`. A file in the lists with the link of the mesh is that mesh.
- When only videos and sounds are left, the step fails with `empty-result`.

### Results that are lost

A result can be paid for and finished, and its link can still lead nowhere. What could be fetched is kept.

- The main result decides. Without it the step fails with `download`. The message names the job, or the id of the file. A 3D job without a mesh has no main result: it fails when there is no report and none of its files could be fetched.
- A file beside it, or one of several pictures, is left out with a `download` warning for each. The step is done. That goes for a 3D file with no output of its own too. A next step that waits for an output that was not filled then fails with `download` and that link.
- When the chosen picture is lost, the first that arrived takes its place. `layers` keeps only the notes of the pictures in `images`, in the same order.
- The whole link is in `url` of the error or warning. It may be signed, so no message has its query, and nothing of it goes to stderr.

### Payments without an account (x402)

- The provider answers 402 with an invoice, the wallet is asked once, and the executor asks the invoice's `completeUrl` for the result. An invoice whose `completeUrl` is not a usable http(s) address is refused before the wallet is asked.
- That question is repeated after 402, 408, 409, 425, 429, 5xx and a lost connection, until the invoice ends.
- Its answer can be the result, and then the request is not sent again. A job is a result too, whether its id is `runId` or `run_id`: it was paid for, and only its status is asked for. An answer that only confirms the payment has neither, and then the request is sent once more with `x-x402-payment-id`.
- Any other error status after the deposit is final, and so is one that is still there at the end. The code is `x402`, the message names the payment, and the request is never sent again.
- When the invoice ends and the deposit was never seen, the code is `x402-expired`.

### Redirects and keys

- A redirect within the provider's origin (scheme, host and port) is followed with the key. After a 307 or 308 the request keeps its method and body. After a 301, 302 or 303 it becomes a GET. Browsers do not say where a redirect leads, so there it is an error.
- A redirect to another origin, also from http to https, is an error with the code `redirect`. Neither the key nor the request goes there.
- A finished result at one of the provider's content paths is fetched with the key: `/api/generate-video/content`, `/api/images/content`, `/v1/audio/content` and `/v1/media/content`. If it leads to a file host, that link is the result, and the key does not go there.
- A link of the provider whose path ends in `/content`, with a `sig` and a time in `expires` (seconds since 1970) that is still ahead, is a finished file that opens by itself. It is the result as it stands, also when a redirect leads to it: it is not fetched to find out, and never with the key. Paths with `/images/` in them are excepted.
- Other API addresses in an answer are never fetched. The step fails with `download`.
- Hosted files in your graph are fetched without the key, except those at the content paths of the provider, which open only with it. Such a link counts only when you put it into an input step yourself.
- A download follows up to 20 redirects, to other hosts too. When it starts at a public host and leads to one of [your own computer or network](#links-to-this-computer-or-its-network), it stops there with `download`, and that host is not asked. At the 21st redirect it is `download` too. The same address may come more than once. A link that starts at your own computer or network may lead anywhere. In a browser the browser follows the redirects.

### Size

A request body holds about 4.4 MiB, and an audio file to transcribe 3.5 MiB. A picture that is too large is made smaller. Anything else over the limit is refused with `body-too-large` before it is sent, with a message that names the step that helps: Trim video or Trim audio. A clip or a 3D file given to an input step is refused before the run when it is over the limit, unless nothing in the graph is a paid step or it only feeds steps that make something new of it or never send it: `trim`, `mixaudio` (any of its ports), `vlettering`, `lipsync` and `game` for a sound, `trimvideo`, `extractaudio`, `vframes`, `vlettering` and `game` for a video, `game` and `build3d` for a 3D file. A hosted sound that has to be uploaded is not downloaded further than its limit. Results have no size limit.

The pictures of a request go out as they are when each of their data URLs has at most 4,482,662 characters (the limit less 128 KiB for the rest of the request) and the whole request is within the limit. Otherwise they are made smaller. Links are never touched.

**The room.** It is 4,482,662 characters, less what goes out inline beside the pictures: the clip of `vedit`, the reference clips and all sounds of a video step, the sound, the clip and the PDF of `llm`, a mesh for `model3d`, and the mask of `inpaint` beside a picture that was redrawn. The prompt counts too, in bytes as it stands in the JSON, and so does the system prompt of an `llm`. Those can be whole documents.

**The share of each picture.** Several pictures get equal shares of the room: the pictures of `edit` and `llm`, all the pictures of a video step (the first, the last, the character, the keyframe, the references that it sends, the presenter and the guest), the views of `model3d`. A picture that needs less than an equal share stays as it is, and leaves the rest to the others. For example, with room for 4,400,000 characters and pictures of 400,000, 5,000,000 and 6,000,000, the first stays and each of the others gets 2,000,000. Every picture is made from its original, never from a version that was already made smaller.

**How one is made smaller.** The first result that is within its share is used. Any program that reads the picture may scale it here. The [exact rule](#how-pictures-are-drawn) is for the pictures that a local step makes.

1. A picture in which no pixel is see-through becomes a JPEG at its own size, first with a quality of about 92 of 100, then about 80. Whether it is a PNG, a JPEG or something else, and whether the file has an unused alpha channel, makes no difference.
2. When that is still too large, both qualities are tried with the longer side at 4096, 2896, 2048, 1448, 1024, 724 and 512 pixels. Sides that are not shorter than the picture's own are skipped. The shape stays.
3. A picture with see-through pixels stays a PNG with them. It goes through the same sizes, starting with its own.
4. When one does not even fit at 512 pixels, or when a share is under 16,384 characters, the step fails with `body-too-large` before anything is sent. The same goes for a request whose pictures all have room as they are, but whose other parts are too large.

Encoders differ a little, so near a limit two executors may end up with different sizes.

When the size in pixels changed, the warning `image-resized` gives both sizes. When only the file changed, a progress remark says so. The picture for `inpaint` is refused instead of made smaller, because it must match its mask. That does not count for a copy that was redrawn for the model, as the next section says: the copy is made to fit beside its mask, and when its size in pixels changes, the mask gets that size too. `decide` has limits of its own.

### Pictures as the model takes them

This comes before the size of the request, and before anything is paid for the step. The result counts as the original in the section above. Links are never touched, and neither is what a custom endpoint gets.

**Kinds.** Models read PNG, JPEG and WebP. A picture given as data that says it is something else (`image/gif`, `image/svg+xml`, `image/avif`, …) is drawn as a PNG, with its see-through parts. It keeps its size, but its longer side is at most 4096 pixels. That of an SVG is at least 1024 too: a small drawing is enlarged from its lines, not from its pixels, and one that says it is 30000 pixels wide is drawn at 4096 right away. Always [Chromium](#svg) draws an SVG, once, at the size that goes out. When a picture cannot be drawn, the step fails with `media-failed`, or with `missing-tool`, before anything is paid for it. An executor that cannot draw a kind does this too. It never sends the picture as it is.

The PNG often takes more room than the file it was made from. A small AVIF photo becomes a PNG of many megabytes. That is no reason to refuse it: the copy is made to fit like any other picture, first as a JPEG of the same size.

A data URL without `;base64` is percent-encoded. A percent sign without two hexadecimal digits after it stands for itself, as in a browser: `width="50%"`.

**Limits.** A picture given as data that is larger than its model takes is made smaller, never larger, and keeps its shape. The warning is `image-resized`. The limits come from the catalog entry:

| Limit | From |
| --- | --- |
| Width and height | `supported_parameters.input_image_constraints.provider`: `max_width`, `max_height`. Else `pricing.max_input_width` and `max_input_height`, as 3D models have them. The limits under `route` do not count. |
| Pixels | `max_total_pixels` in the same place |
| Pixels of the result | `supported_parameters.max_output_pixels`, divided by the square of the factor of an upscaler. The factor counts when `size` is `scale`: `modelOpts.upscale_factor`, else `fixed_upscale_factor`, else the default of `upscale_factor`, else 1. |
| 1920 pixels on the longer and 1080 on the shorter side | `bytedance/dreamactor-v2`, also without a catalog |

The longer side is the largest whole number within all limits, where a limit in pixels is first lowered by 0.2%, for rounding. The shorter side follows and is rounded, a half upwards. The copy is a JPEG with a quality of about 92, or a PNG when some of it is see-through. A picture whose size cannot be read goes out as it is. The mask of `inpaint` gets the size of the picture that goes out.

### A sound that is too long for an avatar

The sound of `lipsync` is never cut to make it fit. When it does not fit beside the smallest version of the picture, or not even without a picture, the step fails with `body-too-large` before anything is sent. The message says how many seconds would fit, and that many do. The picture is to blame only when it leaves no room for one second.

The number is (4,482,562 − P) ÷ 42,666.67, rounded down. A second of sound from a `trim` step has 42,666.67 characters. P is what the picture needs:

| Picture | P |
| --- | --- |
| None, or a link | 0 |
| Inline, up to 524,288 characters | its characters |
| Inline and longer | the characters of its smallest version, but at least 524,288. The smallest version is the JPEG with quality 80, or the PNG when it is see-through, with the longer side at 512 pixels or its own if that is shorter. A picture that cannot be read counts with all of its characters. |
| Not known yet, because an earlier step makes it | 524,288 |

That is 105 without an inline picture, 92 with most large ones, and fewer with a see-through one.

A sound that is over the limit of a request by itself is refused like this before the run starts, so no earlier step is paid for. That holds for a sound in the graph when the step is sure to run and its failure would stop the run, and always for a sound that is given for the run, also behind a gate or with `onError` "skip".

### Empty lengths and sizes

A length, size, shape, frame rate, number of samples or token limit is empty when it is missing, blank, `false`, `0`, `"0"`, or not text or a number.

| Setting | When empty |
| --- | --- |
| `size` of a picture | `1024x1024` is sent. Where the model lists its sizes without that one, it is the first of them. |
| `duration`, `aspect` of a video | the default in the catalog, or nothing |
| `size`, `resolution`, `fps`, `num_samples` of a video | a value for the same key in `modelOpts`, else the default in the catalog, else nothing. The provider then picks one, which may cost more. |
| `aspect` of a picture | a value for the same key in `modelOpts`, else the first shape that the catalog lists, or nothing |
| `duration` and `num_samples` of music, `duration` of a remix, `maxTokens` | nothing |

### Media on a wire

- A picture step can pass on all its pictures as a list, on the port `images`. `edit`, `llm` and `decide` send all of them in order, before the picture of the next port. A custom endpoint gets the list. Every other step uses the first.
- A value on a media port that is no link and no file is refused with `invalid-input` before the request.
- A hosted file that has to be read before the request, such as a sound for `llm` or `transcribe`, is read without a key. An error status or a page fails the step with `download`, and nothing is paid.
- A link to this computer or its network has [rules of its own](#links-to-this-computer-or-its-network).

### Links to this computer or its network

These are `http` and `https` links whose host is one of these, once a URL parser has read it, so `http://2130706433/` is `127.0.0.1` too, and without dots at its end:

- an IPv4 address in 0.0.0.0/8, 10.0.0.0/8, 100.64.0.0/10, 127.0.0.0/8, 169.254.0.0/16, 172.16.0.0/12 or 192.168.0.0/16, also when it is written as IPv6 (`::ffff:192.168.1.10`);
- another IPv6 address that starts with `::` in its shortest spelling, such as `::1`, or one in fc00::/7, fe80::/10 or fec0::/10;
- a name without a dot, such as `localhost` or `nas`, or one that ends in `.localhost`, `.local`, `.lan`, `.internal`, `.home`, `.corp` or `.home.arpa`.

Only the text of the host counts. No name is looked up. NanoGPT cannot open such a link. And whoever writes one chooses what is read on the user's own network, and may get to see it. So it matters where the link comes from:

| The link comes from | A step at the provider | Another custom endpoint | A local step |
| --- | --- | --- | --- |
| An `upload`, `aupload`, `vupload` or `mupload` step of the graph that holds exactly this link, or the saved `url` of a `transcribe` or `cleanvoice` step | gets the file | gets the link | opens it |
| A [custom endpoint](#custom-endpoints) that is itself on this computer or its network and returned it as its picture, clip or sound | gets the file | gets the file | opens it |
| Any other custom endpoint | fails with `download` | gets the link as text | fails with `download` |
| Anything else, such as a text, a model or the `text` of an endpoint from the second row | fails with `download` | gets the link | opens it |

- An endpoint is on this computer or its network when the address that the step asks is such a link, also when `url` or `mode` came by wire.
- A link that other steps passed on, such as a `join` or a `decide`, keeps the rule of the endpoint that it came from. When there are several, it has to be exactly a link that one of those on this network returned as a file.
- An `https` link in the `url` of `transcribe`, or a web link in that of `cleanvoice`, counts like one on its port `audio`, saved or by wire. With another kind of link the step is refused as [described there](#sound). So is `cleanvoice` with a file that came from a local link.
- When an answer of the provider names such a link for a file of a 3D job, the file is not opened to see what it is, and a report behind one is left out with the warning `download`.
- [No download](#redirects-and-keys) follows a redirect from any other address to one of these. A file that a step only looks into, which is the picture for `matchSource` and a file or report of a 3D job, then counts as one that cannot be read.
- Where the table says that a step fails, nothing is opened, and the step at the provider is not paid for.
- Saving an output opens its link, whoever returned it. That file stays on this computer.
- An endpoint in `chat` mode gets the bytes of a sound and not its link. So with a link from the third row it fails with `download` before it is asked.
- A file is read without a key, and once for all steps. Its type is the one that the server names, else what the bytes say. When it cannot be read, or is no picture, sound, clip or 3D file as the port needs, a step at the provider fails with `download` before it is paid for. When the link came from an endpoint, it tries once more before that. Another endpoint gets the link then.
- When the base URL is such an address too, the provider can open these links. Then one from the first or the last row goes on as it is.

### Settings that only some models take

A step keeps these settings for every model. The row of its model in the [catalog](#catalogs) says whether the model takes them, under which key and with which values. What the row does not list is left out. A row without `supported_parameters` says nothing and counts as no row. Only for the number of samples a row with a `pricing` is enough.

**Pictures** (`image`, `edit` and `inpaint`). The key is the same in the row's `supported_parameters` and in the request.

| Field | Key | The row lists it with | What goes out |
| --- | --- | --- | --- |
| `size` | `size` | `resolutions`, a list of texts. [Empty](#empty-lengths-and-sizes) ones, also `0`, do not count. | text from the list. `gpt-image-2.6-flare` and `gpt-image-2.6-sunburst` also take `960x960`. |
| `aspect` | `aspect_ratio` | a list of two or more texts, empty ones not counted, that are not all in `resolutions` too: then `size` already carries the shape | text from the list |
| `negativePrompt` | `negative_prompt` | `true` | the text without spaces around it |
| `steps` | `num_inference_steps` | an object with a `min` below its `max` | a number, held to that range and then rounded, halves up. 0 is a value. |
| `guidance` | `guidance_scale` | the same | a number, held to that range. 0 is a value. |
| `promptExpansion` | `enable_prompt_expansion` | `true` or an object | `true` or `false`. A word that is neither yes nor no is blank. |

A blank `aspect` goes out as the first one in the list, unless `modelOpts` has an `aspect_ratio`. A chosen one wins over that copy. One that is not in the list gives way to it when the list has it. The last four are left out when blank, and also when `modelOpts`, a LoRA or an AIR model has already set that key. A size always goes out: as it was saved when nothing lists the sizes.

**Video** (`tvideo`, `ivideo`, `vedit` and `lipsync`). The keys are in `supported_parameters.parameters`. The first one that the row has is used in the request too.

| Field | Keys |
| --- | --- |
| `size` | `size`, when the row lists its values |
| `resolution` | `resolution` |
| `aspect` | `aspect_ratio`, `orientation`, `resolution_ratio` |
| `duration` | `duration`, `seconds` |
| `fps` | `fps`, `frames_per_second` |

- `tvideo`, `ivideo` and `vedit` send their LoRAs only when the row, if there is one, has a parameter whose name starts with `lora_url`, in any case. Otherwise the links are not checked either.
- `tvideo` and `ivideo` send a chosen length even when the row lists none, as `duration`, just as it was saved. An aspect goes out like that only without a row: a model whose row lists none has one fixed shape, or follows its picture.
- A `size` holds the shape, and for some models the resolution too: `720*1280` or `720p_9:16`. A saved one that is not in the list, or the `aspect` of a step whose `size` is blank, becomes the first listed size of exactly that shape that is otherwise like the default: the same `720p` in front, and as many pixels where it names pixels. `landscape`, `portrait` and `square` are 16:9, 9:16 and 1:1 here. Without such a size the default goes out, or the first one in the list when there is no default.
- An option of another setting whose `showWhen` names sizes is only in its list when one of them goes out.
- A chosen value wins over the same key in `modelOpts`. A blank one is described [above](#empty-lengths-and-sizes).
- `num_frames` is only sent from `modelOpts`.

**Sound** (`music`, `remix` and `tts`). The other fields of these steps go out under their own name when they are filled in.

| Field | With a row | Without one |
| --- | --- | --- |
| `duration` of `music` | Sent when the row has `min_duration` and `max_duration`, held to that range | Sent as it is |
| `duration` of `remix` | The same, but only when the row also has a `pricing.per_second` above 0 | Sent as it is |
| `lyrics` and `instrumental` of `music` | Not sent to a sound effect model: one whose id, a space and `name` fit `(^\|[/\s._-])sfx\|sound[\s_-]?effects?`, in any case | The same, by the id |
| `voice` of `tts` | Sent when the row lists `voices` | Sent |
| `response_format` | Goes out as `upload_audio_format` when the row has `upload_audio_format.options` (texts, or objects with a `value`), else as `output_format` when it has `output_format.values`. The default is `default`; without one it is the first option of `upload_audio_format`, and `mp3` for `output_format`. When the row lists neither, `music` and `tts` send `response_format` unless it is `mp3`, and `remix` sends nothing. | `mirelo-ai/sfx2…`: as `upload_audio_format`, one of `wav` (the default), `mp3`, `aac` and `flac`. Others: as `response_format`, unless it is `mp3` |
| `language` of `tts` | [See below](#the-language-of-speech) | [See below](#the-language-of-speech) |
| `music_mode` of `remix` | Sent when the row has a list `music_mode` with it. When the step has none, or one that is not in the list, the first one except `text` goes out, usually `cover`. `text` counts as not in the list, because it writes a new song. | Not sent |
| `strength`, `repainting_start` and `repainting_end` of `remix` | Sent when the row has the key, held to its `min` and `max`. With `cover`, no repainting range goes out, not even from `extraJson`. | Not sent |

- Where the table names a default, a value in the list goes out in the spelling of the list. Spaces around it do not count. The default is not sent, and any other value is left out.
- A list of formats or languages that is empty, or holds something other than text, counts as not there.

**Text** (`llm`). A row whose `capabilities` do not have `reasoning` leaves `reasoningEffort` out. Where the row has `reasoning_efforts`, a list that is not empty, and the effort is not in it, the first of these that the list has goes out instead: the row's `reasoning.default_effort`, `medium`, the first entry. A first entry `none` is not used, because it would switch the thinking off: then no effort goes out, and the model's default applies. `default` always means that no effort is sent. Without such a row the effort goes out as it was saved.

**Number of samples** (`tvideo`, `ivideo`, `vedit`, `lipsync` and `music`). Every sample is billed.

- The name in `pricing.multiplier_parameter` is the key in the request and the name of the field in the graph, `num_samples` as a rule. Without that name the model has no such setting.
- It goes out as a whole number, halves rounded up, held to `multiplier_min` (at least 1) and `multiplier_max` in `pricing`, or else to the `min` and `max` of the parameter with that name in `supported_parameters.parameters`.
- The default is `multiplier_default`, or else the parameter's. A video step sends it when the field is blank and `modelOpts` does not have the key. `music` never sends it.
- Without a row only models whose id starts with `mirelo-ai/sfx2` get a number: `num_samples`, 1 to 4, default 2.

**Values from a list.** This holds for the size and aspect of a picture, whose default is the first in the list, for the effort above, and for the settings in the video table, but for `size` as described there.

- The list is what `options` has as `value`, as text, without blank ones, or else the values in `enum`. Without either, a parameter with a `min` below its `max` lists `min`, `min + step` and so on up to `max`, rounded to three decimals. A missing `step` is 1.
- A value in the list goes out: a saved number as a number, text in the spelling of the list. Spaces around it do not count, and `3.0` is `3`.
- Any other value is replaced by the default. If the default is `auto`, pixels such as `1536x1024` become the listed ratio of exactly that shape, when there is one.
- If the default is missing or not in the list, the listed shape closest to the value is taken: the one with the smallest 4 × |ln(a ÷ b)| + |ln(p ÷ q)|, where a and b are the width ÷ height of the two shapes, and p and q their pixels. The second part is left out when one of them is a bare ratio. The names in the [table of shapes](#the-shape-of-the-source-picture) count, in any case. If there is no shape to compare, it is the listed value whose first number is closest to the first number in the value, else the first in the list. The earlier one wins a tie.
- The default goes out as text, also when the catalog has a number.
- A range of more than 120 steps, `(max − min) ÷ step`, is no list. The value then goes out as a number: the one that the text starts with, held to the range, moved to the nearest step from `min`, with as many decimals as `step` has. Text that starts with no number is the default, or `min` without one. The default goes out as a number too.
- A parameter with neither a list nor a range takes any value as it was saved, and its default as it is in the catalog.

**Pictures and video without a row**, because there is no catalog or the model is not in it. Only this goes out:

- the aspect and length of `tvideo` and `ivideo`, as they were saved
- the aspect of `bria/fibo-generate-1.5/text-to-image`, `1:1` when blank
- the number of samples of the models above
- the negative prompt of a model named by an AIR (`civitai:…`, `runware:…`, `persona:…` or `custom-civitai`), except from the FLUX family, where it has no effect

**The warning `setting-dropped`.** The step runs. Its message names the setting, the model and what to do: pass a catalog when no row says anything about the model, else change or clear the setting. For a language it also says how to send it all the same. A step gives one for each setting, when it builds its request, so a step that does not run gives none, and one that asks again does not repeat it.

| Case | Warning |
| --- | --- |
| No row and no rule above says that the model takes the setting, and it is not blank | Yes |
| The value is not offered, so another one goes out or the model uses its default. A number that was rounded or moved into its range counts too. | Yes. It has both values, when the default is known. |
| A value in `modelOpts` gives way to another one that the step sends under the same key | Yes. It has both values. |
| The language of speech is one that nobody picked | [See below](#the-language-of-speech) |
| The row of the model does not list the setting. The editor does not show it there either. The same goes for `lyrics` and `instrumental` of a sound effect, and for the repainting range of a `cover`. | No |
| The setting is blank, or what the model does without it: its default, `auto` as a `language`, `mp3` as a `response_format` | No |
| The value that goes out for the key is the one in `modelOpts` or `extraJson`, or it is the negative prompt of an AIR model from the FLUX family | No |

### The language of speech

Only text counts as a `language`, without the spaces around it. The first line that fits decides.

| Case | Sent | Warning |
| --- | --- | --- |
| It is blank, or the default in the row (`language.default` in `supported_parameters`) | No | No |
| The row has no list of languages (`language.values`) | No | No |
| Nobody picked it, and the editor used to fill it in by itself: the first one in the list, when the row names no default or says `autodetect_when_omitted: true`. Without a row it is `ar`, for ids that start with `heygen/heygen-voice`. | No | Yes, unless it is `auto` |
| It is in the list. Letter case counts. | Yes | No |
| It is `auto`, in any letter case | No | No |
| There is a list without it | No | Yes |
| There is no row, and the id fits `qwen[^/]*tts\|seed-(?:speech-)?tts\|^async/tts-pro\|^heygen/heygen-voice`, in any letter case | Yes | No |
| There is no row, and the id is another one | No | Yes |

The third line is for saved graphs. Nobody chose the language there, and an English text must not be read as Arabic, so the model detects the language. A language counts as picked when the field `languagePicked` has the same value, which is what the editor saves beside a language that somebody chose, or when it comes from a wire or from `--set`. In an older graph, put `{"language": "ar"}` into `extraJson` to ask for it all the same. A `language` there always goes out, and no warning is given.

## What each kind of step sends

### Text

- `llm` sends the system message, then the prompt. With media, the content of the user message is a list in this order: the text, the pictures by port number (`image_url`), one sound (`input_audio`), one clip (`video_url`), one PDF ([`file`](#documents)). Without media it is plain text. Temperature is 0.8 unless set.
- `maxTokens` goes out as `max_tokens`, cut to a whole number. `format: JSON` asks for a JSON object. `reasoningEffort` goes out [when the model takes it](#settings-that-only-some-models-take). `google/gemini-4-carbon` gets neither a temperature nor an effort.
- The answer is passed on exactly as it came. An empty answer is a result. A missing one is `empty-result`.
- With `showThinking`, the model's thoughts (`reasoning` in the reply) are kept beside the answer, as [`thinking`](SPEC-report.md#a-step-in-nodes) of the step. They are never part of the text, so the next step gets the answer alone.
- `vision` sends one picture and a question, by default `Describe this image.`

#### Sounds and clips for a chat model

| Part | Carries |
| --- | --- |
| `{"type": "input_audio", "input_audio": {"data", "format"}}` | the base64 bytes, never a link. A hosted sound is downloaded first, without the key. |
| `{"type": "video_url", "video_url": {"url"}}` | an `https` link or a `data:` URL as it is. Any other link, such as `http`, is downloaded without the key and inlined as a `data:` URL. |

- `format` is the second half of the media type without a leading `x-`: `mpeg` is called `mp3`, `wave` and `vnd.wave` are called `wav`, and others are kept, so `audio/ogg` is `ogg` and `video/webm` is `webm`.
- Only a type that starts with `audio/` or `video/` counts. Any other, such as `application/octet-stream`, or none, is replaced by the sound or video type that [the first bytes](SPEC-report.md#file-endings) show, also in the `data:` URL of a clip.
- When neither says what it is, `llm` refuses it with `invalid-input`.
- The `data:` URL of a sound or a clip may have 4.4 MiB of characters. A longer one is `body-too-large`.
- What the graph holds itself is checked before the run, the rest before the request.
### A game

One `game` step sends several chat requests, one after another:

1. The build: the game idea and the wired pictures. The answer is one HTML page.
2. The step plays the page in Chromium. This costs nothing.
3. A repair, when a check failed: the page, the report and, for a model that sees, a picture of the play. The answer is a diff. A part of the diff that does not fit is asked for once more, from a small model. Then the step plays the page again.

It ends when every check holds, or after `rounds` repairs. The default is 3, the most is 8, and 0 only builds and plays. A repair that lowers the score is undone. A failed repair request ends the step with the best game so far.

| Check | Holds when |
| --- | --- |
| `runs`, `clean` | The page starts, and no error is thrown |
| `painted`, `alive` | The canvas shows a picture, and it changes over time |
| `answers` | The keys change the game |
| `map`, `cast` | The game can show its whole world, and each character with its animation frames |
| `plays` | The game's own test plays end as they say |
| `winnable` | The play named `win` reaches the win, and its recorded keys reach it again on a fresh page |

- With a `game` wired in, or a saved one in the field `game`, the prompt is a change to that game. The wire wins. The field holds a data URL or the text of the page. A change that cannot be made is `empty-result`, or `media-failed` when the browser has ended.
- Wired pictures, videos, sound and 3D models are put into the page. It loads nothing from the web.
- A 3D model comes in through `mesh`, `mesh2` and so on, as a GLB file with its skins and animations. All of them together may have 30 MB. The model learns their size, their parts and the names of their clips, and sees a picture of them when it can. A page with a 3D model gets a small 3D renderer. A wired model that no play shows is an error in the report. So is a camera that loses the hero: in the plays that an autopilot steers, the thing that stands where `state().player` says may be outside the picture for at most a tenth of the time, and behind something else for at most 15%.
- A video comes in through `vid1`, `vid2` and so on. All of them together may have 60 MB. The model learns their length, their shape and whether they have sound, and sees a few still pictures of each when it can. A page with a video gets a small player for it. In a playtest the still pictures stand in for the video, on the playtest's clock, so the same play always looks the same and Chromium needs no decoder. A wired video that no play shows is an error in the report.
- The files besides the videos may have 55 MB together, because the page is tried out with them. More is `body-too-large`, before anything is paid for.
- A model wrote the page, so the step keeps Chromium's sandbox on and refuses every request the page makes. Where the sandbox cannot start, the step fails with `missing-tool`. `NANOODLE_CHROME_NO_SANDBOX=1` turns the sandbox off, for a container that isolates the run itself.
- `reasoningEffort: default` sends the effort that the model was tested with, when it has one.
- `report` starts with `finished` or `not finished`.

### A drawing or a 3D model as code

`draw2d` and `build3d` ask a chat model for a short script instead of a file. The step runs the script in Chromium, as it runs a game, and turns it into files:

| Step | `image` | `sheet` | Other outputs |
| --- | --- | --- | --- |
| `draw2d` | The first frame, a PNG with a see-through background | Every frame of every clip, one row for each clip, a PNG | `layout`: JSON with `cell` (width and height) and `clips`, each with `row`, `frames`, `seconds` and `loop` |
| `build3d` | A picture of the model, a PNG | The model in the poses of its clips, a JPEG | `model`: a GLB file with named parts and its animations |

1. The build: the prompt and the wired pictures. The answer is the script.
2. The step runs it and checks it: no error, something is visible, nothing is cut off, every clip moves, a clip that repeats ends as it starts.
3. An improvement: the script, the report and, for a model that sees, a picture of the result. The answer is a diff, or `DONE`. The step runs the script again. A result with a lower score is undone.

It ends when every check holds and the model has had one look at it, or after `rounds` improvements. The default is 2, the most is 6, and 0 only builds. After a change, a result that passes gets no extra look. A failed request ends the step with the best result so far.

- `image` of `draw2d` and `model` of `build3d` carry their script inside the file. Wire them into `drawing` or `mesh` of the same kind of step, and the prompt is a change to them, with at least one round. A picture without a script on `drawing` is `invalid-input` before anything is paid for.
- `mesh` also takes any other GLB file. The step keeps it, with its skins and clips, and adds parts and clips to it.
- `reasoningEffort` is `low` when it is not set, and `default` sends none.
- `report` starts with `finished` or `not finished`.

### The chat requests of Game, Draw 2D and Build 3D

The prompts, the checks and the repairs are the same code in every executor. nanoodle-js runs it directly. The others run it in a page of their own, `src/page-assets/makers`, which asks the executor for files, plays and chat answers. The README there has the protocol, and what the executor refuses.

| Request | Model | Messages |
| --- | --- | --- |
| Build | the step's | `system`, then `user` with the brief. With pictures, `content` is a list: the text, then the pictures |
| Repair, improvement or change | the step's | the same form, with the file, the report and a picture of the last play |
| The parts of a diff that did not fit | `tencent/hy4-flash` | one `user` message with the file and those parts |

- The requests of the step's model have the body of an `llm` step with the same fields: `temperature` 0.8 unless set, and `max_tokens` only when set. `reasoning_effort` is the setting. Where that is empty or `default`, it is as described above for each step.
- The small model always gets `temperature` 0 and `reasoning_effort` `none`, is never streamed, and gets none of the step's settings. When it fails, the step goes on.
- Requests go out one after another. There is one build and, for each round, at most one repair and one request to the small model. A step that changes a finished file has no build.
- An executor may ask the step's model for a streamed answer, with `"stream": true` and `"stream_options": { "include_usage": true }`. The answer then comes as server-sent events, or as plain JSON from a provider that does not stream. Its price is in one of the last pieces. An answer that breaks off is `network`, and an error in the middle is that error. A price that came before it counts. Requests that are paid one by one (x402) are not streamed.
- Pictures are named `image`, `image2`… in the order of the port numbers, without gaps, whatever the numbers are. 3D models are `model`, `model2`… and videos `video`, `video2`… in the same way, and the sound is `audio`. In a game or drawing that is changed, a new file takes the next name that is free. Only `audio` replaces the old one.
- Each wired picture is made smaller by itself, [as if it were the only one](#size). The page of the game holds the picture that was sent.
- Before the first request, all of these are checked: the files can be read and are what they should be, they are not too large, Chromium starts with its sandbox, the videos can be read, and the 3D models can be shown. What fails there costs nothing.
- When Chromium itself ends while the step runs, no repair is asked for any more, because none could be checked. What is there so far is the result. A change that is not made yet fails.
- What a failed repair said, or that Chromium ended, is in `report`, on the last line, after `stopped early: `. A change that fails has no finished file of its own, so the step fails with the error of that request.

### Decide

| `mode` | Needs | Result on `text` |
| --- | --- | --- |
| `pick` (default) | two or more pictures | `image 2`, for example. That picture is on the port `image`. In the other modes the port has the first picture that was wired in. |
| `choose` | two or more lines in `options`, 255 at most (`invalid-setting`) | the chosen label |
| `score` | two to ten lines in `levels`, worst first. More are `invalid-setting` | a number from 1, with up to two decimals |
| `yesno` | text, a picture or a question | `yes` or `no` |

- An answer that is not an object, or lacks what the mode reads, is `empty-result`. It was paid for.
- `pick` asks twice, the second time in reverse order, and averages the answers. That is two prices.
- A wire from `images` can bring enough pictures for a `pick` by itself. How many is known when they arrive. The run is refused before it starts only when there is sure to be a single one: the wire comes from an `image` step whose model is in the catalog without a `fixed_image_count` above 1, and `variations` or `max_output_images` is 1 or not given.
- Pictures are made smaller to fit the model's limits, as JPEG on white. Colours count by their opacity, as in [the rule for drawing](#how-pictures-are-drawn), so a cut-out gets no dark line.
- The limits are `decision_input` of the model's row in the [catalog](#catalogs), under `decision` or else under `chat`. The first row with `decision_input` counts.
- The id of a retired model is replaced by its [successor](SPEC-format.md#older-files) before anything else is looked up: on load, and again when it comes from a wire or a setting. Reports and requests name the successor.
- The port `decision` has the details as compact JSON: `mode`, `model`, `cost`, `rows`, and, depending on the mode, `yes`, `pick`, `score`, `levels` and `confidence`. `branch` is there only when the step branches. So is `bare: true`, after `branch`, when there was no text to pass on.

### Pictures

- `image` sends model, prompt, size and the number of pictures (`variations`, but at most the `max_output_images` of its catalog entry). A model with a `fixed_image_count` above 1 makes that many whatever it is asked for, so that number is sent. `sel` picks the one on the port `image`, counted from 0. All of them are on `images`.
- `edit` sends its pictures in port order. The order can carry meaning. These models need both of the first two pictures: `flux-pro/v1/vto`, `google/virtual-try-on` and `bria/virtual-try-on` a person and a garment, `bria/product-holding` a person and a product. When one is missing, the step is refused before it is paid for (`missing-input`). So is a list of several pictures in one of these places (`invalid-input`).
- `inpaint` [draws](#how-pictures-are-drawn) the mask on black at the size of the picture. White is repainted.
- All three send the [settings that the model takes](#settings-that-only-some-models-take).
- `matchSource: true` in `edit` and `inpaint` asks for [the shape of the first picture](#the-shape-of-the-source-picture).
- A model with `prompt_length.status` `not_applicable` in the catalog works from the picture alone, such as one that removes the background. `edit` and `inpaint` need no instruction for it, and send none, also when the step holds one.
- A model that needs a picture, a mask, a sound or a clip that the step has no input for is not refused, even when the catalog tells. The provider decides.
- `modelOpts` adds the model's own keys. It cannot replace the model, prompt, size, count, picture or mask.

### Video and 3D

- All of them but `model3d` send the [settings that the model takes](#settings-that-only-some-models-take).
- `ivideo` sends `image` as the first picture.
- `vedit` sends the clip, and `keyframe` with `keyframeTime` in seconds. `background` must be a public `https` link, with MP4 output.
- `lipsync` sends the sound and a portrait. Some models need no portrait. The catalog says which. It sends no LoRA, so LoRA fields that are left over from another type are neither sent nor checked.
- The other ports of these four steps come and go with the model. [More below](#the-extra-inputs-of-a-video-step).
- An answer to `lipsync` that asks for a left and a right track ends the step with `unsupported-model-input`. The message names the port `audio2`.
- `model3d` sends pictures, a prompt or a mesh, depending on the model. [More below](#what-a-3d-model-is-given). Without a model it uses `tripo3d/v2.5`, which takes a picture only.
- What a 3D model takes is in its catalog row: `3d` among the input kinds is a mesh. Without a row, or with one that names no input kinds, this is known: `hyper3d/rigging` takes a mesh or a picture, `hyper3d/lowpoly` all three, `tripo3d/segment` a mesh, `tripo3d/v2.5` a picture, and `wavespeed-ai/hunyuan-3d-v3.1-rapid` a prompt or a picture. Any other model may get a prompt, a picture and a wired mesh.
- A wired mesh goes out as `model_url`. For a model whose id starts with `meshy/`, a data URL says `application/octet-stream` in place of its type and parameters: Meshy refuses every other one. A model that takes a mesh needs it, or the step ends with `missing-input`. Only `hyper3d/lowpoly` also builds from a prompt or a picture: it needs a mesh only when `modelOpts` has `input_mode` set to `mesh`. A wired mesh sets its `input_mode` to `mesh`, whatever is saved.

### The extra inputs of a video step

These ports take what only some models know: an end frame, references, a sound, a second voice, named people, a list of shots. The catalog entry of the model decides which of them count and under what name they go out. Below, *entry* is that catalog row, *lists* means that `supported_parameters.parameters` has the key, and *text* is the `description` of a key. Searches in a text ignore letter case. A port that the model does not take is left out with the warning `input-dropped`, one for each kind of port.

An input counts as wired when it brings something. `null` and an empty text do not count: they change no job, are no reference, rule nothing out and do not fill a requirement.

**Names in the request**

| Port | Steps | Goes out as |
| --- | --- | --- |
| `ref1…` | `tvideo`, `ivideo`, `vedit` | A list under the first of `reference_images`, `reference_image_urls`, `referenceImages` that the entry lists. When it lists none but still takes pictures, `reference_images`. |
| `refvideo1…` | the same | A list under the first of `reference_videos`, `reference_video_urls`, `referenceVideos` |
| `refaudio1…` | the same | A list under the first of `reference_audios`, `reference_audio_urls`, `reference_audio`, `referenceAudios` |
| `endframe` | `ivideo`, `vedit` | The first of `last_image`, `end_image`, `lastImageUrl`. `last_image` as well when `lastImageUrl` has that among its `aliases`, and when none is listed but the model takes an end frame. |
| `audio` | `vedit` | The first of `audio`, `audioUrl`, `audio_url`. When that is `audioUrl`, has it among its `aliases`, or none is listed: `audioUrl` for a link and `audioDataUrl` for a file. |
| `audio2` | `lipsync` | `right_audio`. The sound of the port `audio` then goes out as `left_audio` instead of `audioUrl` or `audioDataUrl`. A refusal is not followed by a cut and a second try. |
| `presenter_image`, `presenter_audio`, `guest_image`, `guest_audio` | `tvideo`, `vedit` | The same name |
| `multi_prompt`, `keyframes` | `tvideo`, `ivideo` | The same name, as JSON text |
| `element_list` | `ivideo` | The same name, as JSON text |

Lists are in port order.

**A wire and a saved value.** When `modelOpts` has a value under the name in the table, the wire replaces it. The same holds for what every video step sends by itself: `imageDataUrl`, the clip and the sound. A link and a file are two names for one thing there: a wired sound replaces a saved `audioUrl` and a saved `audioDataUrl`, and a wired clip a saved `videoUrl` and a saved `videoDataUrl`. A saved value goes out when nothing is wired. Other names never replace each other.

**When a model takes them**

- *References.* The step needs one of these: the entry lists one of the ten names above, its `pricing` has `included_reference_images`, `extra_reference_image`, or `reference_to_video` under `per_second_by_mode` or `per_second_by_mode_and_resolution`, or a value of its setting `mode` starts with the word `reference` and it lists no address of a picture, clip or sound (`image_url`, `videoUrl`, `audio_data_url` and the like). Pictures without a listed name need the price or the mode. Clips and sounds need a listed name.
- *References on `ivideo`.* Also needed: the entry lists a name for references and says no `text_to_video` in its `capabilities` (an entry that takes a clip but no picture counts as saying no), or the text of `imageUrl`, `image_url`, `start_image` or a list of references says what becomes of the start picture. It does when, in one sentence, a word with `first` or `start` in front comes before `reference`, `references`, `count` or `counts`, or a word with `includ` in front before one of those, or when it has `combined with reference`.
- *Reference clips on `vedit`.* Not when `videoUrl` and the list are two names of the same key, because the reference would replace the clip.
- *End frame on `ivideo`.* The entry lists a name for it, has `capabilities.start_end_frames`, or the model is one of `minimax-h3`, `minimax/h3-max`, `minimax/h3-max-turbo`, `alibaba/wan-3.0-prime`, `alibaba/wan-3.0/image-to-video`, `google/gemini-omni-flash/v1.1`, `google/gemini-omni-flash/v1.2`.
- *End frame on `vedit`.* The entry lists a name for it. When the model takes text and pictures, the text of that key must also have a word that starts with `extend`, and the job must be one with `extend` in its name.
- *Sound on `vedit`.* The entry lists a name for it, or it takes no pictures and is about lips: it takes sound and its own description does not mention `audio reference`, or its price `unit` has `input_audio`. Not beside sounds as references. The sound is required when its key says `required`, or, without a listed name, when the model takes no text.
- *Second voice.* The entry lists `left_audio` and `right_audio`, and the settings do not ask for a `single` speaker in `people` or `generation_mode`. It is then required.
- *Lists as text.* The `type` of the key is `text` or `string`, and its text does not have `either prompt or`.
- *Settings.* `showWhen` names other settings and the values they may have. Each must have one of them now: the value in `modelOpts`, else the one in `supported_parameters.defaults`, else the `default` of the key, else the first of its options, else `false` for a switch. A setting without any of these hides nothing. This holds for every port but those of people.
- *Jobs.* A text with `reference mode`, `image or extend mode`, `reference/edit mode` and the like limits an end frame or a list of references to these jobs. It fits a job whose name, without `video-` in front and `-to-video` behind, is in those words. Outside `vedit`, words with `reference` fit any job when the step takes references. Without a job, or with `auto`, everything fits.

**How many.** For a list, the first number found counts: `maxItems`, `max_items` or `max` of the key or of one that has it as an alias (`max` of a text counts characters and is not used), then a number from the text (`up to 3 images`, `2-4 reference photos`, `one, two or three clips`), for pictures with a listed name then `up to N images` or `up to N reference images` in the description of the model. Without any it is 3 for clips and sounds. For pictures it is 9 when the model id has `seedance` or `minimax-h3`, 6 for `gemini-omni-flash/v1.2`, 4 with `luma` or `ray`, else `included_reference_images`, else 4. Some places are taken:

- On `ivideo`, when the text says that images and start or end keyframes `share` the maximum: two when the model takes an end frame there, wired or not, else one.
- On `ivideo`, else one when the text of the list says that the first or start picture is included or counts.
- On `vedit`, one clip when the text of the list has `alongside source`.

Files over the limit are left out, with one warning for each kind. The number in a text is the first match of this pattern. A sentence ends at a full stop.

```
(?:up to|[–-]|\bor)\s*(\d+|two|three|four|five|six|seven|eight|nine|ten)\s+(?:[\w/]+\s+){0,3}?(?:images?|photos?|videos?|clips?|files?|audios?|urls?)\b
```

**The job.** Some entries have a setting that picks the job. It is the first of `generation_mode` and `mode` with an option that ends in `-to-video` or is `reference`, `edit` or `extend`. `lipsync` has none. An option is possible for a step like this:

| Option | Steps |
| --- | --- |
| `edit`, `video-edit`, `extend`, `video-extend`, `motion-control`, `hdr` | `vedit` |
| `text-to-video` | `tvideo` |
| `image-to-video` | `ivideo` |
| `image` | `tvideo`, `ivideo` |
| `reference`, `reference-to-video` | `tvideo` and `ivideo` when they take references. `vedit`, unless the entry lists `videoUrl` and, apart from it, a list of reference clips |
| `two`, `multi`, `talking-avatar`, `lipsync`, `layout-to-render` | none of the three |
| any other | all |

The job is the first of these that applies:

1. the one in `modelOpts`, when it is possible;
2. the default of the entry, when it is possible or when no job is;
3. with a `task` in `modelOpts`, the first possible one that ends in it (`extend` finds `video-extend`). For `generate` it is the first that does not end in `edit` or `extend`. When there is none, the default;
4. the first possible one.

Wired references then ask for the first possible job that starts with `reference`, unless the job starts with `auto` or `reference` already, or the step is `vedit`. A reference that the model does not take for that job either is not sent and asks for nothing. The job goes out under its key only when it differs from the one in `modelOpts`, or from the default when there is none there. It is decided first. The [settings](#settings-that-only-some-models-take) and the ports then go by it, in a run and in an estimate.

**What is refused.** All of these stop before the request, and before the run when the graph already holds what is needed to know. A [text that a wire brings into an option](#text-wires-into-settings) and that is not known yet puts this off only when the inputs can depend on that option: `mode`, `generation_mode`, `people`, and one that a `showWhen` of the entry names.

| Case | Code |
| --- | --- |
| A sound or a second voice is required, and neither wired nor saved in `modelOpts`. A saved sound is one under `audio`, `audioUrl`, `audio_url` or `audioDataUrl`. For the second voice both `left_audio` and `right_audio` must be saved. They then go out as saved, beside the sound of the port `audio`. The message calls the second voice the right voice. | `missing-input` |
| An end frame together with a reference that the model takes on this step, unless the text of `end_image` has `combined with reference` | `unsupported-model-input` |
| A clip or a sound that is a file, for a key whose `label` or text has `https` or `public` and does not mention data URLs. For two voices the message says left voice or right voice. | `invalid-input` |
| A list that is not a JSON list with something in it. A code fence around it is removed first. It goes out as compact JSON: no spaces between the parts, letters of all alphabets as they are, and numbers as JavaScript writes them, so `2.0` becomes `2`. | `invalid-input` |
| The entry has `quote_token` as `required`, and `modelOpts` has none, or a blank one. The message is `This model needs a price quote, which nanoodle can’t ask for yet. Pick another model.` | `invalid-setting` |
| Clips and sounds that are together over the [limit of a request](#size). Only the files that this step would send count, with the clip of `vedit` among them. Pictures do not count, because they can be made smaller. | `body-too-large` |

**Without an entry.** A model that is not in the catalog gets every wire. The names are `last_image`, `reference_images`, `reference_videos`, `reference_audios`, `audioUrl` or `audioDataUrl`, `left_audio` and `right_audio`, and those of the ports themselves. The limits are the ones above, and no job is added.

### What the inputs of a video step cost

This is for executors with a cost estimate. The cases are in `conformance/estimates/video.json`. *Rate* means the price of one second, taken for the resolution of the run. A `size` such as `720p_9:16` names that resolution when the row has no `resolution` of its own. The estimate prices the job and the references that the rules above send, so references over the limit of the model cost nothing. An optional input that is still empty counts as filled: the estimate is made before a run, and the run can fill it.

A source clip and each reference clip count as long as the new video, because their real length is seldom known before the run. Reference clips together count up to the seconds that the entry states: `max_reference_video_seconds`, `maximum_reference_video_seconds`, `max_reference_seconds` in `with_video_reference`, or `N s combined`, `N s total` or `capped at N` in its texts. A price that rests on such a length is a guess, and so is any price that a source clip changes, unless the entry says that only the new seconds are billed: `generated output seconds`, `only new seconds` or `rate x output seconds`.

A `vedit` step that sends no length makes a video as long as its source clip, which is the `duration` of the step before. That is certain behind an upload, a `render3d`, or a step that sends the length to a model that takes one. Otherwise it is a guess, and so is a length that is not among those the model lists. With a sound for the lips the longer one of the two counts, the sound in whole seconds, and it is a guess unless both are equal. A rate for a number of frames makes the price a guess too.

The first of these that the entry has gives the price. Where the table names two keys, both spellings are in use, and a value can be a number, a table by resolution, or an object with `per_second_by_resolution`.

| The run | The entry has | Seconds billed at that rate |
| --- | --- | --- |
| Source clip, job with `motion` in its name | `motion_control`, `motion_control_per_second_by_resolution` | the new ones |
| Source clip, job with `extend` | `video_extend`, `video_extend_per_second_by_resolution` | the new ones. Twice when its `billing` mentions the source |
| Source clip, any other job but a reference one | `video_edit`, `video_edit_per_second_by_resolution`. With an `output_per_second` in the entry only when the job has `edit` in its name | the new ones. Twice when `video_edit_billing` has `input plus output` |
| References, no `extend` job | `per_second` in `reference_mode` | the new ones |
| References | `mode_billing.reference_to_video_with_video`, or `…_image_only` without a clip, with `N … seconds … plus` | the new ones plus N at `per_second_by_resolution`. With `up to`, N or the length of the new video, whichever is less |
| A clip, no `extend` job | `video_input_per_counted_second_by_resolution` | the new ones, plus the clips but at least as many again |
| A clip | `with_video_reference`, `video_reference_per_second_by_resolution` | the new ones plus the clips. For `with_video_reference` at least two thirds of the new ones, rounded up, are added |
| A clip | an input rate and an output rate: `reference_video_input_per_second` or `input_video_per_second_by_resolution`, and `output_per_second` or `per_second_by_resolution`. The two can have `text_to_video_with_reference_video_` in front, with a `minimum_per_output_second` | each its own |

*A clip* is a reference clip, and also the source clip of an entry without an edit rate or of a reference job. Without a match the new video is priced by the other rates of the entry.

When the run has a LoRA and the entry has `lora`, only the first three rows apply. Beside an `output_per_second`, `lora` then also has the rate of the new video: `reference_per_second` with references, else `text_or_image_per_second`, for a length within its own `min_duration` and `max_duration`.

Rates can also carry what they cover in their name: `reference_video`, `with_audio`, `fast`, `turbo`, `image_to_video`, as in `turbo_image_to_video_per_second`. The one that fits the run is used. `source_video_per_second` or `input_video_per_second` is added for a source clip. In `up_to_5s_by_resolution` and `over_5s_up_to_10s_by_resolution` the shortest that fits counts, and `reference_to_video.per_image_count` is a price for up to that many pictures.

These are added to the seconds:

- `fixed_per_request`;
- for each reference picture `reference_image_price`, else `per_reference_image` in `reference_mode`, else `extra_reference_image` for those beyond `included_reference_images`. A reference clip or sound is no picture. With a LoRA, `extra_reference_image` is not charged;
- with a LoRA, `reference_image_or_audio` in `lora` for each reference picture and each reference sound.

`high_fps_multiplier` multiplies the seconds unless the frame rate of the run, or else the entry's `default_fps`, is at or below `high_fps_threshold`, or 30 when that is absent.

Some prices are always guesses:

- references, a source clip among them, when `reference_mode` has `per_1000_extra_reference_tokens`;
- a FLUX.3 source clip. Its entry has rates by quality, `full_per_second_by_mode_and_resolution`, `draft_per_second_by_mode` and `enhance_per_second`. Those with modes have `standard` for a new video and `extend` for a source clip or a job with `extend`;
- two voices in a `lipsync` step. Models bill the longer one or both, so the sum of both lengths is taken.

An entry that fits nothing gets a guess from its numbers. Limits and counts, such as `maximum_seconds`, `supported_durations` and `outputs`, are no prices.

### Sound

- `music`, `remix` and `tts` send the settings that are filled in and [that the model takes](#settings-that-only-some-models-take). `speed` 1 is not sent, and `instrumental` only when it is a yes. `extraJson` is added last and can replace any of them, `model` too. Keys that order several songs are removed, because the step keeps one.
- `remix` sends its source track as `audio`, a link or the file itself. When the catalog entry lists `audio_url`, only a link will do, and it goes out under that name. A file is refused with `unsupported-model-input` before it is sent, and before the run when that is known by then. The result of a `trim` or `extractaudio` is always a file. `minimax/music-cover` takes a link as `audio_url` and a file as `audio`. An `audio_url` in `extraJson` wins over the wire for both.
- Models with an id that ends in `/generate-song`, `yue2-3b/text-to-music` or `yue2-3b/music-to-music`, in any case, need lyrics, in a `music` and in a `remix` step. When `extraJson` has the key `lyrics`, that value counts, else the field. A blank is refused with `missing-input` before anything is sent. Lyrics that arrive by wire are judged when they arrive.
- `tts` can copy the voice of a recording. [More below](#a-voice-sample).
- `cleanvoice` needs a public `http(s)` link. The provider cannot read an inline file.
- `transcribe` sends a sound and gives its text. [More below](#a-sound-to-transcribe).

### A voice sample

A recording at the port `audio` of `tts` is the voice to copy. The first line that fits says how it goes out:

| Model | Key | As |
| --- | --- | --- |
| Its row lists `ref_audio` or `reference_audio`, with or without `_url` at the end, as an object | that name | a link when it ends in `_url`, else the file. The model has no other voice when the entry is `required`. |
| `voxtral-mini-tts-3-0` | `ref_audio` | the file |
| `f5-tts` | `ref_audio_url` | a link. It has no other voice. |
| Any other with a row | — | refused with `unsupported-model-input`: `{model} can’t use a voice sample. Pick another model.` |

- `{model}` is the `name` in the row, else the id. Without a row the run [asks for the list](#text-wires-into-settings) first. When the model is not in it, a wired sample is refused with the message for unknown settings there.
- *A link* is the `https` link as it is. Anything else is refused with `unsupported-model-input`: `{model} only takes a voice sample by public link. Give the Audio input a link instead of a file, or pick another model.` A link to [your own computer or network](#links-to-this-computer-or-its-network) is one that NanoGPT cannot open.
- *The file* is its base64 alone, without `data:` in front. A link is downloaded for it, without the key. An MP3 or a WAV of at most 30.5 seconds goes out as it is when its data URL has at most 4,482,662 characters. Everything else becomes a WAV: the first 30 seconds, mono, 16 bits, 24,000 a second. When that leaves something out, the step has the warning `audio-trimmed`. AAC in a bare stream is no MP3, although it starts with the same bits: its layer bits are 0.
- A sample takes the place of the `voice`, which then does not go out. So does one that `extraJson` has under the key of the table, for these models. The wire wins over `extraJson`.
- A model without another voice needs the wire or the key in `extraJson`. Otherwise it is refused with `missing-input`: `{model} needs a voice sample. Connect an Audio input with a public link to a recording.`
- An [optional](SPEC-format.md#fields-that-every-step-accepts) `aupload` that is empty is no sample.

### A sound to transcribe

`transcribe` takes the wired sound. When there is none, it takes the link in `url`, which must start with `https://`. Another one is refused with `invalid-input` before the run. `language` is `auto` unless set.

- An `https` link goes out as JSON, with `file_url`. NanoGPT opens it, so a long recording works. It is not downloaded here.
- Everything else goes out as a form with the field `file`: a sound in the graph, an `http` link, which is downloaded for it, and an `https` link when the catalog entry says `supports_remote_url: false`. The file has the media type of the sound without parameters: `audio/webm`, not `audio/webm;codecs=opus`.
- When the provider answers 400 to a link, it could not open it. If the file can be downloaded here, and is not a web page or JSON, it is uploaded once instead. Otherwise nothing more is sent, and the provider's answer is the error. An answer that names a job or a price above zero is final, and so is any other status.

`output` says what the text looks like:

| `output` | Needs, in the catalog entry | Adds to the request | Text |
| --- | --- | --- | --- |
| `text` | — | nothing | as it came |
| `times` | `verbose_json` in `response_formats` | `response_format`, `timestamp_granularities` | `[m:ss] words` for each line, `[h:mm:ss]` from one hour on |
| `srt` | the same | the same | subtitles: a number, `HH:MM:SS,mmm --> HH:MM:SS,mmm`, the words, an empty line. One line break at the end. |
| `speakers` | `capabilities.diarization` | the same, and `diarize: true` | `Speaker 1: words` for each turn |

An output that the entry does not list is refused with `invalid-setting` before the run. Without a catalog it is sent as if listed.

- `response_format` is `verbose_json` when the entry lists that. `timestamp_granularities` is `["segment"]` for `times` and `srt` when that is listed, otherwise the whole list. Without a list it is not sent. A form carries each item in a field `timestamp_granularities[]`, and `diarize` as `true`.
- The lines are the segments in `diarization.segments`, else those in `segments`. For `speakers`, only a list in which someone is named counts. They can stand at the top level, in `data` or in `metadata`.
- Without segments, the lines are made of `words`. Items of the type `spacing` are left out. A new line starts when the speaker changes, after a pause of more than 1 second, when the line would last more than 6 seconds, and after `.`, `!`, `?`, `。`, `！` or `？`. There is a space between two words, but not before a punctuation mark, and not after a Japanese or Chinese character or comma.
- Speakers are numbered as they first speak, always in English. What one says in a row is one line, joined with spaces.
- Times are rounded to the millisecond for subtitles and then cut to the second for `times`. A subtitle without an end lasts until the next one begins, the last one for 3 seconds.
- When the answer has no times or no speakers, the plain text is handed on with the warning `output-missing`. It was paid for.

### A request that is too large

The message of `body-too-large` names what fills the request, with advice that works for it: a 3D file with its size, whatever pictures go with it, or else the video, the sound, the pictures or the text, whichever takes the most room. Only sound can be cut with a `trim` step, so only a message about sound says that. A request with a [document](#documents) in it has a message of its own.

### What a 3D model is given

A single picture goes out as `imageDataUrl`: the one wired to `image`, else the one stored in the step. For the 3D file on the `model` port see [above](#video-and-3d).

**Several pictures.** `image`, `image2`, `image3` … are views of one object. The model takes them under the first of these keys that its catalog entry lists as an array: `images`, `image_urls`, `view_images`, `multiview_image_urls`. The entry also tells whether the ports stand for sides:

| The entry | The ports | The request |
| --- | --- | --- |
| lists sides in `items.properties.view.enum` | `image` is the front, `image2` the first side in the list, and so on | `imageDataUrl` with the front, and a list of `{ "view", "image_url" }` with the others. A side can be left out. A stored setting `view_<side>` gives way to the wire. |
| has a text like `front, left, back, right` in the description of the key | in that order | the list, in that order. No side before the last one can be left out. |
| names no sides | in port order | the list. The first wired picture takes the first place. |

A list takes the place of `images`, `image_urls`, `imageDataUrl` and `image_url` in the settings. A single picture is never sent as a list.

These are refused before anything is paid, because the result would lack a picture:

| Problem | Code |
| --- | --- |
| The model names sides, and `image` is not there. A prompt does not change that. | `missing-input` |
| A side is missing in a fixed order | `missing-input` |
| Fewer pictures than `minItems` | `missing-input` |
| More pictures than the model takes: `maxItems`, or 4 without it, or the number of named sides, or one | `unsupported-model-input` |
| Any picture at `image2` or later, for a model that takes only a 3D file. One at `image` alone is left out with the warning `input-dropped`, because it is often left from another model. | `unsupported-model-input` |
| A 3D file and several pictures, unless the key is `multiview_image_urls`. This also holds for a model that takes no 3D file, which would run without it beside a single picture. | `unsupported-model-input` |

Without a catalog entry the key is not known, and it is not guessed: only the first picture is sent, and `input-dropped` tells about the others. `image` must be there.

**A model from a wire.** The ports still show the sides of the model that is chosen in the step. When both that model and the one that runs name their sides, each picture goes to the port with its side on the one that runs. A side that this one lacks stops the step with `unsupported-model-input`.

**A reference picture.** `reference` guides the look, or marks the parts. It goes out under the first of these keys that the entry lists: `texture_image`, `texture_image_url`, `style_image`, `ref_image`. When that is `texture_image_url`, several views go out, and the entry lists `texture_image_urls`, it goes out as a list with one item under that key. A model that lists none of them, or no entry, is refused with `unsupported-model-input`.

**Settings.** A setting in `modelOpts` that the entry lists as `array` or `object` and that is still text has a mistake in its JSON. It is refused with `invalid-setting`.

**The format.** When the `model` output is wired to the `model` port of a `render3d` or `slice-3d`, or to a `mesh` port of a `game` or `build3d`, the model is asked for as GLB, which those open. The setting is one whose key is `format`, ends in `_format` or is `target_formats`, and whose `options` have `glb` in any letter case. Its value now is the one in `modelOpts`, else the one in `supported_parameters.defaults`, else its own `default`. When there is one and it is not GLB, a single choice becomes GLB, and GLB is added to a list. When a single choice was made in `modelOpts`, the warning `setting-dropped` tells so.

### The shape of the source picture

An `edit` or `inpaint` with `matchSource: true` keeps the shape of its first picture. Any other value is the same as none. The setting for the shape is `aspect` when the row lists one beside its sizes, as the [table of settings](#settings-that-only-some-models-take) says, else `size`. Its choices are that list. The value that this gives goes out in place of the one from the table, which is called the usual value here, and without a warning about the saved one. A copy in `modelOpts` gives way to it, with the warning. Without a list the usual values go out.

1. When the choices have `auto`, `match_input_image` or `adaptive`, the first of these goes out. The picture is not looked at.
2. Otherwise the shapes among the choices count: `1024x1536` (also with `*` or `×`), `2:3`, and the names in the table. `1k`, `2k` and the like are sizes. When all have the same ratio, rounded to two decimals, the usual value goes out.
3. Each shape is as far off as the difference between ln(width ÷ height) of it and of the picture. Those within 0.03 of the nearest one stay.
4. Of these, the one whose pixels are closest to those of the usual value goes out, by the ratio of the two numbers. A bare ratio such as `2:3` has no pixels, and counts as equal. Then the nearest shape decides, then the order of the list.

| Name | Pixels |
| --- | --- |
| `square`, `square_hd` | 1024 × 1024, 1536 × 1536 |
| `portrait`, `landscape` | 1024 × 1536, 1536 × 1024 |
| `portrait_4_3`, `landscape_4_3` | 1024 × 1365, 1365 × 1024 |
| `portrait_16_9`, `landscape_16_9` | 1080 × 1920, 1920 × 1080 |
| `1k`, `2k`, `4k`, `8k`, but not as a choice for the shape of a picture | 1024, 2048, 4096 and 8192 square |

The rotation that a camera stored counts. A linked picture is read for its size, without the key, and goes out as the link. When that takes more than ten seconds or does not work, the usual value goes out. A stop ends the wait.

### Text wires into settings

A text on a wire can set what a control of the editor sets: a length, a shape, a voice. It often comes from a chat model, so it is read as a person would: `about 8 seconds` is 8, `portrait` the upright size of the list. That goes for these ports. Every other field takes a wire [as it is](SPEC-io.md#how-values-are-read).

| Steps | Ports |
| --- | --- |
| `image` | `size`, `aspect`, `variations`, `seed`, `modelOpts.<key>` |
| `edit`, `inpaint` | `size`, `aspect`, `seed`, `modelOpts.<key>` |
| `tvideo`, `ivideo`, `vedit`, `lipsync` | `resolution`, `aspect`, `size`, `duration`, `fps`, `num_samples`, `modelOpts.<key>` |
| `music` | `duration`, `num_samples`, `seed`, `response_format` |
| `remix` | `duration`, `response_format`, `music_mode`, `strength`, `repainting_start`, `repainting_end` |
| `tts` | `voice`, `language`, `speed`, `response_format` |
| `transcribe` | `language` |
| `trim`, `extractaudio`, `trimvideo` | `start`, `length` |

`<key>` is one option of the model: ASCII letters, digits, `_` and `-`, without a `-` at the start. A wire into the whole `modelOpts` still brings JSON, and the options go on top of it.

**In which order.** A wired model comes first, and the saved settings are [fitted to it](#settings-when-a-wire-names-the-model). Then the texts are put in: `size`, `aspect` and `resolution`, then the other ports, then the options, and last those options that need another choice (`showWhen`, `applies_to`, `formats`). Ports of the same rank follow the order of the wires in the file. What would go out without the wire is the *saved value* in the rules below. At the end every option goes whose other choice is not made, and again until none is left.

**What a setting takes.** The row of the model in the catalog says it. A setting that the model does not have is left out without a word, so that a wire survives a change of the model. The name in quotes is the one in messages.

| Setting | Takes |
| --- | --- |
| `size` of a picture, "size" | The list in `resolutions`. Without one, any text: `1024x1024` ("square"), `1024x1536` ("portrait"), `1536x1024` ("landscape") and `auto` are matched first, with these labels. |
| `aspect` of a picture, "aspect" | The list in `aspect_ratio`, when it has several and some that are no size |
| `variations`, "variations" | 1 to `max_output_images`, when that is above 1. With a `fixed_image_count` above 1 the wire does nothing. |
| `seed`, "Seed" | A whole number |
| `resolution` of a video, "resolution" | Its list. None when its label has the word `LoRA` and the step has no LoRA, except for `vedit`. |
| `aspect` of a video, "aspect" | The list of `aspect_ratio`, `orientation` or `resolution_ratio`, the first that the model has. For `tvideo` and `ivideo` without a list `16:9`, `9:16` and `1:1`. |
| `size` of a video, "size" | Its list |
| `duration` of a video, "duration" | The list of `duration`, else of `seconds`, for the size that goes out; else the steps of a range, up to 120 of them; else the range; else 5 and 10. A time. |
| `fps`, "fps" | The list of `fps`, else of `frames_per_second` |
| `num_samples`, "samples", for music "Samples" | The [numbers that the model takes](#settings-that-only-some-models-take), when its limits are at most 16 apart |
| `duration` of `music` and `remix`, "Duration (sec)" | `min_duration` to `max_duration`, when the row has both. For `remix` only with a price above 0 in `per_second`. A time. |
| `response_format`, "Format" | The formats in the row, else `mp3`, `opus`, `aac`, `flac`, `wav`, `pcm`. For `remix` only with formats in the row. |
| `music_mode`, "What to do with the track" | The list, without `text` |
| `strength`, "Strength"; `repainting_start`, "Repaint or extend from (sec)"; `repainting_end`, "Repaint or extend to (sec)" | `min` to `max` in the row. The last two are times. |
| `voice`, "Voice" | The list in `voices`. Also a word without spaces that no model of the catalog lists: a voice of your own. |
| `language` of `tts`, "Language" | The list in `language.values`, with the default before it when it is not in there |
| `language` of `transcribe`, "language" | `auto` and `supported_languages`. Without a list any word without spaces. |
| `speed`, "Speed" | 0.25 to 2 |
| `start`, "start (sec)"; `length`, "length (sec)" | A number from 0. Times. |
| An option of a picture model, its key with a capital letter and spaces for `_` | One that the model [declares](#settings-when-a-wire-names-the-model) with several values or a range, unless it has `settings` |
| An option of a video model, its `label` or else its key | One of the type `select`, `string` or `text` with a list of several, or of the type `number` or `integer`. Not one that is `hidden`, the number of samples, the [job](#the-extra-inputs-of-a-video-step), `task`, the names above, `num_frames`, or a name that starts with `lora`. |

An option that no wire can fill, or that no model of the catalog has, is refused with `invalid-setting`: `A wire can’t set “{setting}” on this model. Remove that wire from the workflow.` One that only other models have is left out.

**How a text is read.** White space becomes single spaces and is taken off both ends. Then the characters `"`, `'`, `*`, `_` and `` ` `` go at both ends, at the end also `.`, `,`, `;` and `!`. When nothing is left, the setting is cleared, and the model uses its default. For a list the first of these that fits counts:

1. The text as it stands is a choice, or it is one without the characters at its ends. Then a choice, then a label, that is the same when case, spaces, `_` and a `-` that no digit follows do not count and `×` and `*` are `x`.
2. When all choices are numbers (`8`, `8s`, `8 sec`, `2x`, `24 fps`), beside `auto`, `source`, `original` and `default`: the one nearest to the number in the text, the lower one on a tie. Without a number in the text nothing fits, and the next rules are not asked.
3. When the list has two shapes or more: the choice with the shape in the text.
4. The only choice with a digit in it that is a word of the text, as it is or without the `p` at its end: `in 720p` and `720` are both `720p`. Any character but `a-z`, `0-9`, `.` and `:` ends a word.
5. When the text has a size in pixels: the nearest of the choices `1k`, `1.5K`, `4mp` or `1080p`, by the ratio of the pixels, the smaller one on a tie. `4mp` has 4 × 2²⁰ pixels, `1080p` is 1920 × 1080, and `1k` is 1024 × 1024, or 1024 × 576 in a list with a choice such as `720p`.

For a setting without a list the number in the text counts, moved into its limits, and rounded to a whole one for a seed and the type `integer` (halves up). It goes into `modelOpts` as a number, a choice as text.

*The number in a text.* There must be exactly one: `1,000` and `1.5` are one, `1,5` is 1.5, and `16:9` or `2 or 3` are two. A `-` right before it counts when it does not follow a letter, a digit, `_` or `.`. A number before `%` is none. For a time the word right after it, with at most a space and a `-` between, must be a second (`s`, `sec…`, `sek…`, `seg…`, `秒…`), a minute (`m`, `min…`, `分…`) or a millisecond (`ms`, `milli…`), or there is none. So `3 shots` is no time. `1:30`, `1 min 30` and `1m30s` are 90 when they are the whole text. For anything else the word does not matter: `4 images` is 4.

*The shape in a text.* Two numbers with `:`, `/`, `x`, `×` or `*` between them and at most one space on each side, once in the text, and between 1:4 and 4:1. They are pixels as well when both are at least 64 and there is no `:` or `/` between them. Without such numbers one of the words `landscape`, `horizontal`, `wide`, `widescreen` (16:9), `portrait`, `vertical`, `tall` (9:16) or `square`, in a text of at most three words of `a-z`.

*The choice for a shape.* The shape of a choice is a ratio, a size, or a name in the [table of shapes](#the-shape-of-the-source-picture) without `1k` and its like, also behind a resolution as in `720p_9:16`.

- Only choices on the same side count: upright, wide, or square within 2%. So a portrait never becomes a landscape.
- When some have the resolution of the saved value in front, only those.
- For a word, when all of them are sizes in pixels, only those with at most 1.05 times the pixels of the saved value (without one 1024 × 1024), or of the smallest when that is larger. So a word does not make a picture dearer.
- Then those with a shape as near as the nearest: at most 0.03 farther in |ln(a ÷ b)|.
- Of these the largest with at most 1.05 times the wanted pixels, else the smallest above: the least of *wanted ÷ own*, or of 100 × *own ÷ wanted* for one above. Wanted are the pixels in the text, else those of the saved value. Without any, or on a tie, the nearest shape counts, then the first in the list.

**A shape under another name.** A model may have its shapes in `size`, `aspect` or `resolution`. When a wire into `size` or `aspect` finds no such setting, or one without shapes that does not have the text as a choice while the text names a shape, the other one gets it, if it lists shapes and has no wire of its own. The same goes for the shape of the source, when the other one can follow it. A `size` with steps such as `1k` then also gets the step that the text means by the rules for a list.

**The shape of the source.** `auto`, `match`, or one of `source`, `input`, `input image` and `picture`, with or without `the`, alone or after `match`, `same`, `same as` or `as`, sets `matchSource` for `edit` and `inpaint`, when the list has a choice that [follows the picture](#the-shape-of-the-source-picture) or shapes to measure it against. Any other text that is not blank switches it off.

**What fits nothing** stops the step with `invalid-setting`: `{Setting} got “{value}” from its wire. Use one of these: {choices}.` The value is the text, cut after 60 UTF-16 units, but not inside a character, with `…` behind it. Up to 24 choices are named, with ` …` when there are more. For a list of more than 8 numbers with the same distance, and for limits, the end is `Use one number from {min} to {max}.`, without limits `Use one number.`

**Without the model in the catalog** nobody can say what a text means. So the run asks NanoGPT for the list before its first other request: `/api/v1/image-models`, `/api/v1/video-models` or `/api/v1/audio-models`, without the key, once for each run and only for the kinds that are missing. It is a list that costs nothing. The rows that were given come first. When it has no such model either, or does not come within 30 seconds (an answer that is no JSON is not asked for again), the wire is refused with `invalid-setting`: `This model’s settings are not known, so the value from the wire can’t be used. Check your connection or pick another model.` A graph without such a wire asks for no list.

**Before the run** every wire into an option is checked, and every text that is [known](#checks-before-a-run) by then. A model that no list has is refused then too, unless all these wires may bring nothing. When its list is asked for, the other checks of the step wait for it, and still come before the first request that costs money.

### Settings when a wire names the model

A wire into `model` can name another model than the one whose settings are saved in the step. The step is then fitted to the row of this model in the catalog, before its [settings](#settings-that-only-some-models-take) are worked out. Without a row, or when the wire names the saved model, nothing is changed here.

Left out without a warning:

- `llm`: `format` when `structured_output` is `false`, and `showThinking` when `reasoning` is `false`.
- `image`, `edit` and `inpaint`: every key of `modelOpts` that the model does not declare in `supported_parameters`, with a value that it offers. A list of texts, or one under `values` or `options`, names the values. A range has `min` and `max`, or `minimum` and `maximum`. `"type": "boolean"` and `"type": "string"` take anything. These are no such settings: `resolutions`, `aspect_ratio`, `image_size`, `seed`, `loras`, `markup`, `negative_prompt`, `num_inference_steps`, `guidance_scale` and `enable_prompt_expansion`, names that start with `max_`, `min_`, `fixed_`, `target_`, `exact_`, `quote_`, `input_`, `optional_` or `prompt_`, and names that end in `_algorithms`, `_dimensions` or `_constraints`.
- A setting with `applies_to` or `formats` needs one of those values in the choice that offers them, which can be `size`. The settings that a model lists under one value of a choice, such as `gif`, need that value. For all this the saved `size` counts.
- `tvideo`, `ivideo`, `vedit` and `lipsync`: every key of `modelOpts` that is blank or has no entry in the parameters of the model, and every key whose [`showWhen`](#the-extra-inputs-of-a-video-step) does not hold with the options that are left, in their order. When an entry of the type `select`, `string` or `text` lists values, any other value goes too if the list has only one. Else it becomes the default, or the first in the list when the model names none, or the nearest when the default is not in the list.

Different from the saved model:

- An effort of `llm` that is not in `reasoning_efforts`, a list that is not empty, is left to the model, with the warning `setting-dropped`. The saved model follows [the rule for a saved effort](#settings-that-only-some-models-take).
- A picture step without an `aspect` counts with the `aspect_ratio` in its saved `modelOpts`. The rules of the table then decide: a listed one stays, any other becomes the first.
- `edit` and `inpaint` with an automatic shape: when the setting for the shape holds `auto`, `match_input_image` or `adaptive` for the saved model, the wired model gets the shape of the picture as with `matchSource: true`. Not when `matchSource` is `false`.

`format: JSON` is left out for the saved model too when the catalog says that it has no `structured_output`: such an answer is billed and empty.

### Long prompts

Some picture, video and sound models limit the length of a prompt. The executors know the limits that were measured, read those of sound models from the catalog, and learn one from a rejection for later runs of the same loaded workflow. A longer prompt is cut at the end of a sentence or word. `promptTrims` in the report lists each cut. A rejected request is not sent again.

### Media that a model does not take

| Wired media | What happens |
| --- | --- |
| The catalog says that the model cannot take this kind: a picture for `llm`, `vision` or `decide`, a sound, clip or [document](#documents) for `llm`, a portrait for `lipsync`, a character image for `vedit`, a picture for a `model3d` model that takes only text, a file for a `remix` model that takes only links | Refused with `unsupported-model-input` before anything is paid |
| Extras: a keyframe or one of the [extra inputs of a video step](#the-extra-inputs-of-a-video-step) that the model does not list, files over its limit, a mesh for a model that builds from scratch, the picture at `image` for a `model3d` model that takes only a 3D file | Left out, with the warning `input-dropped` |
| Pictures for `model3d` that the model cannot take [as they are wired](#what-a-3d-model-is-given) | Refused before anything is paid |
| The model is not in the catalog, or there is no catalog | Sent, each under its usual name. Also a mesh, unless the model is [known](#video-and-3d) to build from scratch. |

## Catalogs

A catalog is a saved list of what the models support. You supply it with `--catalog FILE`. The executors fetch one only for a [text wire into a setting](#text-wires-into-settings) or a [voice sample](#a-voice-sample) of a model that is not in it. Without it nothing that depends on a model is checked, and [some settings](#settings-that-only-some-models-take) are left out with a warning. A model that is not in it is treated as unknown.

The file is one of these:

- one object with the lists you have: `{"chat": [...], "image": [...], "video": [...], "audio": [...], "model3d": [...], "decision": [...]}`. Each list may also be a whole answer, `{"data": [...]}`.
- a saved answer of `/api/v1/video-models`, or its `data` list.

A file that is not JSON has the code `invalid-json`, one with another shape `invalid-input`.

For chat models these `capabilities` are read: `vision` (pictures), `audio_input`, `video_input` and `structured_output`. A row without `capabilities` says nothing, and a row with them denies every one that is missing or false.

## Custom endpoints

The `endpoint` step posts JSON to the `url` in the graph.

- `https` works for any host. `http` works only for this computer, private network addresses and `.local` names. A user name or password in the URL is refused.
- `auth` goes out as the `Authorization` header. `Bearer ` is added when it is a single word. The provider key is never sent.
- Only a 307 or 308 within the same address is followed. Any other redirect is an error that names the target.
- Relative links in the answer belong to the endpoint's address.
- The step waits 30 minutes for an answer, like other requests. It is never sent twice.
- NanoGPT's [size limit](#size) does not apply.
- An address or a mode that arrives as nothing but spaces leaves the saved one.

| `mode` | Sends | Reads |
| --- | --- | --- |
| `chat` | a chat request | `choices[0].message.content` |
| `image` | `model`, `size`, `n`, `prompt`, `imageDataUrl` | `data[].b64_json` or `data[].url` |
| `video` | `model`, `prompt`, `imageDataUrl`, `videoUrl` or `videoDataUrl` | `url`, `videoUrl` or `output.video.url` |
| `audio` | `model`, `input`, `audioUrl` or `audioDataUrl` | `url`, `audioUrl` or the sound itself |
| `json` | `text`, `image`, `video`, `audio` | text, or the whole answer as text |

In `chat` mode the parts have the same order as in an [`llm`](#text) request, without a clip. A hosted sound is downloaded and inlined. Its `format` is found [in the same way](#sounds-and-clips-for-a-chat-model), but an unknown one goes out as `wav`. Without a prompt, `chat`, `video` and `audio` send an empty text, and `image` and `json` leave it out.

`mode` can also carry an address, as in `image · /v1/images`. A path is joined to the host in `url`.

The result can be a picture, clip or sound behind a [link to this computer or its network](#links-to-this-computer-or-its-network). The step is then done, with the link as its result. The steps after it get the file only when the endpoint is on this computer or its network itself.

A wire into `mode` or `url` can switch the step to another kind of result than the next step is wired to. When none of the ports that a step is wired to came back, that step does not run on its saved fields. A wire whose input another wire fills does not count.

- When another step is wired to something that did come back, it is `skipped` with the reason `branch`, like the other route of a Decide. So is every step after it, also one that has other inputs.
- Otherwise it fails with `missing-input`.

## Local media

### Programs that local steps need

PNG pictures, PCM WAV sound of any length and matching MP4 clips (`combine` with `dedup` off) need no other program. The sprite steps never do.

| Step | Always needs |
| --- | --- |
| `extractaudio`, `soundtrack`, `mixaudio` | `ffmpeg` |
| `vframes` | `ffmpeg`, `ffprobe` |
| `tts` with a [voice sample](#a-voice-sample) that goes out as a file and is no WAV | `ffmpeg`. With `ffprobe` a short MP3 stays as it is. |
| `trimvideo`, `combine` with `dedup` on, which is the default | `ffmpeg`, `ffprobe`, an H.264 encoder |
| `depthshift` | `ffmpeg`, an H.264 encoder |
| `render3d` | Chromium or Chrome. For a video also `ffmpeg` and an H.264 encoder. |
| `lettering`, and `qr` unless its `look` is `plain` | Chromium or Chrome |
| `vlettering` | Chromium or Chrome, `ffmpeg`, an H.264 encoder. With a clip also `ffprobe`. |
| `upload` whose picture is a Texture maker recipe | Chromium or Chrome |
| `resize`, `mask`, `qr`, `composite`, `depthshift` and every step that sends pictures to the provider, with an [SVG](#svg) | Chromium or Chrome |
| `game`, `draw2d`, `build3d` | Chromium or Chrome, with its sandbox. For a `game` with a video also `ffmpeg` and `ffprobe`. |

- Other formats need `ffmpeg` and `ffprobe` on `PATH`, version 4.4 or later. A step that finds them missing fails with `missing-tool`.
- Chromium is found on `PATH`, in Playwright's folder, or at the path in `NANOODLE_CHROME` or `CHROME_PATH`. When a `qr` lacks it, the message also names the `look` that does without: `plain`.
- Chromium that does not start is `missing-tool`. One that ends in the middle of a step is `media-failed`.
- The H.264 encoder is `libx264` when ffmpeg has it, then OpenH264, then an encoder of the graphics card or system. Each is tried on a test picture first.

### Files in 3D

- `mupload` gives its `model`, else its `url`, which must start with `https://`. Another address is refused with `invalid-input` before the run. The link is handed on as it is and never fetched by this step.
- `render3d` opens GLB and self-contained glTF, `slice-3d` also a Gaussian PLY. For any other file they fail with `media-failed`, and the message names the kind of file and what the step opens. The kind is read from the first bytes: GLB, FBX, PLY, BLEND, USDZ, 3MF, ZIP, glTF, STL (also a binary one, by its size) or OBJ. When those do not tell and the file cannot be opened, the ending of the link does.
- A linked 3D file that cannot be downloaded has the code `download`. The message says that the file behind the link cannot be read and should be uploaded.

### What the steps do

| Step | Behaviour |
| --- | --- |
| `resize` | `fit` keeps the shape and never enlarges. `fill` covers the box and cuts both sides equally. `exact` ignores the shape. A PNG stays a PNG. Other pictures become JPEG, or PNG when some of the result is see-through. At most 8192 pixels a side. |
| `vframes` | 1 to 48 pictures. From the end, `frame1` is the last picture and each next one is what is on screen `gap` seconds earlier. From the start, each is the first picture at or after its time. `stride` counts pictures instead and wins over `gap`. `startSec` and `endSec` are inclusive. A range of a WebM is [different](#reading-a-clip). A wire from `frame5` raises a lower count to 5, `0` too. Without such a wire a count outside 1 to 48 is refused as it was given. |
| `combine` | Clips play in port order. The first clip sets the size, as it is shown. Others are fitted with black bars. `dedup` leaves out the first picture of each later clip, and its sound. Pictures keep their times. One clip with sound gives the whole video sound. |
| `soundtrack` | Replaces the sound. The pictures, their times and their shape stay as they are, and the sound ends where the last one ends. `loop` repeats a short sound. `keepSound` [adds the new sound to the video's own](#adding-sounds-up). |
| `mixaudio` | One WAV from several sounds, `together` or in `sequence`. See [adding sounds up](#adding-sounds-up). |
| `trimvideo` | A part of a clip, made small enough for a request or fitted into a size, as an MP4. See [trimming a video](#trimming-a-video). |
| `trim`, `extractaudio` | WAV from `start`, [as good as the next step needs](#the-quality-of-a-cut-sound). A `trim` without a length takes 30 seconds, an `extractaudio` everything. |
| `composite` | Two or more pictures as a PNG: stacked (`over`), side by side (`row`), in a grid (`grid`) or [all on the first one](#pictures-on-the-first-one) (`layer`). At most 8192 pixels a side. |
| `depthshift` | A seamless loop from a picture and its depth map. |
| `slice-3d` | Layers of a GLB, a self-contained glTF or a Gaussian PLY as one strip, with a layout and a preview. With `frames` above 1, one strip per pose of the animation `clip`. A PLY has no animation: `frames` above 1 or a `clip` is `invalid-setting`. |
| `sprite-stack-render` | Draws the strip as a turned stack. An animated strip or `turntable` also gives a video. |
| `render3d` | A picture or a turntable video of a GLB or a self-contained glTF. For a video a `transparent` background is drawn as `#000000`, so that soft edges blend into it. A step that is wired to the video of a render set to a picture fails with `missing-input`, before the run when that is known by then. It does run when the picture of the same render, or another wire to the same port, goes to it too. |
| `mask` | A [black and white picture](#masks) of what is solid or bright in another one, for `inpaint`. A PNG of the same size. |
| `qr` | A [QR code](#qr-codes) in black and white or grown out of two materials, alone or on a picture. The other looks are a JPEG. Black and white is a PNG, but a JPEG on a picture that is neither a PNG nor an SVG. Alone it is 1024 × 1024 pixels. |
| `lettering` | Words cut from one material and sewn on another. A JPEG of 1024 × 1024 pixels. |
| `vlettering` | [Words that move](#video-lettering), alone or over a clip or a picture. An MP4 of at most 3 minutes. |
| `upload` | Hands on its picture. A Texture maker recipe is drawn first: a JPEG of 1024 × 1024 pixels for `size` 1024, otherwise of 512 × 512. |

#### The quality of a cut sound

`trim` and `extractaudio` write 16-bit WAV. The steps that their result is wired to decide the rest, whether those run or not:

| Wired to | Sound |
| --- | --- |
| any `transcribe`, `llm` or `lipsync` | 16 kHz mono |
| else, any step that is not `trim`, `mixaudio`, `soundtrack` or `vlettering` | its own rate with one or two channels. When its samples in base64 would pass 4,482,662 characters, 16 kHz mono. |
| only `trim`, `mixaudio`, `soundtrack` and `vlettering`, or nothing | its own rate with one or two channels. Above 256 MiB (23 minutes at 48 kHz in stereo), 16 kHz mono, because the result must fit in one text. |

More than two channels become two. Without ffmpeg, a WAV file that has more becomes 16 kHz mono.

The rotation that a camera stored in a picture or clip is applied, as in a browser. The one in a WebP is not, because browsers ignore it. The pixel shape of a clip counts in `vframes` and `combine`: pixels come out square. Of an animation, the first picture is used. A file that cannot be read, a video without sound and a start past the end have the code `media-failed`. So has a playlist (HLS, DASH or ffconcat) in place of a file, because ffmpeg would open the files and addresses that it lists.

A step's time limit, the run's limit and Ctrl-C stop the programs that a step started. However a step ends, no program of it keeps running and its temporary files are removed, also the folder that Chrome leaves in the temporary folder when it is killed. A step that draws in Chromium also ends after two minutes, with `timeout`. `vlettering` gets two more minutes with each picture.

### Files from links

- An `upload`, `aupload` or `vupload` hands on a link as it is and fetches nothing. Model steps pass it on where the model opens links, also as the `background` of a `vedit`. A step that has to send the file itself fetches it.
- Every local step takes a link where it takes a file, and downloads it itself. A failure is that step's, with the code `download` and the link in `url`.
- For a picture, sound or video an empty answer is `download` too. So is one that the server calls HTML, XHTML or JSON (`text/html`, `application/xhtml+xml`, `application/json`, `text/json` and those that end in `+json`), unless its first bytes are those of a [known kind of file](SPEC-report.md#file-endings): some servers give every file one type.

### How pictures are drawn

`resize`, `composite` and the mask of `inpaint` draw a picture onto a canvas by one rule. It does not hold for a picture that is only made smaller to [fit into a request](#size).

1. **Average.** `nx` is the width of the picture divided by the width it is drawn at, rounded down, and at least 1. `ny` is the same for the heights. Every block of `nx` × `ny` pixels becomes one pixel, its average. The blocks start at the top left. Those at the right and bottom edge hold what is left.
2. **Blend.** Canvas pixel `x` lies at `(x + 0.5 − left) ÷ drawn width × picture width ÷ nx − 0.5` in the averaged picture, and is a linear blend of the two pixels there. Downwards it is the same, so four pixels count. A position before the first pixel or after the last one takes that pixel.
3. **Opacity.** In both steps a colour counts by its opacity: multiplied by it before, divided by the resulting opacity after. A clear pixel has no say in the colour beside it. Results are rounded to the nearest whole number after each step.

A sample of 16 bits keeps its high byte, also in a mask.

A PNG has to follow this rule in every executor, to within 2 levels of 255 for the opacity and for the colour of an opaque pixel. The colour of a pixel that is partly clear may be further off, the more the clearer it is, because some libraries store it multiplied by the opacity: 4 levels at half opacity. Pillow does all this with `RGBa`, `reduce` and a bilinear affine `transform`. For another format the program that reads it may do the scaling. The pixels can then be a few levels apart, but colours still count by their opacity. Laying the picture on black before it is scaled does that.

#### Pictures on the first one

With the `layout` `layer`, `composite` makes a picture as large as the first one, W × H pixels. The `background` fills it, the first picture is drawn on it at its own size, and then every later one, in the order of the ports. `gap` does nothing here. A later picture of w × h pixels gets this place, worked out in 64-bit floating point and in this order:

```text
k      = scale ÷ 100, where a scale below 1 is 1 and one above 1000 is 1000
fit    = min(W ÷ w, H ÷ h) × k
width  = round(w × fit), at least 1
height = round(h × fit), at least 1
left   = round((W − width) × (x ÷ 100))
top    = round((H − height) × (y ÷ 100))
```

`round` gives the nearest whole number, and the higher one of two that are as near: 2.5 becomes 3 and −2.5 becomes −2. `scale`, `x` and `y` are 50 when they are not set, and may have fractions. `x` and `y` may be below 0 and above 100. What lies outside the first picture is cut off.

#### SVG

- **What is one:** a file whose first element is `<svg`, after a byte order mark, white space, an XML declaration, comments and a document type. Only the first 6144 bytes are looked at. The name and the declared type do not count.
- **Its size** is what a browser gives it: `width` and `height`. When one is missing, the other and the shape of the `viewBox` decide. When both are, that shape is fitted into 300 × 150. Without a `viewBox` a missing side is 300 or 150. A size of 0 is `media-failed`, like an SVG that is not valid XML.
- **`resize`** works out the new size from this one and draws the SVG at the new size, so that edges stay sharp. `fit` does not make it larger. No other program is needed.
- **A step at the provider** sends it as a PNG, [as the model takes it](#pictures-as-the-model-takes-them). An SVG mask is drawn at the size of the source.
- **Other local steps and `decide`** draw it at its own size, at most 8192 pixels a side, and go on as with a PNG.
- **Chromium** draws it, on `page.html` in the package's `page-assets` or `page_assets` folder. The `README.md` there describes its jobs `svgSize` and `svgPicture`. No script in it runs. Nothing is fetched for it and no file is read: links to pictures, styles and fonts stay empty. HTML inside it is drawn, as in the editor. Letters come from the fonts of the computer.
- **Without Chromium** the run is refused with `missing-tool` when a step that has to draw is sure to get an SVG: a `data:` URL in the step itself or in an `upload` that is wired to it, given with `--input` or saved. For a local step and `decide` also the port `image` or `images` of an `image`, `edit` or `inpaint` step whose model makes nothing else. Those models are `ideogram/vector` and `recraft-ai/recraft-vectorize/image-to-vector`. In any other case, also for a link, the step fails with `missing-tool` when the SVG arrives.

### Pictures that are known before the run

A `mask` that goes by transparency fails with a picture that has no see-through parts, and a `qr` fails with one that is too small. When the picture is known before the run, the run is refused before anything is paid. This much is known, by what is wired to the port `image` of the step:

| Wired step | No see-through parts | Pixels of the shorter side |
| --- | --- | --- |
| `upload` that holds a PNG | when its color type is 0, 2 or 3 and no `tRNS` chunk comes before the first `IDAT` | in its `IHDR` |
| `upload` that holds a JPEG | always | in its frame header, the first marker from `C0` to `CF` other than `C4`, `C8` and `CC` |
| `upload` that holds a WebP whose first chunk is `VP8 ` | always | in that chunk |
| `upload` with a [recipe](SPEC-format.md#texture-maker-recipes) | always | 1024 for `size` 1024, otherwise 512 |
| `lettering` | always | 1024 |
| `qr` | always | those of the picture it lies on, or 1024 |
| `mask` | always | those of its own picture |
| `resize` | when its own picture is known to have none | not known |

- The picture is the one that the run will use: saved or given with `--input`, as a `data:` URL. Its first bytes tell what it is, not its stated type. What a damaged file does not say is not known.
- No pixel is looked at. A PNG that has a channel for opacity, but only solid pixels, fails when the step runs.
- The shorter side is the same when the file asks to be turned.
- Nothing is known when several wires lead to the port, because one of them may bring nothing.
- `mask` is checked when its `from` is known, and `qr` when its text is. Anything else is found out when the step runs.

### Masks

`mask` makes every pixel of a picture white (`#ffffff`) or black (`#000000`), always fully opaque. The sums are in 64-bit floating point. R, G, B and A are the pixel's colour and opacity, 0 to 255.

1. **Value.** With `from` set to `brightness` it is `(0.299 × R + 0.587 × G + 0.114 × B) × A ÷ 255`, so that a clear pixel counts as dark. With anything else it is A.
2. **Cut-off.** A pixel is white when `value + 0.000001 ≥ level × 2.55`. A `level` below 1 is 1 and one above 100 is 100. It may have a fraction. The small number makes up for rounding: the three parts of the grey 51 add up to 50.99999999999999, and a `level` of 20 asks for 51. It is the same with 102 at 40 and 204 at 80.
3. **Swap.** With `invert`, black and white change places.
4. **Grow.** `grow` is moved into −1000 to 1000 and then rounded: to the nearest whole number, and to the higher one of two that are as near, so 1.5 is 2 and −1.5 is −1. Above 0, every pixel becomes white that has a white one within that distance: one that lies `dx` pixels across and `dy` pixels down, with dx² + dy² ≤ grow². Below 0, every pixel becomes black that has a black one within the distance, by the same rule. What lies outside the picture is neither black nor white.

`level` is 50 and `grow` is 0 when they are not set. A distance of up to 1000 pixels asks for a way that does not look at every pixel around every other one: first find the distance to the nearest white pixel up or down in each column, then see in each row how far to both sides such a column reaches.

Two results are `media-failed`:

| Problem | Message |
| --- | --- |
| Not by brightness, and no pixel of the picture is less than fully opaque | `This picture has no see-through parts. Connect a cutout, or go by brightness instead.` |
| No pixel of the mask is white | `Nothing is white in this mask. Change the cut-off, or swap black and white.` |

The first one stops the run before it starts when the [picture is known](#pictures-that-are-known-before-the-run) by then.

### Reading a clip

`vframes`, `combine`, `soundtrack` and `trimvideo` go by the pictures in a file, not by the rate and length that it states. Recordings are often uneven, and a file can leave its length out or state a wrong one.

**Size.** With a pixel shape other than 1:1 the narrow side grows, rounded to the nearest pixel. So 720x480 at 32:27 is 853x480, and 720x480 at 8:9 is 720x540. No stated shape, or one with a 0, is 1:1. A stored quarter turn swaps the sides afterwards. In ffmpeg the filter is `scale=round(iw*max(sar\,1)):round(ih/min(sar\,1)),setsar=1`; without `round` it cuts the fraction off. In `combine` it comes before the scale that fits a clip into the frame.

**Times.** `ffprobe -select_streams V:0 -show_entries packet=pts_time,duration_time,flags:format=start_time` lists the pictures without decoding them.

- Take the format's `start_time` off each time and sort by time. Packets come in decoding order.
- Leave out packets with `D` in `flags`. A cut clip still holds those pictures, but they are not shown.
- When a packet has no time, as in an AVI with B-frames, the times are unknown. `vframes` then looks for the last picture 1.5 pictures before the stated length. `combine` goes by the stated rate and length. `trimvideo` goes by the stated length. `soundtrack` plays the clip through once without an output file and reads the end from `-progress`, also when ffprobe is missing.
- Compare times with half a millisecond to spare. WebM rounds them to a millisecond.
- The last picture ends after its stated length. When that is missing or 1 ms, it lasts as long as the one before.
- A recording by Chrome can state a length that ends where its last picture starts. A browser never shows that picture. These steps do.

A clip is even for certain when its video stream states a length and `avg_frame_rate` equals `r_frame_rate`. Then `combine` and `soundtrack` go by the stated numbers, so that a normal clip takes no extra pass. Matroska and WebM never state the length of a stream, and can state one rate for uneven pictures. An uneven MP4 with B-frames can state a length that ends before its last picture: use the longer of the two.

**`vframes`.** Without `startSec`, `endSec` and `stride`, counting back starts at the time of the last picture. The picture for `i` gaps back is the last one that starts at or before that time minus `i × gap`, or the first picture when there is none. Counting forward stops at the last picture.

A range (`startSec` or `endSec`) of a WebM, which starts with the bytes `1a 45 df a3`, goes by the clock as in a browser, which gets no list of its pictures. The last time is `endSec`, but at most a millisecond before the end of the clip. Counting back starts there, counting forward at `startSec`, and each next time is one `gap` further, as long as it is inside the range. The picture for a time is the one on screen: the last that starts at or before it. So one picture can come twice. This does not go for a `stride`, nor for a `gap` of 0 with more than one picture.

A range without a picture is `media-failed`: `No video frames in the requested range`.

**`combine`.**

- The seam is the first picture of a later clip. Its sound goes with it: as many seconds as pass until the second picture. A clip of one picture keeps it.
- The result has a fixed rate only when all clips are even and have the same rate, between 1 and 240 pictures a second. Otherwise each picture keeps its own time (`-fps_mode vfr`) and the last one its own length. No picture is repeated to fill a rate, and none is lost.

**`soundtrack`.** The picture is copied. When MP4 cannot hold its format, as with VP8, it is encoded with `-fps_mode vfr`. Without that option ffmpeg fills a recording by Chrome up to 1000 pictures a second.

**Versions of ffmpeg.** These differences matter:

| Since | Difference |
| --- | --- |
| 5.1 | `-fps_mode` is new. Before it is called `-vsync`, which 9 no longer knows. So try `-fps_mode` first, and the old name when the message says `Unrecognized option 'fps_mode'`. |
| 5.1 | The `setts` bitstream filter can set the length of the last picture (`duration`). For older versions `combine` ends the last clip with a second copy of its last picture, a full picture later, and adds `-enc_time_base 1/90000`. That copy may show up as one extra picture. |
| 5.1 | ffprobe knows the section `stream_side_data`. `stream_side_data_list` works in every version. |
| 7 | `-r` together with `-fps_mode vfr` is an error. |

### Adding sounds up

`mixaudio` makes one sound from those on `audio`, `audio2`, `audio3` and so on. The number in a port belongs to its settings: `volume2` and `start2` are for `audio2`, also when `audio` is empty. `volume` and `start` are for `audio`.

1. **Decode.** Take the first sound of each file at 44.1 kHz with at least 24 bits. One channel stays one. More than two become two, as a browser folds them: with 5.1 sound, left is left + 0.7071 × centre + 0.7071 × left rear. In ffmpeg this is `-map 0:a:0 -af aformat=sample_fmts=flt:sample_rates=44100:channel_layouts=mono|stereo`. AAC fills its last packet with silence, and ffmpeg decodes that too. So a sound in an MP4 or M4A file is cut after `(min(ticks, end) − start) ÷ timescale` seconds: `ticks` is the sum of the packet lengths (`stts`), and `start` and `end` are those of a plain edit list (`elst` with one entry), or 0 and no end without one. Other edits, and files that state no such length, such as raw AAC, keep what ffmpeg decodes.
2. **Place.** With the `mode` `together` a sound begins at sample `round(start × 44100)`. With `sequence` each begins at the sample after the last one of the sound before it, in the order of the port numbers, and `start` does not count. A port that is empty or brings a blank is left out.
3. **Add.** A sample of the result is the sum of the samples at that place, each times its volume ÷ 100. The result has two channels when any of the sounds has, otherwise one. A sound with one channel then goes to both sides at its full level, without the 3 dB that ffmpeg takes off. The result ends with the sound that ends last, also when its volume is 0.
4. **Peak.** `p` is the largest absolute sample, and at least 1 (full scale). Every sample is `sum ÷ p × 32767`, rounded to the nearest whole number. So a mix that would be too loud becomes quieter as a whole, and one that fits stays as it is.

The result is a 16-bit PCM WAV at 44.1 kHz.

| Setting | Read as |
| --- | --- |
| `volume` | A number in percent. Below 0 is 0 and above 400 is 400. What is no number is 100. |
| `start` | Seconds. Below 0 is 0. What is no number is 0. |

- No sound at all is `missing-input`. The run is refused when that is sure before it starts.
- The result can last 20 minutes. A longer one is `media-failed`. With `together` a `start` of 1200 or more on a port that is sure to get a sound refuses the run with `invalid-setting`.
- A file in which no sound can be read, or that holds no samples, is `media-failed`.

**How exact.** The samples of a WAV at 44.1 kHz come through unchanged, so results have to agree to within 2 of 32767. Sound with another rate goes through a converter, and MP3, AAC and Opus through a decoder, which differ a little. A steady level then has to agree to within 20 of 32767, the peak of a tone to within 1 dB and the length to within 0.06 seconds.

**`soundtrack` with `keepSound`.** The result has the pictures of the video, and as its sound the new one added to the video's own. `videoVolume` and `audioVolume` are read as `volume` is. Without `keepSound` they do not count.

- The mix has two channels at 48 kHz and is as long as the pictures: `round(length × 48000)` samples. Each sound is cut there, and silent after its own end. With `loop` only the new sound repeats, without a gap: it is decoded once and cut as in step 1, and after its last sample comes its first one again. Reading the file over and over (`-stream_loop`) leaves holes with MP3, AAC and Opus.
- The length counts from the start of the file, also when the sound of the video begins before its first picture. (Without `keepSound` this library still leaves that time out for a clip with even pictures, and loses as much at the end.)
- The video's own sound keeps its place in time. When it starts after the pictures, or has a hole, there is silence. In ffmpeg that is `aresample=async=1:first_pts=0`.
- The peak rule is the same. The mix is then encoded as the new sound alone would be.
- A video without a sound track gets the new sound alone, at `audioVolume`.
- A sound track that is there but cannot be decoded, or is empty, is `media-failed`. The video is not made silent without a word. So is a new sound without samples.
- A video of more than 20 minutes is `media-failed`.

### Trimming a video

`trimvideo` takes the part from `start` to `start + length` of a clip, on the clock that [reading a clip](#reading-a-clip) gives. The result is an MP4.

| Setting | Read as |
| --- | --- |
| `start` | Seconds. Below 0, or no number, is 0. |
| `length` | Seconds. 0 or less, or no number, is up to the end of the clip. A part never goes past that end. |
| `size` | `send`, `keep`, or the longest side in pixels. Empty is `send`. Capital letters do not count. Any other word, and 0 or less, is 1280. |

1. **The end of the clip** is where its last picture ends. A `start` less than 0.01 seconds before it, or after it, is `media-failed` with `The start is after the end of this video.`
2. **Nothing to do.** The clip comes back as it was given, a link as that same link, when all of this is true: it is an MP4 or MOV file, the part begins before 0.01 seconds and ends less than 0.01 seconds before the end of the clip, and it already fits. With `keep` everything fits, with `send` a file of at most 3,000,000 bytes, and with a number a picture whose longest side is no longer than that.
3. **Length.** Any other part of more than 600 seconds is `media-failed` with `The result would be longer than 10 minutes. Choose a shorter length.`
4. **Sound**, as described below. Its size is the bytes of its packets, plus 16 for each packet.
5. **Size and bit rate**, from the table below.
6. **Pictures.** The first one is what is on screen at `start`, at time 0. Each other one keeps its time. A picture that comes sooner than 0.97 ÷ `cap` − 0.0005 seconds after the last one that was kept is left out. The half millisecond is there because MKV and WebM round times: 60 pictures a second are 16 or 17 ms apart in them, and all of them stay. The last picture stays until the end of the part. No picture is added. A part that ends less than 0.001 seconds after `start`, or after the first picture of the clip, has no picture and is `media-failed`.
7. **Too large.** When a result for `send` has more than 3,000,000 bytes, `room` becomes `room × 0.92 × 3000000 ÷ bytes` and steps 5 to 7 run again. The fourth one that is too large is `media-failed` with `This part is too long to fit in 3 MB. Choose a shorter length, or another size.`

**Size and bit rate.** `w` and `h` are the picture as it is shown, turned and with square pixels. `fps` is the number of pictures in the clip ÷ the seconds they last. To fit into a side means `k = min(1, side ÷ max(w, h))`, and then the width is `max(2, 2 × floor(w × k ÷ 2 + 0.5))` and the height the same of `h`. So nothing is enlarged, and both sides are even.

| `size` | `cap` | Side | Bits a second |
| --- | --- | --- | --- |
| `send` | 30 | the first of 1920, 1280, 1024, 854, 640, 480 and 360 for which `bits ≥ w × h × rate × 0.07`, or 0.03 for 360 | the smaller of `bits` and `w × h × rate × 0.5` |
| `keep` | 60 | 4096 | `w × h × rate × 0.2` |
| a number | 60 | that number | `w × h × rate × 0.2` |

Here `w` and `h` are the fitted sides, `rate = min(cap, fps)`, and `bits = (room × 0.92 − sound) × 8 ÷ seconds`, with `room` 3,000,000 at first. The products with 0.5 and 0.2 are kept between 200,000 and 40,000,000. When not even 360 will do, the step fails as in step 7, before anything is encoded.

**Video.** H.264 in the baseline profile (no B-frames), 4:2:0, a key frame at least every 60 pictures. For `send` the bit rate is a limit: with `libx264` this library uses `-crf 18` and sets `-maxrate` and `-bufsize` both to `rate × seconds ÷ (seconds + 1)`, so that a simple clip does not take more bytes than it needs. Otherwise it is what the encoder aims at.

**Colours.** They stay what they are, and the result names them: matrix, primaries and transfer. A clip that does not name one of the three is taken as a browser takes it: BT.709 when the stored picture, before it is turned, has 720 lines or more, and otherwise BT.601 (`smpte170m` in ffmpeg). The size of the result does not count, so 1920x1080 without a name that becomes 640x360 is named BT.709. RGB, as in a GIF, is converted by the same rule. The result always has the limited range. In ffmpeg: `scale=W:H:out_range=tv`, with `:in_color_matrix=X:out_color_matrix=X` when the matrix has no name, and `setparams=colorspace=…:color_primaries=…:color_trc=…` after `format=yuv420p`. The matrix has to be set in any case, because the scale filter forgets it when it changes the range. HDR is not converted: a clip in HLG or PQ becomes 8-bit video that still is, and says that it is, HLG or PQ.

**Sound.**

- AAC in an MP4 is copied, without decoding, with one packet more in front than the part needs. A decoder needs that one to get the next right. An edit list (`elst`) hides it, so that the sound starts exactly at `start`.
- Sound of another kind, in another container, or that starts later than the part, is encoded as AAC at 48 kHz. So is AAC of more than 750,000 bytes when the size is `send`. The bit rate is `750000 × 8 ÷ seconds`, at least 24,000 and at most 128,000, and 128,000 for other sizes. More than two channels become two, and below 48,000 bits a second there is one. Silence fills the time before the sound starts.
- A clip without a sound track, or whose sound ends before the part, gives a file without one.
- When the sound has to be encoded and cannot be decoded, the packets are copied if they are AAC. Otherwise the step is `media-failed` with `Couldn’t read this video’s sound. Save it as an MP4 file and try again.`

**The same bytes every time.** A paid step finds a job that it already started by exactly what it sent. So the same clip, `start`, `length` and `size` have to give the same bytes in every run of one executor on one computer. A fixed number of encoder threads does it, but not with `libx264` under a limit: there only one thread does. The file holds no date and no name of an encoder: the times in `mvhd`, `tkhd` and `mdhd` are 0, the name in the `avc1` entry is empty, and the messages (SEI) in the stream are removed (`-bsf:v filter_units=remove_types=6`). An encoder that cannot do this needs a cache under the SHA-256 of the clip together with `start`, `length` and `size`.

**How exact.** Executors have to agree on the width and height, the number of pictures, the 3,000,000 bytes, the length of the video to within 0.02 seconds and that of the sound to within 0.05. AAC that is copied is right from the first sample on. A flat colour comes out to within 8 of 255 of what the source shows, and a clip full of noise takes the bytes of its bit rate, give or take a third. Bytes and pixels may differ from one executor, encoder or version of ffmpeg to the next. So may the width and height when the first try was too large: OpenH264 keeps to a bit rate less well than `libx264`.

### Lettering and Texture maker recipes

Both are drawn by the editor's own modules in a local headless Chromium, so the pictures are the editor's. The files come with the package, in a folder named `page-assets` or `page_assets`. Nothing outside this computer is contacted, except to fetch a wired picture that is a link.

**Words.** Tabs and other control characters are spaces. A line feed, U+2028 and U+2029 start a new line. A carriage return is a space. Spaces at both ends of a line are dropped, several in a row are one, and blank lines are left out. White space is what JavaScript's `\s` matches, U+FEFF included. Words on one line are divided into the lines that fill the picture best.

| Words | Code | Message |
| --- | --- | --- |
| None left | `missing-input` | `Type some words first.` |
| More than 6 lines, or more than 120 letters | `invalid-input` | `That’s too many letters. Use up to 120 on at most 6 lines.` |

The drawing decides how many letters there are. Before the run, and before Chromium starts, a count that is never higher decides: the code points of all lines, spaces between words included, without every character that can join the one before it when text is composed (NFC). Those are, in hexadecimal: 0300 to 036F, 0653 to 0655, 093C, 09BE, 09D7, 0B3E, 0B56, 0B57, 0BBE, 0BD7, 0C56, 0CC2, 0CD5, 0CD6, 0D3E, 0D57, 0DCA, 0DCF, 0DDF, 102E, 1160 to 11FF, 1B35, 3099, 309A, 110BA, 11127, 1133E, 11357, 113B8, 113BB, 113C2, 113C9, 114B0, 114BA, 114BD, 115AF, 11930, 1611E to 16120, 16129 and 16D67.

**Material and background.** `material` is what the letters are made of, `background` what they lie on. A wired picture takes the place of `color` or `backgroundColor`. A port that brings nothing or a blank leaves the color. Any picture that Chromium can show will do, up to 64 MiB. Another file, also a video, is `media-failed`. A picture that wraps round without a seam, such as a Texture maker's, repeats at its own size. Any other is cropped to fill.

**Fonts and finishes.** `font` and `finish` are read in any case. An unknown one that is saved or wired counts as the default. Letters that the font lacks, such as Greek or Japanese ones and emoji, come from the fonts of the computer and can look different on another one.

**Recipes.** The picture of a [recipe](SPEC-format.md#texture-maker-recipes) is used wherever a saved picture would be: a saved picture, `--input` and a wire win over it, also a wire that brings a blank, unless it [leaves the field alone](#wires-that-leave-a-field-alone). A blank `--input` keeps it unless the step is `optional`. Chromium is looked for before the run only when the recipe is sure to be drawn. Equal recipes in several steps of one run are drawn once.

### Video lettering

The editor's own modules draw this film too, in the same Chromium. They need no video codec there: ffmpeg reads the clip and writes the film. `vlettering.mjs` in `page-assets` connects the two, and is the same file in every executor. The `README.md` there describes the addresses between them. So the same graph gives the same pictures with the same Chromium. Over a clip a few pixels can differ by one step of 255 from run to run, also in one executor.

**Words.** An empty line starts a new page. A page that has more than 5 lines or 100 letters goes on in the next one. A line that starts with a time, such as `[0:12]` or `0:12-0:15`, starts a page at that moment. Lyrics (LRC) and subtitles (SRT) work as they are.

**Length.** The first of these that is there decides: the wired clip, `duration`, the wired song, and last 5 seconds, 3 seconds a page or the last time in the words, whichever is longest. A song or `duration` above 180 seconds makes a film of 180 seconds. A clip above 180 seconds is `invalid-input`.

**Size and rate.**

- Over a clip or a picture the film has its shape, at least 720 pixels on the short side, and at most as many pixels as 1920 × 1080. With `aspect` set, it is cropped to that shape.
- Otherwise `aspect` decides, blank for 16:9: 1280 × 720, 1080 × 1920, 1080 × 1080 or 1080 × 1350. The finishes that glow or move, which are all but `patch`, `thread` and `inlay`, have 720 pixels on the short side: Chromium draws them here without a graphics chip.
- 30 pictures a second, or the rate of the clip. One below 20 is multiplied until it is 24 or more, and one above 30 becomes 30.

**What wins.** `video` wins over `background`, and `background` over `backgroundColor`. `material` wins over `color`, and both count for the cloth finishes only. `audio` takes the place of the sound of the clip, and fades out when it is longer than the film.

**Finish and other choices.** Case, spaces and signs do not count in `finish`, so `Candy cane` is `candycane`. Blank is `patch`, and `northernlights` is `aurora`. Any other name is `invalid-setting`. In the other settings an unknown value counts as the default. A blank `font` is the finish's own lettering, or `rounded` for cloth.

**Before the run** the saved settings and the texts that are [known](#checks-before-a-run) are checked. Another wire is checked when the step runs.

- Blank words are `missing-input`. An unknown finish is `invalid-setting`, and so is a wired length or color that [cannot be read](SPEC-io.md#how-values-are-read). That is decided without Chromium.
- Only when the words hold a digit, a colon and a digit, the page is asked (its job `vletteringCheck`). It refuses times without words with `missing-input`, and words that all start after `duration`, or after 3 minutes, with `invalid-input`. A length that a clip or a song decides is known only later. When Chromium itself fails in this check, the run goes on.

**The clip.** ffmpeg hands it over as raw pictures, one after the other, at the rate of the film: at each time the picture on screen, [with half a millisecond to spare](#reading-a-clip). Its size and pixel shape are those of [every clip](#reading-a-clip). Its colors keep the matrix that the file names, BT.709 when it names none. See-through parts are not kept. The filter, with the size as shown and the rate of the film, is `scale=W:H:out_range=tv,format=yuv420p,setpts=PTS-STARTPTS,settb=1/1000000,setpts=PTS-500,fps=FPS:round=up`, and `scale` gets `:out_color_matrix=bt709` when the clip is stored as RGB. A clip that cannot be read, or has no picture, is `media-failed`.

**The film.** H.264 at quality 18, `yuv420p`, BT.709, with the index at the front. The filter is `scale=out_color_matrix=bt709:out_range=tv,format=yuv420p`. Each picture goes to ffmpeg as it is drawn and the page waits for it, so neither memory nor the disk holds a film of raw pictures.

**The sound.**

- A wired song is AAC, 48 kHz and 128 kbit/s. The page cuts and fades it, and picks out its beat, which the letters follow. One that cannot be read is `media-failed`.
- The clip's own sound is copied when it is AAC, MP3 or Opus and starts within 0.05 seconds of the picture. Otherwise it is written again as AAC, and starts as long after the picture as in the clip: `asetpts=PTS-START/TB,aresample=async=1:first_pts=0`, where `START` is the `start_time` of the picture less that of the file. One that cannot be read is left out, with a `node-progress`.

**Time.** Two minutes without a new picture end the step with `timeout`. The processor does all the drawing, also in a computer with a graphics chip. On 6 cores of a busy computer a second of film at 1280 × 720 takes 2 to 4 seconds with a cloth finish, and 8 to 25 with one that glows or moves.

### QR codes

**What it holds.** The text without white space at both ends. White space is what JavaScript's `\s` matches, U+FEFF included. A bare link gets `https://` in front, and everything else stays as it is. In a bare link only ASCII letters and digits count, and it has these parts in this order:

1. Names of letters, digits and inner hyphens, each followed by a dot, and then an ending of two or more letters. Together they are the host.
2. Possibly a colon and digits.
3. Possibly `/`, `?` or `#` and any characters without white space, up to the end of the text.

It also has no small letter, dot, capital and small letter in a row in its host, because `end.Then` is a missing space. And one of these is true:

- Its ending, in any case, is one of `com org net edu gov info biz io ai app dev co me tv gg xyz shop store site online cafe page link bio art studio agency cloud tech club uk us ca au nz ie de fr es pt it nl be ch at dk se no fi pl cz gr eu jp kr cn in br mx ar cl za`.
- The text starts with `www.`, in any case.
- It has the third part, and its host has no capitals.

| Text | Code | Message |
| --- | --- | --- |
| Nothing left | `missing-input` | `Type a link or some text for the QR code.` |
| More than 666 bytes in UTF-8, with `https://` when it is added | `invalid-input` | `That’s too long for a QR code. Use a shorter link.` |

Both stop the run before it starts when the text is known by then.

**The code** follows ISO/IEC 18004: one segment of bytes, in UTF-8 and without a mark for that. Its version is the smallest from 3 to 20 that holds the text with level M. These hold 42, 62, 84, 106, 122, 152, 180, 213, 251, 287, 331, 362, 412, 450, 504, 560, 624 and 666 bytes. Its level is the highest of H, Q and M that this version still has room for. Of the eight masks the one with the lowest penalty is used, and the first of several with the same. The penalty is counted on the finished code, with the format squares of that mask:

- 3 for five squares of one color in a row or a column, and 1 for each more.
- 3 for every 2 × 2 squares of one color. They may overlap.
- 40 for every `10111010000` and every `00001011101` in a row or a column, where 1 is dark. For this, four light squares are added at both ends of the line. They may overlap.
- 10 for every full 5 % that the share of dark squares is away from 50 %.

Four light squares are left free on every side. A code with this border has n squares a side: 4 × version + 25.

**Looks.** `look` is `snow` unless it is set, also when an unknown one was saved or wired. `plain` is black and white, and every executor draws it by itself. The others are drawn by the editor's own module in a local headless Chromium, like [Lettering](#lettering-and-texture-maker-recipes). One takes half a minute or so on a computer without a graphics card. A `seed` in the fields, a whole number from 0, changes their details. It is 1 otherwise. The module reads its drawing back, and a code that would not scan is `media-failed`.

**Alone.** `plain` is 1024 × 1024 pixels, pure white. A square has c = ⌊1024 ÷ n⌋ pixels a side and the border starts at ⌊(1024 − n × c) ÷ 2⌋ from the left and the top. Dark squares are pure black.

**On a picture.** The code lies on a white tile on the picture, which keeps its size. `place` says where. An unknown one is `bottom right`. With the picture W × H, the sums are:

```text
short = min(W, H)
c     = round(short × 0.3 ÷ n), at least 6
side  = c × n
gap   = round(short × 0.045)
left  = gap, or W − side − gap at the right, or ⌊(W − side) ÷ 2⌋ in the center
top   = gap, or H − side − gap at the bottom, or ⌊(H − side) ÷ 2⌋ in the center
```

`round` gives the nearest whole number, and the higher one of two that are as near. When side is more than short × 0.6, the step fails with `media-failed` and `The picture is too small for this QR code. Use a larger picture or a shorter link.` This holds for every look. It stops the run before it starts when the text and the size of the [picture are known](#pictures-that-are-known-before-the-run) by then.

For `plain`, each pixel of the result is worked out in one go, in floating point, and then rounded. P is the picture's color from 0 to 255, A its opacity from 0 to 1, and px and py are the middle of the pixel, half a pixel more than its number:

```text
result = P × A × (1 − 0.45 × across × down) × (1 − tile) + ink × tile
across = S((px − left) ÷ b) − S((px − left − side) ÷ b)
down   = S((py − top − 0.6 × c) ÷ b) − S((py − top − 0.6 × c − side) ÷ b)
S(t)   = 1 ÷ (1 + e^(−1.7 × t))
b      = 1.25 × c
```

- `ink` is 0 in a dark square and 255 elsewhere.
- `tile` is 0 outside the tile and 1 on it, except in its round corners. In the square of 1.5 × c pixels at each corner it is 1.5 × c + 0.5 − d, moved into 0 to 1. d is the distance from the middle of the pixel to the corner of that square that points to the middle of the tile.
- The shadow is too weak to change a pixel that is more than 6 × c away from the tile, so those need no sums.
- The result is opaque. Where the picture is clear it becomes black, as in a JPEG.
- On a PNG and on an SVG the result is a PNG, to within 1 level of these sums, and no other program is needed to write it. On any other picture it is a JPEG, written as `resize` writes one. A photo is several times larger as a PNG, often too large for a request.

The other looks use the same place for the tile, and the browser's own shadow and scaling.

## Documents

A `dupload` step gives a file to a workflow: a PDF, or a `.txt`, `.md` or `.csv` file. It costs nothing. The messages here are word for word those of the editor.

**What it hands on.** `document` is the [saved document](SPEC-format.md#documents). `text` is what a text file says. A PDF has no `text`. An optional step without a file hands on an empty text at both ports.

**A new file.** One that a caller gives, from `@` or as bytes with a name, is read like this:

1. The ending of its name says what it is, in any case: `pdf`, `txt`, `md` or `csv`. What stands after the last dot counts, or the whole name when it has none. With any other ending the media type of the caller decides, when it is one of the four. Otherwise the file is refused.
2. A PDF has `%PDF-` in its first 1024 bytes.
3. Another file is text. It is UTF-16 when it starts with the bytes `FF FE` or `FE FF`, and UTF-8 otherwise. When that does not fit all of it, it is read as Windows-1252, as the WHATWG Encoding standard has it: there is a character for every byte. A byte order mark is left out. The step keeps the text as UTF-8.
4. A text with the character U+0000 is refused, and so is one of nothing but white space.
5. The name is what follows the last `/` or `\`, without control, format, private and unassigned characters (Unicode category C) and without white space around it. Its last 100 characters are kept.

**Size.** A saved document may have 4,482,662 characters, all of the `data:` URL counted. A new file is also refused when its bytes × 4 ÷ 3 are more than that.

| Problem | Code | Message |
| --- | --- | --- |
| Another kind of file, a PDF without its mark, or text with U+0000 | `invalid-input` | `Choose a PDF, .txt, .md or .csv file.` |
| A text file without a word | `invalid-input` | `This file is empty.` |
| Too large. The size is that of the file, for a saved one its base64 characters × 0.75, in units of 1,048,576 bytes with one decimal | `body-too-large` | `This document is too large to send: 3.3 MB, and the limit is about 3 MB. Use a smaller file.` |
| A saved document that cannot be read, or another text that came by wire | `invalid-input` | `Couldn’t read this document. Choose the file again.` |
| A PDF, and a wire goes out from `text` | `invalid-input` | `A PDF has no text output. Wire “document” to an LLM step, or use a .txt, .md or .csv file.` |

The last three fail the `dupload` step. They stop the run before it starts, unless `onError` is `skip`.

**In a request.** The port `document` of an `llm` takes the document. An empty one counts as no wire. The prompt of the step comes first, without the white space around it, and it is needed here too.

- The words of a text file go into the prompt: the prompt, an empty line, the name of the file and a colon, and from the next line on its text as it is. The content stays plain text when there is no other media.
- A PDF is the last part of the content: `{"type": "file", "file": {"filename": "report.pdf", "file_data": "data:application/pdf;base64,…"}}`. The base64 is that of the saved document, unchanged.
- The model must be able to read one. When the catalog has a row for it without `capabilities.pdf_upload`, or without `capabilities` at all, the step is refused with `unsupported-model-input` and `NAME can’t read documents. Pick another model.`, also for a text file. NAME is the name in the catalog, or else its id.
- The `messages` of the request may have 4,613,734 bytes as JSON in UTF-8. When there are more, the step is refused with `body-too-large` and `This step would send more than about 4 MB. Use a smaller document, or fewer files next to it.` Pictures beside the document are [made smaller](#size) first. When the document, the typed prompt, the system prompt and a saved sound and clip alone are more than that, the run does not start.

The document goes nowhere else. A wire from `document` into a prompt would pay for megabytes of base64, so it is [refused](SPEC-format.md#what-the-loader-refuses).

## Split text

A `split` step takes fields out of a JSON answer, or lines out of a list. It costs nothing. For each of its [names](SPEC-format.md#split-text) it has an output with the same name, which is always a text. The input is text of a model, so nothing about it can be relied on. White space is what JavaScript's `\s` matches, U+FEFF included, and a digit is `0` to `9`.

**The answer in the text.** The text is cut into rows at every line feed, with or without a carriage return before it.

- A fence is a row with white space, three or more backticks, and then no backtick, `{` or `[`. A list row starts with white space, one of `-`, `*`, `•`, or one to three digits and `.` or `)`, and then white space. This start is its marker. A filled row is one that is no fence and not blank.
- When there is a fence, and no row before the first one is a list row, the answer is what is between that fence and the next row that ends with three or more backticks, white space after them aside. That row counts too, without its backticks. Without such a row the answer goes on to the end. When no filled row is in it, the answer is the whole text.
- The lines of the answer are its filled rows, without their marker and the white space around them. When two or more of them are list rows, only those are lines.

**The JSON in it** is looked for in the rows of the answer, joined with line feeds and without the white space around them:

1. When all of it is a JSON object or list, that is the JSON, and nothing else.
2. Otherwise each `{` and `[` from the start is looked at, at most 100 of them. It ends where its brackets are closed. Brackets between double quotes do not count, and neither does a character after a `\` there. All brackets count alike here, so a `]` may close a `{`.
3. When what is between them is JSON, that is the one, unless it is an object without keys or a list without a text, an object or a list in it. Then the next bracket is looked at.
4. When it is no JSON but looks like the start of some, the JSON is broken, and the search ends. That is so when the next 400 characters fit this pattern: `^[[\s]{0,99}(?:["']|\/[/*]|\{\s{0,99}(?:["']|\/[/*]|[\w$-]{1,99}\s{0,9}:))`
5. JSON with more than 100 objects and lists inside each other counts as broken too.

When there is none in the answer and the answer is not the whole text, a name that is not a number is looked for in the JSON of the whole text.

**What a name gives.** A number counts from 1. It is an item of the JSON when that is a list. Otherwise it is a line, unless the whole answer is a JSON object, or the object has a key with that name. In a list whose items quote some JSON, numbers are always lines: when there are two or more list rows, and the JSON is broken or a list and does not start its row.

Any other name is a key of the JSON. When there is no such key, or it is `null`, the name is a path with dots, such as `scenes.0.prompt`. Items of a list count from 0 there. Only what the JSON has itself counts, never a part that belongs to every object of a language, such as `constructor` or `length`.

A text comes out as it is. Numbers and yes/no values are written as JavaScript does: `3.50` is `3.5`, `1e21` is `1e+21`. An object or a list is compact JSON with its keys in the order of JavaScript: whole numbers first. `null` counts as missing.

**What can go wrong.** With `missing` set to `empty`, a name that is not there gives an empty text, and so does a text without a filled row. Broken JSON fails the step in any case, because the answer was cut off.

| Problem | Code | Message |
| --- | --- | --- |
| No names | `invalid-setting` | `Type at least one name.` |
| No filled row in the text, or no wire | `missing-input` | `There is no text to split.` |
| Broken JSON, and a name that needs it | `invalid-input` | `The JSON in this text is cut off or broken. Run the step it comes from again, or ask for a shorter answer.` |
| A number that is too high, or 0 | `invalid-input` | `There is no line 3 in this list of 2.` |
| A name, and no JSON | `invalid-input` | `This text has no JSON in it, so there is no “title”. Set the LLM’s output format to JSON, or type line numbers.` |
| A name that the JSON does not have | `invalid-input` | `There is no “titel” in this text. It has: title, scenes.0.prompt` |

The last message lists the first 12 paths to a value that is not `null`, joined with a comma and a space, and ` …` after them when there are more. A plain item of a list on the outside has its number from 1, and what is inside an item its path, such as `0.title`. Without any path it says `{}`.

The run does not start when it is sure to end like this: without names, without a wire into `text`, and when the text is [known](#checks-before-a-run). The text of a model may be anything of any length, so the step takes no more than time in line with that length: no pattern that is tried again from every character, and no recursion that a deep text can break.
