# How a run works

The JavaScript, Python and Rust executors run a workflow in the same way: the same requests, step statuses, outputs, cost and error codes. This page says what that way is. The [conformance kit](../conformance/README.md) checks it with more than 1,800 cases. The [known differences](SPEC-report.md#known-differences) are listed in one place.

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

At most 32 steps work at the same time (`--max-concurrency`). A step that waits for another one does not count. A step that waits for a job at the provider does.

Lists in the report follow the graph, not the clock. The order is topological: a step comes after the steps it depends on. Ties go breadth first, then by position in the file.

## Checks before a run

These stop the run with exit code 1, no request and a cost of 0. When one step is to blame, the error has its id.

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
| A picture that is [known](#pictures-that-are-known-before-the-run) to have no see-through parts for a `mask` that goes by transparency, or to be too small for a [`qr`](#qr-codes) | `media-failed` |
| Words for `lettering` that are [too many](#lettering-and-texture-maker-recipes), or a text that is too long for a [`qr`](#qr-codes) | `invalid-input` |
| A Choice without options, a pick with fewer than two pictures, fewer than two labels or levels | `missing-input` |
| A picture, sound or clip wired to a model that the [catalog](#catalogs) says cannot take it | `unsupported-model-input` |
| Media in the graph that is [too large](#size) for `llm`, `remix`, `transcribe` or `inpaint` | `body-too-large` |
| A sound or clip in the graph for `llm` whose [type](#sounds-and-clips-for-a-chat-model) is unknown | `invalid-input` |
| No API key, and a step calls the provider | `no-key` |
| A program that a step always needs is not installed, or Chromium when an [SVG](#svg) is sure to come | `missing-tool` |
| `--out` cannot be written | `output-save-failed` |

A wire decides, also when it brings a blank. So an `upload` without a file that is marked `optional` leaves the port it is wired to empty: `image` and `mask` of `inpaint` and `image` of `model3d` are then missing, although the step holds a picture of its own. That is known before the run, and the run is refused before an earlier step is paid.

Not checked in advance, because the step may never run or the value is not known yet:

- a step with `onError: "skip"`
- a step behind a gate or on a route
- a field that a wire supplies

Such a step is checked when its turn comes. A missing key is an exception: it always stops the run.

## Step statuses

| Status | Meaning |
| --- | --- |
| `done` | It worked. |
| `error` | It failed, or a step it depends on failed. |
| `gated` | A Decide gate that answered no. It ran and may have cost money. |
| `skipped` | It did not run, or it failed with `onError: "skip"`. `skipReason` says why: `gated`, `branch` or `error`. A comment is always `skipped`, without a reason. |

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
- On a route, the chosen port passes on the text that was judged, or the answer when there was none. Steps on the other route are `skipped` with the reason `branch`.
- A step after both routes runs with the one that was taken.
- With `branch`, an answer that is not a probability between 0 and 1 fails the step with `decide-branch`. Neither route opens.
- Only `true` and `"true"` switch `gate` on. `yes` and `no` ports need `branch: true`.
- When both a real failure and a closed gate reach a step, it is an `error`.

## Time limits

| Limit | Default | Set with | Code |
| --- | --- | --- | --- |
| Whole run, with the download of results | none | `--timeout-ms` | `timeout` |
| One step | none | the field `timeoutMs` | `timeout` |
| Answer to one request that can bill, and to a custom endpoint | 30 minutes | `--submit-timeout-ms` | `timeout` |
| Waiting for an audio job | 5 minutes | library option | `timeout` |
| Waiting for a 3D job | 25 minutes | library option | `timeout` |
| Waiting for a video job | see [known differences](SPEC-report.md#known-differences) | library option | `timeout` |

`0` means no limit. The nearest limit counts. A step's own clock starts when the step gets its turn.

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

`remainingBalance` is the last balance that the provider reported. A price or balance that is not a finite number counts as missing.

## Requests

All paths are relative to the base URL, `https://nano-gpt.com` by default.

| Steps | Request |
| --- | --- |
| `llm`, `vision` | `POST /api/v1/chat/completions` |
| `decide` | `POST /api/v1/decisions` |
| `image`, `edit`, `inpaint` | `POST /v1/images/generations` |
| `tvideo`, `ivideo`, `vedit`, `lipsync`, `model3d` | `POST /api/generate-video`, then `GET /api/video/status` |
| `music`, `remix`, `tts`, `cleanvoice` | `POST /api/v1/audio/speech`, then `GET /api/tts/status` when the answer is a job |
| `transcribe` | `POST /api/v1/audio/transcriptions` as a form with a file |

Each carries `Authorization: Bearer KEY`, `x-api-key: KEY` and a `User-Agent` such as `nanoodle-js/0.18.0`, `nanoodle-py/0.11.0` or `nanoodle-rs/0.5.0`. The download of a finished result carries `Authorization` without `x-api-key`.

Spaces and line breaks around the key and the base URL are removed. A key with a control character or a character outside ASCII is refused with `auth`, and a base URL that is not `http` or `https` with `invalid-setting`. Both happen before the run, and the value is not printed. Half of a surrogate pair in a text goes out as an escape such as `\ud83d`.

### Sent once

A request that can bill is never sent again, whatever goes wrong. There is one exception. When a `lipsync` request is rejected because its audio is too long, and the answer names the longest length, the audio is cut and the request is sent once more. The warning `audio-trimmed` says how much was used. That needs all of these:

- The answer was 400, 413, 415 or 422 without a redirect before it.
- The answer names no job, and no price above zero in its headers or its body. A refusal with a price was billed.
- Nothing was paid for it with x402.
- The answer speaks of the duration of the audio and gives a number, as in "audio duration may be up to 30 seconds". An answer that only calls something too large is final, because it does not say what would fit.

The audio is cut to its first part, 0.1 seconds shorter than the length in the answer, but at least 1 second and at most 60. It goes out as a mono WAV at 24 kHz. So after "up to 30 seconds" 29.9 are sent, and after "up to 120 seconds" 60, because 60 seconds in that form already fill most of a request. The picture goes out as before. Only when it does not fit beside the cut audio is the original made smaller for it, [as below](#size). If that is not enough, nothing is sent again and the answer of the provider is the error. A second rejection is final.

These cost nothing and are repeated after status 408, 409, 425, 429 or 5xx or a lost connection:

- a finished result and a hosted file to send: up to three tries
- a status check: until 60 in a row have failed

### Jobs

Video, 3D and some audio answers name a job. The executor reports its id at once and asks for its status every 5 seconds, or every 3 for audio (`--poll-interval-ms`).

- A check that fails, breaks off, is not JSON or is redirected to another origin counts as failed. A good one sets the count back to zero.
- After 60 failed checks in a row, or 60 in a row with a status word that nobody knows, the step fails with `poll-timeout`. The message names the job. The job may still finish.
- A check answered with another 4xx status, such as 401 or 404, ends the step at once.
- A failed job has the code `job-failed` and the provider's reason. A finished job without a usable link has `empty-result`. Price and job id are kept in both cases.

### Results that are lost

A result can be paid for and finished, and its link can still lead nowhere. What could be fetched is kept.

- The main result decides. Without it the step fails with `download`. The message names the job, or the id of the file.
- A file beside it, or one of several pictures, is left out with a `download` warning for each. The step is done.
- When the chosen picture is lost, the first that arrived takes its place. `layers` keeps only the notes of the pictures in `images`, in the same order.
- The whole link is in `url` of the error or warning. It may be signed, so no message has its query, and nothing of it goes to stderr.

### Payments without an account (x402)

- The provider answers 402 with an invoice, the wallet is asked once, and the executor asks the invoice's `completeUrl` for the result. An invoice whose `completeUrl` is not a usable http(s) address is refused before the wallet is asked.
- That question is repeated after 402, 408, 409, 425, 429, 5xx and a lost connection, until the invoice ends.
- Any other error status after the deposit is final, and so is one that is still there at the end. The code is `x402`, the message names the payment, and the request is never sent again.
- When the invoice ends and the deposit was never seen, the code is `x402-expired`.

### Redirects and keys

- A redirect within the provider's origin (scheme, host and port) is followed with the key. After a 307 or 308 the request keeps its method and body. After a 301, 302 or 303 it becomes a GET. Browsers do not say where a redirect leads, so there it is an error.
- A redirect to another origin, also from http to https, is an error with the code `redirect`. Neither the key nor the request goes there.
- A finished result at one of the provider's content paths is fetched with the key: `/api/generate-video/content`, `/api/images/content`, `/v1/audio/content` and `/v1/media/content`. If it leads to a file host, that link is the result, and the key does not go there.
- Other API addresses in an answer are never fetched. The step fails with `download`.
- Hosted files in your graph are fetched without the key.
- A download follows up to 20 redirects, to other hosts too. When it starts at a public host and leads to one of [your own computer or network](SPEC-format.md#public-links), it stops there with `download`, and that host is not asked. At the 21st redirect it is `download` too. The same address may come more than once. A link that starts at your own computer or network may lead anywhere. In a browser the browser follows the redirects.

### Size

A request body holds about 4.4 MiB, and an audio file to transcribe 3.5 MiB. A picture that is too large is made smaller. Anything else over the limit is refused with `body-too-large` before it is sent, with a message that names the step that helps: Trim video or Trim audio. A clip given to an input step is refused before the run when it is over the limit, unless nothing in the graph is a paid step or it only feeds steps that make something smaller of it: `trim`, `mixaudio` (any of its ports) and `lipsync` for a sound, `trimvideo`, `extractaudio` and `vframes` for a video. Results have no size limit.

The pictures of a request go out as they are when each of their data URLs has at most 4,482,662 characters (the limit less 128 KiB for the rest of the request) and the whole request is within the limit. Otherwise they are made smaller. Links are never touched.

**The room.** It is 4,482,662 characters, less what goes out inline beside the pictures: the clip and the references of `vedit`, the sound of `lipsync`, the sound and the clip of `llm`, a mesh for `model3d`. The texts of `llm` and `vision` count too, in bytes as they stand in the JSON. Those can be whole documents.

**The share of each picture.** Several pictures get equal shares of the room: the pictures of `edit` and `llm`, the first and last one of `ivideo`, the character and the keyframe of `vedit`, the views of `model3d`. A picture that needs less than an equal share stays as it is, and leaves the rest to the others. For example, with room for 4,400,000 characters and pictures of 400,000, 5,000,000 and 6,000,000, the first stays and each of the others gets 2,000,000. Every picture is made from its original, never from a version that was already made smaller.

**How one is made smaller.** The first result that is within its share is used. Any program that reads the picture may scale it here. The [exact rule](#how-pictures-are-drawn) is for the pictures that a local step makes.

1. A picture in which no pixel is see-through becomes a JPEG at its own size, first with a quality of about 92 of 100, then about 80. Whether it is a PNG, a JPEG or something else, and whether the file has an unused alpha channel, makes no difference.
2. When that is still too large, both qualities are tried with the longer side at 4096, 2896, 2048, 1448, 1024, 724 and 512 pixels. Sides that are not shorter than the picture's own are skipped. The shape stays.
3. A picture with see-through pixels stays a PNG with them. It goes through the same sizes, starting with its own.
4. When one does not even fit at 512 pixels, or when a share is under 16,384 characters, the step fails with `body-too-large` before anything is sent. The same goes for a request whose pictures all have room as they are, but whose other parts are too large.

Encoders differ a little, so near a limit two executors may end up with different sizes.

When the size in pixels changed, the warning `image-resized` gives both sizes. When only the file changed, a progress remark says so. Some pictures are refused instead of made smaller: the one for `inpaint`, because it must match its mask, and references (`ref1…`). `decide` has limits of its own.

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
| `resolution`, `fps`, `num_samples` of a video | a value for the same key in `modelOpts`, else the default in the catalog, else nothing. The provider then picks one, which may cost more. |
| `aspect` of a picture | a value for the same key in `modelOpts`, else the first shape that the catalog lists, or nothing |
| `duration` and `num_samples` of music, `duration` of a remix, `maxTokens` | nothing |

### Media on a wire

- A picture step can pass on all its pictures as a list, on the port `images`. `edit` sends all of them in order, a custom endpoint gets the list, and every other step uses the first.
- A value on a media port that is no link and no file is refused with `invalid-input` before the request.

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

A blank `aspect` goes out as the first one in the list, unless `modelOpts` has an `aspect_ratio`. A chosen one wins over that copy. The last four are left out when blank, and also when `modelOpts`, a LoRA or an AIR model has already set that key. A size always goes out: as it was saved when nothing lists the sizes.

**Video** (`tvideo`, `ivideo`, `vedit` and `lipsync`). The keys are in `supported_parameters.parameters`. The first one that the row has is used in the request too.

| Field | Keys |
| --- | --- |
| `resolution` | `resolution` |
| `aspect` | `aspect_ratio`, `orientation`, `resolution_ratio` |
| `duration` | `duration`, `seconds` |
| `fps` | `fps`, `frames_per_second` |

- `tvideo`, `ivideo` and `vedit` send their LoRAs only when the row, if there is one, has a parameter whose name starts with `lora_url`, in any case. Otherwise the links are not checked either.
- `tvideo` and `ivideo` send a chosen aspect and length even when the row lists none, as `aspect_ratio` and `duration`, just as they were saved.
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

- Where the table gives a list, a value in it goes out in the spelling of the list. Spaces around it do not count. The default is not sent, and any other value is left out.
- A list of formats or languages that is empty, or holds something other than text, counts as not there.

**Text** (`llm`). A row whose `capabilities` do not have `reasoning` leaves `reasoningEffort` out. Where the row has `reasoning_efforts`, a list that is not empty, the effort is one of them, and `medium` is the default, or the first one in a list without it. `default` always means that no effort is sent. Without such a row the effort goes out as it was saved.

**Number of samples** (`tvideo`, `ivideo`, `vedit`, `lipsync` and `music`). Every sample is billed.

- The name in `pricing.multiplier_parameter` is the key in the request and the name of the field in the graph, `num_samples` as a rule. Without that name the model has no such setting.
- It goes out as a whole number, halves rounded up, held to `multiplier_min` (at least 1) and `multiplier_max` in `pricing`, or else to the `min` and `max` of the parameter with that name in `supported_parameters.parameters`.
- The default is `multiplier_default`, or else the parameter's. A video step sends it when the field is blank and `modelOpts` does not have the key. `music` never sends it.
- Without a row only models whose id starts with `mirelo-ai/sfx2` get a number: `num_samples`, 1 to 4, default 2.

**Values from a list.** This holds for the size and aspect of a picture, whose default is the first in the list, for the effort above, and for the four settings in the video table.

- The list is what `options` has as `value`, as text, without blank ones. Without options, a parameter with a `min` below its `max` lists `min`, `min + step` and so on up to `max`, rounded to three decimals. A missing `step` is 1.
- A value in the list goes out: a saved number as a number, text in the spelling of the list. Spaces around it do not count, and `3.0` is `3`.
- Any other value is replaced by the default. If the default is `auto`, pixels such as `1536x1024` become the listed ratio of exactly that shape, when there is one.
- If the default is missing or not in the list, the listed shape closest to the value is taken: for the shapes a and b, each width ÷ height, the one with the smallest |ln(a ÷ b)|. `square`, `landscape` and `portrait`, in any case, are 1, 3 ÷ 2 and 2 ÷ 3. If there is no shape to compare, it is the listed value whose first number is closest to the first number in the value, else the first in the list. The earlier one wins a tie.
- The default goes out as text, also when the catalog has a number.
- A range of more than 120 steps, `(max − min) ÷ step`, is no list. The value then goes out as a number: the one that the text starts with, held to the range, moved to the nearest step from `min`, with as many decimals as `step` has. Text that starts with no number is the default, or `min` without one. The default goes out as a number too.
- A parameter with neither options nor a range takes any value as it was saved, and its default as it is in the catalog.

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
| The row of the model does not list the setting. The editor does not show it there either. The same goes for `lyrics` and `instrumental` of a sound effect. | No |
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

- `llm` sends the system message, then the prompt. With media, the content of the user message is a list in this order: the text, the pictures by port number (`image_url`), one sound (`input_audio`), one clip (`video_url`). Without media it is plain text. Temperature is 0.8 unless set.
- `maxTokens` goes out as `max_tokens`, cut to a whole number. `format: JSON` asks for a JSON object. `reasoningEffort` goes out [when the model takes it](#settings-that-only-some-models-take).
- The answer is passed on exactly as it came. An empty answer is a result. A missing one is `empty-result`.
- With `showThinking`, the model's thoughts stand before the answer in a fenced block.
- `vision` sends one picture and a question, by default `Describe this image.`

#### Sounds and clips for a chat model

| Part | Carries |
| --- | --- |
| `{"type": "input_audio", "input_audio": {"data", "format"}}` | the base64 bytes, never a link. A hosted sound is downloaded first, without the key. |
| `{"type": "video_url", "video_url": {"url"}}` | an `https` link or a `data:` URL as it is. Any other link, such as `http`, is downloaded without the key and inlined as a `data:` URL. |

- `format` is the second half of the media type: `audio/mpeg` is `mp3`, `audio/x-wav` and `audio/wave` are `wav`, and others are kept, so `audio/ogg` is `ogg` and `video/webm` is `webm`.
- Only a type that starts with `audio/` or `video/` counts. Any other, such as `application/octet-stream`, or none, is replaced by the sound or video type that [the first bytes](SPEC-report.md#file-endings) show, also in the `data:` URL of a clip.
- When neither says what it is, `llm` refuses it with `invalid-input`.
- The `data:` URL of a sound or a clip may have 4.4 MiB of characters. A longer one is `body-too-large`.
- What the graph holds itself is checked before the run, the rest before the request.

### Decide

| `mode` | Needs | Result on `text` |
| --- | --- | --- |
| `pick` (default) | two or more pictures | `image 2`, for example. That picture is on the port `image`. In the other modes the port has the first picture that was wired in. |
| `choose` | two or more lines in `options`, 255 at most (`invalid-setting`) | the chosen label |
| `score` | two to ten lines in `levels`, worst first. More are `invalid-setting` | a number from 1, with up to two decimals |
| `yesno` | text, a picture or a question | `yes` or `no` |

- An answer that is not an object, or lacks what the mode reads, is `empty-result`. It was paid for.
- `pick` asks twice, the second time in reverse order, and averages the answers. That is two prices.
- Pictures are made smaller to fit the model's limits, as JPEG on white. Colours count by their opacity, as in [the rule for drawing](#how-pictures-are-drawn), so a cut-out gets no dark line.
- The limits are `decision_input` of the model's row in the [catalog](#catalogs), under `decision` or else under `chat`. The first row with `decision_input` counts.
- The id of a retired model is replaced by its [successor](SPEC-format.md#older-files) before anything else is looked up: on load, and again when it comes from a wire or a setting. Reports and requests name the successor.
- The port `decision` has the details as compact JSON: `mode`, `model`, `cost`, `rows`, and, depending on the mode, `yes`, `pick`, `score`, `levels` and `confidence`. `branch` is there only when the step branches.

### Pictures

- `image` sends model, prompt, size and the number of pictures (`variations`). `sel` picks the one on the port `image`, counted from 0. All of them are on `images`.
- `edit` sends its pictures in port order. The order can carry meaning: for a try-on model, `image` is the person and `image2` the garment.
- `inpaint` [draws](#how-pictures-are-drawn) the mask on black at the size of the picture. White is repainted.
- All three send the [settings that the model takes](#settings-that-only-some-models-take).
- `modelOpts` adds the model's own keys. It cannot replace the model, prompt, size, count, picture or mask.

### Video and 3D

- All of them but `model3d` send the [settings that the model takes](#settings-that-only-some-models-take).
- `tvideo` and `vedit` send `ref1…` as references in port order.
- `ivideo` sends `image` as the first picture. `endframe`, when wired, is always sent as the last one, in place of a `last_image` in `modelOpts`.
- `vedit` sends the clip, and `keyframe` with `keyframeTime` in seconds. `background` must be a public `https` link, with MP4 output.
- `lipsync` sends the sound and a portrait. Some models need no portrait. The catalog says which. It sends no LoRA, so LoRA fields that are left over from another type are neither sent nor checked.
- A `lipsync` answer that asks for a left and a right track ends the step with `unsupported-model-input`. The message says that the model wants two separate audio tracks, because a mono clip would not help.
- `model3d` sends a picture, a prompt or a mesh, depending on the model. Without a model it uses `tripo3d/v2.5`, which takes a picture only.
- What a 3D model takes is in its catalog row: `3d` among the input kinds is a mesh. Without a row, or with one that names no input kinds, this is known: `hyper3d/rigging` takes a mesh or a picture, `hyper3d/lowpoly` all three, `tripo3d/segment` a mesh, `tripo3d/v2.5` a picture, and `wavespeed-ai/hunyuan-3d-v3.1-rapid` a prompt or a picture. Any other model may get a prompt, a picture and a wired mesh.
- A wired mesh goes out as `model_url`. A model that takes one needs it, or the step ends with `missing-input`. Only `hyper3d/lowpoly` also builds from a prompt or a picture: it needs a mesh only when `modelOpts` has `input_mode` set to `mesh`. A wired mesh sets its `input_mode` to `mesh`, whatever is saved.

### Sound

- `music`, `remix` and `tts` send the settings that are filled in and [that the model takes](#settings-that-only-some-models-take). `speed` 1 is not sent, and `instrumental` only when it is a yes. `extraJson` is added last and can replace any of them, `model` too. Keys that order several songs are removed, because the step keeps one.
- Models with an id that ends in `/generate-song`, `yue2-3b/text-to-music` or `yue2-3b/music-to-music`, in any case, need lyrics, in a `music` and in a `remix` step. When `extraJson` has the key `lyrics`, that value counts, else the field. A blank is refused with `missing-input` before anything is sent. Lyrics that arrive by wire are judged when they arrive.
- `cleanvoice` needs a public `http(s)` link. The provider cannot read an inline file.
- `transcribe` sends the sound as a file. `language` is `auto` unless set.

### Long prompts

Some picture, video and sound models limit the length of a prompt. The executors know the limits that were measured, read those of sound models from the catalog, and learn one from a rejection for later runs of the same loaded workflow. A longer prompt is cut at the end of a sentence or word. `promptTrims` in the report lists each cut. A rejected request is not sent again.

### Media that a model does not take

| Wired media | What happens |
| --- | --- |
| The catalog says that the model cannot take this kind: a picture for `llm`, `vision` or `decide`, a sound or clip for `llm`, a portrait for `lipsync`, a character image for `vedit`, a picture for `model3d` | Refused with `unsupported-model-input` before anything is paid |
| Extras: references or a keyframe that the model does not list, pictures over its limit, a mesh for a model that builds from scratch | Left out, with the warning `input-dropped` |
| The model is not in the catalog, or there is no catalog | Sent, also a mesh, unless the model is [known](#video-and-3d) to build from scratch. References go out in the way that is known for the model family. |

## Catalogs

A catalog is a saved list of what the models support. You supply it with `--catalog FILE`. The executors never fetch one. Without it nothing that depends on a model is checked, and [some settings](#settings-that-only-some-models-take) are left out with a warning. A model that is not in it is treated as unknown.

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

## Local media

### Programs that local steps need

PNG pictures, PCM WAV sound of any length and matching MP4 clips (`combine` with `dedup` off) need no other program. The sprite steps never do.

| Step | Always needs |
| --- | --- |
| `extractaudio`, `soundtrack`, `mixaudio` | `ffmpeg` |
| `vframes` | `ffmpeg`, `ffprobe` |
| `trimvideo`, `combine` with `dedup` on, which is the default | `ffmpeg`, `ffprobe`, an H.264 encoder |
| `depthshift` | `ffmpeg`, an H.264 encoder |
| `render3d` | Chromium or Chrome. For a video also `ffmpeg` and an H.264 encoder. |
| `lettering`, and `qr` unless its `look` is `plain` | Chromium or Chrome |
| `upload` whose picture is a Texture maker recipe | Chromium or Chrome |
| `resize`, `mask`, `qr`, `inpaint`, `composite`, `depthshift`, `decide` with an [SVG](#svg) | Chromium or Chrome |

- Other formats need `ffmpeg` and `ffprobe` on `PATH`, version 4.4 or later. A step that finds them missing fails with `missing-tool`.
- Chromium is found on `PATH`, in Playwright's folder, or at the path in `NANOODLE_CHROME` or `CHROME_PATH`. When a `qr` lacks it, the message also names the `look` that does without: `plain`.
- The H.264 encoder is `libx264` when ffmpeg has it, then OpenH264, then an encoder of the graphics card or system. Each is tried on a test picture first.

### What the steps do

| Step | Behaviour |
| --- | --- |
| `resize` | `fit` keeps the shape and never enlarges. `fill` covers the box and cuts both sides equally. `exact` ignores the shape. A PNG stays a PNG. Other pictures become JPEG, black where they were see-through. At most 8192 pixels a side. |
| `vframes` | 1 to 48 pictures. From the end, `frame1` is the last picture and each next one is what is on screen `gap` seconds earlier. From the start, each is the first picture at or after its time. `stride` counts pictures instead and wins over `gap`. `startSec` and `endSec` are inclusive. A wire from `frame5` raises a lower count to 5, `0` too. Without such a wire a count outside 1 to 48 is refused as it was given. |
| `combine` | Clips play in port order. The first clip sets the size, as it is shown. Others are fitted with black bars. `dedup` leaves out the first picture of each later clip, and its sound. Pictures keep their times. One clip with sound gives the whole video sound. |
| `soundtrack` | Replaces the sound. The pictures, their times and their shape stay as they are, and the sound ends where the last one ends. `loop` repeats a short sound. `keepSound` [adds the new sound to the video's own](#adding-sounds-up). |
| `mixaudio` | One WAV from several sounds, `together` or in `sequence`. See [adding sounds up](#adding-sounds-up). |
| `trimvideo` | A part of a clip, made small enough for a request or fitted into a size, as an MP4. See [trimming a video](#trimming-a-video). |
| `trim`, `extractaudio` | 16 kHz mono WAV from `start`. A `trim` without a length takes 30 seconds, an `extractaudio` everything. |
| `composite` | Two or more pictures as a PNG: stacked (`over`), side by side (`row`), in a grid (`grid`) or [all on the first one](#pictures-on-the-first-one) (`layer`). At most 8192 pixels a side. |
| `depthshift` | A seamless loop from a picture and its depth map. |
| `slice-3d` | Layers of a GLB, a self-contained glTF or a Gaussian PLY as one strip, with a layout and a preview. With `frames` above 1, one strip per pose of the animation `clip`. A PLY has no animation: `frames` above 1 or a `clip` is `invalid-setting`. |
| `sprite-stack-render` | Draws the strip as a turned stack. An animated strip or `turntable` also gives a video. |
| `render3d` | A picture or a turntable video of a GLB or a self-contained glTF. For a video a `transparent` background is drawn as `#000000`, so that soft edges blend into it. |
| `mask` | A [black and white picture](#masks) of what is solid or bright in another one, for `inpaint`. A PNG of the same size. |
| `qr` | A [QR code](#qr-codes) in black and white or grown out of two materials, alone or on a picture. The other looks are a JPEG. Black and white is a PNG, but a JPEG on a picture that is neither a PNG nor an SVG. Alone it is 1024 × 1024 pixels. |
| `lettering` | Words cut from one material and sewn on another. A JPEG of 1024 × 1024 pixels. |
| `upload` | Hands on its picture. A Texture maker recipe is drawn first: a JPEG of 1024 × 1024 pixels for `size` 1024, otherwise of 512 × 512. |

The rotation that a camera stored in a picture or clip is applied, as in a browser. The one in a WebP is not, because browsers ignore it. The pixel shape of a clip counts in `vframes` and `combine`: pixels come out square. Of an animation, the first picture is used. A file that cannot be read, a video without sound and a start past the end have the code `media-failed`.

A step's time limit, the run's limit and Ctrl-C stop the programs that a step started. However a step ends, no program of it keeps running and its temporary files are removed, also the folder that Chrome leaves in the temporary folder when it is killed. A step that draws in Chromium also ends after two minutes, with `timeout`.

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
- **`resize`** works out the new size from this one and draws the SVG at the new size, so that edges stay sharp. `fit` does not make it larger. The result is a JPEG on black, and no other program is needed.
- **`inpaint`** needs an SVG source only for its size, and sends it as it is. An SVG mask is drawn at the size of the source.
- **Other local steps and `decide`** draw it at its own size, at most 8192 pixels a side, and go on as with a PNG.
- **Chromium** draws it, on `page.html` in the package's `page-assets` or `page_assets` folder. The `README.md` there describes its jobs `svgSize` and `svgPicture`. No script in it runs. Nothing is fetched for it and no file is read: links to pictures, styles and fonts stay empty. HTML inside it is drawn, as in the editor. Letters come from the fonts of the computer.
- **Without Chromium** the run is refused with `missing-tool` when the step is sure to get an SVG: a `data:` URL in the step itself or in an `upload` that is wired to it, given with `--input` or saved, or the port `image` or `images` of an `image`, `edit` or `inpaint` step whose model makes nothing else. Those models are `ideogram/vector` and `recraft-ai/recraft-vectorize/image-to-vector`. In any other case, also for a link, the step fails with `missing-tool` when the SVG arrives.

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

**Recipes.** The picture of a [recipe](SPEC-format.md#texture-maker-recipes) is used wherever a saved picture would be: a saved picture, `--input` and a wire win over it, a wired blank does not bring it back, and a blank `--input` keeps it unless the step is `optional`. Chromium is looked for before the run only when the recipe is sure to be drawn. Equal recipes in several steps of one run are drawn once.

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
