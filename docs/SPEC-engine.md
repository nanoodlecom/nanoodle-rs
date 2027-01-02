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
4. **Collect.** The [outputs](SPEC-io.md#outputs) are the steps whose result nothing uses.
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
| A list or object where text belongs, or something that is not a file, also when a [known text](#media-on-a-wire) brings it by wire | `invalid-input` |
| A setting that cannot be read or is out of range, `modelOpts` or `extraJson` that is not a JSON object, a LoRA link or CivitAI id that cannot work, saved or brought by a [known text](#checks-before-a-run) | `invalid-setting` |
| A time limit that is not a number of milliseconds from 0 to 2147483647, saved or brought by a [known text](#checks-before-a-run) | `invalid-timeout` |
| A model step without a model | `no-model` |
| Required text or media that is neither wired, saved nor supplied | `missing-input` |
| A song model that needs [lyrics](#sound), and there are none | `missing-input` |
| A [`url`](SPEC-format.md#public-links) of an Image, Audio or Video input that is no full `https` link, or that only your own computer or network can open | `invalid-input` |
| A picture, sound, video or 3D file saved as a data URL without any content, or a saved `game` that is neither a page nor a link, unless a game is wired in | `invalid-input` |
| A [document](#documents) that cannot be read, is too large, or is a PDF whose text is wired | `invalid-input`, `body-too-large` |
| A `split` without names, or one whose [text is known](#split-text) and lacks what it takes | `invalid-setting`, `missing-input`, `invalid-input` |
| A `compare` without a wire into `text` or without a value, or one whose value or [known text](#checks-before-a-run) [cannot be compared](#compare) | `missing-input`, `invalid-setting`, `invalid-input` |
| A picture that is [known](#pictures-that-are-known-before-the-run) to have no see-through parts for a `mask` that goes by transparency, or to be too small for a [`qr`](#qr-codes) | `media-failed` |
| A wire from a [picture](#picture-sets) that a step is not set to make | `missing-input` |
| Words for `lettering` that are [too many](#lettering-and-texture-maker-recipes), or a text that is too long for a [`qr`](#qr-codes) | `invalid-input` |
| Words for `vlettering` that all [start after the film ends](#video-lettering) | `invalid-input` |
| A setting, plan or sprite layout of `particles` or `animate2d` that [the editor refuses](#particle-backdrops-and-animate-2d) | `invalid-setting`, `missing-input` |
| A [transition](#particle-morph-and-ink-transition) with an invalid control, plan or end word, an end image that the action cannot use, or a Motion director connected to the wrong step or field | `invalid-setting`, `invalid-input` |
| A `finish` of `vlettering` that does not exist, or a texture for a [`qr`](#qr-codes) that is no whole recipe | `invalid-setting` |
| A wrong target, mismatched plan or invalid field on a [game asset](#game-assets) | `invalid-setting` |
| A design wire with the wrong purpose, such as a plan used as a brief | `invalid-input` |
| A target, plan, prompt or model that [Motion director](SPEC-motion-diff.md#before-the-request) cannot take | `invalid-setting`, `invalid-input`, `missing-input`, `no-model` |
| A Choice without options, a pick with fewer than two pictures, fewer than two labels or levels | `missing-input` |
| A picture, sound, clip or document wired to a model that the [catalog](#catalogs) says cannot take it, or [more of them](#how-many-pictures-an-edit-takes) than it takes | `unsupported-model-input` |
| A picture or video model that [needs an input](#what-a-model-needs) which the step has no port for | `unsupported-model-input` |
| A 3D input whose [kind of file](#files-in-3d) the next step or its model does not read | `media-failed`, `unsupported-model-input` |
| A file for an input that [takes only a link](#inputs-that-take-only-a-link) | `invalid-input`, `unsupported-model-input` |
| A [link to the user's own network](#links-to-this-computer-or-its-network) that a known text brings to a step at the provider | `download` |
| A wire from the video of a render that is [set to make a picture](#files-in-3d) | `missing-input` |
| Media in the graph that is [too large](#size) for `llm` or `inpaint`, or a sound for `remix` or a video step that is too large [in its smallest copy](#sounds-that-share-a-request) too | `body-too-large` |
| A text for `tts` or a sound in the graph for `transcribe` that would need more than 40 [parts](#paid-parts) | `unsupported-model-input` |
| A sound or clip in the graph for `llm` whose [type](#sounds-and-clips-for-a-chat-model) is unknown | `invalid-input` |
| Wires of a video step that its model cannot work with, or a model that needs a price quote | [the codes for video steps](#the-extra-inputs-of-a-video-step) |
| A [text wire into a setting](#text-wires-into-settings) that cannot work, or a `yes` or `no` wired into a switch | `invalid-setting` |
| A [voice sample](#a-voice-sample) that the model of a `tts` step cannot use | `unsupported-model-input` |
| No voice sample for a `tts` model that has no other voice | `missing-input` |
| No API key, and a step calls the provider | `no-key` |
| A program that a step always needs is not installed, or Chromium when an [SVG](#svg) is sure to come, or Chromium [cannot start its sandbox](#programs-that-local-steps-need) for a step that runs what a model wrote | `missing-tool` |
| A picture in the graph on `drawing` of `draw2d` that [carries no script](#a-drawing-or-a-3d-model-as-code) | `invalid-input` |
| `--out` cannot be written | `output-save-failed` |

A wire decides, also when it brings a blank. Blank is a text of nothing but white space, and white space is everywhere what JavaScript's `\s` matches, U+00A0 and U+FEFF included. So an `upload` without a file that is marked `optional` leaves the port it is wired to empty: `image` and `mask` of `inpaint` and `image` of `model3d` are then missing, although the step holds a picture of its own. That is known before the run, and the run is refused before an earlier step is paid. The same goes for a blank `text` that is marked `optional`. A wire that brings nothing is over no limit, fills no place that a model needs, and brings no lyrics.

**What a wire brings** is known when it comes from a `text`, a `choice` or the `text` of a `dupload` without a wire of its own, and no other wire into its port brings something else. The `document` of such a `dupload` is known too. That counts for the `model` of every step, which is then checked as if it was saved there, [fitted](#settings-when-a-wire-names-the-model), for the [settings of a model](#text-wires-into-settings), and for [`vlettering`](#video-lettering), [`particles`, `animate2d`](#particle-backdrops-and-animate-2d), [`transitionimage`](#particle-morph-and-ink-transition), [`transitionvideo`](#video-transitions), [`motiondirector`](#motion-director), [`dupload`](#documents), [`split`](#split-text) and [`compare`](#compare). It also counts for every field of a step that holds a number, a color or JSON, such as `width`, `maxTokens`, `modelOpts`, `extraJson` and `timeoutMs`, and for the `url` of `transcribe` and `cleanvoice`. A text that leaves the field [alone](#wires-that-leave-a-field-alone) does not count as a wire. A blank one leaves any other field that takes text empty, so a step that needs a prompt is refused.

Not checked in advance, because the step may never run or the value is not known yet:

- a step with `onError: "skip"`
- a step behind a gate or on a route, or with [`runIf`](#run-only-if) unless one of these wires is sure to open it: one from an input step without a wire of its own that holds a text or a file, or from the first output of another step when that is a file. The first output of `endpoint`, `render3d`, `vframes`, `model3d`, `splitsong` and `videosound` is not sure to come, and neither is any of a step with `onError: "skip"`
- a field that any other wire supplies. An unknown text at `modelOpts` of a video step still leaves one thing to check: a wire that [no option of the model](#what-a-video-step-refuses) lets in is refused. Whether its sounds fit into the request is seen when the text has come. The same goes for `model` and `extraJson`

Such a step is checked when its turn comes. Four things are looked for in it all the same: a missing key, a `yes` or `no` wired into a switch, a wire into `runIf` from a [picture](#picture-sets) that will not be made, and two wires that compete for one input whatever is answered.

The known texts are put into the settings of all steps before the needs of the first one are checked. So the order of the steps in the file does not matter. This goes for steps that may not run too, because another step can ask what they make. What is wrong with their own settings is said at their turn.

## Step statuses

| Status | Meaning |
| --- | --- |
| `done` | It worked. |
| `error` | It failed, or a step it depends on failed. |
| `gated` | A Decide gate that answered no. It ran and may have cost money. |
| `skipped` | It did not run, or it failed with `onError: "skip"`. `skipReason` says why: `gated`, `branch` (also when [`runIf`](#run-only-if) said no, and for [another kind of result](#custom-endpoints) of a custom endpoint) or `error`. A comment is always `skipped`, without a reason. |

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
- It does nothing on a Decide with `branch` or on a `compare`, because both routes would be lost.

Any other value of `onError` means nothing.

### Gates and routes

A `decide` step in yes/no mode can control what follows.

| Switch | Answer yes (0.5 or more) | Answer no |
| --- | --- | --- |
| `gate: true` | Steps after it run. | The step is `gated`. Everything after it is `skipped` and costs nothing. |
| `branch: true` | Steps wired to `yes` run. | Steps wired to `no` run. |

A [`compare`](#compare) step always works like a Decide with `branch: true`: it answers on its port `yes` or on its port `no`. These two are the steps that *answer* below.

- A closed gate is a result, not a failure. The run succeeds. The output it held back is `null`.
- On a route, the chosen port passes on the text that was judged. When there was none, it has only the answer, `yes` or `no`, which [leaves a filled-in field alone](#wires-that-leave-a-field-alone). Steps on the other route are `skipped` with the reason `branch`.
- A step after both routes runs with the one that was taken. Wires from both sides may lead into one input, because only one side runs.
- When two wires bring a value into one input for every set of answers with which a step runs, the graph is refused with `competing-input-wires` before anything is paid. [More below](#two-wires-into-one-input).
- With `branch`, an answer that is not a probability between 0 and 1 fails the step with `decide-branch`. Neither route opens.
- Only `true` and `"true"` switch `gate` on. `yes` and `no` ports need `branch: true`.
- When both a real failure and a closed gate reach a step, it is an `error`.

### Two wires into one input

Two wires may lead into one input when only one of them brings a value in a run. Before the run each step is looked at that has more than one wire from different outputs into an input other than `runIf`. For a step that is sure to run, two wires that are sure to bring something are enough to refuse the graph. For any other step this is what the run does not know yet, counted over the step and all the steps before it:

- **An answer** is a step that answers yes or no. All its wires count as one, and it brings its `yes` or its `no`.
- **An open question** is an output of a step that is wired into [`runIf`](#run-only-if) and is no yes or no, as long as nobody knows whether it brings something. It opens these wires or closes them, all in one. Two outputs of one step are two questions. The `text` of a step that answers is one too.

A wire that is known to bring nothing is closed, and one that is [sure to open `runIf`](#checks-before-a-run) is open. With up to 8 answers and questions every set of them is tried as the routes above say. A set with which the step does not run does not count. The graph is refused when at least one set lets the step run, and in every such set two wires that are sure to bring something are open for one input. The message names the outputs that are open in the last such set. The sets are counted up, the first step of the order being the lowest bit, 1 for a yes or an open wire.

With more than 8 of them the graph is refused only when two wires from steps that are sure to run, and that are no yes or no, lead into one input. Each step has its own count, so answers in another part of the graph change nothing, and the work for a step has a limit.

These are left to the run, and the step fails when it gets there:

- A step that a [gate](#gates-and-routes) can switch off, here or anywhere before it. A set in which only a gate decides whether the step runs is no reason to refuse the graph, and the run starts when nothing competes in it.
- Wires that may bring nothing: from a step with `onError: "skip"`, from an output that is [not sure to come](#checks-before-a-run).

`inspect` and loading give the same message as a warning. They do not know the inputs of a run, so they leave every question to it.

### Run only if

A wire into the port `runIf` says whether the step runs, and nothing else. It brings no value, changes no field and does not count as an input.

- **Two sets of wires.** The first are the wires into `runIf`. The second are, of the others, those from the `yes` or `no` of a step that answers, or, when there are none, those from steps that have a set of their own. The step runs when each of its sets has an open wire. A set without wires asks nothing.
- **Closed** is a wire from the port that was not chosen, one from a step that was passed over because of these sets, and one into `runIf` that brings nothing or a blank text. A list is blank when all its items are. A [picture](#picture-sets) that was not made, or could not be collected, is nothing. Every other wire is open. So any text opens `runIf`, also `no` or `false`: only a `yes` or `no` port carries an answer.
- A step that is not run has the status `skipped` and the reason `branch`. When its `runIf` wires were closed, the progress event has `byRunIf: true`. It costs nothing, and steps that need it do not run either.
- The step waits for these wires as for any other. When the step before one of them failed, this one fails with `upstream-failed`, unless one of its sets is closed. When it failed with `onError: "skip"`, the wire is closed. A closed gate before it closes the step as `gated`.
- An `optional` input that was left empty closes the wire. That is known before the run. So a graph in which such a wire would let two wires compete for one input is not refused.
- A step that only leads to `runIf` ports is still an [output](SPEC-io.md#outputs), unless the wire takes its answer.

A graph without a wire into `runIf` and without a step that answers runs every step.

### Wires that leave a field alone

A wire into a field replaces what is saved there. Two kinds do not:

- One from the `text` of a `text` or `dupload` step with `optional` on that was left empty. Spaces count as empty. The step then runs as if this wire were not there, whatever is saved in the field.
- One from the `yes` or `no` of a branching `decide` or a `compare` whose `text` input was missing or blank. It decides whether the step runs. The saved text stays, and the answer goes in only where the field is blank or not text, and never into a [setting that reads texts](#text-wires-into-settings). The answer never becomes the `text` that another `decide` or `compare` judges. A `decide` then passes on only its answer too.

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
- A [part](#paid-parts) that is on its way is waited for after the report, for up to two minutes, and stderr says so. Its answer is kept for the next run. The next signal ends that at once.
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
| `llm`, `vision`, `game`, `draw2d`, `build3d`, `trainnet`, `circuit`, `case`, `program`, `animated`, `skeleton`, `facerig`, `motiondirector`, `artdirector` | `POST /api/v1/chat/completions` |
| `decide` | `POST /api/v1/decisions` |
| `image`, `edit`, `inpaint` | `POST /v1/images/generations` |
| `tvideo`, `ivideo`, `vedit`, `lipsync`, `model3d` | `POST /api/generate-video`, then `GET /api/video/status` |
| `music`, `remix`, `tts`, `cleanvoice`, `splitsong`, `videosound` | `POST /api/v1/audio/speech`, then `GET /api/tts/status` when the answer is a job |
| `transcribe` | `POST /api/v1/audio/transcriptions`, then `POST /api/transcribe/status` when the answer is a job |

Each carries `Authorization: Bearer KEY`, `x-api-key: KEY` and a `User-Agent` with the name and the version of the executor: `nanoodle-js/1.2.3`, `nanoodle-py/1.2.3` or `nanoodle-rs/1.2.3`. The download of a finished result carries `Authorization` without `x-api-key`.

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

### Results in an answer

| Answer | Where the link is, in this order |
| --- | --- |
| pictures | for each item of `data`: `b64_json`, else `url` |
| sound | `url`, `audioUrl`, `data.url`, `data.audioUrl` |
| a finished sound job | `audioUrl`, `url`, `data.audioUrl`, `data.url` |
| a finished video job | in `output`, or in the status itself: `video.url`, `url`, `video[0].url` |

- A link is a text that is not blank. A number or an object in such a place is no link: the next place is read. When none has one, the step fails with `empty-result` and keeps what it cost.
- A link that begins with one `/` belongs to the provider. One that begins with `//` names another host, and is opened over the scheme of the base URL.
- The text of a chat answer is `content`, and what the model thought is `reasoning`. Each is a text, or a list whose texts, and the `text` of its other parts, follow each other without anything between them.

The same holds for the answers of an [`endpoint`](#custom-endpoints), in the places of its table.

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

### Paid parts

A text that is longer than a `tts` model takes, and a recording that a `transcribe` model does not take whole, go out in parts. [Here](#a-long-text-to-speak) and [here](#a-recording-in-parts) is where they are cut. Each part is a request of its own with the same settings, one after the other. More than 40 are refused before the first one with `unsupported-model-input`. The price of the step is the sum of its parts.

A part that is paid for is never bought again. When a part fails, or the run is stopped, the parts before it are kept, and so is the id of a job that a part became. The next run of the step with the same content sends only what is missing, and asks for that job instead of paying for another one. The message of a failed part ends with `Part 2 of 5 failed. Run this step again: it sends only the parts that are missing.`

- *The same content* is: the base URL, the id of the step, the model, every setting that goes out, and the texts of the parts, or the bytes of the recording with the number of its parts, their length and their kind of file. When the recording is now cut in another way, such as after ffmpeg was installed, all its parts are bought again. An old one would leave a hole in the text.
- The parts of an unfinished step are a *take*. Two runs of a `tts` step at the same time never use the same take, because each has to give a sound of its own. A run takes an unfinished take that nobody uses, else it begins a new one. For `transcribe` runs in one process share a take, because the same recording gives the same text.
- When the step has its result, the take is gone. So a run after that buys everything again.
- A job that failed, came back empty or is not known any more (404 or 410) is sent again by the next run. After any other failure the next run asks for the same job.
- When a run is stopped or its time is up, a request that has left goes on for up to two minutes without the step, and its answer is kept. Not with [x402](#payments-without-an-account-x402), where a payment ends with its step.

A library keeps takes in memory, with the loaded workflow. The command line keeps them in the folder `unfinished-parts` in `--out`, so they are there for the next command with the same `--out`. The report then has the warning `parts-kept`.

- Each take is a folder, named after the content by a hash (and `-2`, `-3` … for more takes of the same), with a file for each part that has an answer or a job. The files are readable for the user alone and hold no key.
- A process that uses a take marks it, and gives a sign at least every 30 seconds. A take without a sign for 30 seconds, or whose process is gone from this computer, is free. So two commands at the same time have takes of their own, for `transcribe` too.
- A take that is used is deleted, and `unfinished-parts` with the last one. A file that cannot be read counts as a part that is missing.
- When the folder cannot be written, the run goes on with a warning on stderr. The parts are then in memory only.

### What a 3D job returns

The reply is `data.output` of the last status answer, else `output`. A 3D job succeeds when the reply has a mesh, a picture, another file that is no video or sound, or a report. A print check, for example, returns only a report.

- **The mesh.** When `kind` is `3d` or `format` is `glb`: the first of `model_url`, `model.url`, `video.url` and `videoUrls[0]`. For `speridlabs/idol` it is `model_mesh.url`. A link to a picture, `.json` or `.txt` file there is not a mesh, and neither is any link of a model whose catalog entry lists `output_modalities` without `3d`. It counts as a file with the label `result`.
- **The files.** `model3d_assets` and `processing_assets`, each with `label` (else `filename`), `url` and `contentType`. When there is no mesh and neither list has a link, every link in the reply is a file, with the name of its field as label and spaces for `_`. A link starts with `https://`, `http://`, `//`, `/api/` or `/v1/`.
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
- A site that answers with status 401, 403, 404 or 410 no longer has the file for us. The message then ends in ` — its link may have expired`.
- When the chosen picture is lost, the first that arrived takes its place. The other pictures [keep their numbers](#picture-sets). `layers` keeps only the notes of the pictures in `images`, in the same order.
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

A request body holds about 4.4 MiB, and an audio file to transcribe 3.5 MiB. A picture that is too large is made smaller, and so are most [sounds](#sounds-that-share-a-request). A recording for `transcribe` goes [in parts](#a-recording-in-parts). Anything else over the limit is refused with `body-too-large` before it is sent, with a message that names the step that helps: Trim video or Trim audio. A sound, a clip or a 3D file given to an input step is refused before the run when it is over the limit, unless nothing in the graph is a paid step or it only feeds steps that make something new of it, send it smaller or in parts, or never send it: `trim`, `mixaudio` (any of its ports), `tts`, `transcribe`, `remix`, `vedit`, `vlettering`, `lipsync` and `game` for a sound, also at `refaudio` of a video step and at `presenter_audio` and `guest_audio`, `trimvideo`, `extractaudio`, `vframes`, `vlettering` and `game` for a video, `game` and `build3d` for a 3D file. Results have no size limit.

The pictures of a request go out as they are when each of their data URLs has at most 4,482,662 characters (the limit less 128 KiB for the rest of the request) and the whole request is within the limit. Otherwise they are made smaller. Links are never touched.

**The room.** It is 4,482,662 characters, less what goes out inline beside the pictures: the clip of `vedit`, the reference clips and all sounds of a video step, the sound, the clip and the PDF of `llm`, a mesh for `model3d`, and the mask of `inpaint` beside a picture that was redrawn. The prompt counts too, in bytes as it stands in the JSON, and so does the system prompt of an `llm`. Those can be whole documents.

**The share of each picture.** Several pictures get equal shares of the room: the pictures of `edit` and `llm`, all the pictures of a video step (the first, those in the middle, the last, the character, the keyframes, the look, the references that it sends, the presenter and the guest), the views of `model3d`. A picture that needs less than an equal share stays as it is, and leaves the rest to the others. For example, with room for 4,400,000 characters and pictures of 400,000, 5,000,000 and 6,000,000, the first stays and each of the others gets 2,000,000. Every picture is made from its original, never from a version that was already made smaller.

**How one is made smaller.** The first result that is within its share is used. Any program that reads the picture may scale it here. The [exact rule](#how-pictures-are-drawn) is for the pictures that a local step makes.

1. A picture in which no pixel is see-through becomes a JPEG at its own size, first with a quality of about 92 of 100, then about 80. Whether it is a PNG, a JPEG or something else, and whether the file has an unused alpha channel, makes no difference.
2. When that is still too large, both qualities are tried with the longer side at 4096, 2896, 2048, 1448, 1024, 724 and 512 pixels. Sides that are not shorter than the picture's own are skipped. The shape stays.
3. A picture with see-through pixels stays a PNG with them. It goes through the same sizes, starting with its own.
4. When one does not even fit at 512 pixels, or when a share is under 16,384 characters, the step fails with `body-too-large` before anything is sent. The same goes for a request whose pictures all have room as they are, but whose other parts are too large.

Encoders differ a little, so near a limit two executors may end up with different sizes.

When the size in pixels changed, the warning `image-resized` gives both sizes. When only the file changed, a progress remark says so. The picture for `inpaint` is refused instead of made smaller, because it must match its mask. That does not count for a copy that was redrawn for the model, as the next section says: the copy is made to fit beside its mask, and when its size in pixels changes, the mask gets that size too. `decide` has limits of its own.

### Sounds that share a request

A cut from `trim` or `extractaudio` has [its full sound](#the-quality-of-a-cut-sound). A step that sends one gets a copy that fits:

| Step | What goes out |
| --- | --- |
| `transcribe`, `llm`, `lipsync` | a cut in mono at 16 kHz, unless it is that or less already. A sound that is no cut goes out as it is. `transcribe` makes [its parts](#a-recording-in-parts) from the full sound. |
| `remix`, `tvideo`, `ivideo`, `vedit` | every inline sound that the request carries: whole when there is room, else its best copy that fits |
| `endpoint` | the same, for a cut only |

The copies of a sound, best first: as it is, then in mono at 44,100 (or its own rate when that is lower), 24,000 and 16,000 samples a second, without the rates above its own. A copy counts as *seconds* × *rate* × *channels* × 8 ÷ 3 + 100 characters. A sound that is no WAV counts as having 48,000 samples a second in two channels, but goes out at its own size as long as that fits.

1. The *room* is 4,482,662 characters, less the fields of the step as JSON (without the pictures in them) and every other inline file but the pictures. The *pictures* are all characters of the inline pictures that go out.
2. *Least* is the size of a sound or that of its last copy, whichever is less. A sound *needs* its own size when that is at most 4,482,662, else its least. When the needs, and the pictures with at most 100,000 characters for each, are more than the room, every sound needs its least.
3. *Spare* is what the room has beyond the needs. The pictures take their characters from it first.
4. The sounds follow in the order in which the request has them. Each may use what it needs and an equal share of the spare: what is left of it, divided by the number of sounds that are still to come, itself included. It goes out whole when that is enough, else in the best copy that fits. What it does not use stays for the others.
5. The pictures are made to fit into what is left, as above.

A cut of more than 105 seconds goes out at 16 kHz for `endpoint` too. Any other sound of that length, or one whose length cannot be read, stays as it is, and the usual rule for a request that is too large follows. Where the graph holds the sounds, that is refused before the run.

When a sound is reduced for the last three rows of steps, the step has the warning `sound-reduced`: `Sound sent in mono at 24 kHz to fit the size limit.` Several rates are given as `24 / 16`.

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
| Pixels of the result | `supported_parameters.max_output_pixels`, else `pricing.max_output_megapixels` times 1,000,000, divided by the square of the factor of an upscaler. The factor counts when `scale` is the size that goes out: `modelOpts.upscale_factor`, else `fixed_upscale_factor`, else the default of `upscale_factor` in the row, else [the one that the row leaves out](#settings-that-the-catalog-leaves-out), else 1. |
| 1920 pixels on the longer and 1080 on the shorter side | `bytedance/dreamactor-v2`, also without a catalog |

The longer side is the largest whole number within all limits, where a limit in pixels is first lowered by 0.2%, for rounding. The shorter side follows and is rounded, a half upwards. The copy is a JPEG with a quality of about 92, or a PNG when some of it is see-through. A picture whose size cannot be read goes out as it is. The mask of `inpaint` gets the size of the picture that goes out.

### A sound that is too long for an avatar

**The limit in the catalog.** Many entries of video models say how long a sound may be. A longer one, by more than 0.2 seconds, is refused with `unsupported-model-input`, and nothing is sent. That holds for `audio` and `audio2` of `tvideo`, `ivideo`, `vedit` and `lipsync` when the model gets them, not for references and not for [new lips](#new-lips-for-a-clip), which end with the clip. A file that the graph holds is refused before the run when [its bytes tell its length](#how-long-a-file-plays), and every other sound when the step has it. A link is downloaded for this. A sound that cannot be measured goes out.

For the [Avatar jobs with their own pricing rules](#pricing-a-voice-or-a-selected-length), preflight also checks a recording supplied as a data URL from a known Text or Choice input. [Fabric](#fabric-versions) uses its selected version's limit when available. For the ordinary limit, the entry needs the capability `audio_input`. Use the first applicable rule below.

1. A number above 0 in `pricing`, or else in `supported_parameters`, whose key begins with `max_` or `maximum_`, has `audio` in it and ends in `seconds` or `duration`. `maximum_billable_duration` has no `audio` in it and is no limit: a longer sound works and costs no more. It is different when the entry has rates of its own for [a portrait that talks](#a-portrait-that-talks). Then `pricing.talking_avatar.max_duration`, else `maximum_billable_duration`, comes before all of this, in every step.
2. The first length that the description of the parameter `audio`, else `audio_url`, else `audioUrl`, names.
3. The greatest length that the sentences with `audio` or `voice` in the description of the model name. The website takes the first, which can be that of a clip.

A text names a length when it has `up to`, `at most`, `to`, or a digit with a dash behind it, and then a whole number and `second` or `minute`, with or without an `s`. In "audio (4–300 seconds)" it is 300 seconds.

**The room in the request.** The sound of `lipsync` is never cut to make it fit. When it does not fit beside the smallest version of the picture, or not even without a picture, the step fails with `body-too-large` before anything is sent. The message says how many seconds would fit, and that many do. The picture is to blame only when it leaves no room for one second.

The number is (4,482,562 − P) ÷ 42,666.67, rounded down. A second of sound from a `trim` step has 42,666.67 characters when it [goes out](#sounds-that-share-a-request). P is what the picture needs:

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

- A picture step can pass on all its pictures as a list, on the port `images`. These inputs take all of them, in order, before the picture of the next port. Every other input takes the first picture, also `reference` of `model3d`, a keyframe, an Image input, and an input that reads text.

| Step | Inputs that take the whole list | More than the model takes |
| --- | --- | --- |
| `llm` | `img1…` | — |
| `decide` | `img1…` | [Refused](#decide) |
| `edit` | `image`, `image2…`. Not with a model that has [a place for each picture](#pictures) | Left out, with the warning `input-dropped` |
| `composite`, `game`, `draw2d`, `build3d`, `trainnet`, `circuit`, `case`, `program`, `animated` | `image`, `image2…` | — |
| `model3d` | `image`, `image2…` when the model takes several pictures and [names no sides](#what-a-3d-model-is-given) | Left out, with the warning `input-dropped` |
| `tvideo`, `ivideo`, `vedit` | `ref1…`, `refvideo1…`, `refaudio1…`, `middle1…` | Left out, with the warning `input-dropped` |
| `endpoint` | every one. It always gets a list, also when that holds one picture | — |

- A value on a media port that is no link with a host, no [link of the provider](#results-in-an-answer) and no data URL is refused with `invalid-input` before the request, and before the run when it is a [known text](#checks-before-a-run). A data URL is `data:`, no white space up to the first `;` or `,`, and a comma: "Data: 7, roughly" is a text. A blank text brings nothing. Only `endpoint` gets any other text as it came, because its server can know a file by a name.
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
- Such a link in a [known text](#checks-before-a-run) is refused before the run, with the same code and message, when it is sure to reach a step at the provider that is sure to run: at a port for a file, as the `url` of `transcribe` or `cleanvoice`, or by way of the file of an input step.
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
| `response_format` | First use `upload_audio_format.options` (texts or objects with a `value`), then `output_format.values`, then for `tts` only `response_format.values`. Use the corresponding key. Omit its listed default. With no default use the first option of `upload_audio_format`, or `mp3` for `output_format`. An explicit `response_format.values` list has no implicit default. With no list, `music` and `tts` send `response_format` unless it is `mp3`, and `remix` sends nothing. | `mirelo-ai/sfx2…` uses `upload_audio_format`, one of `wav` (the default), `mp3`, `aac` and `flac`. Others send `response_format` unless it is `mp3` |
| `speed` of `tts` | A positive `speed.min` below `speed.max` sets the range. A saved speed outside it goes out at the nearest end with a warning. Omit `speed.default` if it is in range, else omit 1. | Sent unless it is 1 |
| `instructions` of `tts` | A positive integer `instructions.max_length` limits the final instructions, including spaces, in Unicode code points. Check `extraJson.instructions` when supplied and also `extraJson.instruction` when `instructions.alias` names that key. Refuse an overlong string with `invalid-setting`. | Sent when filled in |
| `language` of `tts` | [See below](#the-language-of-speech) | [See below](#the-language-of-speech) |
| `music_mode` of `remix` | Sent when the row has a list `music_mode` with it. When the step has none, or one that is not in the list, the first one except `text` goes out, usually `cover`. `text` counts as not in the list, because it writes a new song. | Not sent |
| `strength`, `repainting_start` and `repainting_end` of `remix` | Sent when the row has the key, held to its `min` and `max`. With `cover`, no repainting range goes out, not even from `extraJson`. | Not sent |

- Where the table names a default, a value in the list goes out in the spelling of the list. Spaces around it do not count. The default is not sent, and any other value is left out.
- A list of formats or languages that is empty, or holds something other than text, counts as not there.

**Text** (`llm`). A row whose `capabilities` do not have `reasoning` leaves `reasoningEffort` out. Where the row has `reasoning_efforts`, a list that is not empty, and the effort is not in it, the first of these that the list has goes out instead: the row's `reasoning.default_effort`, `medium`, the first entry. A first entry `none` is not used, because it would switch the thinking off: then no effort goes out, and the model's default applies. `default` always means that no effort is sent. Without such a row the effort goes out as it was saved. Some models have a temperature of their own, and NanoGPT ignores another one: those whose id fits `(^|/)(azure-)?o(1|3|4)(-|$)|(^|/)gpt-5(?![.\d-]*chat)|(^|/)gpt-latest$|-search-preview$|^google/gemini-4-carbon$`. A wire into `temperature` does nothing there.

For an adjustable `llm` temperature use the [model's sampling limits](https://docs.nano-gpt.com/api-reference/endpoint/models#discovering-sampling-parameter-support) when the final model is known, including a model named by a wire. Use only its own `sampling_parameters` with `status` equal to `declared`, `scope` equal to `automatic_routes` and a `supported_parameters` array of strings that includes `temperature`. A provider-specific limit only covers one route. Absence from the shared list does not say that every route ignores the setting.

Use the `minimum` and `maximum` in `sampling_parameters.constraints.temperature` when at least one is present. A missing end is 0 or 2 respectively. Ignore both if a supplied end is not a finite number in [0, 2], or the minimum exceeds the maximum. With valid limits, keep the temperature within that inclusive range, including the default 0.8 and values from wires. A saved number or an override that has to move to a limit gives a `setting-dropped` warning with the value used. Leave the graph as saved. Without valid limits the usual rules still apply.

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

**Pictures and video without a row**, because the model is not in the catalog and not in the [public list](#when-a-run-asks-for-a-list), or the list did not come. Only this goes out:

- the aspect and length of `tvideo` and `ivideo`, as they were saved
- the aspect of `bria/fibo-generate-1.5/text-to-image`, `1:1` when blank
- the number of samples of the models above
- the negative prompt of a model named by an AIR (`civitai:…`, `runware:…`, `persona:…` or `custom-civitai`), except from the FLUX family, where it has no effect

**The warning `setting-dropped`.** The step runs. Its message names the setting, the model and what to do: pass a catalog when no row says anything about the model, else change or clear the setting. For a language it also says how to send it all the same. A step gives one for each setting, when it builds its request, so a step that does not run gives none, and one that asks again does not repeat it.

| Case | Warning |
| --- | --- |
| No row and no rule above says that the model takes the setting, and it is not blank. The run has [asked for the list](#when-a-run-asks-for-a-list) by then. `matchSource` counts too. | Yes |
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
3. A repair, when a check failed: the page, the report and, for a model that sees, a picture of the play. The answer is a diff. Its parts go in one by one, including those under a bare `@@`. A part that quotes the same lines in several places must identify one of them. The nearest place to its line number wins unless the next place is at most twice as far away. In that case, or with no line number, the part is left out. The parts that are left out or fit nowhere are asked for once more, from a small model. Only hunks and edit blocks of its answer count. It cannot replace the page. Not so a part for another file, a part outside the fence of the diff, and a last part that the end of the answer cuts off: these are left out at once. A part that is still not in the page is named in the next repair request. Then the step plays the page again.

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
- Wired pictures, videos, sound and 3D models live in the page under stable names in `window.art`. It loads nothing from the web. The build and edits get instructions for using the files, with sizes, clip names, timing and loop behaviour where available. An edit distinguishes new files from those already in the game. Animated PNG, GIF and WebP pictures supply their frame count, duration per play and repeat behaviour where present in the original file, even when the model receives a still image.
- `window.artInfo` uses the same names. It gives scripts measurements without loading or parsing the original file. The fields below are optional. A failed measurement leaves the original file usable.
  - Pictures have `width`, `height`, an approximate `palette` of up to four RGB colors, `alpha` for transparency, visible `bounds` in source pixels [left, top, right, bottom] with an exclusive far edge, and `coverage` as a fraction. `sprite` gives the validated cell and clips. `animation` holds the frame count, playback seconds and play count (zero repeats indefinitely). For up to 256 frames, `durations` gives each frame delay in seconds when available.
  - Ordinary models report XYZ `min`, `max` and `size` at rest, `floor`, `triangles`, joint count, parts and `clips`. Each clip has a name, seconds, loop flag and any known pose times and travel. A sparse clip without pose markers may have `keyTimes`. Use `kit3d.bounds(model, { clip, time })` for the local bounds of a particular pose. A face rig exposes only its public controls and speech interface.
  - Audio has `seconds`, `channels` and authored WAV `cues` with time, id and optional label. Estimated `onsets` are seconds, `activity` holds [start, end] intervals and `energy` has up to 16 equal time bins from 0 through 9. These estimates describe changes in sound level. They do not identify words or beats. In a game with a face rig the voice stays private.
  - Videos have `width`, `height`, `seconds`, `sound`, the number of sampled stills and up to six large `changes` as [time, mean RGB difference from 0 to 1]. Time is in seconds throughout.
- A Draw 2D sheet with a valid layout gives the page `window.kitSprite`. For example, `const s = kitSprite(art.image)` loads a sheet once. After `await s.ready`, `s.draw(ctx, clipName, elapsedSeconds, x, y, width, height)` draws a frame. A repeating clip starts over at the end. Others hold their last frame. A missing or unusable layout leaves an ordinary picture.
- A model that sees gets pictures of the new references when building or changing the game. A large picture gets a smaller preview. If the preview is unavailable or no smaller, use the complete picture prepared for the model. A repair uses the picture of the play and the file descriptions, without repeating the reference pictures. Each attachment is identified in the prompt. An embedded drawing program and its source images stay out of picture attachments.
- Patchling edits the game source. Inline base64 media in that source are represented by reversible references during the edit, including when another model helps a diff fit. The game is played and saved with the original media restored. Source without a suitable representation stays intact.
- For a face rig, only its public interface reaches the model. This includes the facing direction, control and gesture names, the game dialogue flag and any speech clip with its duration. A wired voice plays once. The playtest sends the check results alone. Pictures, play names, state, errors and the GLB stay local to the runner.
- A 3D model comes in through `mesh`, `mesh2` and so on, as a GLB file with its skins and animations. All of them together may have 30 MB. The model learns their size, their parts and the names of their clips, and sees a picture of them when it can. A page with a 3D model gets a small 3D renderer. A wired model that no play shows is an error in the report. So is a camera that loses the hero: in the plays that an autopilot steers, the thing that stands where `state().player` says may be outside the picture for at most a tenth of the time, and behind something else for at most 15%.
- A video comes in through `vid1`, `vid2` and so on. All of them together may have 60 MB. The model learns their length, their shape and whether they have sound, and sees a few still pictures of each when it can. A page with a video gets a small player for it. In a playtest the still pictures stand in for the video, on the playtest's clock, so the same play always looks the same and Chromium needs no decoder. A wired video that no play shows is an error in the report.
- The files besides the videos may have 55 MB together, because the page is tried out with them. More is `body-too-large`, before anything is paid for.
- A model wrote the page, so the step keeps Chromium's sandbox on and refuses every request the page makes. Where the sandbox cannot start, the step fails with `missing-tool`. `NANOODLE_CHROME_NO_SANDBOX=1` turns the sandbox off, for a container that isolates the run itself.
- `reasoningEffort: default` sends the effort that the model was tested with, when it has one.
- `report` starts with `finished` or `not finished`.

### Game networks

Each local step returns one compact JSON string on `network`. For example, the default Collision Network returns `{"version":1,"kind":"collision","style":"rubber","strength":70,"seed":1}`. The three behavior settings follow this order. [Voice](#voice-network) has its own settings. Trim surrounding spaces and use the defaults for missing, null or blank fields. Style names are lowercase. Strength and seed are whole numbers in the listed ranges. Stored or wired text for a number must contain decimal digits only. Reject invalid fields with `invalid-input` as soon as they are known, before any paid request when possible. These steps require no model choice, key, browser or network access.

In the editor, Game shows one violet **Network** slot. Connect a Network node and the next slot appears. The saved keys are `collision`, `effects`, `steering` and `voice`. Each takes only the `network` output of its matching step (`collisionnet`, `effectsnet`, `steeringnet` or `voicenet`). Slot order has no effect on routing. A mismatched source or a file wired to a Network setting is an `invalid-target-port`. A recipe can also feed an ordinary text input. A network from [Train Network](#a-network-trained-for-a-game) goes into `trained`, `trained2` and so on, at most four of them.

The game page provides `window.kitNetwork` with only the connected methods and their `settings`. On a change to a saved game, keep its behavior recipes and replace each kind rewired. Speech requires a fresh Network connection on the new Game. The build and repair prompts describe the interface and styles. The code and trained weights stay in the local page. Regenerate that code from the recipes when editing, and reject an invalid or unsupported recipe before calling the model.

- `collision(a, b, options)` tests circles (`r`), centered axis-aligned rectangles (`w`, `h`) or a mix. It returns null on a miss, otherwise a contact and position and velocity updates for each body. With `options.dt` up to one second, test before moving. The result stops at first contact `hit.time` seconds into that step. Advance the remainder separately. A mass of zero fixes a body. The network shapes rebound, friction, visual compression and recovery time. The geometry and impulse solver decide contact and separation.
- `effects(hit, options)` returns particles with starting positions, velocities, acceleration, color, radius, delay and lifetime. It accepts the contact above or a point with optional energy and direction. The event and individual particles use the same learned Effects generator. A fixed seed and event replay the same burst.
- `steering(actor, target, options)` returns a velocity capped by the caller's speed. Actors can approach, orbit or evade a moving target.
- [`voice(model?)` or `voice(name, model?)`](#voice-network) creates a speaker for a narrator or a fitted character. Call `say(line)` on the speaker after player input.
- The three behavior methods leave arguments unchanged. Use seconds and game units. A seed and an optional event number choose repeatable variations. Keep the event stable for one actor. Per-call style, seed and strength overrides leave the wired defaults intact.

### A drawing or a 3D model as code

`draw2d` and `build3d` ask a chat model for a short script instead of a file. The step runs the script in Chromium, as it runs a game, and turns it into files:

| Step | `image` | `sheet` | Other outputs |
| --- | --- | --- | --- |
| `draw2d` | The first frame, a PNG with a see-through background | Every frame of every clip, one row for each clip, a PNG | `layout`: JSON with `cell` (width and height) and `clips`, each with `row`, `frames`, `seconds` and `loop` |
| `build3d` | A picture of the model, a PNG | The model in the poses of its clips, a JPEG | `model`: a GLB file with named parts and its animations |

Game, Draw 2D and Build 3D use the same rules for repairs. A repeated numbered part in one reply counts once, also below a second file header, in a second fence, and in the reply to a repair request. When a numbered replacement already appears at its target, or much nearer to it than the lines it replaces, it stays there. When a numbered part adds new lines after its context, those lines can already be in place immediately after that context. In that case they are kept once. When the diff has a part that is in the page already, and the new line number of a later part confirms that the diff was written for the page before that, the later part moves by the lines of the earlier one. To add another copy deliberately, show both copies in the new lines of the diff. When a part only removes lines, and the page already has the lines around them next to each other, the lines are not removed from another place. A position-only insertion or a deletion with no context cannot by itself show that an earlier reply made the change.

The Draw 2D sheet also carries its `layout` JSON in an uncompressed PNG `iTXt` chunk named `nanoodle.sheet`. Game checks the rows and frame counts against the actual sheet dimensions before using them.

1. The build: the prompt and the wired pictures. The answer is the script.
2. The step runs it and checks it: no error, something is visible, nothing is cut off, every clip moves, a clip that repeats ends as it starts.
3. An improvement: the script, the report and, for a model that sees, a picture of the result. The answer is a diff, or `DONE`. The step runs the script again. A result with a lower score is undone.

It ends when every check holds and the model has had one look at it, or after `rounds` improvements. The default is 2, the most is 6, and 0 only builds. After a change, a result that passes gets no extra look. A failed request ends the step with the best result so far.

- `image` of `draw2d` and `model` of `build3d` carry their script inside the file. Wire them into `drawing` or `mesh` of the same kind of step, and the prompt is a change to them, with at least one round. The picture has the script in a chunk of the type `iTXt` with the keyword `nanoodle`, as JSON with the text `code`. A picture without one on `drawing` is `invalid-input`: before the run when the graph holds it, else before the first request of the step.
- `mesh` also takes any other GLB file. The step keeps it, with its skins and clips, and adds parts and clips to it.
- `reasoningEffort` is `low` when it is not set, and `default` sends none.
- `report` starts with `finished` or `not finished`.

### A circuit board and its case

`circuit` and `case` ask a chat model for code, as `build3d` does. `circuit` takes a description and optional sketches, schematics or photos, and gives a board that a factory can assemble. `case` takes that board and a description, and gives the printed parts around it.

| Step | Output | What it is |
| --- | --- | --- |
| `circuit` | `board` | The board from above, a PNG. The main output |
| | `schematic` | The schematic, a PNG |
| | `model` | The board with its parts, a GLB file |
| | `files` | What a factory needs, a ZIP archive: gerbers, parts list, placement, the code and the report |
| | `parts` | The parts with order number, stock and price, as text |
| | `netlist` | What is connected with what, as text |
| | `circuit` | The whole circuit as JSON, for a `case` or for another `circuit`. `request` has the words it was made for (up to 4,000 characters), `missing` the points that are missing, and `compared` is `true` only when a comparison judged every point of it |
| `case` | `model` | The finished thing with the board in it, a GLB file. The main output |
| | `image` | The case whole, from the side, cut in half and taken apart, a PNG |
| | `files` | What a printer needs, a ZIP archive: an STL file for each part, the code and the report |
| both | `report` | How it ended, then every check with its reason |

**The circuit kit** compiles, routes, checks and draws. It is a program of its own, outside this package, because it is large. It is kept in the public repository of nanoodle.com, in the folder [`vendor/circuit-kit`](https://github.com/nanoodlecom/nanoodle/tree/main/vendor/circuit-kit). `NANOODLE_CIRCUIT_KIT` names a copy of that folder, or its `kit.mjs`. Nothing else is looked for, also no installed package of that name, which anybody could publish. A host that cannot start a program, such as a page, gives the kit as a function instead, and that one comes first. Before the run the kit is started once and asked whether it can work. When it is missing, speaks another version, cannot start its browser or, for a `case`, cannot draw in 3D, the run ends with `missing-tool` and nothing is paid for.

**Where the code of the model runs.** Never in the process of the executor. The executor starts the kit as a child process without any variable whose name looks like a key, hands it one line of JSON and reads one line back. The kit runs the code in a page of a Chromium with its sandbox on, without files and without addresses. In a page, the kit runs it in a locked frame of another origin. Look at the answer as at any file from a stranger: outputs that the step does not have are dropped, and files of another kind are `media-failed`.

1. The list: up to 20 short points that the prompt and the wired pictures ask for, each of them something that a person can tick off on the result. A longer list holds too, up to 40. For a `circuit` also up to 8 phrases, of 60 characters at most, for parts that the contract's table lacks. This request holds the prompt, the pictures and the names of the parts in that table, not the contract itself. The answer is JSON.
2. The kit looks those parts up, all in one job. Without an answer the step goes on, and the report names the parts that nobody could look up.
3. The design: the kit's contract (what the code may use and what is checked), the prompt, the list, the parts that were found and the pictures. The answer is the code.
4. The kit runs and checks it.
5. A repair: the code, the report, the list, the parts and, for a model that sees, pictures of the result. The answer is a diff, or `DONE`. The kit checks again. A result with a lower score is undone, and the next request says what it broke. So is one in which a check that failed before can no longer be made: a fault that only went out of sight is no repair.
6. As soon as no check fails, the comparison: the model goes through the list with the pictures of the request and of the result, the report, the parts, the netlist and the code. It also gets the number of parts of each kind, and what the last change took away. It says of each point `there`, `missing` or `cannot tell`, with a reason. Missing points are repaired like failed checks, and then the list is gone through again.

`rounds` limits the number of repairs. For Circuit, Case and Program, a blank or unreadable saved number means 4. Drop the fraction and keep the result between 0 and 8. With 0 a new circuit or case has the list, the design and one comparison. A blank `circuit` input means a new design on Circuit. Changing an existing circuit takes at least one round for the change itself. It has a list and a comparison too, and no design. There are at most 4 comparisons, and no repair of a missing point that none is left for. `reasoningEffort` is `low` when it is not set, and `default` sends none.

- **How it can end.** The first line of `report` starts with one of these words. All but the first are also a warning of the run with the code `not-finished`:

  | Word | Meaning | `files` |
  | --- | --- | --- |
  | `finished` | Every check holds, and the comparison found every point of the list there | yes |
  | `NOT COMPARED` | Every check holds, but no comparison judged this result: the answer could not be read, the request failed, the answer left out points, the board inside a `case` was not compared, or a repair took parts away and only the model says that nothing is missing | yes |
  | `NOT FULLY CHECKED` | A check could not be made, or the comparison could not judge a point. The line names it | yes |
  | `NOT AS ASKED` | No check fails, and the points that it names are missing | yes |
  | `NOT FINISHED` | A check failed | no |

  A failed check and a check that could not be made also stand in the pictures. What is missing does not stand in the pictures: the kit makes them before the comparison. The archive in `files` is made then too, so the step puts its own report into it, as `report.txt`, and the first line of it at the top of `READ ME.txt`.
- **The list stands in the report**, each point with the reason. Points that the comparison could not judge are there for the person. No repair is paid for them, and the result is not `finished`. A point that is there only in part is missing. What an answer words in a way that nobody can read counts as `cannot tell`. So does what it leaves out, and then the result is `NOT COMPARED`.
- **An answer without a list** does not stop the step. The report says so, and the comparison makes the list then.
- **Nothing is taken away to make a check hold.** The kit counts the parts of a board by kind. When a repair leaves fewer of a kind than before, the comparison has to find every point there, or the repair is undone with that reason. Parts that only serve others, such as resistors, capacitors, transistors and plugs, count only when the list names them, and only for the points that name them. When the comparison finds every point there after lights, buttons or chips went, the repair stands and the result is `NOT COMPARED`: the model that took them away is also the one that judges, so the first line names the numbers for a person to count. A repair that takes away as much as one that a comparison has already turned down is undone without asking. One of the 4 comparisons is kept for the end: when only that one is left, the repair is undone without asking. So is a repair after which more points are missing than before.
- **What a `case` knows.** Its list comes from its own prompt and pictures. Every request also says where the lights, buttons, microphones, modules and plugs of the board sit, which lights are switched together, and what the circuit was made for. A `case` around a board that is `NOT AS ASKED` is not as asked either. When the text of a circuit does not say that it was compared, it was not. A circuit that came as a text, and not straight from a `circuit`, is believed: nothing of it is checked again, and the report of a `case` or `program` says so.
- No request is sent twice. An empty or unreadable list or comparison is not asked for again.
- **A check that failed.** The step is still `done` and shows the preview. Any `ok` of `false` withholds `files` even if the kit supplied an archive. Each check must have an `ok` of `true`, `false` or `null`. The executor rejects a kit response with a missing or malformed check state.
- **A saved board.** A `status` of `failed` or a check named in `failed` means failure. A board passes only with `status` set to `passed` and no names in either `failed` or `notChecked`. All remaining cases are `not fully checked`. A `case` or `program` on a failed board stops with `invalid-input`. When the graph already holds that board, the whole run stops before any paid request. A `circuit` can still repair it.
- **A check that could not be made is not a pass.** Its state is `null`, for example when the kit does not know the voltage range of a part. `files` is there, and the report names the check, for a person to make it.
- The score is the number of checks that hold minus twice the number that failed. Between equal scores the newer one stays.
- All checks are computed. None of them has measured a real board or a printed part. `finished` says that they hold, not that the thing works.
- When the code gives no board or no body at all, when a change could not be made, and when an answer holds no code, the step fails with `empty-result`. The error carries what the model wrote as `text`.
- When the kit itself fails, the same job goes to it once more. Then the step fails with `media-failed` and the newest code in `text`, or ends with the best result so far. In that case `report` ends with the code that could not be checked. No repair is paid for that nobody could check.
- When the step is stopped, runs out of time or fails in another way after the model wrote code, its error has the newest code as `text` too, whatever its code is. Before there is code, it has the model's last answer, such as the list.
- The port `circuit` takes the output of that name, or a saved one from a `text` step. Another output of a `circuit`, or the result of a step that asks a provider, is `invalid-target-port`. A text in the graph that is no circuit is `invalid-input` before the run. `files` can be saved but not wired.
- `mesh` of `case` is the `model` of the `circuit`. With it the finished thing shows the real board. Without it, blocks of the same size.

**What goes out.** The kit looks up parts at `jlcsearch.tscircuit.com` and their shapes at `easyeda.com`. These addresses get order numbers and search words that the model wrote, at most 8 phrases before the design and 600 questions for a check, and nothing else of the run. Nothing is ordered.

### The program of a board

`program` writes the program for the module on a board that a `circuit` made, in CircuitPython 9. It takes the `circuit` text of that step, a prompt that says what the finished thing should do, and the pictures that came with it. `mesh` is optional: the finished thing as a 3D file, from `model` of a `case` or a `circuit`. It needs no circuit kit and no Chromium, and runs in a page too.

| Output | What it is |
| --- | --- |
| `program` | The whole `code.py` as text, the main output. Its first line is a comment that says that no real board has run it, or that it is not finished |
| `simulation` | A page as an HTML file that shows the thing on a table with its program running. See [the page](#the-page-of-a-simulation) |
| `report` | How it ended, what it did when somebody pressed, talked and blew, every check with its reason, what each pin is used for, and what nobody tried |

**No real board runs the program.** It is read against the wires, and then it runs on [a simulated board](#the-simulated-board). The report says so in its first line, also when every check holds.

1. Free, and before anything is paid for: the text on `circuit` is a circuit, and has a module with something wired to its pins `D0`, `D1` and so on, such as a Seeed Studio XIAO. Otherwise the step fails with `invalid-input`.
2. The program: the request holds the prompt, the words that the circuit was made for, its parts and wires, and what hangs on each pin, followed through resistors and transistors. It also holds rules for what is on this board: lights, buttons, sensors, a microphone. The answer is the code.
3. The program is read, checked and tried, see below.
4. When nothing failed, a comparison: the model gets the request, what the program did in the simulation, and the code, without pictures. It makes a list of at most 10 things that were asked for and that a program decides, and says for each whether it is there, missing, or cannot be told. Later comparisons go by the same list. There are 4 at most.
5. While a check fails or something is missing, a repair: the same request with the code and what does not fit. The answer is a diff, or `DONE`. A program with a lower score, or one that does less of the list, is undone. `rounds` is the largest number of repairs: 4 when it is not set, at most 8, and 0 for none. `reasoningEffort` is `low` when it is not set, and `default` sends none.

| Check | It holds when |
| --- | --- |
| `circuit` | The circuit says that its own checks passed. A failed one is no fault of the program, so it is not repaired here |
| `reads` | The text can be read as Python to its end. A cut answer fails here, and then the other checks cannot be made |
| `names` | Every name that it reads is made somewhere in it, or comes with Python |
| `modules` | It imports only what comes with CircuitPython for this module. An import inside `try` with an `except` does not count |
| `pins` | Every pin of `board` that it names is wired on this board, or is a light of the module itself |
| `uses` | Each pin is opened for what hangs on it: an output for what a transistor or resistor leads to, an input for a button, the clock and data of a microphone, a sound chip or an I2C bus each on its own wire |
| `every_pin` | Every wired pin is opened, and read or set somewhere. A light that starts dark and that nobody sets, and a button that nobody reads, fail |
| `pull_ups` | Only with a button: `Pull.UP` for one that joins its pin to ground, `Pull.DOWN` for one that joins it to the supply, or a resistor on the board that does the same. For `keypad.Keys`, `value_when_pressed` fits |
| `simulation` | It ran for the whole time without an error and did not come to an end. It is `null` when the program needs something that the simulation lacks, and the two checks below are missing then |
| `outputs` | Everything that the program drives lit up or moved at some time. When nothing ever did, it fails. When only some did, it is `null` |
| `answers` | Only with a button, a knob or a microphone: each of them changes something. It is compared with the same program left alone |

Pins are followed through names, tuples, dictionaries, loops, functions and classes. Where that ends, or where only a data sheet could tell, the state of the check is `null`. It is then neither a pass nor a fault, and is not repaired.

- The first line of `report` starts with `finished`, or with one of these words, which are also the warning `not-finished`. The first that fits is taken: `NOT FINISHED` when a check failed, `NOT AS ASKED` when the circuit names something in its key `missing`, which no program can make up for, `NOT FULLY CHECKED` when a check could not be made, and `NOT COMPARED` when the `compared` of the circuit is not `true` or no answer compared the program. A thing that was asked for and is missing is also `NOT AS ASKED`, and one that cannot be told is `NOT FULLY CHECKED`.
- `finished` says that the program fits the wires and that it did what was asked for in the simulation. That no real board has run it stands in the first line too.
- An answer without a program is `empty-result`, with the answer as `text`. So is an empty one. When a repair fails, the step ends with the best program so far, and `report` ends with `stopped early` and the reason. When the step is stopped or runs out of time, its error has the first program as `text`.

#### The simulated board

The simulation is a part of this package. It costs nothing, asks nobody, and sends nothing anywhere. `src/simulation/` has an own interpreter for the Python of CircuitPython 9, and stands in for its modules `board`, `digitalio`, `pwmio`, `analogio`, `audiobusio` (the microphone), `keypad`, `neopixel_write`, `touchio`, `time`, `math`, `random`, `array`, `struct`, `collections` and a few more. Other modules of the board end it with `null`. I2C, SPI and UART are there and nothing answers on them, as if the chip was missing. The report names them.

- **Time is simulated.** A statement takes 6 µs, `sleep` and `record` take as long as on the board, and 40 seconds take about one. Numbers with a point have the precision of the module. Clock and pin conflicts raise the same errors as there.
- **What is done to it.** 12 seconds nothing. Then for each button two taps and twice 1.5 seconds held, and for each knob or sensor one high and one low turn. With a microphone somebody talks for 3 seconds at 78 dB, claps at 112 dB and blows for 0.7 seconds at 108 dB, and a button is tapped after that. Contacts bounce.
- **What counts as a change.** The mean brightness before and after, as an eye sees it (the power of 1 / 2.2), beyond what the light does on its own. A knob is looked at while it is turned.
- **What a program can reach.** Only what stands in these modules. It gets no more memory than a quarter of a megabyte, and its own text is the only thing of the run that it can see.

Sounds are made from numbers with the loudness and the pitch of the real ones, and no recording is in them. No light fails, no solder joint breaks, and no part is out of its tolerance there.

#### The page of a simulation

The page is one HTML file of about 0.4 MB and the size of the 3D file. It works offline and loads nothing: its security policy is `default-src 'none'`. The program runs there in a worker, live. With a 3D file it shows the finished thing in the evening and by day, whole and taken apart. Its lights shine where they sit on the board, through clear plastic and a little through a thin light wall. It can be turned, pressed, blown at, clapped at and talked to, and it shows by itself what it does until somebody takes over. Without a 3D file it shows the board. It speaks the languages of nanoodle.com.

A GLB of a `case` or `circuit` says where its board sits (`extras.boardAt`). Another 3D file is shown, but its lights stay dark.

### A network trained for a game

`trainnet` makes a small neural network that draws endless new ones of one thing while a game runs: waves, flames, floors, creatures, heights. A chat model writes a program that makes examples. The step then trains the network on them, on the computer of the user. The training asks no model and costs nothing.

1. The build: the prompt and the wired pictures. The answer is a script that sets `window.examples`. It says what the network is for, which values a pixel holds, whether it is a still or a clip of 8 frames, whether its edges meet, and what can be chosen (`traits`, each from 0 to 1). `sample(random)` makes one example.
2. The step runs the script in Chromium and checks it: the same random numbers give the same example, all values are from 0 to 1, the examples differ, their shapes are large enough to be learned, edges and loops meet, nothing stands on a plain background (colors can have `alpha`, in clips too), and the traits use their whole range. It makes a picture of examples for the model.
3. Improvements, as for [a drawing or a 3D model](#a-drawing-or-a-3d-model-as-code), with the same `rounds`, `reasoningEffort` and rules.
4. The script makes 704 examples of 32 × 32 pixels. The network learns from 512 of them. The other 192 only serve to measure it.
5. The training. `training` is `quick` (700 steps), `normal` (1,500) or `long` (4,000). A slow computer stops with fewer steps after 75, 180 or 480 seconds. The version with the best score is kept.

When the examples are not steady, hardly differ or are mostly noise after all rounds, the step fails with `empty-result` and trains nothing.

The network is a generative adversarial network with learned particles, the idea of ParticleGAN: each particle starts out tied to one example. It is a small trainer of its own in JavaScript and WebAssembly, not the Python package. It has about 68,000 weights. The same examples give the same network on the same kind of processor, for any number of threads.

| Output | What it is |
| --- | --- |
| `network` | JSON text of about 120,000 characters: the weights as whole numbers from -127 to 127, the particles, the description, and the script |
| `preview` | A small HTML page that runs the network, with a button for another sample and a slider for each trait. It fits a frame of 260 × 320 pixels |
| `image` | A new sample, a PNG of 512 × 512 pixels |
| `sheet` | New samples with the first trait from low to high. Of a clip each row is one sample over time |
| `guide` | How to use it in a game, for a person or another chat |
| `report` | `finished` or `not finished`, the checks, and how well it learned |

- The report gives two measures. *Closeness* compares new samples with examples that the network never saw. 100% is what a second set of real examples reaches. The other one is the share of particles that draw their own example better than any other.
- Wire `network` into `trained` of a `game`. The page gets `window.kitNetwork.trained`, and the model is told what it shows, its traits and how to call it: `make({ seed, trait: 0.8 })`, `picture(time)`, `at(u, v, time, value)` and `mix(a, b, amount)`. A playtest that never shows or reads a sample is a fault, as for the other networks. Weights and script never enter a prompt. A later change to the game keeps its trained networks, and a new wire replaces the one with the same name.
- Wire `network` into `network` of another `trainnet`, and the prompt is a change to its script, with at least one round. Then it trains anew.
- A `text` step may hold a saved network for both. Every other source is `invalid-target-port`. The text is read with a whitelist: only numbers, short names, colors and plain words, in exactly the sizes that its description asks for. Anything else is `invalid-input` before the first request.
- A page whose security policy allows no WebAssembly can serve the text of `trainerSource()` as a file and put its address in `globalThis.nanoodleTrainWorker`.

### Game assets

**Spell Forge and Living Worlds** run locally with embedded ParticleGAN weights. A network samples visual and motion parameters. Fixed drawing code turns the results into a model or a loop. A seed identifies a variation within a release. A new version of the weights can change the art.

- Each step can start without any wires. A text wire can set each field in [the table](SPEC-io.md). A direct `plan` is a JSON object or its text, up to 16,384 UTF-16 code units. Blank means no edits. Only the named settings of the target are valid. A plan cannot contain another plan, a prompt, a file or a model. Reject repeated keys, unknown keys, invalid enum values, nulls, nonnumeric JSON values for numbers, and numbers outside their limits. Only `duration` allows fractions. A plan overrides the corresponding individual controls.
- A single optional `image` sets the accent last. Sample a 64 × 64 copy locally, omitting pixels below 16 alpha. Group RGB components in bins of 32, weight pixels by alpha times 12 plus the RGB range in parentheses, and average the most heavily weighted bin. A failed decode or an entirely invisible swatch is `invalid-input`. The resulting color appears in the returned plan. No image is needed for an explicit `#RRGGBB` color. Blank lets the generator choose.
- The result always includes a complete `plan` and a readable `report`. A plan identifies controls. A complete plan wire from a matching asset or Art Director supplies the controls, so the input form hides the individual controls. Arbitrary text can supply a partial plan.
- Validate the active sources, including known Text values, before paying. Connect a plan only to a matching target. Motion plans and design plans are incompatible. Recheck conditional wires once their sources are selected. A wrong picture or text wire is `invalid-target-port` when loading the graph.

**Living Worlds** (`livingworlds`) has an animated GLB and a separate JSON `map` of the island. The map includes tile and height rows, a key, origin, spacing, buildings and the bridge when present. Rows advance toward +Z. Heights are in centimetres. Game can also read the map from `asset.extras.nanoodleWorld.map`. Living Worlds produces a 1024 × 1024 transparent PNG `image` and a 2 × 2 view `sheet` of the same size. The sheet shows different angles, without timed clip rows.

**Spell Forge** (`spellforge`) makes a 768 × 768 transparent PNG `image` at half phase. Its PNG `sheet` is one row of 256 × 256 cells sampled at frame number divided by frame count. `layout` names the primary spell, row zero, frame count, seconds and loop flag. The same JSON is in the `nanoodle.sheet` PNG note for Game. Wire both sheet and layout to Animate 2D as for Draw 2D.

**Art Director** (`artdirector`) takes a chat model, a nonblank text brief, a fixed `target` (`spellforge` by default, or `livingworlds`) and an optional starting plan. It can edit a previous matching plan. It makes one nonstreaming chat request with temperature 0 and low reasoning effort. Patchling presents a complete `design.json` in memory and applies the answer as one unified diff. Only that file may change. Require every original key, valid values and at least one change. A bad answer is `empty-result` and counts toward the bill. Never ask for a repair. The only output is `plan`. The palette image stays local. The initiating application can still send other content explicitly in the brief.

### Face Rig and Lip Sync 3D

Wire `build3d.model` or an uploaded self-contained GLB to `facerig.mesh`. The file must fit within 30 MiB, have triangle meshes in an active scene and use embedded buffers and textures. Export without Draco or meshopt. Use a neutral face with the mouth closed and eyes open. Existing bones, textures, animation records and base geometry stay in the file.

**Placement.** Face Rig uses one Patchling call to the selected step model. The request includes a measured proposal, node numbers and names, optional notes, and four small labelled views when the model accepts pictures. No mesh bytes, stored source or trained parameters are included. The model edits the `fit` value of `motion.json`. The result must contain only four fields.

- `front` is `+Z`, `-Z`, `+X` or `-X`. Left and right refer to the character.
- `keys` lists active mesh node IDs with named shape keys. The mesh names in `extras.targetNames` must identify a jaw opening or all five vowel shapes. Recognised controls bind to their existing targets, leaving other weights alone. In this mode `parts` is empty and `anchor` is null.
- Capture rigs can use ARKit-style `Left` and `Right` names or `_L` and `_R` suffixes. A dense rig with a jaw, pucker, stretch, upper lip raise, smile and two blinks gets softer speech and expressions. Direct shape controls still have full range. The fit prefers pucker over funnel and leaves the independent `mouthClose` shape alone when the jaw shuts. Use a neutral source. This mapping does not reproduce all 52 capture coefficients.
- Otherwise `keys` is empty. `parts` maps any of `head`, `mouth`, `upperLip`, `lowerLip`, `teeth`, `tongue`, `eyes`, `leftEye`, `rightEye`, `leftBrow` and `rightBrow` to nodes in the scene. Prefer a separate mouth or both lips. The step computes local morph deltas on the chosen static parts. It refuses to replace existing keys or stretch a skinned part.
- Use `eyes` when both eyes are one part. Each half of that part blinks on its own. Use `leftEye` and `rightEye` instead when the parts are separate.
- When a detached smile shares a mesh, `mouth` can be `[node, primitive, vertex]`. Only the connected region containing that vertex moves. Exact duplicate positions at seams are treated as connected. A unique small, dark component below a labelled eye pair can be measured automatically on a +Z face. Check it in preview. This does not separate a mouth welded to the skin.
- For a solid static head, `anchor` specifies the mouth centre x from the viewer’s left, y from the bottom, and full width as percentages of the head mesh in front view. This adds a mouth on the surface. It cannot erase painted features or infer hidden anatomy. Otherwise `anchor` is null.
- A skinned surface with no existing shape keys may use a projected mouth if it has a distinct `Head` joint and the mouth region is rigidly attached to it. In this mode `head` identifies the mesh node. Measure the percentages on the rigid portion of the head. Only triangles fully weighted to that joint can carry the mouth. The new parts follow the joint. The original skin and joint weights stay intact. For a bending face, provide facial shape keys.

Lip Sync 3D reads `mode`, `take`, `strength`, `expression` and `blink` as scalar values. Reject arrays and objects with `invalid-setting` before checking for missing media, even a list containing one choice. The text inputs `dialogue` and `cues` use `invalid-input` for these shapes.

**Game dialogue.** Set `lipsync3d.mode` to `game` and connect just the fitted face to `mesh`. Lip Sync 3D prepares reusable poses for the selected take. The GLB carries speech strength, expression and blink preferences. Its public controls include `"dialogue":true`. Prior animations remain available, with no active recording, new baked clip, transcript or sound file. The step returns `model`, `image`, `sheet`, `controls` and `report`. The `audio`, `dialogue` and `cues` input wires and the `audio` and `cues` outputs belong to recording mode. Refuse incompatible wires before paid work when the mode is known. The recording settings `dialogue` and `cues` do not supply Game lines.

Connect `model` to `game.mesh` for the face. To give the game a voice, also connect Voice Network to `game.voice`. A model by itself stays silent. `game.audio` remains available for a sound file.

#### Voice Network

When opening graphs from the development preview, map `voicenetwork` to `voicenet` and its `voice` output on existing Game voice wires to `network`. This migration applies only to the old source type.

A local `voicenet` step grants a Game the ability to pronounce new English lines during play. It works in a 2D or 3D game, with or without a character. No key, browser or speech provider is needed to run this step. Creating or editing a game still costs the usual Game model calls.

Only a wire from `voicenet.network` to `game.voice` grants this ability. A missing, null or blank string in `game.fields.voice` grants nothing. Reject any other value, including empty arrays and objects, with `invalid-setting`. One Voice Network may feed several games. Reject a nonmatching source on any Game network input before paying for work (`invalid-target-port`). A Game may receive one Voice Network. Its characters share one model. Text settings, audio files, model metadata and code from a saved game cannot grant the capability. On an edit, drop previously embedded kits and install the ones the graph supplies now.

The `network` output is a compact JSON string, for example `{"version":1,"kind":"voice","speaker":"bright","delivery":"natural","pace":100}`. Ignore surrounding whitespace in settings and use the defaults for blank settings. Validate the choices and integer percentage in [the settings table](SPEC-io.md) before paid work when known. Fail with `invalid-setting` for other values. The output carries a reference to built-in weights and settings. Preview lines stay on the device.

An optional `cast` setting assigns a stable speaker to each named character. Write up to four lines such as `Pip = bright` and `Kit = deep`. Each identifier starts with an ASCII letter and may contain up to 23 more ASCII letters, digits, hyphens or underscores. Ignore blank lines and trim each side. Read both sides case-insensitively. Reject duplicate identifiers, unknown speakers and malformed lines with `invalid-setting` before paid work. Append the normalized entries to the recipe as a single lowercase `cast` string in input order, with one space on each side of `=` and a newline between entries. Omit an empty cast.

Use `kitNetwork.voice("pip")` to get a named voice. Pass an optional fitted actor as the second argument on first use. The name selects the saved speaker independently of the order of calls, language content, playback rate or previous lines. Within the game, looking up the same name returns the same handle. Reject unknown names and attempts to bind the same name to a different actor. `kitNetwork.voice.names` lists the configured identifiers. Each named speaker has independent playback, captions, word and mouth cues. Speaking or stopping on one leaves the others alone. Unnamed calls share the original narrator channel. Only the assignments persist across reloads.

A nonblank `pronunciations` setting supplies up to eight distinct word readings, one per line. For example, `Nyx = nicks` keeps the name Nyx in captions while saying “nicks”. The left side is one word, the right side one to four words. Each word contains 1 to 24 ASCII letters. Ignore blank lines, trim both sides and collapse spaces or tabs between words. Reject malformed or duplicate rules with `invalid-setting` before paying for work when known. Lowercase the left side, preserve the right side’s case and join the rules with newlines as `name = reading` in the optional `pronunciations` field of the network recipe. Omit the field if empty. Match whole words case-insensitively once before expanding acronyms. Skip substitutions that would add more than 320 extra characters in total to a line.

In a wired game, create `const host = kitNetwork.voice()` once, then call `host.say("You have " + score + " points!")` on a game event after user input. Use `host.text` and `host.active` for captions, and `host.stop()` to interrupt. A new line replaces the previous line on that channel. For a fitted 3D actor, pass its loaded model to `kitNetwork.voice(hero)` and draw `{ model: hero, speech: host }` every frame. The optional second argument to `say` accepts `muted`, a `rate` from 0.5 to 2 and a `delivery` for this line. Both `prepare` and `say` accept `natural`, `upbeat` or `gentle`. Missing or unrecognized delivery uses the network setting. Use short lines of up to 320 characters.

By default a line uses the delivery on the connected Voice Network. A game can override it for one line with `host.say("You did it!", { delivery: "upbeat" })`. The delivery ParticleGAN takes the selected label as input alongside the speaker and the same particle for that take. `natural` keeps the original reading. `upbeat` tends to be faster and more animated, and `gentle` tends to be slower with less pitch movement. The effect varies with the line and the character. The player's word and mouth cues follow the timing of that reading, including in muted play. A game can read the default from `kitNetwork.settings.voice.delivery`.

For repeat events, `host.say("Time to go!", { take: 3 })` requests the third reading by that speaker. Both `say` and `prepare` accept `take` as an integer from 1 through 4. A missing or invalid value uses 1. Each reading keeps the speaker and words and can change pitch, emphasis, duration and the timing of captions and mouth movements. Repeating the same phrase within one line advances the reading, wrapping after 4. A new call starts at the requested take. Call order and preparation never change the result.

Start the first audible line directly in a click or key handler. Captions appear immediately. If the audio device is starting, the word and mouth wait together for up to 2.5 seconds after a gesture. Another input or hiding the page cancels pending audio. The line can continue silently in captions.

If a short line is known in advance, `host.prepare(text, { rate: 1 })` asks a local worker to prepare it silently. Omit the second argument for the default rate. The call returns immediately and leaves the current line, audio device, captions, mouth and playtest results alone. It is a hint. Call `say` with the same text, rate, delivery and take at the actual event. A fresh line takes priority over queued hints. When workers are unavailable, `prepare` has no effect and `say` still works.

For timed captions, `host.word` gives `{text, index, start, end}` during a word and `null` otherwise. `index` starts at zero in the spoken line after expanding numbers and controls. Times are seconds from the start of that line. A sprite can select a mouth image from `host.viseme` each frame. Its values are `rest`, `aa`, `oh`, `ee`, `mbp`, `sh`, `dd`, `l`, `rr`, `fv`, `ih`, `ss` and `ou`. It returns `rest` during pauses and when stopped. Both properties work with muted speech and without a face.

The game embeds eleven conditional ParticleGAN generators. Five supply vocal pulses, breath, delivery, accents and variation across vocal cycles. The other six handle unfamiliar spellings, timing and resonance, accent selection, waveform detail, vocal regularity and frequency bands. Each draws from its own learned particles. The spelling of a word selects the same row across characters and takes. The spoken line and take select the other temporal rows. Replaying the same text with the same settings in the same player gives the same performance.

The dictionary, user pronunciations and signal processing run locally. The game uses no system speech service, audio download or secondary sampler. Muted and blocked playback keep captions and face timing. Scripted playtests stay silent and use the virtual clock. A wired game must trigger a line in a playtest, and each character prepared for game dialogue must speak on screen.

#### Recording

The default `mode` is `recording` for saved workflows. Connect the resulting `model` to `lipsync3d.mesh` and a voice to `audio`. This local step accepts one browser-decodable audio file up to 12 MiB and 0.05 to 60 seconds. It uses 16 kHz mono internally and passes on the original audio. The English timing model predicts mouth categories, with silence as rest. ParticleGAN generates the gesture parameters locally. Pick a repeatable `take` from 1 to 8, `strength` from 0.25 to 1.5 and an optional `expression`. Take 1 follows sound duration, relative level and the next mouth shape. On rigs with an independent jaw it also uses a learned lip separation curve based on nearby mouth cues and relative loudness. This leaves M/B/P contact and the timing of edits intact. Silent recordings and takes 2 through 8 use fixed gestures. `blink` controls automatic blinks. Controls unavailable on the model are skipped.

**Optional dialogue.** Set `dialogue` to the actual English line, including pauses and punctuation. Write numbers as words. The limit is 2,000 characters and 240 words of up to 24 letters including apostrophes. A local spelling model predicts mouth categories and the voice determines their timing. A silent recording or a line that cannot fit is rejected. Correct mispronunciations, unfamiliar names or missing contacts in the cues.

**Timing edits.** A nonempty `cues` field replaces both automatic and dialogue-guided timing. Use at most 250,000 characters of JSON with `mouthCues` and optionally `expressions`. Each track consists of ordered, non-overlapping intervals in seconds. Gaps in speech are rest. A supplied `duration` or Rhubarb `metadata.duration` must agree with the voice within 75 ms. The end may overrun the recording by up to 25 ms to accommodate rounding.

```json
{"mouthCues":[{"start":0.05,"end":0.14,"value":"mbp"},{"start":0.14,"end":0.31,"value":"aa"}],"expressions":[{"start":0.02,"end":0.48,"value":"happy"}]}
```

- Up to 6,000 mouth cues can use `rest`, `aa`, `ee`, `ih`, `oh`, `ou`, `mbp`, `fv`, `ss`, `sh`, `l`, `dd` and `rr`. Rhubarb `A B C D E F G H X` map to `mbp ss ee aa oh ou fv l rest` in that order.
- Up to 256 expressions can use `happy`, `worried`, `surprised`, `focused`, `blink` or `wink`. Expression timing is independent of speech.
- The one-shot clip `Speech` gets a numbered suffix on collision. It stores glTF `weights` channels with linear interpolation, sampled every 20 ms, at cue centres and at the onset of lip closures, beginning and ending at rest. The GLB has no audio stream.
- A face channel targets only the mesh it controls. If a controlled mesh contains a descendant with morph targets, keep its transform and move its surface to a separate leaf. Bind both existing and new weight tracks to that surface. This prevents players that visit all descendants from sending the same weights to the mouth and eyelids.

**Outputs and Game.** Each step returns `model`, `image` (PNG), `sheet` (JPEG), `report` and `controls` (JSON text). In recording mode Lip Sync 3D adds `cues` (JSON text with seconds and intervals) and `audio`. Connect `model` to Game’s `mesh` and `audio` to Game’s `audio`. The game page has access to the actual assets. The chat and Patchling repairs receive a face interface with version, front axis, control and gesture names and, when present, clip name and seconds. The model’s geometry, private labels, poses, timed curves, voice and previews stay local. Repairs get named pass/fail checks without runtime logs, state or pictures. Other explicitly wired references and the user’s brief retain their usual meaning.

Game uses `kit3d.model(art.model).face` and per-actor `face` controls between 0 and 1. A finite `speech` in seconds overlays the speech clip on the body. It clamps to the clip duration. Set it from `voice.currentTime` after starting the voice on user input. Manual face values override the channels they affect. Omit a value to release it. A complete `mbp` wins over competing vowel gestures.

### Animate an existing 3D model

`animated` takes one self-contained GLB on `mesh` (up to 30 MiB), a motion description on `prompt` and optional reference pictures. The chat model sees a list of parts and joints with their pivots and, if it can see pictures, a small preview and the references. The mesh, its textures and any saved build script stay local.

Patchling edits only `motion.json`, starting with an empty `move` object. Each target is a node ID from the scene or `whole` for the entire model. Each track is a series of [fraction, vector] keys in increasing order. Turns are in degrees relative to the rest rotation, translations are offsets and scales multiply the rest scale. The host checks the plan as data, writes glTF channels and samples the resulting poses, including skinned vertices. A missing target, a bad edit or a clip that does not move can be corrected with up to `rounds` further chat calls. No second model is used. A provider failure or cancellation ends the attempt.

The new clip comes first. Earlier clips, geometry, materials and skeletons stay in the GLB. If its name is taken, a number is appended, starting at 2. The step controls the name, length and looping. A loop returns smoothly to its first pose, allowing full turns. A one-shot plays through its final key. The GLB stores the preference in the animation's `extras.loop`. Other viewers can choose their own playback behaviour.

The main output is the animated GLB on `model`. The step also gives a PNG preview on `image`, a JPEG pose sheet on `sheet` and a text `report` with the clip name and checks. A model without separate parts or joints can move as one object. This step does not add bones or skin weights.

Render 3D selects the new clip for video unless a different clip is specified. A loop skips the duplicate end frame. A one-shot reaches the last pose and holds it if the movie continues. The preview can replay it from the start.

With two or more frames, Slice 3D also takes the new clip by default. For a one-shot from Animated it samples both endpoints, writes `loop: false` in `layout.animation` and sets the APNG play count to 1. Sprite stack render holds that last pose through any remaining turntable time. A looping clip keeps the usual evenly spaced samples without a repeated end pose and a play count of 0.

### Skeleton and Moveset

Wire one `model3d` output to `mesh`. All three steps give `model` (a GLB), `image` (a PNG), `sheet` (a JPEG)
and `report` (text). Only text can feed their fields. Grid units and embedded images survive a round trip.
The GLB, including new data, must fit in Game's 30 MiB.

**Skeleton** fits one standing humanoid. Start with a self-contained, uncompressed, static triangle GLB
with Y up, feet apart, no pedestal and arms clear of the waist. The mesh must have vertices around the
joints. Avoid props, overlapping limbs and long skirts. Existing skins, clips, morphs and sparse accessors
are refused. A fit can process up to 750,000 vertices and one million triangles.

For a **Build 3D** input, request a standing character alone, with separate feet,
no ground and an empty `clips: {}`. The fitted character keeps the parts and their
materials. Static solids made by Build 3D can share one skin to reduce the cost
of previewing and playing the result. The fitter appends transformed positions
and normals in a common coordinate system. It keeps the separate inverse binds
for reflections, near singular transforms, tangent frames and large inputs.
Embedded Build 3D code is discarded when writing the rig.

The step measures horizontal sections of the mesh, checks the stance for a turn and renders
four aligned views. The shoulder estimate follows the arms up from the hands, ignoring disconnected
strips of clothing or ears higher up. If a pouch hides part of a forearm the fit can use
the visible hand below it. For hands close to the trunk it also measures gaps in depth.
It asks the selected chat model for **one** Patchling diff of `motion.json` on every fit.
The model gets measurements, optional fitting notes and, if it accepts images, a single
labelled four-view JPEG. The request identifies the two views across the shins. The shoe
direction is an estimate. The edit can change it, including when the fitting notes name
the front. No mesh or build program is in that request. The diff must specify a
facing axis and the positions of hips, shoulders, neck and wrists plus wrist reach.
An invalid or missing edit fails the step. There is no repair request.
The step centers the character on the floor facing +Z, fits 19 joints to the measured surface,
weights the vertices and draws the skeleton in front and side views. On relaxed figures it
uses mesh connectivity to separate the arms from nearby clothing. The suggested fit accounts
for the taper of broad shoulders above the armpits. If thick sleeves hide the upper arm
on a broad figure, look for the collar above them, the narrower cuff above each palm and
separate elbow contours in depth. Follow the surface up from the gloves only while they
remain separate from the body. Patchling still supplies the final landmarks.
On long boots the weight transition rises toward the toes. Vertices at the same position
in the standing pose share weights across material boundaries and mesh nodes. Their original
texture coordinates and normals stay separate. It repairs invalid lengths in
floating-point normals and reconstructs zero-length tangents from those normals. Valid directions
are preserved across changes of coordinates. It reports repairs. Check the overlay before reuse.
For Build 3D solids with positive transforms, the binder can bake the transforms
into vertex positions and normals so that all parts use one skeleton palette.
It reuses dedicated position and normal views in the output when each belongs
to exactly one solid. Repeated meshes keep separate transformed arrays.
The standing input stays available for refitting. Moveset follows both the
corners of flat soles and the curved edges as each boot rolls.

**Local Skeleton** (`localskeleton`) accepts the same static mesh as Skeleton and
writes the same kind of rig, joint overlay and report. The compact transformer
included in the runner writes a complete Patchling diff once per new fit. It
uses the mesh measurements and optional short notes. The overlay still uses
the actual mesh. This step never sends model requests, needs no key and
cannot fall back to a hosted model. The serialized type preserves that choice
when a graph moves between the editor, an exported app and a library.
The selected model on a regular Skeleton step is independent.

Use `lower wrists 2 points` for a relative correction to the measured candidate,
or `wrists=43, reach=20.5` for absolute values. Exact keys are `facing` (+Z, +X,
-Z or -X), `hips`, `shoulders`, `neck`, `wrists` and `reach`. The model needs
at least one free field. Exact numeric values take up to two decimal places.
A duplicate key, a malformed pin or a missed pin stops the fit. No generated
reply is silently repaired. The small model only understands a limited range
of English phrases, so review the reported measurements and overlay.

**Moveset** reads that humanoid skin, including when reloaded from disk. It has no chat or key.
The browser runs three bundled ParticleGAN generators, retargets motion to the fitted proportions and
adds named glTF clips. It preserves earlier clips. A duplicate name gets a space and the first free
integer from 2. The sheet previews up to eight new clips. For a different variation set `take` to a
number from 1 through 8. The default is 1. Set `take` to 0 for **All 8 takes** in one model.
The first take includes every selected move, followed by the second take in the same order,
and so on. A fresh rig with `moves: "All"` and `take: 0` yields 192 animations. The first walk
is `Walk`, followed in later sets by `Walk 2` through `Walk 8`. `extras.take` always stores the
actual performance number, even when a name was already in use. `speed` changes duration only.

| Pack | Clips in order |
| --- | --- |
| Starter | Idle, Walk, Run, Jump, Punch, Kick, Slash, Block, Dodge, Flinch |
| All | Starter, Jab, Duck, Sneak, Limp, Backpedal, Sidestep, Look, Wave, Recoil, Stagger, Throw, Taunt, Laugh, Bow |
| Travel | Idle, Walk, Run, Sneak, Backpedal, Sidestep, Limp, Look |
| Combat | Punch, Jab, Kick, Slash, Block, Dodge, Duck, Flinch, Throw |
| Reactions | Block, Dodge, Duck, Flinch, Limp, Recoil, Stagger |
| Gestures | Look, Wave, Taunt, Laugh, Bow |

`moves` accepts pack and clip names in any case, separated by commas. Each clip is added once
per take, in first mention order. The eight Travel clips loop. All others play once. Travel is in place.

For a single set, add `@` and one digit from 1 through 8 directly after a clip name to
choose its take. For example, `All, Idle@5, Walk@3, Jump@7, Punch@4, Kick@7` gives 24
clips. The rest use the card's take. An explicit choice applies even if a pack or an earlier
name already included that clip. It never changes the clip's name or position in the list.
`Walk@3, Walk, walk@3` gives one clip called `Walk` with `extras.take` of 3.
The report lists the default take and the individual choices in clip order.

A choice on a pack, malformed choice, two different choices for one clip, or any
individual choice together with `take` of 0 is an `invalid-setting` error.
Check as soon as the needed settings are known, including when a wire supplies them.

Fit the arm swing and hand positions to the character's surface. Use joint rotations
to reduce crossings with the head, collar, torso, legs, floor and opposite forearm without
stretching the bones. Ease fast turns on broad shoulders before applying the contact
corrections. On broad figures with gloves reaching below the knees, also keep hands
clear of boot tops during deep bends. Sample the undersides of long boots more densely and allow extra clearance
between them. Smooth the changes over time, including the loop boundary. The report
says whether there was enough surface on both arms and the body to fit them.
When the boots are close, use each rotated shoe's heel, toe and inside edge to
separate the ankles before solving the knees. Ease the correction in and out as
the shoes pass. This reduces intersections but cannot guarantee clearance on every mesh.
The six travelling loops estimate displacement from the supporting shoe. Walk, Sneak,
Backpedal, Sidestep and Limp add clearance as the opposite foot swings. Run keeps the
flight and swing heights of the generated performance. Game chooses when and where the
actor moves. See the clip's `extras.travel` for its estimated displacement over one cycle in
model units, rounded to eight significant digits where available. A Game with a large library can
choose a few moves for the scene. Numbered takes can share a line in the prompt. Each still
has its own timing and stride in the model.

For a Moveset character, Game shows how to pass a previous pose and a blend fraction.
When blending two Moveset clips on a Skeleton rig, keep the character above its local
floor and give the forearms space to move past the body. A blend of zero or one plays
the corresponding endpoint unchanged. This only affects the player's intermediate
poses. It does not edit animation tracks or change blends with other kinds of clips.

Render 3D and Slice 3D treat Moveset clips like Animated clips. A looping movie omits the
repeated last pose. A one-shot reaches the final pose and holds it. In Slice 3D, two or more
frames of a one-shot include both endpoints and the layout specifies `loop: false`.

### The chat requests of Game, Draw 2D, Build 3D, Animated, Skeleton and Moveset

Circuit and Case use the same form: one request for the list, one design, then for each round at most one repair and one request to the small model, and at most 4 comparisons in all. The list and the comparison go to the model of the step with its effort, as a `system` and a `user` message. Their answer is the JSON object between the first `{` and the last `}`.

The prompts, the checks and the repairs are the same code in every executor. nanoodle-js runs it directly. The others run it in a page of their own, `src/page-assets/makers`, which asks the executor for files, plays and chat answers. The README there has the protocol, and what the executor refuses.

| Request | Model | Messages |
| --- | --- | --- |
| Build | the step's | `system`, then `user` with the brief. With pictures, `content` is a list: the text, then the pictures |
| Repair, improvement or change | the step's | the same form, with the file, the report and a picture of the last play |
| Animated, including a correction | the step's | an edit of `motion.json`, the list of controls, the direction and optional pictures |
| Skeleton | the step's | one edit of `motion.json` with measurements and optional views |
| Local Skeleton | bundled | one local Patchling edit, no provider call |
| Moveset | none | no chat requests |
| The parts of a diff that did not fit | `tencent/hy4-flash` | one `user` message with the file and those parts |

- The requests of the step's model have the body of an `llm` step with the same fields: `temperature` 0.8 unless set, and `max_tokens` only when set. `reasoning_effort` is the setting. Where that is empty or `default`, it is as described above for each step.
- The small model always gets `temperature` 0 and `reasoning_effort` `none`, is never streamed, and gets none of the step's settings. When it fails, the step goes on.
- Requests go out one after another. Skeleton makes exactly one fit request. Moveset does not call a model. Animated makes one initial request and at most one more to the same model per repair. For Game, Draw 2D and Build 3D there is one build and, for each round, at most one repair and one request to the small model. A step that changes a finished file has no build.
- An executor may ask the step's model for a streamed answer, with `"stream": true` and `"stream_options": { "include_usage": true }`. The answer then comes as server-sent events, or as plain JSON from a provider that does not stream. Its price is in one of the last pieces. An answer that breaks off is `network`, and an error in the middle is that error. A price that came before it counts. Requests that are paid one by one (x402) are not streamed.
- Pictures are named `image`, `image2`… in the order of the port numbers, without gaps, whatever the numbers are. 3D models are `model`, `model2`… and videos `video`, `video2`… in the same way, and the sound is `audio`. In a game or drawing that is changed, a new file takes the next name that is free. Only `audio` replaces the old one.
- Each wired picture is prepared by itself, [as if it were the only one](#size). Game and Draw 2D keep the original browser-readable picture when it fits in the page, even if the model gets a smaller view.
- Draw 2D, Build 3D and Animated use the same picture descriptions and preview fallback as Game. Each distinct attachment appears once per request. Text-only calls get measurements. For a visual comparison or a new edit, include the references as needed. Once a result is visible, a mechanical repair uses its preview and the descriptions. A correction of a valid motion plan can use the plan, controls and failed check alone. Keep the visual target when a draft or plan is missing.
- Inline base64 media in `art.js` get the same reversible references as in Game. Keep the rest of the program editable. Failure to restore a reference rejects that edit.
- Before the first request, all of these are checked: the files can be read and are what they should be, they are not too large, Chromium starts with its sandbox, the videos can be read, and the 3D models can be shown. What fails there costs nothing in this step.
- When Chromium itself ends while the step runs, no repair is asked for any more, because none could be checked. What is there so far is the result. A change that is not made yet fails.
- What a failed repair said, or that Chromium ended, is in `report`, on the last line, after `stopped early: `. A change that fails has no finished file of its own, so the step fails with the error of that request.

### Motion director

`motiondirector` sends one chat request, with `temperature` 0, for a change to a motion plan. The director's `target` selects the plan for `animate2d`, `particlemorph` or `inktransition`. Only a missing target defaults to `animate2d`. An explicit blank, `null` or any other [invalid target](SPEC-motion-diff.md#before-the-request) stops the whole run before any paid request. Patchling applies the returned diff locally. The `text` output is the complete new plan for the selected step. An unusable answer fails the step with `empty-result` and its price. There is no paid repair. See [plan formats and diff rules](SPEC-motion-diff.md) and [matching a director with its destination](#particle-morph-and-ink-transition).

### Decide

| `mode` | Needs | Result on `text` |
| --- | --- | --- |
| `pick` (default) | two or more pictures | `image 2`, for example. That picture is on the port `image`. In the other modes the port has the first picture that was wired in. |
| `choose` | two or more lines in `options`, 255 at most (`invalid-setting`) | the chosen label |
| `score` | two to ten lines in `levels`, worst first. More are `invalid-setting` | a number from 1, with up to two decimals |
| `yesno` | text, a picture or a question | `yes` or `no` |

- An answer that is not an object, or lacks what the mode reads, is `empty-result`. It was paid for.
- `pick` asks twice, the second time in reverse order, and averages the answers. That is two prices.
- A wire from `images` can bring enough pictures for a `pick`, or for a `composite`, by itself. How many is known when they arrive. The run is refused before it starts only when there is sure to be a single one: the wire comes from an `image` step whose model is in the catalog without a `fixed_image_count` above 1, and `variations` or `max_output_images` is 1 or not given.
- Pictures are made smaller to fit the model's limits, as JPEG on white. Colours count by their opacity, as in [the rule for drawing](#how-pictures-are-drawn), so a cut-out gets no dark line.
- The limits are `decision_input` of the model's row in the [catalog](#catalogs), under `decision` or else under `chat`. The first row with `decision_input` counts.
- The id of a retired model is replaced by its [successor](SPEC-format.md#older-files) before anything else is looked up: on load, and again when it comes from a wire or a setting. Reports and requests name the successor.
- The port `decision` has the details as compact JSON: `mode`, `model`, `cost`, `rows`, and, depending on the mode, `yes`, `pick`, `score`, `levels` and `confidence`. `branch` is there only when the step branches. So is `bare: true`, after `branch`, when there was no text to pass on.

### Pictures

- `image` sends model, prompt, size and the number of pictures. `edit` and `inpaint` send the same and their pictures. The number has [rules of its own](#picture-sets).
- `edit` sends its pictures in port order. The order can carry meaning. These models need both of the first two pictures: `flux-pro/v1/vto`, `google/virtual-try-on` and `bria/virtual-try-on` a person and a garment, `bria/product-holding` a person and a product. When one is missing, the step is refused before it is paid for (`missing-input`). Each input of these models, also a later one, takes one picture, so of a [list](#media-on-a-wire) it is the first.
- `inpaint` [draws](#how-pictures-are-drawn) the mask on black at the size of the picture. White is repainted. A mask that is a [cutout](#cutouts-as-a-mask) becomes white first. For three models it goes out [in another way](#a-mask-with-a-name-of-its-own).
- All three send the [settings that the model takes](#settings-that-only-some-models-take).
- `matchSource: true` in `edit` and `inpaint` asks for [the shape of the first picture](#the-shape-of-the-source-picture).
- A model with `prompt_length.status` `not_applicable` in the catalog works from the picture alone, such as one that removes the background. `edit` and `inpaint` need no instruction for it, and send none, also when the step holds one. When the row has no status, or there is no row, that holds for these ids: `bria/upscale-exact`, `bria/rmbg-3`, `google/virtual-try-on`, `recraft-ai/recraft-creative-upscale`, `recraft-ai/recraft-crisp-upscale`, `topaz/restore/image`, `topaz-transparent-upscale`, `topaz-denoise-max`, `topaz-super-focus`, `birefnet/v2`, `marigold-v2`, `Cropper`, `ideogram-v3-remove-text`, `vosr2/image`, `seedvr2-image`, `clarity-ai-crystal-upscaler`, `clarity-ai-pro-upscaler`, `clarity-ai-flux-upscaler`, `clarity-ai-creative-upscaler`, `flux-pro/v1/erase`, `bria/fibo-edit-1.5/eraser`, `Upscaler`, `ghiblify` and `background-remover`.
- Some `edit` models read an instruction at most as a hint. A blank one is then no reason to stop, and the request has no `prompt`. One that is typed is sent. These are `bria/remove-background-guided`, `bria/fibo-edit-1.5/expand`, `bytedance/seedream-v5.5/layer-decomposition`, `bytedance/seedream/v5/flash/layerize`, `kandinsky/image-sr-2.0`, `depth-pro-2/image`, every id with `upscal` in any letter case, and `ideogram/vector` when `modelOpts` has `vector_operation` set to `convert`. Any other model without an instruction is refused with `missing-input`.
- `modelOpts` adds the model's own keys. It cannot replace the model, prompt, size, count, picture or mask.

### A mask with a name of its own

These models read the mask of an `inpaint` step only as `mask_url`, so it goes out there and not as `maskDataUrl`. It is the same picture as a data URL.

| Model | Its mask | Also goes out | Left out |
| --- | --- | --- | --- |
| `ideogram/v4.5/edit` | black marks what to change | — | `aspect_ratio` |
| `ideogram/v4.6` | black marks what to change | — | `aspect_ratio`, `background` |
| `bria/fibo-2` | white, as for all others | `fibo2_mode: "edit"`, `fibo2_masked_edit: true` | `aspect_ratio`, `fibo2_mode` of the step |

- Where black marks the change, the mask is turned round after it was drawn at the size of the picture: every colour value `v` becomes `255 − v`, and the picture stays opaque.
- The result has the size of the picture that goes in. So `size` is always `auto`, and the only choice of a text wired into it. There is no `aspect` to choose. `matchSource` changes nothing.
- A saved size, shape or setting that is not used gives the warning `setting-dropped`, as [everywhere](#settings-that-only-some-models-take), one for each. The shape is named `aspect_ratio`, also when it is the `aspect` of the step. A `fibo2_mode` that is `edit` already gives none. A text wire into `modelOpts.background` or `modelOpts.fibo2_mode` is left out as for a model that lacks the setting.
- The id alone decides, also without a catalog and when a wire names the model. `image` and `edit` with these models send what they always do.

### How many pictures an edit takes

A model in the catalog takes `supported_parameters.max_input_images` pictures, or one when the row gives no number above 0. An `edit` with more picture wires is refused with `unsupported-model-input`. The message names the first one over the limit: `nanoodle’s picture limit for {model} is {number}. Remove the wire to “image 3” or pick another model.` The wires count, in the order of their ports, and a gap between the ports does not. When one wire brings a list, the pictures over the limit are left out with the warning `input-dropped`. A model without a row gets all of them.

`{model}` is the `name` of the row in all these messages, or its `id`.

### What a model needs

Some models cannot run without an input that the step has no port for. A run with one would be refused by the provider, or paid for something else, so it is refused before it starts, with `unsupported-model-input`. The catalog has no field for this. The rules read the row, without regard to letter case. A model without a row is not judged. In the tables, *inputs* are the words before `->` in `architecture.modality`, split at `+`, or `input_modalities` when there is no `modality`. *Lists* means that `supported_parameters.parameters` has the key.

| A picture model needs | When |
| --- | --- |
| a brushed area | its id has `inpaint` or `/erase` |
| a picture | not the above, and one of these: its id has `upscal`, `image-to-image` or `img2img`. It is `hidream-e1-1`, `wan-2.6-image-edit` or `vidu-q2-reference`. Or it has `capabilities.image_to_image`, a tag `image-edit` or `image-to-image` or an id with `/edit` or `-edit` as a whole word, and no tag that starts with `text-to-` or is `image-generation` |

`image` has a port for neither, `edit` has none for a brushed area.

| A video model needs | When |
| --- | --- |
| a sound | it has the tag `audio-driven`. Or its inputs have no `text`, it is no reference model, its description does not say `optional audio`, and its inputs have `audio`, or are a single one and it has the tag `avatar` or `talking-avatar` |
| a clip | it lists `videoUrl` as `required`. Or the options of `task` are only `edit` and `extend`. Or its inputs have `video`, it is no reference model, and they do not have both `text` and `image` |
| a picture | its `capabilities` have `image_to_video` and say `false` for `text_to_video`, it is no reference model, and its inputs have neither `video` nor `text` |
| a reference picture | its inputs have no `image`, no key that it lists has `image` or `photo` in its name, and in its description the word `using` or `with` comes before `reference photo`, `reference image` or `reference picture` with no `.` or `;` between them, but `optional` does not come before a word that starts with `image` with no `.` between them |

A reference model has `reference-to-video` in its id, or lists `reference_images`, `reference_audios`, `reference_audio` or `reference_audio_urls`.

`tvideo` lacks the main inputs for a sound, a clip and a picture, checked in that order. `ivideo` lacks the first two and `lipsync` lacks the clip. A model that needs a sound on `vedit` must also need the clip. No step has a port for a reference picture of the kind in the last row. A reference clip cannot stand in for a required source clip.

The message is `This model needs {a picture, a brushed area, a sound or a video}. Use it on the {title} step.` The step is Inpaint for a brushed area and Edit for a picture model that needs a picture. For a video model it is the first of these that offers the model and has the port: `tvideo` (`text_to_video`, and not a clip without a picture among the inputs), `ivideo` (`image_to_video`), `vedit` (`video_to_video`), and `lipsync` by the list below. These names are flags in `capabilities`. Without one it ends in `, which this step can’t take. Pick another model.` For a reference picture it is `This model needs a reference picture, which nanoodle can’t send yet. Pick another model.`

**Models that take only text.** A row with `text` as its sole input, `text_to_video` true and `image_to_video` false rules out `ivideo`. It also rules out `vedit` when `video_to_video` is explicitly false, and `lipsync` when `audio_input` is explicitly false. The message is `This model takes text only. Use it on the Text→Video step.`

Apply that rule only when the row is unambiguous. A further listed input, `i2v` true, a picture or reference in the model name, tags, parameters, aliases or job choices, or pricing for references keeps the model eligible for the ordinary checks. For `vedit` also look for a video input or an edit, extension or motion control job, including `supported_tasks`. For `lipsync` look for a voice or sound input or an avatar or lip sync job.

All four video steps refuse an incompatible pairing with `unsupported-model-input` even when a wire still has to supply `modelOpts`. The estimate leaves it unpriced. A wire into a compatible port can still supply a missing value later.

`lipsync` offers a model when its inputs have no `video` and the first of these that applies says so:

1. The model lists `left_audio` or `right_audio`, and neither `people` nor `generation_mode` has the option `single`: when it lists both and has the flags `audio_input` and `image_to_video`.
2. It lists `reference_audios`, `reference_audio` or `reference_audio_urls`: no.
3. It has the flag `audio_input` or needs a sound: when it has the flag `image_to_video`, or its only input is `audio` and it has a tag `avatar`, `lip-sync` or `talking-avatar` or `avatar` in its `category`.
4. It has the flag `audio_input`, its only input is `audio`, and it lists `audio_url`, `audioUrl` or `audioDataUrl`: yes.

### Inputs that take only a link

The provider opens some files itself, so these inputs take a public link and no file. A link to [the user's own computer or network](#links-to-this-computer-or-its-network) that is saved in an input step counts as a file here, because the step at the provider would get the file behind it:

| Input | When | Refused with |
| --- | --- | --- |
| `audio`, `video` or `url` of `cleanvoice` | always | `invalid-input` |
| `audio` of `remix` | the row lists `audio_url`, or the model is `minimax/music-cover` in any letter case. Not when `extraJson` has an `audio_url` | `unsupported-model-input`, `This model needs a hosted track. Wire one from a Music step, or pick another model.` |
| `audio` of `splitsong` | always | `invalid-input`, `Split song needs a public link to the song. A file from your device has none, and neither has a sound that was cut or mixed here. Paste a link into the Audio input, or connect a Music step.` |
| `video` of `videosound` | always | `invalid-input`, `Sound for video needs a public link to the video. A file from your device has none, and neither has a video that was cut or joined here. Paste a link into the Video input, or connect a step that makes a video.` |
| `background` of `vedit` | always, and only an `https` link | `invalid-input`, `Use the sample background or connect an image with a public HTTPS URL.` |
| a clip or a sound of a video step | the `label` or the text of its key has the word `https` or `public`, and does not mention a data URL | `invalid-input`, `“{port}” only takes a file with a public web link. Connect one made by another step, or pick another model.` |
| `model` of `model3d` | the same goes for the text of `model_url` in the row, as for the Tripo models | `invalid-input`, `“model” only takes a file with a public web link. Connect one made by another step, or pick another model.` |
| `audio` of `tts` | [some models](#a-voice-sample) | `unsupported-model-input` |
| `image` or `video` of `music` | [always, and only an `https` link](#a-picture-or-a-video-for-music) | `invalid-input` |

Which wires are sure to bring a file is known before the run. Such a run is refused before it starts:

- An `upload`, `aupload`, `vupload` or `mupload` that holds a file, a texture recipe or a link to the user's own network. One that holds another link in the place of the file, or no file and a [`url`](SPEC-format.md#public-links), brings a link. A [known](#checks-before-a-run) text on a wire into the step counts like a saved value.
- These steps always make a file: `trim`, `extractaudio`, `mixaudio`, `soundtrack`, `combine`, `transitionvideo`, `overlayvideo`, `vlettering`, `particles`, `animate2d`, `transitionimage`, `vframes`, `resize`, `mask`, `composite`, `lettering`, `qr`, `draw2d`, `build3d`, `trainnet`, `circuit`, `case`, `animated`, `facerig`, `lipsync3d`, `game`, `render3d`, `slice-3d`, `sprite-stack-render`, `depthshift` and `videosound`.
- `trimvideo` hands on a link as it came when nothing has to be cut. It is sure to make a file when its `start` is known and 0.01 or more, or when its own clip is sure to be a file. The `start` is known when it is saved and no wire decides it, or when a [known](#checks-before-a-run) text does. An optional `text` that is blank decides nothing.
- The port `image` of `decide` hands on one of its pictures: in the mode `pick` any of them, in the other modes the first by number that arrives. A picture is sure to arrive when its step is sure to run and to stop the run when it fails, unless the step can finish without it: `endpoint`, `vframes`, `render3d`, `game`, the pictures beside the model of `model3d`, and the `layers` of `edit` and `inpaint`. So the port is sure to bring a file when all pictures up to the first sure one are files. For a `pick`, and while a wire still has to say the mode, all have to be.
- `tts` makes a file when its text is [known](#checks-before-a-run) before the run and goes out [in more than one part](#a-long-text-to-speak), because the sounds are joined here.

When several wires reach the port, or several pictures a `decide`, the one that serves best counts, in this order: not known, an `https` link, a picture of `image`, `edit` or `inpaint`, an `http` link, a file. The run starts unless even that one will not do. What a model makes can be a link or a file, so it is not known. A picture of `image`, `edit` or `inpaint` is different: these models send the picture itself. So `background` of `vedit` and `image` of `music`, which open nothing but an `https` link, refuse it like a file. It is not known when the id of the model that makes it starts with `recraft-ai/`, in any letter case, because some of these answer with a link, or while a wire still has to name that model. All of this is looked at once more when the step has its inputs, before its request.

### Picture sets

`image`, `edit` and `inpaint` can make several pictures with one request.

**How many.** `n` in the request, which the price is multiplied by, is the first of these that applies:

1. Without a row for the model in the catalog: `variations`, a whole number, at least 1. Missing or blank is 1.
2. The `fixed_image_count` of the row when it is above 1. Such a model makes that many whatever it is asked for.
3. 1 when `modelOpts.vector_operation` is `convert`.
4. `variations`, but at most the `max_output_images` of the row, and 1 when the row has none.

**Outputs.** `images` has all of them, in the order of the answer. `picture1` to `picture99` have one each: `picture3` the third, whatever is chosen. `image` has the chosen one, `sel`, counted from 0; without `sel`, or when there is none at that place, the first. A picture that [could not be collected](#results-that-are-lost) leaves the numbers of the others alone.

**Before the run** the number is known when the model has a row, unless one of these is true:

- A wire still has to bring `model`, `modelOpts`, `modelOpts.vector_operation` or `modelOpts.nano_banana_3_mode`, or `variations` without a `fixed_image_count` above 1. A text that is [known](#checks-before-a-run) by then counts as saved.
- The model takes a picture apart: its id has `layer` in it, in any case, or `modelOpts.nano_banana_3_mode` is `layer-decomposition`.
- One picture is asked for without a `fixed_image_count` above 1, and the id has `sequential` in it, in any case.

A step that is sure to run and has a wire from a higher number is then refused with `missing-input`, before anything is paid: `There will be no picture 3: Cats is set to make 2. Change that or remove the wire.` The wire is never left out, not even into an optional input. A wire into `runIf` is refused like this too, whether its step is sure to run or not: it would never open.

**After the run** a step that waits for a picture that was not made fails with `missing-input` and sends nothing: `There is no picture 3: Cats made 2. Wire another picture or remove the wire.` That holds also when another wire fills the same input, but not for `runIf`, which [stays closed](#run-only-if) then. For a picture that was made and lost the code is `download`.

**Without a row** a run asks NanoGPT for the list of image models before its first other request, [as it does for a setting](#when-a-run-asks-for-a-list), when `variations` is above 1 or `picture2` or a later one is wired. When the list does not come or does not have the model, the run goes on by rule 1.

### Settings that the catalog leaves out

Many picture models take settings that their rows do not declare. They are in `image-settings.json`, beside the drawing pages in the folder `page-assets` or `page_assets` of the package, as the website had them on the day in `asOf`. A run sends `modelOpts` as it always did, whatever this table says, and a default out of it is never sent. It counts for [wires](#text-wires-into-settings), for [a wired model](#settings-when-a-wire-names-the-model), for [the largest picture](#pictures-as-the-model-takes-them), for [pictures that are known before the run](#pictures-that-are-known-before-the-run) and for the price that an estimate gives.

**Which settings a model has.** Those that its row [declares](#settings-when-a-wire-names-the-model), and those of the table under the names that `supported_parameters` does not have as `true`, a list or an object. A plain number there, such as `max_images: 1`, is a limit and declares nothing, and neither does `false` or `null`.

**How the table is written.** Under `settings`, each key is a row of settings with `;` between them, and its value the ids of the models that have them, with spaces between them. No model is in two rows. One setting is `name=choices`, and may have more around that, in this order:

| Part | Means |
| --- | --- |
| `+` or `-` in front | It counts only for `edit` and `inpaint`, or only for `image`. A wire into it from another step does nothing. A saved one is still sent. |
| `a\|*b\|c` | A list of texts. The default is the one with the `*`, else the first. An empty one, as in `\|a\|b`, leaves it to the model: the setting has no default. |
| `#2\|4` | The same, but a choice goes out as a number |
| `on`, `off` | A switch, and its default |
| `1..50/0.5@28` | A number from 1 to 50 in steps of 0.5, with the default 28. Without a step it is 1. With a whole step the setting takes whole numbers only, else any number. A default can be missing. |
| `text` | Any text |
| `?other=a\|b` | It counts only while the setting `other` has one of these values, by its default when it is not set. `size` is the size of the step. There can be several. |
| `$…` | What it does to the listed price, for values with a `,` between them: `v*2` multiplies it by 2 when the value is `v`, `v+0.04` adds $0.04, and a `~` after that says that it can be more still. With nothing after the `$`, any value above the default costs more, and nobody says how much: one that comes later in the list, a larger number, or on instead of off. |

In messages a setting has its name under `names`. Without one it is the key with a space before each capital letter that follows a small one, spaces for `_`, and a capital letter in front.

### Video and 3D

- All of them but `model3d` send the [settings that the model takes](#settings-that-only-some-models-take).
- `ivideo` sends `image` as the first picture.
- `vedit` sends the clip. `background` must be a public `https` link, with MP4 output: any other `output_format` in `modelOpts` is `invalid-setting`.
- `lipsync` sends the sound and a portrait. A model without `capabilities.image_to_video` in its row needs no portrait. One that is wired is left out, with the warning `input-dropped`. It sends no LoRA, so LoRA fields that are left over from another type are neither sent nor checked. A model that also makes plain clips is asked for [a portrait that talks](#a-portrait-that-talks).
- The other ports of these four steps come and go with the model. [More below](#the-extra-inputs-of-a-video-step).
- An answer to `lipsync` that asks for a left and a right track ends the step with `unsupported-model-input`. The message names the port `audio2`.
- `model3d` sends pictures, a prompt or a mesh, depending on the model. [More below](#what-a-3d-model-is-given). Without a model it uses `tripo3d/v2.5`, which takes a picture only.
- What a 3D model takes is in its catalog row: `3d` among the input kinds is a mesh. Without a row, or with one that names no input kinds, this is known: `hyper3d/rigging` takes a mesh or a picture, `hyper3d/lowpoly` all three, `tripo3d/segment` a mesh, `tripo3d/v2.5` a picture, and `wavespeed-ai/hunyuan-3d-v3.1-rapid` a prompt or a picture. Any other model may get a prompt, a picture and a wired mesh.
- A wired mesh goes out as `model_url`. For a model whose id starts with `meshy/`, a data URL says `application/octet-stream` in place of its type and parameters: Meshy refuses every other one. A model that takes a mesh needs it, or the step ends with `missing-input`. Only `hyper3d/lowpoly` also builds from a prompt or a picture: it needs a mesh only when `modelOpts` has `input_mode` set to `mesh`. A wired mesh sets its `input_mode` to `mesh`, whatever is saved. A model that is known to take none refuses it with `unsupported-model-input`: `Choose a model that accepts a 3D file.`
- The port `model` of a `model3d` also takes the name of a model from a text. A text that is a full `https` link, without its outer spaces and with none inside, is a mesh and no name.
- Meshy N1 paints from a picture. When the row lists `texture_model` and `modelOpts` has it set to `meshy-n1`, the step needs a picture or a `reference`, unless `should_texture` is `false`. Without one it is refused with `missing-input`.

### The extra inputs of a video step

These ports take what only some models know: an end frame, pictures in the middle or at set times, the look for a layout, references, a sound, a second voice, named people, a list of shots, background music. The catalog entry of the model decides which of them count and under what name they go out. Below, *entry* is that catalog row, *lists* means that `supported_parameters.parameters` has the key, and *text* is the `description` of a key. Searches in a text ignore letter case. A wire into a port that the model does not take is [refused](#what-a-video-step-refuses). The run would be paid for without it.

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
| `keyframe`, `keyframe2…` | `vedit` | `keyframes`, a list of `{"time": seconds, "image_url": picture}`. [More below](#pictures-at-set-times) |
| `middle1…` | `ivideo` | `keyframes`, a list of pictures |
| `look` | `vedit` | `reference_image_url` |
| `background_music` | `tvideo`, `vedit` | The same name |
| `multi_prompt`, `keyframes` | `tvideo`, `ivideo` | The same name, as JSON text. [More below](#a-list-of-shots) |
| `element_list` | `ivideo` | The same name, as JSON text |

Lists are in port order. Only keyframes are in the order of their times.

**A wire and a saved value.** When `modelOpts` has a value under the name in the table, the wire replaces it. The same holds for what every video step sends by itself: `imageDataUrl`, the clip and the sound. A link and a file are two names for one thing there: a wired sound replaces a saved `audioUrl` and a saved `audioDataUrl`, and a wired clip a saved `videoUrl` and a saved `videoDataUrl`. A saved value goes out when nothing is wired. Other names never replace each other.

**When a model takes them**

- *References.* The step needs one of these: the entry lists one of the ten names above, its `pricing` has `included_reference_images`, `extra_reference_image`, or `reference_to_video` under `per_second_by_mode` or `per_second_by_mode_and_resolution`, or a value of its setting `mode` starts with the word `reference` and it lists no address of a picture, clip or sound (`image_url`, `videoUrl`, `audio_data_url` and the like). Pictures without a listed name need the price or the mode. Clips and sounds need a listed name.
- *References on `ivideo`.* Also needed: the entry lists a name for references and says no `text_to_video` in its `capabilities` (an entry that takes a clip but no picture counts as saying no), or the text of `imageUrl`, `image_url`, `start_image` or a list of references says what becomes of the start picture. It does when, in one sentence, a word with `first` or `start` in front comes before `reference`, `references`, `count` or `counts`, or a word with `includ` in front before one of those, or when it has `combined with reference`.
- *Reference clips on `vedit`.* Not when `videoUrl` and the list are two names of the same key, because the reference would replace the clip.
- *End frame on `ivideo`.* The entry lists a name for it, has `capabilities.start_end_frames`, or the model is one of `minimax-h3`, `minimax/h3-max`, `minimax/h3-max-turbo`, `alibaba/wan-3.0-prime`, `alibaba/wan-3.0/image-to-video`, `google/gemini-omni-flash/v1.1`, `google/gemini-omni-flash/v1.2`.
- *End frame on `vedit`.* The entry lists a name for it. When the model takes text and pictures, the text of that key must also have a word that starts with `extend`, and the job must be one with `extend` in its name.
- *Sound on `vedit`.* The entry lists a name for it, or it takes no pictures and is about lips: it takes sound and its own description does not mention `audio reference`, or its price `unit` has `input_audio`. Not beside sounds as references. The sound is required when its key says `required`, for [new lips](#new-lips-for-a-clip), or, without a listed name, when the model takes no text.
- *Second voice.* The entry lists `left_audio` and `right_audio`, and the settings do not ask for a `single` speaker in `people` or `generation_mode`. It is then required.
- *Lists as text.* The `type` of the key is `text` or `string`.
- *Keyframes on `vedit`.* The entry lists `keyframes` with the `type` `array`, and its text does not have the word `middle`. When the key says `required`, one is needed.
- *Pictures in the middle on `ivideo`.* The entry lists `keyframes` with the `type` `array`, and its text has the word `middle`.
- *Look.* The entry lists `reference_image_url` and the job is [`layout-to-render`](#the-video-of-a-layout). It is then required.
- *Background music.* The entry lists `background_music`.
- *Settings.* `showWhen` names other settings and the values they may have. Each must have one of them now: the value in `modelOpts`, else the one in `supported_parameters.defaults`, else the `default` of the key, else the first of its options, else `false` for a switch. A setting without any of these hides nothing. This holds for every port but those of people.
- *Character on `vedit`* (`image`). The inputs of the model have `image` and `video` and no `text`. It then cannot do without one. Exceptions: its id has `reference-to-video`, `modelOpts` has `swap_type` set to `object`, or `modelOpts` has a value for `image`, `images`, `imageUrl`, `image_url` or `imageDataUrl`. A wire that brings the character takes the place of all five, so none of them goes out beside it.
- *Background on `vedit`.* The entry lists `background_image`.
- *Jobs.* A text such as `reference mode`, `image or extend mode` or `reference/edit mode` limits an end frame, the pictures in the middle on `ivideo` or a list of references to these jobs. It is the first place where one or more of the words `text`, `image`, `reference`, `edit` and `extend`, joined by `/`, `or` or `and`, stand before `mode`. It fits a job whose name, without `video-` in front and `-to-video` behind, is in those words. Outside `vedit`, words with `reference` fit any job when the step takes references. Without a job, or with `auto`, everything fits.

**How many.** For a list, the first number found counts: `maxItems`, `max_items` or `max` of the key or of one that has it as an alias (`max` of a text counts characters and is not used), then a number from the text (`up to 3 images`, `2-4 reference photos`, `one, two or three clips`), for pictures with a listed name then `up to N images` or `up to N reference images` in the description of the model. Without any it is 3 for clips and sounds. For pictures it is 9 when the model id has `seedance` or `minimax-h3`, 6 for `gemini-omni-flash/v1.2`, 4 with `luma` or `ray`, else `included_reference_images`, else 4. Some places are taken:

- On `ivideo`, when the text says that images and start or end keyframes `share` the maximum: two when the model takes an end frame there, wired or not, else one.
- On `ivideo`, else one when the text of the list says that the first or start picture is included or counts.
- On `vedit`, one clip when the text of the list has `alongside source`.
- On `ivideo`, of the pictures in the middle, when their text has `share a N` with a number: one of these N for the first picture, and one more when the model takes an end frame.

For keyframes and pictures in the middle the number is found in the same way, and is 1 without any. Keyframes whose text has `layout to render` are for that job. In the others the model takes one.

More wires than that are [refused](#what-a-video-step-refuses). The wires count, in the order of their ports, and a gap between the ports does not. When one wire brings a list of pictures, those over the limit are left out with the warning `input-dropped`. The number in a text is the first match of this pattern. A sentence ends at a full stop.

```
(?:up to|[–-]|\bor)\s*(\d+|two|three|four|five|six|seven|eight|nine|ten)\s+(?:[\w/]+\s+){0,3}?(?:images?|photos?|videos?|clips?|files?|audios?|urls?)\b
```

**A switch that belongs to a sound.** When the text of a key for a sound has `Enable` in front of the name of another key that the entry lists, that one goes out as `true` with the wired sound, whatever is saved: `Enable generate_audio` sets `generate_audio`. This search does not ignore letter case.

**A switch with two names.** Models call the switch for their own sound `generate_audio` or `generateAudio`. When the entry lists one of the two, as a `switch` or a `boolean`, and `modelOpts` has the other, the value goes out under the listed name, and the estimate counts it the same way. A value that is saved under the listed name wins. When the entry lists both, they are two settings.

**A saved task.** `task` set to `edit` or `extend` belongs to `vedit`. The other steps leave it out and make a new clip, except for [MAGIXX](#magixx), which checks that the task agrees with the job.

**A mode of another step.** `generation_mode` or `mode` in `modelOpts` can be `talking-avatar`, `lipsync`, `edit`, `extend`, `video-edit`, `video-extend`, `motion-control`, `hdr` or `layout-to-render`. When the options of the key have that value and it is not possible on this step, the run is refused with `invalid-setting`: `This step can’t do “{label}”. Use the {title} step, or pick another mode or model.` `{label}` is the label of the option. `{title}` is Avatar / lipsync for `talking-avatar`, and Video edit for a model with `video` among its inputs when `vedit` can do it. Without such a step the message is `This step can’t do “{label}”. Pick another mode or model.` The model would make a plain clip instead. The table below says what is possible. Any other mode gives way, as follows.

**The job.** Some entries have a setting that picks the job. It is the first of `generation_mode` and `mode` with an option that ends in `-to-video` or is `reference`, `edit` or `extend`. On `lipsync` it is the first with the option `talking-avatar`, and that is its only job. An option is possible for a step like this:

| Option | Steps |
| --- | --- |
| `edit`, `video-edit`, `extend`, `video-extend`, `motion-control`, `hdr` | `vedit` |
| `text-to-video` | `tvideo` |
| `image-to-video` | `ivideo` |
| `image` | `tvideo`, `ivideo` |
| `reference`, `reference-to-video` | `tvideo` and `ivideo` when they take references. `vedit`, unless the entry lists `videoUrl` and, apart from it, a list of reference clips |
| `lipsync` | `vedit`, when the entry lists `video` and `audio` |
| `layout-to-render` | `vedit`, when the entry lists `reference_image_url` |
| `two`, `multi`, `talking-avatar` | none of the three |
| any other | all |

The job is the first of these that applies:

1. the one in `modelOpts`, when it is possible;
2. the default of the entry, when it is possible or when no job is;
3. with a `task` in `modelOpts`, the first possible one that ends in it (`extend` finds `video-extend`). For `generate` it is the first that does not end in `edit` or `extend`. When there is none, the default;
4. the first possible one.

Wired references then ask for the first possible job that starts with `reference`, unless the job starts with `auto` or `reference` already, or the step is `vedit`. A reference that the model does not take for that job either is not sent and asks for nothing. The job goes out under its key only when it differs from the one in `modelOpts`, or from the default when there is none there. It is decided first. The [settings](#settings-that-only-some-models-take) and the ports then go by it, in a run and in an estimate.

#### MAGIXX

For video jobs, `magixx` and the former ID `wavespeed-ai/magixx` select the same model. Apply this rule to the effective model after settings and wires. Keep the spelling in the saved graph. Send `"model": "magixx"` to `/api/generate-video` for either spelling. This applies only to these two exact video IDs. Other models, including `other/magixx`, and other model lists are unchanged.

For `tvideo`, `ivideo`, `vedit` and `lipsync`, use the step's selected model whenever that model or `modelOpts.model` is either MAGIXX ID. Compare only strings, trimming whitespace and preserving case. Apply this rule to the combined saved and wired options, including a JSON wire into `modelOpts`. Keep the other options subject to their usual checks. For example, selecting `pixverse-v7` with `--set` takes precedence over a saved `modelOpts.model` of `wavespeed-ai/magixx`. Other overrides and 3D jobs keep their usual behavior.

Use the `magixx` catalog entry for validation, prompt limits, request options and estimates. The estimate item names `magixx` for either spelling. When only the old entry exists, use it for either spelling. When both exist, the `magixx` entry wins in either order. If neither exists, follow [the rules for models without an entry](#models-without-an-entry). Once the model is known, check for its entry before paying a writer to fill `modelOpts`.

MAGIXX requires a prompt. The step supplies `model` and `prompt` even when `modelOpts` holds copies. A known MAGIXX job on `lipsync` gives `invalid-setting`. A missing prompt gives `missing-input`. Both checks run before paying a writer to fill `modelOpts`. A prompt wire can still supply the text. These rules take precedence over the general job selection above.

| Step | Job with `mode` omitted or `auto` | Other choices |
| --- | --- | --- |
| `tvideo` | A new clip from text. With references, send `reference-to-video` | `text-to-video` or `reference-to-video` |
| `ivideo` | A new clip from a first frame. With references, send `reference-to-video` | `image-to-video` or `reference-to-video` |
| `vedit` | Send `video-edit`, or `video-extend` with `task` set to `extend` | `video-edit` or `video-extend` |

An explicit `task` must agree with the mode. Use `generate` for a new clip, `edit` for an edit and `extend` for an extension. An incompatible choice gives `invalid-setting`. Both source jobs require the clip on `video` and omit aspect. An edit uses the source length and drops `duration` and `seconds`, including saved options. An extension takes the number of seconds to add. New and added lengths are whole seconds from 4 to 30, default 5.

**References.** A generation with references needs `reference-to-video`. An explicit reference job needs at least one picture, clip or sound. On `ivideo` the first frame counts as `@image_1` and travels only as the first frame. An end frame can accompany plain `image-to-video`. Combining it with references gives `unsupported-model-input`.

| Job | Pictures | Clips | Sounds |
| --- | --- | --- | --- |
| `reference-to-video` | 10 including the first frame | 3 | 3 |
| `video-edit` | 10 | 0 | 0 |
| `video-extend` | 10 | 0 | 3 |

For each permitted kind, the catalog's `max_items` supplies the limit, with the table values as defaults. Every picture in a wired list counts. Too many wired files or a reference kind the job cannot use gives `unsupported-model-input`. Pictures and clips can be uploaded files or public HTTPS links. Reference sounds require public HTTPS links. A local address, credentials in the URL or an unsuitable file gives `invalid-input`.

**Saved and wired values.** Read `imageUrl`, `lastImageUrl`, `videoUrl`, `reference_images`, `reference_videos` and `reference_audios` before their listed aliases. The first nonempty value wins. A wire replaces all spellings of its input. A wire of one reference kind replaces the entire saved list of that kind. A saved list can be an array or its JSON text. A malformed list, a blank entry or too many saved entries gives `invalid-setting`. A saved first frame, end frame or source clip left on a step that cannot send it gives `unsupported-model-input`.

The `seed` is an integer within the listed bounds, normally −1 through 2,147,483,647. Signed decimal integer text is sent as a number. The sound switch `generate_audio` also accepts `generateAudio`. It reads `true`, `yes`, `on` and `1` as true, and `false`, `no`, `off` and `0` as false, ignoring letter case. A bad seed or switch gives `invalid-setting`.

See [long prompts](#long-prompts) and [what these jobs cost](#magixx-prices).

#### PixVerse V7 provider

For `pixverse-v7`, read the [combined settings](#text-wires-into-settings) before checking the provider. An explicit `fal` accepts only `tvideo` and `ivideo`. Trim and lowercase `provider`, `task` and `mode`. The task may be absent or `generate`. The mode may be absent, `auto` or the one matching the input.

| Input on `fal` | Matching mode |
| --- | --- |
| Text alone | `text-to-video` |
| Text and one starting picture | `image-to-video` |

A starting picture on `ivideo` replaces every saved spelling of the first frame. On `tvideo` at most one of `imageUrl`, `image`, `image_url` and `imageDataUrl` can supply it. Ignore blank strings. A second picture, an end frame, any reference, another media input or an incompatible job gives `unsupported-model-input`.

The step supplies its own model and prompt, dropping copies from `modelOpts`. A missing prompt gives `missing-input`. Count the final prompt after trimming both ends. Up to 2,048 UTF-8 bytes fit. A longer prompt gives `unsupported-model-input` without cutting the text. Check known values before spending anything and a writer's answer before sending the video request. The automatic route keeps its own limits and [rates](#combining-input-and-output-lengths).

#### A portrait that talks

Some models make plain clips and can also make a portrait talk to a sound. `lipsync` always asks them for that: the option `talking-avatar` goes out under the first of `generation_mode` and `mode` that has it, whatever is saved. Without it the model would make a plain clip at full price. A saved mode that no such step does, such as `video-edit`, is not replaced but [refuses the run](#what-a-video-step-refuses). `talking-avatar` that is saved for another model, under a key that does not have it, is left out.

- The settings are those that `showWhen` allows with this mode. Of them `duration`, `seconds`, `aspect_ratio`, `orientation`, `resolution_ratio` and `size` are not used, and neither is a parameter of the type `switch` or `boolean` that has `audio` in its name or is `sound`, `generate_sound`, `with_sound` or `enable_sound`, in any letter case and also without the `_`: the portrait talks as long as the sound, in its own shape. Values that are saved for them, or that a wire brings, are left out.
- When the entry has rates for the job, `per_second_by_resolution` in `talking_avatar` or `talking_avatar_per_second_by_resolution`, only the sizes with a rate are offered. Another saved size gives way, [as always](#settings-that-only-some-models-take).

#### Fabric versions

For `veed-fabric-1.0` on `lipsync` with a nonempty `pricing.versions` table, use the exact string in `modelOpts.version`. Only an absent key uses `pricing.default_version`, the version parameter's default, then `1.0` in that order. An explicit blank, number or `null` is invalid. A version missing from the table or a resolution outside the selected version's rate table gives `invalid-setting`. Use the step's resolution first, then the one in `modelOpts`, then the version default. Without a versions table the ordinary settings apply.

| Version | Default | Allowed resolutions | Longest voice |
| --- | --- | --- | --- |
| `1.0` | 480p | 480p, 720p | 120 seconds |
| `2.0` | 720p | 720p, 1080p, 2K | 300 seconds |

A positive numeric `maximum_duration` in the chosen version sets the [audio limit](#a-sound-that-is-too-long-for-an-avatar). Check a recording the graph holds, including a data URL from a text input, as soon as that version is known. If a writer can still change the version, check the result before the video request. Going over the limit by more than 0.2 seconds gives `unsupported-model-input`. The [estimate](#pricing-a-voice-or-a-selected-length) uses the listed limit exactly.

#### New lips for a clip

`vedit` with the saved `generation_mode` or `mode` `lipsync` gives the people in the clip new lips for the sound at `audio`. Without a sound the run is refused. The settings are those that `showWhen` allows with this mode, and values that are saved for others are left out. A prompt is not needed.

**Names.** A talking portrait and new lips are jobs on one sound. When the entry lists `video` and another of its keys has `videoUrl` as an alias, the clip goes out as `video` instead of `videoUrl` or `videoDataUrl`. The same holds for `audio` and `audioUrl`. A value that is saved in `modelOpts` under one of the usual names goes out under the new one too, unless a wire brings the file. P-Video 2 Pro reads the usual names as references.

#### The video of a layout

`vedit` with the saved `mode` `layout-to-render` turns the clip of a 3D scene into a film with the look of the picture at `look`. It needs that picture and a prompt that is not blank. The settings are those that `showWhen` allows with this mode. Stills at set times go on its keyframe ports.

#### Pictures at set times

The time of a keyframe is the field `keyframeTime` for `keyframe` and `keyframeTime2` for `keyframe2`, in seconds from the start of the clip. A text counts by the number that it starts with, after any spaces, and `1e1` is 10. The first one is at 0 when it has no time, or one that is no number, not finite (`1e999`) or below 0. Any other then refuses the run, and so do two keyframes with the same time. The list goes out in the order of the times.

#### A list of shots

`multi_prompt` is a JSON list that a text brings. For most models it goes out beside the prompt. When the text of its key has `either prompt or`, in any letter case, it goes out in place of the prompt:

- The request has no `prompt`, and `tvideo` needs none.
- When every shot has a `duration`, a number or a text that starts with one, and `duration` has options in the entry, the length of the clip is their sum, rounded to 3 decimals. It is sent in place of the one that is saved. When the model has no such length, the run is refused: `The shots add up to {sum} s. This model makes clips of {lengths} s. Change their durations.` More than two lengths that go up by 1 are shown as `3–15`, others as `5, 10`.
- When a shot has no duration, or the sum is not above 0, the length of the step counts.

A wire that brings nothing changes nothing: the step needs its prompt.

#### What a video step refuses

All of these stop before the request, and before the run when the graph already holds what is needed to know.

A [text that a wire brings into an option](#text-wires-into-settings) of the model may still have to be written by an earlier step. The step is then judged with the saved options and with every choice that the option has, which is `yes` and `no` for a switch. With several such wires all combinations count. The run is refused, with the first problem found, only when every one of them has one. With more than 500 combinations it starts. The step is judged again by the texts that came, before its request.

| Case | Code |
| --- | --- |
| A wire into a port that the model does not take on this step with these options. The message is `nanoodle can’t send “{port}” to {model}. Remove that wire or pick another model.` | `unsupported-model-input` |
| More wires than the model takes. For pictures the message is the one of [`edit`](#how-many-pictures-an-edit-takes), for the others `{model} takes up to {number} of these. Remove the wire to “{port}” or pick another model.` | `unsupported-model-input` |
| A model that [needs an input](#what-a-model-needs) which the step has no port for | `unsupported-model-input` |
| A saved mode of another step | `invalid-setting` |
| No character on `vedit` for a model that needs one, no keyframe where one is required, or no look: `This model needs “{port}”. Connect it or pick another model.` | `missing-input` |
| A sound or a second voice is required, and neither wired nor saved in `modelOpts`. A saved sound is one under `audio`, `audioUrl`, `audio_url` or `audioDataUrl`. For the second voice both `left_audio` and `right_audio` must be saved. They then go out as saved, beside the sound of the port `audio`. The message calls the second voice the right voice. | `missing-input` |
| `layout-to-render` without a prompt. The message is `This mode needs a prompt. Describe the result you want.` | `missing-input` |
| A keyframe after the first without a time: `“{port}” has no time. Type the second of the clip it belongs to.` | `invalid-setting` |
| Two keyframes with the same time: `“{port}” and “{other}” have the same time. Give each its own.` | `invalid-setting` |
| Pictures in the middle together with a reference that the model takes: `This model doesn’t take “{port}” and “{other}” together. Remove one of them.` | `unsupported-model-input` |
| Shots that add up to a length which the model does not make | `invalid-input` |
| An end frame together with a reference that the model takes on this step, unless the text of `end_image` has `combined with reference` | `unsupported-model-input` |
| A file for a clip or a sound that [takes only a link](#inputs-that-take-only-a-link). For two voices the message says left voice or right voice. | `invalid-input` |
| A list that is not a JSON list with something in it. A code fence around it is removed first. It goes out as compact JSON: no spaces between the parts, letters of all alphabets as they are, and numbers as JavaScript writes them, so `2.0` becomes `2`. | `invalid-input` |
| The entry has `quote_token` as `required`, and `modelOpts` has none, or a blank one. The message is `This model needs a price quote, which nanoodle can’t ask for yet. Pick another model.` | `invalid-setting` |
| Clips and sounds that are together over the [limit of a request](#size). Only the files that this step would send count, with the clip of `vedit` among them. Pictures do not count, because they can be made smaller. | `body-too-large` |

In these messages `endframe` is called end frame, `ref1` ref 1, `refvideo1` ref video 1, `refaudio1` ref audio 1, `middle1` middle picture 1, `keyframe2` keyframe 2, `look` look picture, `background_music` background music, `image` character, `audio2` right voice, `multi_prompt` shots (JSON), `element_list` elements (JSON), `keyframes` keyframes (JSON), `presenter_image` presenter, `presenter_audio` presenter’s voice, `guest_image` guest, and `guest_audio` guest’s voice. The others have their own name.

#### Models without an entry

The following steps [ask for the list](#when-a-run-asks-for-a-list) and require an entry for their model.

- Any video step using [MAGIXX](#magixx).
- `lipsync` with one of the models in the list below.
- Any of the four with `talking-avatar` or `lipsync` saved as `generation_mode` or `mode`, or with the `mode` `layout-to-render`.

When the list does not come, the run is refused with `unsupported-model-input` and the message `The video model list is unavailable. Check your connection and try again once it loads.` When it comes without the model, the message is `The video model list has no “{model}”, so nothing says how to ask it for this. Pick another model.` A step with a wired list of shots asks for the list too, but then runs as below.

The models in the `lipsync` list are `bytedance/seedance-2.6`, `bytedance/seedance-2.6-flash`, `alibaba/happy-wan`, `alibaba/happy-wan/prime`, `pruna-ai/p-video-2-pro` and `pruna-ai/p-video-2-pro/text-to-video`.

Any other model that is not in the catalog gets every wire. The names are `last_image`, `reference_images`, `reference_videos`, `reference_audios`, `audioUrl` or `audioDataUrl`, `left_audio` and `right_audio`, `keyframes` for keyframes with their times and for pictures in the middle, and those of the ports themselves. A look has no usual name and is left out with the warning `input-dropped`. The limits are the ones above, 8 for pictures in the middle and none for keyframes. Files over them are left out with the warning `input-dropped`, one for each kind, because the real limit is not known. No job is added.

### What the inputs of a video step cost

This is for executors with a cost estimate. The cases are in `conformance/estimates/video.json`. *Rate* means the price of one second, taken for the resolution of the run. A `size` such as `720p_9:16` names that resolution when the row has no `resolution` of its own. The estimate prices the job and the references that the rules above send, so references over the limit of the model cost nothing. An optional input that is still empty counts as filled: the estimate is made before a run, and the run can fill it. A wire from [`images`](#media-on-a-wire) into an input that takes the whole list brings as many pictures as [its step will make](#picture-sets). When that is not known, the price is the dearer one of a single picture and of as many as the model takes. It is a guess when these two differ. That holds for `edit` and `model3d` too.

For a job priced by the clip on a wire, use the measured length when the graph holds the file. Otherwise use a positive numeric duration from its step. The estimate fetches nothing. An uncertain length gives a guess unless the job requires a known length. A missing required length or a [model the step cannot use](#what-a-model-needs) leaves it unpriced. A saved output duration cannot supply a missing source length.

#### Pricing a voice or a selected length

When an Avatar request sends a length beside the voice and either could set the price, compare the two charges. Vary only the output length. Keep any source and reference clip measurements unchanged. A portrait alone contributes no clip seconds. If the requested length costs more, use that charge as a guess. On PixVerse V7 `auto` at 720p, a five-second request with a six-second voice costs $0.48. With a three-second voice the estimate is $0.40 and marked as a guess.

The following jobs have their own rules. Check the unrounded length of the recording against the applicable limits. A recording held as a data URL in a known Text or Choice input can supply the duration too. A required length outside the pricing window leaves the job unpriced, even within the encoder allowance for sending a recording. The [checks before sending](#a-sound-that-is-too-long-for-an-avatar) use the actual catalog's upper limit. The lower bounds for VibeMV and Pruna apply to the estimate.

| Job | What determines the charge |
| --- | --- |
| [Fabric](#fabric-versions) | Bill each started second, at least 3, at the selected version's rate for the resolution sent. Require `USD/input_audio_second` and agreement between the default version and any repeated top-level rates. An uncertain voice length gives a guess |
| PixVerse VibeMV | Require a known 10–360 second track. Charge each started second at $0.06 for 720p or $0.09 for 1080p. These rates require the reviewed USD minimum of $0.60, required audio, the listed tier and matching rates wherever the row supplies them |
| LTX 2.5 Fast and Pro driven by audio | Use the 1080p rate and each started second of voice, regardless of the settings for generation from text or a picture. A fractional or uncertain length gives a guess |
| HeyGen Avatar 6 and Turbo | For a positive voice length up to 8 seconds, round up and apply the selected model's resolution rate. Always mark the estimate as a guess because the provider bills generated video seconds |
| `pruna-ai/p-video-2-pro/text-to-video`, `talking-avatar` | Use the selected speed or quality rate for the resolution and a voice from 1 through 180 seconds. Round up and mark a fractional length as a guess. The separate `lipsync` job needs a source clip on Video edit |
| MagiHuman | When the row bills selected output duration, multiply the fitted duration by the resolution rate. A voice supplied for lip sync leaves that duration alone |

A saved mode that requires a different step leaves Avatar unpriced. Where the job requires a voice length and none can be determined, a saved output length alone gives no price.

#### MAGIXX prices

A saved `modelOpts.model` ignored by the [MAGIXX rule](#magixx) adds no uncertainty to the selected model's price. Strict estimates still leave the video step unpriced when its free-form options are nonempty.

The [job and its active references](#magixx) decide the bill. Use the resolution sent, or the catalog default (720p). Each billed reference picture adds `reference_image_usd` ($0.015) and each reference sound adds `reference_audio_usd` (currently zero). The sound switch is free.

| Job | Billable seconds |
| --- | --- |
| Text or first frame | Requested output at `per_second_by_resolution`. The first and last frames are free |
| Reference | Output plus the combined time of the reference clips at the same rate. Count at least 2 seconds per clip, add them, round the sum up once and cap it at 30. Count the first frame of `ivideo` as one reference picture |
| Edit | Round the known source length up, keep it between 4 and 30 seconds and use `video_edit_per_second_by_resolution` |
| Extension | Added seconds plus `video_extend_read_surcharge_seconds` (3) at the ordinary rate. The source clip must be wired and its length is immaterial |

The reference calculation needs a known length for each clip unless the two-second minimum for each unknown clip already brings the rounded sum to 30. For example, a 27.1-second clip and one of unknown length count for 30 seconds. With a 27-second clip the same job is unpriced. An incompatible mode, a rejected reference combination or a missing applicable rate also leaves it unpriced.

#### LTX 2.5 video sizes

For `lightricks/ltx-2.5/upscale` use the selected mode's table. For `lightricks/ltx-2.5/shot-edit` use the shot edit table. Both bill the source length. Keep fractional seconds unless the job lists `minimum_billable_seconds`, in which case round up and apply that minimum. A clip beyond `maximum_seconds`, a missing job or a missing required tier gives no price.

| Job | Rate selection | Seconds in the listed terms |
| --- | --- | --- |
| Upscale | Output resolution sent | Keep fractions |
| Reframe | Output resolution sent | Keep fractions, up to 60 seconds |
| Compositing | Source short side through 720, 1080, 1440 or 2176 pixels. Pixel area limits the frame count only | Started seconds, up to 20 |
| HDR | Source width times height through 2,073,600, 3,686,400 or 8,294,400 pixels | Keep fractions |
| Alpha generation | Source short side through 1080, 1440 or 2160 pixels | Keep fractions |
| Shot edit | Source short side through 720 or 1080 pixels, with a long side up to 1920 | Started seconds |
| Layout to render | Rendered short side through 720, 1080 or 1920 pixels. The rendered size is unknown before the run | Started seconds |

Take the first band that includes the measured size. A known size beyond the last band has no price. Use the source step's width and height when available. For a direct MP4 upload use the display size from its single video track, discarding saved dimensions when the file is ambiguous. If the relevant size is unknown, use the highest rate in the job's complete table as a guess. Keyframes on Shot edit and the look and keyframes on Layout to render add no fee.

#### Measured sources on Video edit

Ignore spaces in the formulas below. Use the rate for the requested resolution in the job's own `per_second_by_resolution` table.

| Job on `vedit` | Catalog `billing` | Seconds to charge |
| --- | --- | --- |
| `reference-to-video` using `with_video_reference` | `output + max(ceil(2 * output / 3), ceil(sum(max(2, clip))))` | For a single wired source, add to the output the greatest of two seconds, the source rounded up and two thirds of the output rounded up. A clip over `max_reference_seconds` or another video input leaves the step unpriced |
| `video_extend` | `new + max(ceil(2 * new / 3), min(30, ceil(source)))` | New seconds plus the greater of two thirds of the new seconds rounded up and the source seconds rounded up and capped at 30 |
| `video_edit` or `motion_control` | `max(4, ceil(source))` | Source seconds rounded up, at least four. The output duration has no effect |

A saved mode takes precedence over `task` unless the mode is `auto`. With neither selected, use the edit price for a source clip.

The following `vedit` prices also require a source length. Use the resolution and new duration that the run sends after fitting them to the catalog. A required rate must be positive and listed for that exact tier. A missing rate, an unknown variant or a refused clip leaves the step unpriced.

| Catalog terms | Charge |
| --- | --- |
| Seedance 2.0 Turbo and Fast Turbo, with source, output and combined minimum rates | Round the source up to at least two seconds. Use the greater of the separate source and output charges and the minimum rate times the sum of both lengths |
| Seedance 2.0 Mini, where standard and turbo bill both clips | Add the output seconds to the rounded-up source seconds, at least two for standard and one for turbo. Multiply by the selected variant's rate, using the catalog variant default when omitted |
| `input plus output seconds` with a flat `video_edit_per_second_by_resolution` table | An edit or automatic edit bills measured input plus requested output at the edit rate. Keep fractional source seconds and mark the result as a guess because the catalog gives no rounding rule. No other job takes this rate |
| `seedance25-flash` | Require a whole-second source. Edit and motion bill its length once at their respective rates, from 4 to 30 seconds. Extension takes a 1 to 30 second source and bills the new segment plus the greatest of the source, two seconds and two thirds of the new segment rounded up |
| `USD/input_video_second` with a per-resolution rate | Round up and clamp to the billable interval. If the entry refuses longer clips, leave them unpriced. A `source` tier following the clip takes precedence over an old resolution setting |
| `USD/driving_video_second` | Round up to at least the billable minimum. A source longer than the maximum is refused |
| A named `video-edit` with `USD/rounded_source_second` | Round the source up, then clamp to the mode's minimum and maximum |
| A named `video-extend` with `USD/added_second` | Require at least the mode's minimum source length. Charge only the new whole seconds within its output interval |
| Aleph 2, `USD/source_video_second` | Require a single source of known length from 2 through 30 seconds. Keep fractions at `price_per_second`. Any listed five-second, minimum and maximum charges must agree |
| Grok Imagine Video Edit | Round up and keep within 1–8 seconds. Multiply `base_price_per_second` by the resolution multiplier |
| Pruna P-Video Edit | Round up to at least 1 second. Use the draft rate when `draft` is true and the full rate otherwise. Leave clips over 15 seconds unpriced |
| Music Remover and SeedVR2 | Round up and keep within 3–600 seconds. Use the flat rate for Music Remover and the requested resolution for SeedVR2 |
| Pruna P-Video Animate and PixVerse Mimic | Animate bills 1–20 seconds after rounding up. Mimic requires 1–30 seconds before rounding. Use the rate for the selected resolution |
| OpenJutsu | Round up and keep within 3–15 seconds, then add `per_image` for every picture sent. A wired `image` replaces all saved pictures. Use at most one saved list or single-picture key. Conflicting keys or a count above the selected swap limit leave the step unpriced |
| FLUX 3 Video Upscale | Round up to at least 1 second and leave clips over 20 seconds unpriced. `creativity` selects creative (1) or precise (0). Until the scaled size is known, use the highest of the 1080p, 2K and 4K rates for that mode as a guess |
| PixVerse Swap, `USD/video_clip` | Use the clip price through 5 seconds or the next tier through 10 seconds, at the requested resolution. Keep fractions when choosing the tier and respect the model's maximum |
| Pruna P-Video Upscale | Limit source seconds to `(frame limit − 2) / fps` before rounding up. Use the frame limit and rate at `target_resolution` when set, else the selected resolution. Only 60 fps takes the high frame rate multiplier |
| Recast, `max_source_output` | The longer of input and output is billed. Use the rounded-up source within the allowed range as a guess until that reaches the maximum. The reservation alone gives no price |
| Mirelo 1.6 and 2.0 | Multiply by the number of samples sent in `modelOpts`. Version 1.6 rounds the source up to a supported whole second. Version 2.0 uses the shorter of the requested sound and the source, preserving fractional source seconds |

**Topaz processing credits.** For Bit Depth and Colorize, round the source up to seconds, multiply by 30 frames per second, divide by the applicable frames per credit, then round up once for the job. Each credit costs $0.10. Require matching catalog terms, including the minimum. Other Topaz video processing jobs without a supported conversion remain unpriced.

| Job | Frames per credit | Maximum clip | Minimum |
| --- | --- | --- | --- |
| Bit Depth | 13.0208 at 720p or 1080p, 5.9589 at 2K or 4K | 300 s | $0.30 |
| Colorize | 518 at 1080p, 129 at 2K or 4K | 15 s | $0.10 |

**Language and framing jobs.** Apply the listed minimum charge. VEED Dubbing and Dubbing Pro bill started seconds. VEED Reframe rounds to the nearest second, then bills started minutes, at least one. AI Video Editor Translator and Captioner bill started minutes. Only Captioner trims to its time limit. The others leave an overlong clip unpriced.

VEED Subtitles rounds up to the next whole second, observes the billable minimum and rejects a length over the maximum. Multiply the base minute rate for a source above 1080p and for a preset whose catalog label says `dynamic`. Then add the translation rate for a nonblank `translation_language` and prorate the result by the billed seconds. Use the shorter side of the source or its resolution. A direct MP4 upload needs a single video track with a readable display size. An unknown size or missing preset label uses the higher applicable rate as a guess.

#### Combining input and output lengths

Use only the clips sent, in numeric port order up to the model's limit. A wired reference list replaces its saved value. Each timed port needs one source. A saved URL whose length the rule needs leaves the job unpriced. The rules below apply when the catalog gives these terms for the job.

| Job | Charge |
| --- | --- |
| Happy Wan | Bill source and reference seconds at the input rate. For an edit the output matches the source. For generation or extension use the requested output. Motion control takes only the driving clip at its own rate. Keep fractional input seconds and mark the price as a guess when their rounding is unspecified |
| Kling 4 | Use 3–30 output seconds. For an edit with `duration` set to `auto`, estimate the rounded-up source as output. Add the output to the greater of that output and the combined inputs rounded up once and capped at 30 seconds. Apply the counted-second rate. An extension bills only new seconds at the output rate |
| Kling O3 4K | Use the source-video rate for both jobs. `source_video_mode` selects the rounded-up source within 3–16 seconds for an edit or the requested output within 3–15 seconds for a reference |
| Kling O1 | An edit bills the greater of the requested length and the source rounded up and held to 3–10 seconds. A reference bills the output. In auto use the higher charge, marking a guess if the prices differ or only the requested minimum is known |
| Wan 3.0 Prime | Round the source, the sum of the references and the output up separately. Apply the reference rate to their sum only within both the reference and combined time limits |
| PixVerse V7, `auto` | Add the rounded-up sum of input clips to the requested seconds. Inputs over 30 seconds leave the job unpriced. Reference images and sounds add no fee |
| PixVerse V7, [`fal`](#pixverse-v7-provider) | Require the selected mode in `pricing.providers.fal.modes`. Multiply the 3–60 requested whole seconds by the exact resolution rate in `pricing.providers.fal.per_second`. At 720p, 5 seconds at $0.07104 cost $0.3552. A missing mode or tier leaves the job unpriced |

#### Other video prices

For `minimax/h3-max/extend-video` and its `h3-max-turbo` counterpart, an entry with only a minimum of $0.25 or $0.025 respectively can use an earlier quote as a guess. At 480p, 768p, 1080p and 2K the rates per new second are $0.05, $0.08, $0.16 and $0.32. Turbo charges half. The defaults are 5 seconds and 768p.

For the other rules below a source clip and each reference clip count as long as the new video, because their real length is seldom known before the run. Reference clips together count up to the seconds that the entry states: `max_reference_video_seconds`, `maximum_reference_video_seconds`, `max_reference_seconds` in `with_video_reference`, or `N s combined`, `N s total` or `capped at N` in its texts. A price that rests on such a length is a guess, and so is any price that a source clip changes, unless the entry says that only the new seconds are billed: `generated output seconds`, `only new seconds` or `rate x output seconds`.

A `vedit` step that sends no length makes a video as long as its source clip, which is the `duration` of the step before. That is certain behind an upload, a `render3d`, or a step that sends the length to a model that takes one. Otherwise it is a guess, and so is a length that is not among those the model lists. With a sound for the lips the longer one of the two counts, except for new lips, the sound in whole seconds, and it is a guess unless both are equal. A rate for a number of frames makes the price a guess too.

**Prices for one job.** These take the place of the prices of the entry. What they do not say is then not known.

| The job | Its prices | Its length |
| --- | --- | --- |
| A portrait that talks, with [rates of its own](#a-portrait-that-talks) | those rates, with the `default_resolution` of the entry | that of the sound: at least N seconds when the `billing` in `talking_avatar` has `max(N`, else `minimum_billable_duration`. At most `max_duration` in `talking_avatar`, else `maximum_billable_duration` |
| The same without such rates | all but `lipsync` | that of the sound, without a minimum or a maximum |
| New lips for a clip | `lipsync`, or the prices of the entry when it has none | the shorter of the clip, in whole seconds rounded up, and the sound, within the `minimum_billable_duration` and `maximum_billable_duration` of `lipsync`. A guess unless both are certain |
| `vedit` with an entry that has `modes` | the ones under the mode of the run: the saved one, else the default | that of the clip. `output_video_second` counts like `input_video_second` here |

For other `input_video_second` jobs with `per_second_by_output_short_side`, `per_second_by_input_short_side` or `per_second_by_input_pixel_count`, estimate the `up_to_1080` tier or `up_to_2073600` for pixels as a guess. A listed `minimum_billable_seconds` means every started second counts, at least that many. A clip over `maximum_seconds` has no price.

A [list of shots](#a-list-of-shots) that goes out in place of the prompt sets the length when its text is known. A list that is not known makes the price a guess.

For jobs without one of the source formulas above, the first of these that the entry has gives the price. Where the table names two keys, both spellings are in use, and a value can be a number, a table by resolution, or an object with `per_second_by_resolution`.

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
- two voices in a `lipsync` step. The longer one counts when they speak together, and both when they take turns, which `order` in `modelOpts` says with a value that starts with `left_` or `right_`. The catalog has this in words only.

An entry that fits nothing gets a guess from its numbers. Limits and counts, such as `maximum_seconds`, `supported_durations` and `outputs`, are no prices.

### Sound

- `music`, `remix` and `tts` send the settings that are filled in and [that the model takes](#settings-that-only-some-models-take). The default speed is omitted and `instrumental` goes out only when it is a yes. `extraJson` is added last and can replace any of them, `model` too. Keys that order several songs are removed, because the step keeps one.
- For a price by the second, when no length goes out and no other default is listed, use a positive `supported_parameters.duration.default` within the stated range. Skip this fallback if `duration_seconds.automatic_when_omitted` is true.
- `remix` sends its source track as `audio`, a link or the file itself. When the catalog entry lists `audio_url`, and for `minimax/music-cover`, [only a link will do](#inputs-that-take-only-a-link), and it goes out under that name. An `audio_url` in `extraJson` wins over the wire.
- Models with an id that ends in `/generate-song`, `/extend-song`, `yue2-3b/text-to-music` or `yue2-3b/music-to-music`, in any case, need lyrics, in a `music`, a `remix` and a `tts` step. When `extraJson` has the key `lyrics`, that value counts, else the field. A blank is refused with `missing-input` before anything is sent. Lyrics that arrive by wire are judged when they arrive, unless it is known that the wire brings nothing.
- `music` can work from [a picture or a video](#a-picture-or-a-video-for-music) beside the text.
- `tts` can copy the voice of a recording. [More below](#a-voice-sample). A long text is [spoken in parts](#a-long-text-to-speak).
- `cleanvoice` needs a public `http(s)` link. The provider cannot read an inline file. The link goes out as `audio`, with an empty `input` and `duration` 60. That number is not measured and changes no bill: the provider measures the file itself.
- `transcribe` sends a sound and gives its text. [More below](#a-sound-to-transcribe).
- `splitsong` takes a song apart, and `videosound` makes the sound of a video. [More below](#split-song-and-sound-for-video).

### A picture or a video for Music

`music` has the ports `image` and `video`. The file goes out as `image_url` or `video_url`, and only a model whose row lists that key as an object takes one. What the description of the model says does not count.

- Without a row the run [asks for the list](#when-a-run-asks-for-a-list) first, when a wire brings a file. When the model is not in it, the wire is refused with the message for unknown settings there.
- A file for a model that lists no such key is refused with `unsupported-model-input`: `nanoodle can’t send “image” to {model}. Remove that wire or pick another model.` `{model}` is the `name` of the row, else its `id`. When both ports have such a file, the picture is named.
- NanoGPT opens the file itself, so only an `https` link will do. It goes out as it came, and nothing here opens it. Anything else is refused with `invalid-input`. For a picture: `This model takes a picture by public link only. Paste a link into an Image input. A file from your device or a picture made here has none.` For a video: `This model takes a video by public link only. Paste a link into a Video input, or connect a step that makes a video. A file from your device has none.`
- [What is known before the run](#inputs-that-take-only-a-link) is refused there: a file, a link without `https`, the picture of an [`image`, `edit` or `inpaint` step](#inputs-that-take-only-a-link), and a text that is known and, without the blanks around it, no `https` link. The rest is looked at when it arrives, before the request.
- When the key is `required` in the row, and neither a wire nor `extraJson` brings it, the step is refused with `missing-input`: `This model needs “image”. Connect it or pick another model.`
- The wire wins over the same key in `extraJson`.
- A sound for a video has a shortest length of its own. With a `video_url`, from the wire or from `extraJson`, a `duration` below `video_min_duration` in the row goes out as that number, with one warning `setting-dropped`. A model that takes no video keeps what `extraJson` says.

**Its price** where the entry has a price for the length: a sound for a video is as long as `duration`, else `default_video_duration`, else `default_text_duration` of the row. It ends with the video, and at least `video_min_duration` is billed. While the length of the video is not known, as always when only `extraJson` names it, a price above that least one is a guess.

### A voice sample

A recording at the port `audio` of `tts` is the voice to copy. The first line that fits says how it goes out:

| Model | Key | As |
| --- | --- | --- |
| Its row lists `ref_audio` or `reference_audio`, with or without `_url` at the end, as an object | that name | a link when it ends in `_url`, else the file. The model has no other voice when the entry is `required`. |
| `voxtral-mini-tts-3-0` | `ref_audio` | the file |
| `f5-tts` | `ref_audio_url` | a link. It has no other voice. |
| Any other with a row | — | refused with `unsupported-model-input`: `{model} can’t use a voice sample. Pick another model.` |

- `{model}` is the `name` in the row, else the id. Without a row the run [asks for the list](#when-a-run-asks-for-a-list) first. When the model is not in it, a wired sample is refused with the message for unknown settings there.
- *A link* is the `https` link as it is. Anything else is refused with `unsupported-model-input`: `{model} only takes a voice sample by public link. Give the Audio input a link instead of a file, or pick another model.` A link to [your own computer or network](#links-to-this-computer-or-its-network) is one that NanoGPT cannot open.
- *The file* is its base64 alone, without `data:` in front. A link is downloaded for it, without the key. An MP3 or a WAV of at most 30.5 seconds goes out as it is when its data URL has at most 4,482,662 characters. Everything else becomes a WAV: the first 30 seconds, mono, 16 bits, 24,000 a second. When that leaves something out, the step has the warning `audio-trimmed`. AAC in a bare stream is no MP3, although it starts with the same bits: its layer bits are 0.
- A sample takes the place of the `voice`, which then does not go out. So does one that `extraJson` has under the key of the table, for these models. The wire wins over `extraJson`.
- A model without another voice needs the wire or the key in `extraJson`. Otherwise it is refused with `missing-input`: `{model} needs a voice sample. Connect an Audio input with a public link to a recording.`
- An [optional](SPEC-format.md#fields-that-every-step-accepts) `aupload` that is empty is no sample.

### A long text to speak

When the text of a `tts` step, without the spaces around it, is longer than the limit of its model, it is spoken [in parts](#paid-parts), and never cut. The limit is the one that a rejection taught the loaded workflow, else `supported_parameters.max_chars` or the byte limit described below. When a text of more than 200 UTF-16 units goes to a model that is not in the catalog, the public list of audio models is asked for it, once in a run and without the key. Without a limit the text goes out whole. A model with `voice-design` in its id makes another voice for every request, so its text is [cut](#long-prompts) as before.

For Speech models that can speak in parts and take `input`, a supplied `extraJson.input` replaces the text before splitting and pricing. The step still needs a prompt. The override must be a nonblank string, otherwise the step fails with `invalid-setting`. A string within the limit goes out exactly as written, including surrounding spaces. Over the limit, the usual rules for trimming and splitting apply. Each request gets its own part once, along with the other settings.

Characters normally count as UTF-16 units. A `tts` row whose `supported_parameters.character_weighting` is exactly `Han characters count twice. Other Unicode code points count once.` counts each Unicode code point with `Script=Han` as two units and every other code point as one. For example, `汉𠀀😀A` counts as six. This rule applies to both catalog and learned limits. A Han character anywhere in a text with a one-unit limit fails the step with `unsupported-model-input` before buying any part.

A Speech model that can speak in parts can instead set a byte limit. This requires both a positive integer `supported_parameters.max_input_bytes` and a positive `pricing.per_thousand_utf8_bytes` rate. A positive `max_chars` or the Han rule above takes precedence. With the byte rule, limits, split points, estimates and warnings count UTF-8 bytes. For example, `Aあ😀` counts as eight bytes. A code point that cannot fit by itself fails the step with `unsupported-model-input` before buying any part. A byte limit alone may describe an uploaded file and does not change Speech.

Every Speech estimate uses the text sent in each request. This includes text from a known wire and any settings from a known `extraJson` wire. A wire replaces the entire saved `extraJson` object. When a wire makes the spoken words unknown, the forecast assumes 600 units. A price that depends on this assumption is a guess and strict mode leaves it unpriced. Each request is priced separately. Spaces removed between parts do not count, and no joining space is added. With the Han rule the warnings also count these same units. The provider's reported charge still determines the actual cost.

While the rest is longer than the limit, one part is taken off:

| Kind of place, best first | Where |
| --- | --- |
| 1 | after `.`, `!`, `?` or `…` and any closing marks behind it (`"'”’»)]`) when a space follows; after `。`, `！` or `？` and any of `"'”’」』）]`; after a line break |
| 2 | after `,`, `;` or `:` when a space follows; after a `—` or `–` between spaces; after `、`, `，`, `；` or `：` |
| 3 | after a space |

Of each kind the last place within the limit counts, and of the kinds the first whose place leaves a part of at least 40% of the limit in the model's units. The character behind the limit may be the space that has to follow. Without a place the part takes as many whole code points as fit. For models counting UTF-16 units with a limit of 1, a surrogate pair is a part of its own. Spaces at both ends of a part are left out.

The sounds of the parts become one:

- WAVs with the same `fmt ` chunk become one WAV with all their samples.
- MP3s with the same sample rate, MPEG version and number of channels (mono or not) become one MP3 with all their frames. In front is a new `Info` frame with the number of frames, the number of bytes and the 100 places of a table for seeking. The describing frames (`Xing`, `Info`, `VBRI`) and tags of the parts are left out.
- Anything else is decoded into one WAV with 48,000 samples a second, 16 bits and as many channels as the widest part has, two at most.
- Files that nothing here can read are put one behind the other.

When the link to a part cannot be opened here, nothing more is paid. The step gives the parts before it, or that link when it is the first, with the warning `text-cut`: `The parts can’t be joined here, so only the first 812 of 4100 characters are read out.`

### Split song and Sound for video

Both send a public link and tell how many whole seconds it plays, because that is billed.

| | `splitsong` | `videosound` |
| --- | --- | --- |
| Input | `audio`, a song | `video` |
| Words | — | `prompt`, saved or by wire: what to hear |
| Without a `model` | `demucs` | `mmaudio-v2` |
| Request | `{"model", "input": "", "audio": link, "duration": seconds}` | `{"model", "input": words, "video_url": link, "duration": seconds}` |
| Seconds | the length, rounded up, 1 at least | the length less 0.08, rounded up, from 1 to 30. The model gives back up to 0.08 seconds more than it is told, and cuts the rest off. |
| Longest | 3600 seconds | 30.5 seconds |
| Outputs | `vocals`, `drums`, `bass`, `guitar`, `piano`, `other` | `video`, `audio` |

- The length is that of the file itself, which is opened without the key, and [without what an encoder put around the sound](#how-long-a-file-plays). The first of these that applies refuses the step before it sends anything, before the run when that is known by then: nothing is wired or, for `videosound`, there are no words (`missing-input`); it is a file and no link (`invalid-input`); the length cannot be read, or is over the limit (`invalid-input`). When the file could not be fetched the code is `download`, with the link in `url`.
- The answer to `splitsong` is a job. When it is done, `audioOutputs` lists its sounds as `{"stem", "url"}`, in any order. Without a list that has a link, the link of the job is `vocals`, and without that one too the step fails with `empty-result`. An output that did not come has no value, and a step that is wired to it fails with `missing-input` before it sends anything, unless another wire fills the same port.
- `videosound` answers with a file at once. An MP4 (`ftyp` from byte 4) is the `video`, and its sound, uncut and in full quality, is the `audio`. That needs `ffmpeg`. When it cannot be cut out, the step still gives the video, with the warning `output-missing`. Any other file is the `audio` alone. A link that cannot be opened here is the `video`.
- Without any other choice the main output is `vocals`, or the first that came, and `video`, or else `audio`.

#### How long a file plays

Whole seconds are billed, so a tenth of a second too much can cost one more. An encoder puts silence in front of a sound and behind it, and players leave that out. `ffprobe` counts it for an MP3, and `ffmpeg` decodes the end of it for an MP4, so a recording of exactly 900 seconds would seem to be longer. These files tell their length themselves:

| File | Seconds |
| --- | --- |
| WAV | its samples ÷ its rate. A header may claim more samples than the file has, and a size of 0 means all that follows. |
| MP3 | its frames × 1152 (576 for MPEG 2 and 2.5) ÷ its rate. A first frame with `Xing`, `Info` or `VBRI` does not count. Behind its fields, an `Xing` or `Info` frame can name the encoder with nine letters that begin with `LAME`, `Lavf` or `Lavc`. 21 bytes after the first of them are two numbers of 12 bits, the samples in front and behind. Both are taken off. A file with 65,536 bytes or more behind the last frame does not count as one of these. |
| AAC without a container | 1024 × the blocks of all frames ÷ its rate. A frame has the last two bits of its seventh byte + 1 blocks. |
| MP4, M4A | its longest track: the sum of `stts` ÷ the timescale of the track, less what the edit list leaves out. A list with several entries, a pause or another speed leaves out nothing. A file with a `moof` box does not count as one of these. |
| OGG with Opus or Vorbis | the number in its last page, less the *pre-skip* of Opus, ÷ 48,000 or the rate of Vorbis. That page begins in the last 65,307 bytes. |
| FLAC | the number of samples in its first block ÷ its rate |

Any other file plays as long as `ffprobe` says. A stranger can have made the file, so the parts of it are counted one by one and never put into a list: an MP4 of one megabyte can claim 300 million samples.

This length is what counts for a [limit](#a-sound-that-is-too-long-for-an-avatar), for the seconds that are billed and for [parts](#a-recording-in-parts). `trim`, `extractaudio`, `mixaudio` and parts go by the sound alone: of an MP4 that is its first sound track, however long the picture is. The `start` of a cut counts from the first sample, also when the sound begins later than the picture. A cut is at least 0.05 seconds long: when less is left behind `start`, it begins that much before the end.

### A sound to transcribe

`transcribe` takes the wired sound. When there is none, it takes the link in `url`, which must start with `https://`. Another one is refused with `invalid-input` before the run. `language` is `auto` unless set.

- An `https` link goes out as JSON, with `file_url`. NanoGPT opens it, so a long recording works. It is not downloaded here.
- Everything else goes out as a form with the field `file`: a sound in the graph, an `http` link, which is downloaded for it, and an `https` link when the catalog entry says `supports_remote_url: false`. The file has the media type of the sound without parameters: `audio/webm`, not `audio/webm;codecs=opus`. A type that names no sound format, such as `application/octet-stream`, gives way to the one that [the first bytes](SPEC-report.md#file-endings) show, for the parts of a recording and in an estimate too. When they show none either, it goes out as `audio/mpeg`.
- When the provider answers 400 to a link, it could not open it. If the file can be downloaded here, and is not a web page or JSON, it is uploaded instead, once or [in parts](#a-recording-in-parts). Otherwise nothing more is sent, and the provider's answer is the error. An answer that names a job or a price above zero is final, and so is any other status.

**Qwen Audio 4 ASR.** These rules apply to `qwen-audio-4-asr` even when its catalog row is missing. An HTTPS recording is downloaded without a key and uploaded as a file. The model detects the language. Blank or `auto` in any letter case sends `language` set to `auto`. The only output is `text`, read from the completed JSON reply. Check the effective settings after any wires. Another language or output gives `invalid-setting` before the request.

`output` says what the text looks like:

| `output` | Needs, in the catalog entry | Adds to the request | Text |
| --- | --- | --- | --- |
| `text` | — | nothing | as it came |
| `times` | `verbose_json` in `response_formats` | `response_format`, `timestamp_granularities` | `[m:ss] words` for each line, `[h:mm:ss]` from one hour on |
| `srt` | the same | the same | subtitles: a number, `HH:MM:SS,mmm --> HH:MM:SS,mmm`, the words, an empty line. One line break at the end. |
| `speakers` | `capabilities.diarization` | the same, and `diarize: true` | `Speaker 1: words` for each turn |

An output that the entry does not list is refused with `invalid-setting` before the run. Without a catalog it is sent as if listed except for `qwen-audio-4-asr`. `Elevenlabs-STT` gives `times` and `srt` although its entry lists only `json`: nothing extra is asked for, and the finished job has the times of each word.

- `response_format` is `verbose_json` when the entry lists that. `timestamp_granularities` is `["segment"]` for `times` and `srt` when that is listed, otherwise the whole list. Without a list it is not sent. A form carries each item in a field `timestamp_granularities[]`, and `diarize` as `true`.
- The lines are the segments in `diarization.segments`, else those in `segments`. For `speakers`, only a list in which someone is named counts. They can stand at the top level, in `data` or in `metadata`.
- Without segments, the lines are made of `words`. Items of the type `spacing` are left out. A new line starts when the speaker changes, after a pause of more than 1 second, when the line would last more than 6 seconds, and after `.`, `!`, `?`, `。`, `！` or `？`. There is a space between two words, but not before a punctuation mark, and not after a Japanese or Chinese character or comma.
- Speakers are numbered as they first speak, always in English. What one says in a row is one line, joined with spaces.
- Times are rounded to the millisecond for subtitles and then cut to the second for `times`. A subtitle without an end lasts until the next one begins, the last one for 3 seconds.
- When the answer has no times or no speakers, the plain text is handed on with the warning `output-missing`. It was paid for.

### A recording in parts

A sound that is uploaded goes [in parts](#paid-parts) when one of these holds. Otherwise its request is the one above. A link goes in parts only when it has to be uploaded.

- It has more than 3.5 MiB (3,670,016 bytes).
- It plays longer than `supported_parameters.max_duration_seconds`. For models other than `qwen-audio-4-asr`, omit this check up to 400,000 bytes.
- Its kind is not in `supported_parameters.supported_formats`, and the model is `meta/muse-voice-transcribe…`, `qwen/qwen3-asr-…` or `voxtral-…`, which refuse every other kind. The kind comes from its media type, else from its first bytes: `mpeg` is `MP3`, `mp4` is `M4A`, `opus` is `OGG`.
- It needs conversion to integer PCM WAV for `qwen-audio-4-asr`. Check the file itself even when its media type says WAV. Decode other formats to mono PCM WAV at 16 kHz, using one part if it fits.

Each `qwen-audio-4-asr` upload must contain 1 to 300 seconds of sound. A recording too short to upload gives `unsupported-model-input`. Keep the multipart body within 4 MiB, using the usual 3.5 MiB file limit. Respect tighter catalog limits on seconds, file size and request size, leaving 1 KiB for the form fields and boundaries. Shorten the parts and narrow the range of cuts as needed to keep every part within these limits. If no split fits, refuse with `unsupported-model-input` before the first upload.

When the model is not in the catalog, and the file has more than 400,000 bytes or the model is one of the three that check `supported_formats`, the public list is asked for it, once in a run and without the key.

**The form of a part.** Mono at 16 kHz. These models get Opus in an OGG file (24 kbit/s that the encoder keeps to, `-vbr constrained` in ffmpeg, in packets of 20 ms), named `audio.ogg` with the type `audio/ogg`, of at most 900 seconds: ids that begin with `nvidia/parakeet-tdt`, `voxtral-mini-transcribe` or `qwen/qwen3-asr-`, and `gemini-transcribe-1`, `elevenlabs/scribe-v3`, `Whisper-Large-V3`, `whisper-1` and `microsoft/mai-transcribe-2.5`. Every other model gets a 16-bit WAV of at most 110 seconds, and so do these when ffmpeg cannot write Opus. No part is longer than `max_duration_seconds`.

**Where it is cut.** *Most* is that length. A recording that plays longer gives *g* = the smaller one of 20 and *most* ÷ 10, and is cut into *n* = its seconds ÷ (*most* − *g*) parts, rounded up. Cut *i* is looked for within *g* ÷ 2 seconds on both sides of *i* × seconds ÷ *n*: in the middle of the quietest 0.3 seconds there. The sound is measured in steps of 0.05 seconds as the mean of the squares of its samples, from −1 to 1, and six steps in a row are added up. A sum below 10⁻⁷ counts as 10⁻⁷. Of several that are as quiet, the one nearest to the middle counts.

**One text out of many.**

| `output` | How the parts are put together |
| --- | --- |
| `text` | without the spaces around each and without empty ones, joined with a space. Not after a Japanese or Chinese character or `。`, `！`, `？`. |
| `times`, `srt` | the lines of all parts, each moved by the start of its part. A part without times is one line at its start. When no part has times, it is the plain text with the warning `output-missing`. |
| `speakers` | The model tells the speakers apart in each part on its own. So each has a heading, `[Part 2, from 14:32]` (`1:02:07` from one hour on, cut to the second), and an empty line stands between two. A part without speakers gives its plain text, with the warning `output-missing`. |

An answer without a text is an empty part, without a warning. When no part has a text, the step fails with `empty-result`.

One part alone, as for a kind of file that the model refuses, gives its text like that too, without a heading.

The time and memory that this takes stay small for a recording of an hour: it is decoded once into a temporary file, and only one part is held at a time.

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

One wire can bring a [list of pictures](#media-on-a-wire). For a model that takes several and names no sides, all of them count, and those over its limit are left out with the warning `input-dropped`. Otherwise the first one counts. The checks before the run go by the number that an `image` step asks its model for, where [that is known](#picture-sets). Of other lists they take one picture as certain, and more as possible. The pictures are counted again when they are there.

These are refused before anything is paid, because the result would lack a picture:

| Problem | Code |
| --- | --- |
| The model names sides, and `image` is not there. A prompt does not change that. | `missing-input` |
| A side is missing in a fixed order | `missing-input` |
| Two or more pictures, but fewer than `minItems`. Before the run a list that nobody can count may bring those that are missing. | `missing-input` |
| More wires than the model takes pictures: `maxItems`, or 4 without it, or the number of named sides, or one | `unsupported-model-input` |
| Any picture at `image2` or later, for a model that takes only a 3D file. One at `image` alone is left out with the warning `input-dropped`, because it is often left from another model. | `unsupported-model-input` |
| A 3D file and several pictures, unless the key is `multiview_image_urls` | `unsupported-model-input` |

**Without a catalog entry** the key is not known, and it is not guessed. So the run [asks for the list](#when-a-run-asks-for-a-list) at `/api/v1/3d-models` when a wire that brings something goes to `image2` or later or to `reference`, or comes from the port `images`. When it does not come, the run is refused with `unsupported-model-input`: `The 3D model list is unavailable. Check your connection and try again once it loads.` When it comes without the model, the message is `The 3D model list has no “{model}”, so nothing says how to ask it for this. Pick another model.` One picture at `image` goes out without a list.

**A model from a wire.** The ports still show the sides of the model that is chosen in the step. When both that model and the one that runs name their sides, each picture goes to the port with its side on the one that runs. A side that this one lacks stops the step with `unsupported-model-input`.

**A reference picture.** `reference` guides the look, or marks the parts. It goes out under the first of these keys that the entry lists: `texture_image`, `texture_image_url`, `style_image`, `ref_image`. When that is `texture_image_url`, several views go out, and the entry lists `texture_image_urls`, it goes out as a list with one item under that key. A model that lists none of them is refused with `unsupported-model-input`.

**Settings.** An entry can tie a setting to others: by `requires`, which names a switch that has to be on, and by [`showWhen`](#the-extra-inputs-of-a-video-step). While that does not hold, the setting is left out. The settings are looked at in the order of `modelOpts`, without those that were left out before. A wired mesh sets `input_mode` first, for the models that have it. When the value is neither blank nor the default of the entry, the warning `setting-dropped` says `{key} was not sent, because {model} takes it only with {other key} {value or value}. Set that too, or clear {key}.`, with ` and ` between several other keys. What is left out is not checked either.

A setting in `modelOpts` that the entry lists as `array` or `object` and that is still text has a mistake in its JSON. It is refused with `invalid-setting`.

**The format.** When the `model` output is wired to the `model` port of a `render3d` or `slice-3d`, or to a `mesh` port of `game`, `build3d`, `case`, `animated`, `facerig`, `lipsync3d`, `skeleton` or `moveset`, the model is asked for as GLB, which those open. The setting is one whose key is `format`, ends in `_format` or is `target_formats`, and whose `options` have `glb` in any letter case. When they have no `glb` but `gltf`, and one of these steps is a `render3d` or `slice-3d`, which open that too, it is glTF instead. Its value now is the one in `modelOpts`, else the one in `supported_parameters.defaults`, else its own `default`. When there is one and it is another kind, a single choice becomes GLB or glTF, and it is added to a list. When a single choice was made in `modelOpts`, the warning `setting-dropped` tells so.

Some models make one kind of file whatever they are asked for: `meshy/print/multi-color` a 3MF, `tripo3d/splat` a SPLAT, `speridlabs/idol` a PLY, and `tripo3d/v2.5`, `tripo3d/h3.0`, `tripo3d/p2` and `tripo3d/convert` an FBX when `quad` in `modelOpts` is on. Their format is left as it is. When a next step cannot open that kind, the step runs all the same, because the file is still good to save, and gives the warning `file-not-opened` with the name of the first such step: `Quads make this an FBX file, which {step} can’t open. Turn quads off.` or `This model makes a 3MF file, which {step} can’t open. Pick another model.` `slice-3d` opens a PLY.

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
| `image`, `edit`, `inpaint` | `size`, `aspect`, `variations`, `seed`, `modelOpts.<key>` |
| `tvideo`, `ivideo`, `vedit`, `lipsync` | `resolution`, `aspect`, `size`, `duration`, `fps`, `num_samples`, `modelOpts.<key>` |
| `music` | `duration`, `num_samples`, `seed`, `response_format`, `instrumental` |
| `remix` | `duration`, `response_format`, `music_mode`, `strength`, `repainting_start`, `repainting_end` |
| `tts` | `voice`, `language`, `speed`, `response_format` |
| `transcribe` | `language` |
| `trim`, `extractaudio`, `trimvideo` | `start`, `length` |
| `overlayvideo` | `scale`, `x`, `y`, `start` |
| `lettering`, `vlettering` | `x`, `y` |
| `llm` | `temperature`, `showThinking` |
| `resize` | `width`, `height` |

`<key>` is one option of the model: ASCII letters, digits, `_` and `-`, without a `-` at the start. A wire into the whole `modelOpts` still brings JSON, and the options go on top of it.

**Combining video options.** For [PixVerse V7](#pixverse-v7-provider) and [versioned Fabric](#fabric-versions), start with the saved options. A wire into `modelOpts` replaces the whole object with its JSON. Apply the individual option wires last. A known `modelOpts.provider` or `modelOpts.version` therefore settles that choice even when a writer still has to supply the rest of the object. Use the same order for checks, the estimate and the request. An empty optional text input leaves the value in place.

**In which order.** A wired model comes first, and the saved settings are [fitted to it](#settings-when-a-wire-names-the-model). Then the texts are put in: `size`, `aspect` and `resolution`, then the other ports, then the options, and last those options that need another choice (`showWhen`, `applies_to`, `formats`). Ports of the same rank follow the order of the wires in the file. What would go out without the wire is the *saved value* in the rules below. At the end every option goes whose other choice is not made, and again until none is left.

**What a setting takes.** The row of the model in the catalog says it. A setting that the model does not have is left out without a word, so that a wire survives a change of the model. The name in quotes is the one in messages.

| Setting | Takes |
| --- | --- |
| `size` of a picture, "size" | The list in `resolutions`. Without one, any text: `1024x1024` ("square"), `1024x1536` ("portrait"), `1536x1024` ("landscape") and `auto` are matched first, with these labels. |
| `aspect` of a picture, "aspect" | The list in `aspect_ratio`, when it has several and some that are no size |
| `variations`, "variations" | 1 to `max_output_images`, when that is above 1. With a `fixed_image_count` above 1, or for `edit` and `inpaint` with `vector_operation` `convert`, the wire does nothing. |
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
| `speed`, "Speed" | The positive range from `speed.min` to `speed.max` when declared, otherwise 0.25 to 2 |
| `start`, "start (sec)"; `length`, "length (sec)" | A number from 0. Times. |
| `start` of `overlayvideo`, "Start (s)" | A number from 0. A time. |
| `scale`, "Size (%)"; `x`, "Left to right (%)"; `y`, "Top to bottom (%)" | 1 to 400; 0 to 100; 0 to 100. In percent. |
| `width`, "width (px)"; `height`, "height (px)" | A whole number from 1 |
| `temperature`, "temperature" | 0 to 2, within the [limits of the model](#settings-that-only-some-models-take). None for a model with a temperature of its own. |
| `showThinking`, "show thinking" | A switch. None when the row says that the model has no `reasoning`. |
| `instrumental`, "Instrumental (no vocals)" | A switch. None for a [sound effect model](#settings-that-only-some-models-take). |
| An option of a picture model, its key with a capital letter and spaces for `_` | One that the model [declares](#settings-when-a-wire-names-the-model) with several values or a range, unless it has `settings`. With `"type": "boolean"` it is a switch. |
| An option of a picture model that [the catalog leaves out](#settings-that-the-catalog-leaves-out), its name there | Any but a free text. Also `aspect_ratio`, which is no shape there. |
| An option of a video model, its `label` or else its key | One of the type `select`, `string` or `text` with a list of several, of the type `number` or `integer`, or a switch: `switch` or `boolean`. Not one that is `hidden`, the number of samples, the [job](#the-extra-inputs-of-a-video-step), `task`, the names above, `num_frames`, or a name that starts with `lora`. |

An option that no wire can fill, or that no model of the catalog has, is refused with `invalid-setting`: `A wire can’t set “{setting}” on this model. Remove that wire from the workflow.` One that only other models have is left out.

**How a text is read.** White space becomes single spaces and is taken off both ends. Then the characters `"`, `'`, `*`, `_` and `` ` `` go at both ends, at the end also `.`, `,`, `;` and `!`. When nothing is left, the setting is cleared, and the model uses its default. Only a switch then stays as it is saved. For a list the first of these that fits counts:

1. The text as it stands is a choice, or it is one without the characters at its ends. Then a choice, then a label, that is the same when case, spaces, `_` and a `-` that no digit follows do not count and `×` and `*` are `x`.
2. When all choices are numbers (`8`, `8s`, `8 sec`, `2x`, `24 fps`), beside `auto`, `source`, `original` and `default`: the one nearest to the number in the text, the lower one on a tie. Without a number in the text nothing fits, and the next rules are not asked.
3. When the list has two shapes or more: the choice with the shape in the text.
4. The only choice with a digit in it that is a word of the text, as it is or without the `p` at its end: `in 720p` and `720` are both `720p`. Any character but `a-z`, `0-9`, `.` and `:` ends a word.
5. When the text has a size in pixels: the nearest of the choices `1k`, `1.5K`, `4mp` or `1080p`, by the ratio of the pixels, the smaller one on a tie. `4mp` has 4 × 2²⁰ pixels, `1080p` is 1920 × 1080, and `1k` is 1024 × 1024, or 1024 × 576 in a list with a choice such as `720p`.

For a setting without a list the number in the text counts, moved into its limits, and rounded to a whole one for a seed and the type `integer` (halves up). It goes into `modelOpts` as a number, a choice as text, except for the choices that are numbers in [the table](#settings-that-the-catalog-leaves-out).

A [data URL](#media-on-a-wire) fits nothing: it is a file, and its base64 can name a value by chance.

A switch is on for `yes`, `on`, `true` and `1`, and off for `no`, `off`, `false` and `0`, in any case. It is saved as `true` or `false`. A wire from the `yes` or `no` of a step that [answers](#gates-and-routes) cannot turn one. It brings the text that was judged, and on the other answer the step does not run. So it is refused before anything is paid, also for a step that may not run: `A yes or no only decides whether a step runs, so it can’t turn “{setting}” on or off. Connect it to “run only if” instead.` When an earlier step names the model, the text is read when it comes.

*The number in a text.* There must be exactly one: `1,000` and `1.5` are one, `1,5` is 1.5, and `16:9` or `2 or 3` are two. A `.` or `,` right before it is its decimal point, unless it follows a letter, a digit, `_`, `.` or `,`: `.5` and `,5` are 0.5, `Nr.5` and `...5` are 5. After such a point the digits may have no other separator. A `-`, `−` (U+2212) or `–` (U+2013) right before all this counts when it does not follow a letter, a digit, `_` or `.`: `−5` and `-.5` are negative, `GPT-4` is 4. Letters are ASCII here. A number before `%`, with at most a space between, is none, except for a setting in percent: there `30%` is 30. For a time the word right after it, with at most a space and a `-` between, must be a second (`s`, `sec…`, `sek…`, `seg…`, `秒…`), a minute (`m`, `min…`, `分…`) or a millisecond (`ms`, `milli…`), or there is none. So `3 shots` is no time. `1:30`, `1 min 30` and `1m30s` are 90 when they are the whole text. For anything else the word does not matter: `4 images` is 4.

*The shape in a text.* Two numbers with `:`, `/`, `x`, `×` or `*` between them and at most one space on each side, once in the text, and between 1:4 and 4:1. They are pixels as well when both are at least 64 and there is no `:` or `/` between them. Without such numbers one of the words `landscape`, `horizontal`, `wide`, `widescreen` (16:9), `portrait`, `vertical`, `tall` (9:16) or `square`, in a text of at most three words of `a-z`.

*The choice for a shape.* The shape of a choice is a ratio, a size, or a name in the [table of shapes](#the-shape-of-the-source-picture) without `1k` and its like, also behind a resolution as in `720p_9:16`.

- Only choices on the same side count: upright, wide, or square within 2%. So a portrait never becomes a landscape.
- When some have the resolution of the saved value in front, only those.
- For a word, when all of them are sizes in pixels, only those with at most 1.05 times the pixels of the saved value (without one 1024 × 1024), or of the smallest when that is larger. So a word does not make a picture dearer.
- Then those with a shape as near as the nearest: at most 0.03 farther in |ln(a ÷ b)|.
- Of these the largest with at most 1.05 times the wanted pixels, else the smallest above: the least of *wanted ÷ own*, or of 100 × *own ÷ wanted* for one above. Wanted are the pixels in the text, else those of the saved value. Without any, or on a tie, the nearest shape counts, then the first in the list.

**A shape under another name.** A model may have its shapes in `size`, `aspect` or `resolution`. When a wire into `size` or `aspect` finds no such setting, or one without shapes that does not have the text as a choice while the text names a shape, the other one gets it, if it lists shapes and has no wire of its own. The same goes for the shape of the source, when the other one can follow it. A `size` with steps such as `1k` then also gets the step that the text means by the rules for a list.

**The shape of the source.** `auto`, `match`, or one of `source`, `input`, `input image` and `picture`, with or without `the`, alone or after `match`, `same`, `same as` or `as`, sets `matchSource` for `edit` and `inpaint`, when the list has a choice that [follows the picture](#the-shape-of-the-source-picture) or shapes to measure it against. Any other text that is not blank switches it off.

**What fits nothing** stops the step with `invalid-setting`: `{Setting} got “{value}” from its wire. Use one of these: {choices}.` The value is the text, cut after 60 UTF-16 units, but not inside a character, with `…` behind it. Up to 24 choices are named, with ` …` when there are more. For a list of more than 8 numbers with the same distance, and for limits, the end is `Use one number from {min} to {max}.`, without limits `Use one number.`, for a switch `Use yes or no.`

**Without the model in the catalog** nobody can say what a text means, except for `llm`. So the run [asks for the list](#when-a-run-asks-for-a-list). When it has no such model either, or does not come, the wire is refused with `invalid-setting`: `This model’s settings are not known, so the value from the wire can’t be used. Check your connection or pick another model.`

**Before the run** every wire into an option is checked, and every text that is [known](#checks-before-a-run) by then. The file or link that an input step holds is known too, and is read like a text. A model that no list has is refused then too, unless all these wires may bring nothing. When its list is asked for, the other checks of the step wait for it, and still come before the first request that costs money.

### Settings when a wire names the model

A wire into `model` can name another model than the one whose settings are saved in the step. The step is then fitted to the row of this model in the catalog, before its [settings](#settings-that-only-some-models-take) are worked out. When the model is in no list, not even in [the one that the run asks for](#when-a-run-asks-for-a-list), or when the wire names the saved model, nothing is changed here.

Left out without a warning:

- `llm`: `format` when `structured_output` is `false`, `showThinking` when `reasoning` is `false`, and `temperature` when the model has [one of its own](#settings-that-only-some-models-take).
- `image`, `edit` and `inpaint`: every key of `modelOpts` that the model does not declare in `supported_parameters`, or [here](#settings-that-the-catalog-leaves-out), with a value that it offers. A list of texts, or one under `values` or `options`, names the values. A range has `min` and `max`, or `minimum` and `maximum`. `"type": "boolean"` and `"type": "string"` take anything. The value goes on in the form of the new model: a number for a range, for the type `integer` only a whole one (2.5 is left out, not rounded), and the text of a list, or its number where [the table](#settings-that-the-catalog-leaves-out) has numbers. In `supported_parameters` these are no such settings: `resolutions`, `aspect_ratio`, `image_size`, `seed`, `loras`, `markup`, `negative_prompt`, `num_inference_steps`, `guidance_scale` and `enable_prompt_expansion`, names that start with `max_`, `min_`, `fixed_`, `target_`, `exact_`, `quote_`, `input_`, `optional_` or `prompt_`, and names that end in `_algorithms`, `_dimensions` or `_constraints`.
- A setting with `applies_to` or `formats`, or with a `?` in the table, needs one of those values in the choice that offers them, which can be `size`. The settings that a model lists under one value of a choice, such as `gif`, need that value. For all this the saved `size` counts.
- `tvideo`, `ivideo`, `vedit` and `lipsync`: every key of `modelOpts` that is blank or has no entry in the parameters of the model, a saved `talking-avatar` that this model does not offer in the [setting for that job](#a-portrait-that-talks), and every key whose [`showWhen`](#the-extra-inputs-of-a-video-step) does not hold with the options that are left, in their order. When an entry of the type `select`, `string` or `text` lists values, a job that the step [cannot do](#the-extra-inputs-of-a-video-step) is none of them. A saved [mode of another step](#what-a-video-step-refuses) stays all the same, and refuses the run. Any other value goes too if the list has only one. Else it becomes the default, or the first in the list when the model names none, or the nearest when the default is not in the list.
- `model3d`: the same, without what is said there of jobs and modes. Of a list for a setting of the type `multiselect`, or of the type `array` with an `items.enum`, the entries that the model offers stay, and the setting is left out when none does.

Different from the saved model:

- An effort of `llm` that is not in `reasoning_efforts`, a list that is not empty, is left to the model, with the warning `setting-dropped`. The saved model follows [the rule for a saved effort](#settings-that-only-some-models-take).
- A picture step without an `aspect` counts with the `aspect_ratio` in its saved `modelOpts`, unless [the table](#settings-that-the-catalog-leaves-out) has that as a setting of the saved model. The rules of the table then decide: a listed one stays, any other becomes the first.
- `edit` and `inpaint` with an automatic shape: when the setting for the shape holds `auto`, `match_input_image` or `adaptive` for the saved model, the wired model gets the shape of the picture as with `matchSource: true`. Not when `matchSource` is `false`.

`format: JSON` is left out for the saved model too when the catalog says that it has no `structured_output`: such an answer is billed and empty.

### Long prompts

For [MAGIXX](#magixx), read `supported_parameters.max_prompt_characters` when positive and `prompt_length` gives `utf16_code_units` with status `known` or absent. The current limit is 15,000 UTF-16 units. Count after trimming the ends when `trim_whitespace` is true. Keep a prompt that fits as received. A cut keeps both halves of a surrogate pair together.

Some picture, video and sound models limit the length of a prompt. The executors know the limits that were measured, read those of sound models from the catalog, and learn one from a rejection for later runs of the same loaded workflow. A longer prompt is cut at the end of a sentence or word, but for `tts`, which [speaks it in parts](#a-long-text-to-speak). `promptTrims` in the report lists each cut. A rejected request is not sent again.

### Media that a model does not take

| Wired media | What happens |
| --- | --- |
| The catalog says that the model cannot take this kind: a picture for `llm`, `vision` or `decide`, a sound, clip or [document](#documents) for `llm`, a picture for a `model3d` model that takes only text, a mesh for one that builds from scratch, a character, background, keyframe or one of the [extra inputs](#the-extra-inputs-of-a-video-step) for a video step | Refused with `unsupported-model-input` before anything is paid |
| More pictures wired to `edit`, or more references to a video step, than the model takes | Refused in the same way |
| A file for an input that [takes only a link](#inputs-that-take-only-a-link) | Refused before anything is paid |
| Pictures over the limit that come in a list on one wire, a portrait for a `lipsync` model that needs none, the picture at `image` for a `model3d` model that takes only a 3D file | Left out, with the warning `input-dropped` |
| Pictures for `model3d` that the model cannot take [as they are wired](#what-a-3d-model-is-given) | Refused before anything is paid |
| The model is not in the catalog, or there is no catalog | Sent, each under its usual name. Also a mesh, unless the model is [known](#video-and-3d) to build from scratch. |

## Catalogs

A catalog is a saved list of what the models support. You supply it with `--catalog FILE`. A run also [asks for one](#when-a-run-asks-for-a-list) where it cannot do without. Without a list nothing that depends on a model is checked, and [some settings](#settings-that-only-some-models-take) are left out with a warning. A model that is not in it is treated as unknown.

The file is one of these:

- one object with the lists you have: `{"chat": [...], "image": [...], "video": [...], "audio": [...], "model3d": [...], "decision": [...]}`. Each list may also be a whole answer, `{"data": [...]}`.
- a saved answer of `/api/v1/video-models`, or its `data` list.

A file that is not JSON has the code `invalid-json`, one with another shape `invalid-input`.

### When a run asks for a list

Some things only the row of a model can tell. So a run asks NanoGPT for its public list before its first other request, when no given list has the model of a step that has one of these:

- a [text wire into a setting](#text-wires-into-settings), a [voice sample](#a-voice-sample), or a [picture or a video for `music`](#a-picture-or-a-video-for-music)
- a [set of pictures](#picture-sets)
- a [long text to speak](#a-long-text-to-speak) or a [large recording](#a-recording-in-parts)
- a [job of a video model](#models-without-an-entry) that only its entry explains, or a wire into `modelOpts` of a video step whose text is not known yet
- a wire into `model` of `tvideo`, `ivideo`, `vedit` or `lipsync` whose text is not known yet, when the supplied video list is absent or empty
- a list of shots, or [more than one picture for a 3D model](#what-a-3d-model-is-given)
- a wire that names another model than the saved one, or whose text is not known yet, when `modelOpts` of a picture, video or 3D step holds a value, or a picture step has a `size`: they are [fitted](#settings-when-a-wire-names-the-model) to the row
- one of the settings below. Without the row nothing says whether the model takes it, or under which key, and the model would use its own default instead, such as 1080p for a saved 480p. That can cost more.

| Step | Settings that need the row |
| --- | --- |
| `tvideo`, `ivideo`, `vedit`, `lipsync` | `resolution`, `size`, `aspect`, `duration`, `fps`, `num_samples` (not for `mirelo-ai/sfx2…`), and `generate_audio` or `generateAudio` in `modelOpts` |
| the same with `kling-4.0` or `vidu-q4` | none has to be saved: these models make a clip from a picture unless [another job](#the-extra-inputs-of-a-video-step) is named |
| `image`, `edit`, `inpaint` | `aspect` (not for `bria/fibo-generate-1.5/text-to-image`), `steps`, `guidance`, `negativePrompt` (not for a model named by an [AIR](#settings-that-only-some-models-take)), `promptExpansion`, on or off, and for `edit` and `inpaint` `matchSource`. `aspect` and `matchSource` do not count for an `inpaint` with [a mask of its own](#a-mask-with-a-name-of-its-own) |
| `music`, `tts`, `remix` | a `response_format` other than `mp3`, when `extraJson` has none (not for `mirelo-ai/sfx2…`) |
| `music` | `num_samples` (not for `mirelo-ai/sfx2…`) |
| `tts` | a `language` that the last line of [its table](#the-language-of-speech) leaves out |
| `tts` with `qwen-audio-4-tts`, `qwen-audio-3.1-tts-flash`, `qwen-audio-3.1-tts-plus`, `heygen/heygen-voice` or `heygen/heygen-voice/turbo` | Also an explicit `mp3` format, a speed other than 1, or voice instructions. A format or speed replaced by `extraJson` needs no lookup of its own. |
| `remix` | none has to be saved, because its track goes out as `audio` or as `audio_url`. `minimax/music-cover` takes `audio_url`, so there only `music_mode`, `strength`, `repainting_start` and `repainting_end` count |
| `transcribe` | `output`: `times`, `srt` or `speakers`. For `qwen-audio-4-asr`, both output and language are known without a list. |

A blank setting is none, and neither is 0, except for `steps`, `guidance`, `strength` and the repainting range. A setting that a [known text](#checks-before-a-run) brings counts with that text, and one that an earlier step still has to write counts as filled in. A step counts also when it may not run, or may fail without failing the run. `llm`, `vision` and `decide` never ask.

A video model that a writer still has to name can require a catalog entry, even when the saved model needs none. Use a supplied nonempty video list or read the public list once before calling the writer. When the model name arrives, apply the rules for that model, including [both MAGIXX IDs](#magixx). An unknown name on the wire alone does not make an entry mandatory.

The lists are `/api/v1/image-models`, `/api/v1/video-models`, `/api/v1/audio-models` and `/api/v1/3d-models`. They cost nothing, and the request has no key. Each is asked for at most once in a run, and only when a step of its kind needs it. The rows that were given come first. The checks of such a step that need its model wait for the list, and still come before the first request that costs money. A list that does not come within 30 seconds is done without, and so is one without the model. An answer that is no JSON is not asked for again. Then each part of this specification says what happens. A saved setting is left out with the warning [`setting-dropped`](#settings-that-only-some-models-take), as described there.

`inspect` and an estimate ask for nothing.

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
| `tts` with a [voice sample](#a-voice-sample) that goes out as a file and is no WAV | `ffmpeg`. A short MP3 stays as it is. |
| `videosound` with a wire from its `audio` | `ffmpeg` |
| `transcribe`, `remix` and the video steps with a sound in the graph that is no WAV and [too large](#sounds-that-share-a-request) to go out as it is | `ffmpeg` |
| `trimvideo`, `transitionvideo`, `overlayvideo`, `combine` with `dedup` on, which is the default | `ffmpeg`, `ffprobe`, an H.264 encoder |
| `depthshift` | `ffmpeg`, an H.264 encoder |
| `render3d` | Chromium or Chrome. For a video also `ffmpeg` and an H.264 encoder. |
| `lettering`, and `qr` unless its `look` is `plain` and it has [no side of its own](#qr-codes) | Chromium or Chrome |
| `vlettering` | Chromium or Chrome, `ffmpeg`, an H.264 encoder. With a clip also `ffprobe`. |
| `particles`, `animate2d`, `transitionimage` | Chromium or Chrome, `ffmpeg`, an H.264 encoder |
| `upload` whose picture is a Texture maker recipe | Chromium or Chrome |
| `resize`, `mask`, `qr`, `composite`, `depthshift` and every step that sends pictures to the provider, with an [SVG](#svg) | Chromium or Chrome |
| `spellforge`, `livingworlds` | Sandboxed Chromium or Chrome. Living Worlds needs WebGL 2. |
| `artdirector` | The JS executor can apply a Patchling edit directly. Python and Rust use the shared page in sandboxed Chromium or Chrome. |
| `game`, `draw2d`, `build3d`, `trainnet`, `animated`, `skeleton`, `localskeleton`, `moveset`, `facerig`, `lipsync3d` | Chromium or Chrome, with its sandbox. For a `game` with a video also `ffmpeg` and `ffprobe`. |
| `circuit`, `case` | [The circuit kit](#a-circuit-board-and-its-case), which needs Chromium or Chrome with its sandbox |

- Other formats need `ffmpeg` and `ffprobe` on `PATH`, version 4.4 or later. A step that finds them missing fails with `missing-tool`.
- `NANOODLE_CHROME` selects the browser executable. An unusable explicit path gives `missing-tool`. Otherwise check `CHROME_PATH`, the installed Chrome on Linux, Playwright's folder and `PATH`. Linux may allow the installed browser’s sandbox while refusing a downloaded one. When a `qr` without a side of its own lacks Chromium, the message also names the `look` that does without: `plain`.
- Only a start tells whether Chromium can have its sandbox on this computer. So for `game`, `draw2d`, `build3d`, `trainnet`, `animated`, `skeleton` and `moveset` it is started once before the run and closed again.
- Chromium that does not start is `missing-tool`. One that ends in the middle of a step is `media-failed`.
- When a network of the computer comes or goes while Chromium opens a page of the package, it answers `net::ERR_NETWORK_CHANGED`. The page is then opened again.
- The H.264 encoder is `libx264` when ffmpeg has it, then OpenH264, then an encoder of the graphics card or system. Each is tried on a test picture first.

### Files in 3D

- `mupload` gives its `model`, else its `url`, which must start with `https://`. Another address is refused with `invalid-input` before the run. The link is handed on as it is and never fetched by this step.
- What a `mupload` holds is known before the run, by the first of these that tells:
  1. The first 400 bytes of a file: GLB (`glTF`), FBX (`Kaydara FBX` or `; FBX`), PLY, BLEND (`BLENDER`), a zip (`PK`), which is USDZ with a name in `.usd…` and 3MF with `[Content_Types]` or `3D/` in it, glTF (white space and `{`), STL (`solid`) or OBJ (`mtllib`, `o`, `g` or `v`, also after lines with `#`). Then a binary STL, when the size of the file is 84 + 50 × the 32-bit number (little endian) at byte 80.
  2. The ending of the saved name, `modelFile.name`, unless the file was given for this run. It is one of `glb`, `gltf`, `ply`, `fbx`, `obj`, `stl`, `usdz`, `3mf` and `blend`.
  3. The type in the data URL: `model/` or `application/`, with or without `x-`, and then `gltf-binary` for GLB, `gltf`, `ply`, `fbx`, `obj` or `stl`.
  4. The ending of the link, without its query.
- When a `mupload` that is wired to the port holds a known kind that the step does not read, the run is refused: `This 3D file is {kind}, and {step} takes {kinds}. Save it as GLB, or convert it with a 3D model step first.` The code is `unsupported-model-input` for `model3d` and `media-failed` for the others. An unknown kind is never refused. A step whose failure would be skipped, or that may not run, looks when it starts, before its request.

  | Step | Reads |
  | --- | --- |
  | `render3d` | GLB, glTF |
  | `slice-3d` | GLB, glTF, PLY |
  | `game`, `build3d`, `case`, `animated`, `skeleton`, `localskeleton`, `moveset`, `facerig`, `lipsync3d` | GLB |
  | `model3d` with `tripo3d/smart-segment/model` | GLB |
  | `model3d` with `tripo3d/smart-uv` | GLB, glTF, OBJ, STL |
  | `model3d` with `tripo3d/texture`, `tripo3d/convert`, `tripo3d/rig` or any `meshy/…` | GLB, glTF, FBX, OBJ, STL |
  | `model3d` with `hyper3d/lowpoly` or `hyper3d/rigging` | GLB, FBX, OBJ, STL, USDZ |
  | `model3d` with any other model | not known, so nothing is refused |
- `render3d` opens GLB and self-contained glTF, `slice-3d` also a Gaussian PLY. For any other file, such as one that a model made, they fail with `media-failed`, and the message names the kind of file and what the step opens. The kind is read from the first bytes: GLB, FBX, PLY, BLEND, USDZ, 3MF, ZIP, glTF, STL (also a binary one, by its size) or OBJ. When those do not tell and the file cannot be opened, the ending of the link does.
- `render3d` makes a picture or a video, and `sprite-stack-render` a video only with `turntable` or a strip of several poses. A step that is wired to the video of one that made a picture fails with `missing-input`. That is known before the run when no wire decides the `mode`, or the `turntable` and the `frames` of the `slice-3d` that makes the strip. A strip from anywhere else can have poses, so that run starts. The message says what to change: `Render 3D is set to Still image. Set its Output to Video to use its video.` or `Sprite stack render made a still picture. Turn on “Record turntable” to use its video.` It does run when the picture of the same render, or another wire to the same port, goes to it too.
- A linked 3D file that cannot be downloaded has the code `download`. The message says that the file behind the link cannot be read and should be uploaded.

### What the steps do

| Step | Behaviour |
| --- | --- |
| `resize` | `fit` keeps the shape and never enlarges. `fill` covers the box. `focusX` and `focusY` set how much of the excess width or height to cut from the left or top, in percent. An absent, blank or nonnumeric position means 50 (centered). Clamp saved numbers to 0–100. `exact` ignores the shape. A PNG stays a PNG. Other pictures become JPEG, or PNG when some of the result is see-through. At most 8192 pixels a side. |
| `vframes` | 1 to 48 pictures. From the end, `frame1` is the last picture and each next one is what is on screen `gap` seconds earlier. From the start, each is the first picture at or after its time. `stride` counts pictures instead and wins over `gap`. `startSec` and `endSec` are inclusive. A range of a WebM is [different](#reading-a-clip). A wire from `frame5` raises a lower count to 5, `0` too. JPEG, but not for [pictures with see-through parts](#see-through-parts-of-a-clip). Without such a wire a count outside 1 to 48 is refused as it was given. |
| `combine` | Clips play in port order. The first clip sets the size, as it is shown. Others are fitted with black bars. `dedup` leaves out the first picture of each later clip, and its sound. Pictures keep their times. One clip with sound gives the whole video sound. |
| `soundtrack` | Replaces the sound. The pictures, their times and their shape stay as they are, and the sound ends where the last one ends. `loop` repeats a short sound. `keepSound` [adds the new sound to the video's own](#adding-sounds-up). |
| `mixaudio` | One WAV from several sounds, `together` or in `sequence`. See [adding sounds up](#adding-sounds-up). |
| `trimvideo` | A part of a clip, made small enough for a request or fitted into a size, as an MP4. See [trimming a video](#trimming-a-video). |
| `transitionvideo` | [Two clips with a crossfade or a directional wipe](#video-transitions), with a matching audio fade. |
| `overlayvideo` | One video over another, as an MP4. See [one video over another](#one-video-over-another). |
| `trim`, `extractaudio` | WAV from `start`, [in full quality](#the-quality-of-a-cut-sound). A `trim` without a length takes 30 seconds, an `extractaudio` everything. |
| `composite` | Two or more pictures as a PNG: stacked (`over`), side by side (`row`), in a grid (`grid`) or [all on the first one](#pictures-on-the-first-one) (`layer`). At most 8192 pixels a side. |
| `depthshift` | A seamless loop from a picture and its depth map. |
| `slice-3d` | Layers of a GLB, a self-contained glTF or a Gaussian PLY as one strip, with a layout and a preview. With `frames` above 1, one strip per pose of the animation `clip`. A PLY has no animation: `frames` above 1 or a `clip` is `invalid-setting`. |
| `sprite-stack-render` | Draws the strip as a turned stack. An animated strip or `turntable` also gives a video. |
| `render3d` | A picture or a turntable video of a GLB or a self-contained glTF. For a video a `transparent` background is drawn as `#000000`, so that soft edges blend into it. See [what a render hands on](#files-in-3d). |
| `mask` | A [black and white picture](#masks) of what is solid or bright in another one, for `inpaint`. A PNG of the same size. |
| `qr` | A [QR code](#qr-codes) in black and white or made of two materials, alone or on a picture. The other looks are a JPEG. Black and white is a PNG, but a JPEG on a picture that is neither a PNG nor an SVG. Alone it is 1024 × 1024 pixels. |
| `lettering` | Words cut from one material and sewn on another. A JPEG of 1024 × 1024 pixels, unless it takes [the shape of its background](#lettering-and-texture-maker-recipes), or a PNG of the words alone. |
| `vlettering` | [Words that move](#video-lettering), alone or over a clip or a picture. An MP4 of at most 3 minutes. |
| `particles`, `animate2d` | A [loop of moving lights](#particle-backdrops-and-animate-2d), and a picture or a sprite sheet that moves along a path. An MP4 of 1 to 30 seconds without sound. |
| `transitionimage` | A [transition](#particle-morph-and-ink-transition) made with sparks or spreading ink. A silent MP4 of 1 to 30 seconds, one way or there and back. |
| `upload` | Hands on its picture. A Texture maker recipe is drawn first: a JPEG of 1024 × 1024 pixels for `size` 1024, otherwise of 512 × 512. |

#### The quality of a cut sound

`trim` and `extractaudio` write 16-bit WAV with the rate of their source and one or two channels. Two things can make it less:

- A result that goes to a `game` is made to fit into a request: its best [copy](#sounds-that-share-a-request) of at most 4,482,662 characters, else 16 kHz mono.
- A cut of more than 256 MiB (23 minutes at 48 kHz in stereo) becomes its best mono copy that is not larger, because it must fit in one text. The step then has the warning `sound-reduced`. When all steps that it is wired to are `transcribe`, `llm` or `lipsync`, whether they run or not, a cut of more than ten minutes is 16 kHz mono from the start, without a warning. A wire into `runIf` does not count here.

A step that sends a cut makes [a smaller copy](#sounds-that-share-a-request) of it for its request. The other steps still get the full one.

A cut from the start has the sound from its first sample on. Opus in a WebM begins a few milliseconds before the picture. So ffmpeg gets no `-ss` in front of `-i` for the time 0: with one it leaves out the first packet, 20 ms, of a clip that has a picture too. That goes for the sound of `trimvideo` as well.

More than two channels become two. Without ffmpeg, a WAV file that has more becomes 16 kHz mono.

The rotation that a camera stored in a picture or clip is applied, as in a browser. The one in a WebP is not, because browsers ignore it. The pixel shape of a clip counts in `vframes` and `combine`: pixels come out square. Of an animation, the first picture is used. A file that cannot be read, a video without sound and a start past the end have the code `media-failed`. So has a playlist (HLS, DASH or ffconcat) in place of a file, because ffmpeg would open the files and addresses that it lists.

On Unix, Chromium needs a short path for its local socket. If the temporary directory is too long, the executor gives Chromium a private, short directory under `/tmp` and removes it when the browser closes. The limit counts bytes, including the socket name. The sandbox and network restrictions stay the same.

A step's time limit, the run's limit and Ctrl-C stop the programs that a step started. However a step ends, no program of it keeps running and its temporary files are removed, also the folder that Chrome leaves in the temporary folder when it is killed. A step that draws in Chromium also ends after two minutes, with `timeout`. `vlettering`, `particles`, `animate2d` and `transitionimage` get two more minutes with each picture. When the executor itself is killed, its Chromium ends too, and only that folder is left.

Without a graphics chip Chromium draws on the processor, and a single picture can keep every core busy for a minute. Several at once would all run out of time. So these are drawn one at a time in a process, for all its runs together: `lettering`, the `qr` that needs Chromium, and the picture of a Texture maker recipe. The first that is ready comes first. The two minutes count from the turn of a step, and what it reads for the drawing counts too. A turn ends when its Chromium is gone. A stop and the time limit of the step or the run end the wait at once, without a start of Chromium, and leave the others in their order. Equal recipes in one run are still drawn once. `vlettering`, `particles`, `animate2d`, `transitionimage`, `render3d`, an SVG that becomes pixels and the pages of `game`, `draw2d` and `build3d` do not wait.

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

With the `layout` `layer`, `composite` makes a picture as large as the first one, W × H pixels. The `background` fills it and the first picture is drawn at its own size. `gap` does nothing here.

Each later picture keeps its original port number N, even if an earlier optional upload is blank. The first port is 1. Pictures arriving together on one port keep that number and their order. Draw the overlays in increasing order of `zN` (default N − 1). Equal ranks retain the original port and list order. The first picture always stays at the back. Other layouts ignore these ranks.

Read `scaleN`, `xN` and `yN` separately for each overlay, falling back to `scale`, `x` and `y` for each missing or nonnumeric value. This keeps the placement in older workflows. A later picture of w × h pixels gets this place, worked out in 64-bit floating point and in this order:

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
| `lettering` | unless `backing` is `transparent`, or not known yet, and no background is sure to come | 1024, but not known when `shape` is `background`, or not known yet, and a background is wired, or when it can have see-through parts |
| `qr` | always | those of the picture it lies on, or 1024 |
| `mask` | always | those of its own picture |
| `resize` | when its own picture is known to have none | not known |
| `image`, `edit`, `inpaint` | when `modelOpts.output_format` is `jpeg` or `jpg`, in any case. When that is not set, by the default of the model, in its row or in [the table](#settings-that-the-catalog-leaves-out). Not while a wire still has to bring the model or the format. | not known |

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

#### Cutouts as a mask

A picture without its background can be the `mask` of an `inpaint`: its shape counts, not its colors. The mask is first drawn onto a clear canvas at the size of the source, by the [rule for drawing](#how-pictures-are-drawn). Then every pixel is looked at. R, G, B and A are 0 to 255. A canvas of a browser keeps a color multiplied by its opacity, in whole numbers, so each color counts as round(round(c × A ÷ 255) × 255 ÷ A). *Low* and *high* are the lowest and the highest of the three.

- *Clear*: some pixel has A below 250.
- *White*: no pixel with A above 0 has a low below 250.
- Of the pixels with A of 32 or more: *seen* is how many there are, *hued* how many of them have a high more than 24 above their low, *dark* the lowest high, and *light* the highest low.

It is a cutout when it is clear, not white, and has hued > seen ÷ 100 or light − dark < 96. Then every pixel becomes white and keeps its opacity. In both cases the result is laid on black. So brush strokes, and masks in black, grey and white with see-through parts, stay as they are.

### Reading a clip

`vframes`, `combine`, `soundtrack`, `trimvideo`, `transitionvideo` and `overlayvideo` go by the pictures in a file, not by the rate and length that it states. Recordings are often uneven, and a file can leave its length out or state a wrong one.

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
- When the clips are [encoded](#programs-that-local-steps-need), the sound has two channels at 48 kHz. Sound with one channel goes to both sides at its full level, without the 3 dB that ffmpeg takes off: `pan=stereo|c0=c0|c1=c0` in place of `aformat=channel_layouts=stereo`. A clip without sound is silent for its length.

**`soundtrack`.** The picture is copied. When MP4 cannot hold its format, as with VP8, it is encoded with `-fps_mode vfr`. Without that option ffmpeg fills a recording by Chrome up to 1000 pictures a second.

**Versions of ffmpeg.** These differences matter:

| Since | Difference |
| --- | --- |
| 5.1 | `-fps_mode` is new. Before it is called `-vsync`, which 9 no longer knows. So try `-fps_mode` first, and the old name when the message says `Unrecognized option 'fps_mode'`. |
| 5.1 | The `setts` bitstream filter can set the length of the last picture (`duration`). For older versions `combine` ends the last clip with a second copy of its last picture, a full picture later, and adds `-enc_time_base 1/90000`. That copy may show up as one extra picture. |
| 5.1 | ffprobe knows the section `stream_side_data`. `stream_side_data_list` works in every version. |
| 7 | `-r` together with `-fps_mode vfr` is an error. |

#### See-through parts of a clip

The pictures of `vframes` keep the see-through parts of a clip. Each picture is judged by itself:

1. All pixels opaque: a JPEG, as from any other clip.
2. Otherwise a PNG with opacity. When its data URL is longer than 64 MiB (2²⁶ characters) divided by the number of pictures that the step takes, it is a WebP with opacity, of quality 90. An ffmpeg that writes no WebP leaves the PNG.
3. When the data URLs together pass 64 MiB, and not all of them are JPEG, the step fails with `media-failed`: `These frames are larger than 64 MB together. Take fewer frames or use a smaller video.`

Such a clip never becomes JPEG only because it is large. It is one whose first stream of pictures has a pixel format with opacity (`pix_fmt` such as `yuva420p` or `argb`), or is VP8 or VP9 with the tag `alpha_mode` (in any case) `1`. The decoders that ffmpeg takes for VP8 and VP9 leave that part out, and `pix_fmt` is then `yuv420p`. `-c:v libvpx` or `-c:v libvpx-vp9` before `-i` reads it. When ffmpeg lacks that decoder, the step fails with `missing-tool`. It counts the pictures as `ffprobe` lists them, so nothing else changes. They are written as PNG with `-pix_fmt rgba`. A matrix that the file does not name is BT.709 or BT.601 [as in a browser](#trimming-a-video), which has to be told to the `scale` filter with `in_color_matrix`, because a PNG is not written in it.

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

**Colours.** They stay what they are, and the result names them: matrix, primaries and transfer. A clip that does not name one of the three is taken as a browser takes it: BT.709 when the stored picture, before it is turned, has 720 lines or more, and otherwise BT.601 (`smpte170m` in ffmpeg). VP9 without a name is BT.601 at any size. The size of the result does not count, so 1920x1080 without a name that becomes 640x360 is named BT.709. RGB, as in a GIF, is converted by the same rule. The result always has the limited range. In ffmpeg: `scale=W:H:out_range=tv`, with `:in_color_matrix=X:out_color_matrix=X` when the matrix has no name, and `setparams=colorspace=…:color_primaries=…:color_trc=…` after `format=yuv420p`. The matrix has to be set in any case, because the scale filter forgets it when it changes the range. HDR is not converted: a clip in HLG or PQ becomes 8-bit video that still is, and says that it is, HLG or PQ.

**Sound.**

- AAC in an MP4 is copied, without decoding, with one packet more in front than the part needs. A decoder needs that one to get the next right. An edit list (`elst`) hides it, so that the sound starts exactly at `start`.
- Sound of another kind, in another container, or that starts later than the part, is encoded as AAC at 48 kHz. So is AAC of more than 750,000 bytes when the size is `send`. The bit rate is `750000 × 8 ÷ seconds`, at least 24,000 and at most 128,000, and 128,000 for other sizes. More than two channels become two, and below 48,000 bits a second there is one. Silence fills the time before the sound starts.
- A clip without a sound track, or whose sound ends before the part, gives a file without one.
- When the sound has to be encoded and cannot be decoded, the packets are copied if they are AAC. Otherwise the step is `media-failed` with `Couldn’t read this video’s sound. Save it as an MP4 file and try again.`

**The same bytes every time.** A paid step finds a job that it already started by exactly what it sent. So the same clip, `start`, `length` and `size` have to give the same bytes in every run of one executor on one computer. A fixed number of encoder threads does it, but not with `libx264` under a limit: there only one thread does. The file holds no date and no name of an encoder: the times in `mvhd`, `tkhd` and `mdhd` are 0, the name in the `avc1` entry is empty, and the messages (SEI) in the stream are removed (`-bsf:v filter_units=remove_types=6`). An encoder that cannot do this needs a cache under the SHA-256 of the clip together with `start`, `length` and `size`.

**How exact.** Executors have to agree on the width and height, the number of pictures, the 3,000,000 bytes, the length of the video to within 0.02 seconds and that of the sound to within 0.05. AAC that is copied is right from the first sample on. A flat colour comes out to within 8 of 255 of what the source shows, and a clip full of noise takes the bytes of its bit rate, give or take a third. Bytes and pixels may differ from one executor, encoder or version of ffmpeg to the next. So may the width and height when the first try was too large: OpenH264 keeps to a bit rate less well than `libx264`.

### Video transitions

`transitionvideo` joins the first clip on `video` to the second on `video2`. A missing clip gives `missing-input` with `Connect the first clip.` or `Connect the second clip.`. The two settings can come from a text wire or a run override. A known invalid choice stops the run with `invalid-setting` before any paid step.

| Setting | Meaning | Default |
|---|---|---|
| `effect` | `crossfade` or a wipe moving in the named direction, `wipeleft`, `wiperight`, `wipeup` or `wipedown` | `crossfade` |
| `duration` | Overlap in seconds, from 0.1 through 10. A numeric string is accepted. | `1` |

Each clip can last up to 10 minutes and must yield at least two pictures at 30 fps. Round both lengths and the overlap to whole frames at that rate. Cap the overlap at one frame less than the shorter clip so both endpoints remain visible. For example, two 3-second clips with a 1-second overlap produce a 5-second video. Use `combine` for a straight cut.

The first clip sets the frame shape, at most 1920 pixels on the long side. Scale the second to fit, with black bars as needed. The output is H.264 MP4 at 30 fps. The crossfade changes the mix linearly. A wipe reveals the second picture from the opposite edge to the direction of travel. Sound fades linearly over the same interval for all five effects. Hold the first or last frame while the clip’s audio plays outside its picture track. Missing audio contributes silence. Two silent inputs produce a silent file without an audio track.

### One video over another

`overlayvideo` lays the video on `top` over the one on `video`. The result is an MP4, as long and as large as the lower one. Both inputs are required, and a run that is sure to lack one is refused before anything is paid: `Connect the video below.`, `Connect the video on top.`

| Setting | Read as |
| --- | --- |
| `scale` | The width of the upper video in percent of the lower one's. Kept between 1 and 400. No number is 30. |
| `fitInside` | Shrink an oversized upper video until all of it fits. On for `true` or `1`, also as strings, ignoring case. Off by default. |
| `place` | One of nine spots. Empty is `bottom right`. |
| `x`, `y` | Where it lies between the edges, in percent, kept between 0 and 100: 0 is the left or top edge, 50 the middle, 100 the other edge. No number: what the place says, 0 for a place with `left` or `top` in it, 100 with `right` or `bottom`, otherwise 50. |
| `start` | When it appears, in seconds. Below 0, or no number, is 0. |
| `ending` | What shows after its end: with `loop` it starts again, with `leave` it is gone. Any other word is `stay`: its last picture stays. |
| `sound` | `top` or `both`. Any other word is `below`. |

**Reading.** Each video has a size as it is shown, turned and with square pixels, the times at which its pictures begin, a length, and a rate, which is the number of its pictures ÷ the seconds they last.

- *MP4 and MOV* go by their own table, without rounding: a time is the sum of the lengths in `stts` before a picture, plus its `ctts`, minus the start of a plain edit list, ÷ timescale. The length is all of them together, or up to the end of the edit when that is earlier.
- *WebM and MKV* count from the first picture. The length is the time of the last picture plus one average step between pictures, unless the file states an end more than a step after that. A sound that runs on for a moment would otherwise make a loop drift.
- *Other files* follow [reading a clip](#reading-a-clip). When a picture has no time, the pictures lie evenly in the stated length.
- Pictures that begin before 0, or in the last millisecond, do not count.

These stop the step with `media-failed`: a file without pictures, `Couldn’t read one of the videos. Use an MP4 file.`; more than 600 seconds, `Each video can be 10 minutes long at most. Shorten it with a Trim video step.`; and a `start` later than 0.01 seconds before the end of the lower video, `The video on top starts after the other one has ended. Set an earlier start.` That last one refuses the run when the graph holds the lower video, no wire decides `start`, and it is not before the end that the [file states](#sounds-that-share-a-request) (`moov`).

**Size and place.** The frame is that of [`trimvideo`](#trimming-a-video) with `keep`: at most 4096 on the longest side, both sides even. All numbers are rounded to the nearest whole one, halves up.

- The upper video is `w = max(1, round(W × scale ÷ 100))` wide and `h = max(1, round(w × its height ÷ its width))` high.
- If `fitInside` is on and either side exceeds the frame, multiply both original sides by the smaller of `W ÷ its width` and `H ÷ its height`. Round each to at least one pixel. Position this new rectangle as usual.
- It begins at `round((W − w) × x ÷ 100)` from the left and `round((H − h) × y ÷ 100)` from the top. Multiply before dividing on each axis. For example, 70% of 45 pixels is 31.5, which rounds to 32. What reaches over the frame is cut off.

**Which pictures.** Every picture of the lower video gives one, and more when the upper one has a higher rate, so that neither jerks:

1. The result changes at 0 and wherever a picture of the lower video begins, except in the first and last 0.0001 seconds.
2. Each of these stretches is cut into `max(1, round(its seconds × rate))` equal parts. `rate` is the higher rate of the two, at most 60.
3. A part that begins less than 0.97 ÷ 60 − 0.0005 seconds after the last one that was kept is left out, and the one before it lasts longer.
4. A part shows what the two videos show in its middle. For the lower one that is the last picture that begins until then. For the upper one it is the picture at `middle − start`: none below 0. From its length on `loop` takes the remainder after division by its length, `leave` shows none, and `stay` the last picture.

**Clear parts.** Those of the upper video let the lower one through, and those of the lower one are black. [See-through parts of a clip](#see-through-parts-of-a-clip) says how to read them. Colours must not bleed out of clear parts when a picture is made smaller, so multiply them by the opacity first.

**Pictures.** H.264 as `trimvideo` makes it for `keep`, with the same colours, of which the lower video decides. The higher rate of the two counts for the bit rate. The upper video is converted when its matrix is another one. Each picture lasts until the next begins, the last one until the end of the lower video.

**Sound.** It is as long as the pictures.

- `below` keeps the sound of the lower video as `trimvideo` does: AAC in an MP4 is copied, anything else is encoded at 48 kHz and 128,000 bits a second. A lower video without sound gives a file without sound, whatever the upper one has.
- `top` has the sound of the upper video only, and `both` adds the two [as `mixaudio` does](#adding-sounds-up), at 48 kHz and each at 100%, with the same rule for the peak. The upper one begins at `start`, is cut after the upper video's length, and comes again with every pass of `loop`. It is not heard while the last picture stays. When the upper video has no sound, `both` is `below`, and `top` gives a file without sound.
- A sound that begins after its pictures keeps that pause: the empty edits (`media_time` −1) in front in an MP4, and in a WebM its first time minus that of the first picture, never below 0. Such a sound is encoded with silence in front, never copied.
- A sound that cannot be read is `media-failed`, as for `trimvideo`.

**How exact.** The [same bytes every time](#trimming-a-video) goes for this step too. Executors have to agree on the width and height, on the number of pictures and when each begins, on which pictures of the two videos show in each, on the place to the pixel, and on lengths and flat colours as `trimvideo` does. With ffmpeg alone the `overlay` filter picks pictures by its own clock and gets some of them wrong. This library works out the list of parts itself. It writes a tiny MP4 with one picture for each part, at a time where both videos are sure to show the right one, and takes that as the first input of the filter.

### Lettering and Texture maker recipes

Both are drawn by the editor's own modules in a local headless Chromium, so the pictures are the editor's. The files come with the package, in a folder named `page-assets` or `page_assets`. Nothing outside this computer is contacted, except to fetch a wired picture that is a link.

**Words.** Tabs and other control characters are spaces. A line feed, U+2028 and U+2029 start a new line. A carriage return is a space. Spaces at both ends of a line are dropped, several in a row are one, and blank lines are left out. White space is what JavaScript's `\s` matches, U+FEFF included. Words on one line are divided into the lines that fill the picture best.

| Words | Code | Message |
| --- | --- | --- |
| None left | `missing-input` | `Type some words first.` |
| More than 6 lines, or more than 120 letters | `invalid-input` | `That’s too many letters. Use up to 120 on at most 6 lines.` |

The drawing decides how many letters there are. Before the run, and before Chromium starts, a count that is never higher decides: the code points of all lines, spaces between words included, without every character that can join the one before it when text is composed (NFC). Those are, in hexadecimal: 0300 to 036F, 0653 to 0655, 093C, 09BE, 09D7, 0B3E, 0B56, 0B57, 0BBE, 0BD7, 0C56, 0CC2, 0CD5, 0CD6, 0D3E, 0D57, 0DCA, 0DCF, 0DDF, 102E, 1160 to 11FF, 1B35, 3099, 309A, 110BA, 11127, 1133E, 11357, 113B8, 113BB, 113C2, 113C9, 114B0, 114BA, 114BD, 115AF, 11930, 1611E to 16120, 16129 and 16D67.

**Material and background.** `material` is what the letters are made of, `background` what they lie on. A wired picture takes the place of `color` or `backgroundColor`. A port that brings nothing or a blank leaves the color. Any picture that Chromium can show will do, up to 64 MiB. Another file, also a video, is `media-failed`. A picture that wraps round without a seam, such as a Texture maker's, repeats at its own size. Any other is cropped to fill.

**Ground and shape.** Without a picture for the background, `backing` decides: `color` lays the words on `backgroundColor`, `transparent` on nothing. That is a PNG, cut to the words and their shadow. With a picture, `shape` decides: `square` is 1024 × 1024 pixels, and `background` a JPEG in the shape of that picture, with its longer side moved into 1024 to 2048 and at most 4 times the shorter one. A setting of the other case has no effect. An unknown value of either counts as the default, `color` and `square`.

**Place.** `x` and `y` say where the middle of the words goes, in percent of the picture: 0 is the left or top edge, 100 the right or bottom one. No number is 50, and a number outside is moved to the nearer end. The words stay whole and keep a margin of a tenth of the shorter side, so beside an edge their middle is as near to the place as that allows. There they also have less room, and get smaller or take more lines: what lies between the margins, less `|2x − 100|` percent of the width and `|2y − 100|` percent of the height, but at least 40 percent of each. At 50 and 50 the picture is to the byte the one without them. A see-through picture is cut to its words, so there they change nothing.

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

**Place.** `x` and `y` say where the middle of the words goes, in percent of the film, read as those of [Lettering](#lettering-and-texture-maker-recipes). Without a number `x` is 50 and `y` is what `place` says: 0 for `top`, 100 for `bottom`, else 50. So `y` takes over from `place`, and `x` goes with either. The words of each page stay whole, and their rows, with the space between rows counted in, keep a margin: 8% of the width and 5.5% of the height, or 6% and 9% in a film that is higher than wide. Beside an edge they get smaller or take more rows. They have 84% of the width, 88% in a high film, less `|2x − 100|`, but at least 40%. Of the height they have 70% less `|2y − 100|`, but at least 32%, or 80% and 50% with the `size` `large`.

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

### Particle backdrops and Animate 2D

`particles` makes a loop of moving lights, and `animate2d` moves a picture along a path. The editor's own modules draw both in the same Chromium as [Video lettering](#video-lettering), and ffmpeg writes the film in the same way. `motion.mjs` in `page-assets` connects the two, and is the same file in every executor. So the same graph gives the same pictures with the same Chromium, and equal settings give the same file to the byte on the same computer with the same number of cores. They are free and need no network. A browser with a graphics chip rounds the colors of a few points in another way.

**Size.** 24 pictures a second, 1280 × 720 for `16:9`, 720 × 1280 for `9:16` and 960 × 960 for `1:1`. The film has `duration` × 24 pictures, rounded. It ends where it begins, so it can be repeated. It has no sound.

**What is drawn**, from back to front:

- The wired `background`, large enough to fill the film, with its middle in the middle. Its see-through parts show `color`.
- Without one, an `animate2d` step has the sea when `backdrop` is `sea`, or when it is `auto` and there is neither a wired `image` nor a particle. Otherwise it has `color`, unless `backdrop` is `auto` and there are particles.
- The particles. Over a `background`, `color` or the sea only the lights are drawn, and otherwise the whole scene of the effect with its own background.
- For `animate2d` the wired `image`, or a jellyfish without one, on the path of the plan.

**The settings are read by the editor's modules**, and not by the [rules for the other steps](SPEC-io.md#how-values-are-read): a saved or wired value stays as it is, and one that cannot be read is refused with `invalid-setting` and these words. Only the empty text and a missing value are not set. `--set` still takes a choice in any case and a color without its `#`.

| Setting | What it takes | Otherwise |
| --- | --- | --- |
| `effect` | `fireflies`, `current`, `stars`, `aurora`, `petals`, `galaxy`, `rain`, or the names on the card: Fireflies, Silk current, Star trails, Aurora lake, Cherry blossoms, Spiral galaxy, Neon rain. In any case, and outer spaces are fine. A text of spaces is not set. `animate2d` also takes `none`, and `plan` for what the plan says, which is its default. | `Choose fireflies, current, stars, aurora, petals, galaxy or rain for the particles.` |
| `density` | `light`, `medium`, `dense` | `Choose light, medium or dense for the particles.` |
| `seed` | a whole number from 0 to 9999, also as a text | `Set the pattern seed to a whole number from 0 to 9999.` |
| `cycles` | a whole number from 1 to 4, also as a text | `Choose 1 to 4 whole particle loops.` |
| `aspect` | `16:9`, `9:16`, `1:1` | `Choose a landscape, portrait or square frame.` |
| `duration` | 1 to 30, read as JavaScript's `Number()` does: a text of spaces is 0 and `true` is 1 | `Set the animation length from 1 to 30 seconds.` |
| `backdrop` | `auto`, `sea`, `solid` | `Choose Auto, Sea or Solid for the background.` |
| `color` | `#` and six hexadecimal digits | `Choose a six-digit background color.` |

- They are checked in the order of this table, after the plan and before the layout.
- `density`, `seed` and `cycles` count only when there are particles. With `none`, or with `plan` and a plan without an effect, nothing in them is refused.
- `false`, `0` and `null` count as not set in `aspect`, `backdrop` and `color`, and `null` does in all of them.
- `particles` has no `backdrop` and no `color`, but refuses them when the file holds broken ones.

#### Motion plans

An `animate2d` step reads the [motion plan](SPEC-motion-diff.md#animate-2d) first. For each of `path`, `size` and `travel`, a key in the plan takes precedence over the step's own control, even if the control holds an invalid value. A path name alone replaces only `path`. A blank plan leaves all three controls in effect.

| Control | Default | How the step reads it |
| --- | --- | --- |
| `path` | `drift` | A path name in any case, ignoring outer spaces. Whitespace alone uses the default. A custom path needs points in the plan. |
| `size` | 42 | 1 to 100, the picture's longer side as a percentage of the shorter side of the frame. |
| `travel` | 18 | 0 to 45, the distance from the center of the path as a percentage of each frame dimension. |

Missing controls, `null` and the empty string use the default. The two numbers can also be nonblank numeric strings. A boolean or a string containing only spaces is invalid. A number inside the JSON plan must be a number. The step's `cycles` counts particle loops, while the plan's `cycles` counts trips along the path.

Check the resolved settings before any paid request, including [known text wires](#checks-before-a-run). A pending plan from Motion directors alone will replace all three controls. For any other pending plan, check the controls with an empty plan because the source may supply only some keys. A pending wire into a control defers that control's check. With a pending path, a valid list of points may still receive `custom`. Check again when the wires arrive.

#### Sprite sheets

With a `layout`, the wired `image` is a sheet: one row of pictures for each clip. It is what [Draw 2D](#a-drawing-or-a-3d-model-as-code) gives on its port `layout`, an object or its JSON text: `{ "cell": [width, height], "clips": { "walk": { "row": 0, "frames": 8, "seconds": 0.8, "loop": true } } }`. Other keys are ignored. `clip` is the name of the clip, without outer spaces, or blank for the one in the first row. A clip with `loop: false` stays at its last picture.

| Problem, in this order | Message |
| --- | --- |
| A `clip` and no `layout` | `Connect the Draw 2D layout to choose a clip.` |
| A text that is too long, or no JSON | as for a plan, with `The sprite layout` |
| `cell` is not two whole numbers from 1 to 8192, or `clips` is not an object with 1 to 16 clips | `Use the layout output from Draw 2D with its sprite sheet.` |
| `row` is no whole number from 0 to 15, `frames` none from 1 to 32, `seconds` is below 0.05, or `loop` is there and neither true nor false | `Check the row, frames, seconds and loop values in the sprite layout.` |
| The row of a clip ends beyond 8192 pixels or beyond the picture, across or down | `The layout doesn’t fit the picture. Connect the sprite sheet and layout from the same Draw 2D step.` |
| There is no clip with this name | `Clip not found. Use a clip name from the layout or leave it blank for the first row.` |
| A layout, and no `image` | `Connect a sprite sheet with its layout.` |
| No layout, and the `image` is the `sheet` of a `draw2d` | `Connect the layout output from Draw 2D as well as the sprite sheet.` |

The first and the two last ones are `missing-input`, all others `invalid-setting`. The clips are looked at one after the other. Whether the layout fits the picture shows only when the film is drawn.

#### Before the run

The saved settings and the texts that are [known](#checks-before-a-run) are checked, and then nothing is paid. This needs no Chromium.

- As long as the `plan` or the `effect` is not known, it can bring particles. Check known values for `density`, `seed` and `cycles`. A [director wired to a particle control](#director-output-on-a-film-control) is checked once the step is sure to use particles.
- A `layout` that a step brings needs an `image` too.
- When `image` and `layout` come from the ports `image` and `layout` of the same `draw2d`, the picture is not the sheet: `Connect the sprite sheet output of Draw 2D to the cutout or sheet input.`, with `missing-input`.
- When the step runs, this and the rule for a sheet without its layout go by the wires that bring something.
- [The rest](#checks-before-a-run) is checked when the step runs, before its Chromium starts.

A wire of the wrong kind is refused with `invalid-target-port`, on whatever route it lies: `image` and `background` take only an output that gives a picture (`Connect a picture to this animation input.`), also when a text holds a link. All other ports but `runIf` take only an output that gives text (`Connect a text output to this motion setting.`). `yes`, `no` and `decision` of a `decide` or a `compare` give text.

**Pictures.** An SVG is drawn by Chromium itself. One that cannot be read is `media-failed`.

**Time.** As for [Video lettering](#video-lettering), two minutes without a new picture end the step. Chromium paints a canvas as if there was a graphics chip, and without one a picture can take seconds. So `motion.mjs` has the processor paint from the start, also in a computer with a graphics chip. On 4 cores of a very busy computer a second of film takes 4 to 7 seconds with any scene.

### Particle morph and Ink transition

`transitionimage` offers two effects. Set `effect` to `particlemorph` (the default) or `inktransition`. A different value fails with `invalid-setting` and `Choose Particle morph or Ink transition.`. The old step types [load with the corresponding effect](SPEC-format.md#node-types-and-ports).

Both effects take optional pictures on `image` (start) and `image2` (end). Either may be given alone. Both return `video`, a silent H.264 MP4 drawn locally by the editor's own modules in Chromium and encoded by ffmpeg. The [frame sizes, picture loading and two-minute limit between frames](#particle-backdrops-and-animate-2d) are the same as for Animate 2D.

With an end picture, `morphFit: "auto"` centers and fits each visible subject for Particle morph.
The editor sets this on new cards. Omit `morphFit` or use `"original"` to keep each picture’s
existing margins. Ink transition uses its own `fit` setting. Switching effects preserves both.

#### Plans and wires

Both effects take a [transition plan](SPEC-motion-diff.md#transition-plans) as JSON on `plan`. Each key replaces the corresponding setting, even when the setting underneath it is invalid. For example, `{"direction":"center","hold":15}` changes only the direction and pauses of an Ink transition. The other controls keep their values. In a control, a missing value, `null` or an empty string uses the default. Numeric controls also take nonblank numeric strings. Numeric values in a plan must be numbers.

- `image` and `image2` accept picture outputs only. A text containing a URL is still a text. Other ports except `runIf` need text outputs. These are [structural wire checks](SPEC-format.md#what-the-loader-refuses) on every route.
- A direct wire from a Motion director's `text` to `plan` must match its destination. The source's `target` must match `effect` for `transitionimage`, `animate2d` for Animate 2D, or the next director's `target` for a chain of directors. Apply setting overrides before comparing. A mismatch is `invalid-setting` with `Choose the matching animation in Motion director before running.`
- Connecting a director to `word`, `effect`, `layout` or `clip` on a motion step is `invalid-input` with `Connect Motion director to Motion plan.`
- Before a paid request, check the eligible wires between steps certain to run, plus saved settings and [known texts](#checks-before-a-run). When all sources of a pending plan are directors, a complete plan will replace all its controls. Skip their saved values. Another source may give a partial plan, so check the fallback controls. Defer an unknown word and a word whose mode is still unknown. Check again with the values and sources that actually arrived before drawing the film.

#### Director output on a film control

A Motion director always returns a JSON object as text. Connect its `text` output to `plan`. If an individual control on `particles`, `animate2d` or `transitionimage` is certain to read that object as a number, a color or a choice, refuse the run before any paid request. Use `invalid-setting` and the same message as for that value on the running step. The separate rules for `word`, `effect`, `layout` and `clip` above still apply.

Only apply this check when the film is certain to run and every wire into the control comes directly from a director that is certain to supply a plan. Check the actual values again at the step. A control may be unused in these cases.

- A plan can replace `path`, `size` or `travel` on Animate 2D, or any key of a [transition plan](SPEC-motion-diff.md#transition-plans) on its own transition. A known plan replaces only the keys it supplies. If the plan has yet to arrive, defer the check on those wires.
- On Animate 2D, a director wired to `density`, `cycles` or `seed` matters only when particles are on. Defer when the effect is still unknown, including when it follows a pending plan. An explicit particle scene turns the check on even with a pending plan.
- On Transition image, only check the controls used by the chosen effect. Particle morph reads `morphFit` only with an end picture. An optional upload with a picture supplied for this run counts. An empty upload, a conditional source or an output that might omit the picture cannot establish that the control will be used. Ink transition always reads `fit`.

#### Picture and word settings

**Particle morph.** The start picture is centered and scaled to fit, with a margin on each side. Without one the step draws a butterfly. The particles sample the visible parts of the artwork. `scatter` sets their spread and `seed` determines their paths.

- In `morph` the sparks form the end picture. Without one they form the trimmed `word`, or `BLOOM` for a blank word. When an end picture arrives, the word is ignored.
- With an end picture, `morphFit` applies to both pictures. `original` preserves their transparent margins and is the default for saved workflows without `morphFit`. `auto` measures each picture’s visible bounds separately, centers that region and scales it to fit. Enlarging a cutout isolates its edges from the surrounding transparent pixels. Without an end picture the step ignores `morphFit` and keeps the original framing.
- In `scatter` the start picture disperses. In `gather` the sparks assemble into that picture. Both actions ignore `word` and refuse an end picture.
- The `night` backdrop is a night sky. `solid` fills the frame with `color`, by default `#101522`.

**Ink transition.** Spreading ink reveals the second picture through the first. Each missing picture has its own default, falling petals at the start and an aurora at the end. The pictures are centered. `fit` set to `cover` fills the frame, cropping the edges as needed. `contain` keeps the whole picture visible. Empty space and transparent areas show `color`, by default `#0a1320`. The direction is the direction of travel, or `center` for an outward spread. `detail` controls the roughness of the ink edge.

After the plan, check the following in order. Each failure is `invalid-setting`.

| Setting | Accepted | Message |
| --- | --- | --- |
| `aspect` | `16:9`, `9:16`, `1:1` | `Choose a landscape, portrait or square frame.` |
| `color`, even behind a night sky | `#` and six hexadecimal digits | `Choose a six-digit background color.` |
| Ink transition, `fit` | `cover`, `contain` | `Choose Fill frame or Fit picture.` |
| Particle morph, `mode` | `morph`, `scatter`, `gather` | `Choose Morph, Scatter or Gather.` |
| `image2` on Particle morph | Only in `morph` | `Only Morph uses an end image. Choose Morph or disconnect that picture.` |
| Particle morph, `morphFit` with an end image | `auto`, `original` | `Choose Auto-fit both or Original.` |
| `word` when used | Text up to 256 UTF-16 units before trimming and 64 Unicode code points after trimming, with no CR or LF left | `Use one line of up to 64 characters for the end word.` |
| Particle morph, `backdrop` | `night`, `solid` | `Choose Night sky or Solid.` |

The renderer also checks that Particle morph has visible pixels to sample. A fully transparent picture gives `The image is fully transparent.` A word that draws no visible letters gives `Use a word with visible letters.` Both failures have code `media-failed`.

#### Playback

The film has `N = round(duration × 24)` frames at 24 frames a second. Count frames from `i = 0` to `N − 1`. A half rounds up. For `once`, progress is `i / (N − 1)` so the last frame reaches the destination. For `loop`, let `T = round(N / 2)`. Use `i / T` through frame `T` and `(N − i) / (N − T)` on the return. With no hold, the first frame is not repeated at the join.

`hold` pauses at **each** end of **each** pass. With `h = hold / 100`, clamp `(progress − h) / (1 − 2h)` to the range 0 to 1. Particle morph uses this value `p` directly. Ink transition uses `p² × (3 − 2p)`.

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

**Looks.** `look` is `snow` unless it is set, also when an unknown one was saved or wired. `plain` is black and white, and every executor draws it by itself. The others are drawn by the editor's own module in a local headless Chromium, like [Lettering](#lettering-and-texture-maker-recipes). One takes half a minute or so on a computer without a graphics card. A `seed` in the fields, a whole number from 0, changes their details. An emptied one, which is blank or `null`, is 0. Without one it is 1, and so is anything else. The module reads its drawing back, and a code that would not scan is `media-failed`.

**Sides of its own.** Either side of the look can be another material. The code itself takes the first of these that is there, and what is behind it the same from the names in brackets:

1. The picture that is wired to `material` (`background`), cut to a square. A port that brings nothing or a blank does not count.
2. The texture `codeTexture` (`backTexture`) in the color `codeColor` (`backColor`), or in its usual one. `plain` is that color without a texture. Without a color it is black for the code and white behind it.
3. The side of the look, in the color `codeColor` (`backColor`) when there is one. The sides of `plain` are black and white without a texture.

A color is six hexadecimal digits, read as [those of Lettering](SPEC-io.md#how-values-are-read). A texture is one of the names in the [table of settings](SPEC-io.md#defaults-and-limits), or a [recipe](SPEC-format.md#texture-maker-recipes) as an object in the file. Another name that is saved or wired counts as none: that side is the look's, for `plain` a plain color. An unknown look is `snow`. Only the names of the tables themselves count, not what a language adds to its objects, such as `constructor`. Of a recipe only `a`, `b`, the amounts, `wear` and a `v` of 3 count, so `seed` and `size` may be missing. With `v: 3` the material comes from the second network, with any other `v` or none from the first. One where these are not whole is refused with `invalid-setting` before the run, unless a picture takes its place: `codeTexture does not hold a whole Texture maker recipe. Make the texture again, or choose one by its name.`

With any of the six, also with the look `plain`, the browser draws the code: a JPEG. Two sides that a camera could not tell apart are moved apart in lightness. The module then says so, or that the code is light on dark. Either is a warning with the code `qr-colors`, and the step is done:

- `The colors were too close to scan, so they were moved apart.`
- `Light on dark: some scanner apps can’t read this. Try yours first.`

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

## Compare

A `compare` step answers yes or no without a model, and costs nothing. It [routes](#gates-and-routes) like a Decide with `branch: true`. `op` says how the text is compared with `value`: `at least`, `at most`, `equals` or `contains`. The text comes from a model, so nothing about it can be relied on. White space is what JavaScript's `\s` matches, U+FEFF included. It is taken off both ends of the text and of the value first.

**Numbers.** Every `%` is taken out, and the rest is read as [the number in a text](#text-wires-into-settings), not as a time: `8 points` is 8, `85%` is 85, `8/10` is none. `at least` and `at most` need a number on both sides. `equals` compares numbers when the value looks like one: `^[-−–]?[\d.,]+ ?%?$`. When both sides have a number and it is the same, the answer is yes.

**Words.** Both sides in lower case, with every run of white space as one space. `contains` looks for the value anywhere in the text, also within a word. `equals`, whose answer is not yes by number, also takes the characters `"`, `'`, `*`, `_`, `` ` `` and spaces off both ends, at the end also `.`, `,`, `;` and `!`, unless nothing is left then. So `**Yes.**` equals `yes`.

**The result.** The text goes on through the port `yes` or `no`. When it is blank, the answer itself does, which [leaves a filled-in field alone](#wires-that-leave-a-field-alone). `decision` has `branch` (`yes` or `no`), `bare` (`true` when the text was blank, else `false`) and `saw`: the number that was compared, written as JavaScript does, or else the text, cut like the [value in a message](#text-wires-into-settings).

| Problem | Code | Message |
| --- | --- | --- |
| No wire into `text`, or one that brings nothing. A blank text with `at least` or `at most` | `missing-input` | `There is no text to compare.` |
| A blank value | `invalid-setting` | `Type what to compare with.` |
| A value without a number for `at least` or `at most` | `invalid-setting` | `“{value}” is not one number. Type one number to compare with.` |
| A text without a number for `at least` or `at most` | `invalid-input` | `“{text}” is not one number, so it can’t be compared. Have the step before answer with a number only.` |

The value and the text in a message are cut the same way. The run does not start when it is sure to end like this. The step takes no more time than in line with the length of the text.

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
