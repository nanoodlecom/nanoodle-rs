# The loop page for Game, Draw 2D, Build 3D, Animated, Skeleton, Local Skeleton, Moveset, Face Rig, Lip Sync 3D and game assets

In Game, Draw 2D and Build 3D a chat model writes a program, the step plays it, and the model repairs it. Animated edits keyframes with Patchling. Skeleton runs one Patchling edit for the joint measurements. Moveset runs the local ParticleGAN generators without any chat calls. The loop page contains all of the logic for
the prompts, the playtests, the repairs, the report and the finished files. nanoodle-js runs the same code directly. An executor
in another language runs the page and answers its questions.

`page.html` is written by `node scripts/makers-page.mjs` in nanoodle-js, from `src/makers-page.mjs` and what it imports. Do not
edit it. `--check` says whether it is current. nanoodle-py and nanoodle-rs get this folder from `conformance/sync.mjs`.
`tests/harness/loop-page.mjs` in nanoodle-js is a complete driver, with every check described here.

Animated uses the same runner to edit a JSON keyframe file with Patchling. The page that
plays this step runs only the kit, with the GLB and keyframes as data. It checks the
exported file for motion and asks for another edit only if a check fails.

Face Rig edits a placement plan with Patchling in one step-model call. It previews a GLB and its poses.
Lip Sync 3D decodes the wired voice and drives a fitted GLB locally. It has no chat budget.
Both return the portable controls as JSON text alongside the rendered files.

## Two browsers

| | The loop page | The pages that are played |
| --- | --- | --- |
| What runs there | `page.html`, our own code | Code that a model wrote. Treat it as hostile |
| Browser | A Chromium of its own | Another Chromium, started when the page sends `open` |
| Pages | One, for the whole step | A new page in a new browser context for every play |

Use the same rules for both:

- Chromium is the one that `render3d` uses, and is looked for in the same places. Without it the step fails with `missing-tool` before the first step that costs money.
- Chromium's sandbox is on. It is off only with `NANOODLE_CHROME_NO_SANDBOX=1`. Playwright turns it off by itself: pass `chromium_sandbox=True`. When the sandbox cannot start, the step fails with `missing-tool`.
- Every request is refused, except the one for the page itself. Give the page its text by answering that request (`Fetch.fulfillRequest`, or a Playwright route), at `http://makers.invalid/` and `http://game.invalid/`, with the type `text/html; charset=utf-8`. Use exactly these addresses: the errors of a played page name its own, and the chat model reads them.
- These flags stop what does not come as a request: `--host-resolver-rules=MAP * ~NOTFOUND`, `--webrtc-ip-handling-policy=disable_non_proxied_udp` and `--force-webrtc-ip-handling-policy=disable_non_proxied_udp`. Popups and WebSockets do not pass through request interception, and the first flag stops those. The others stop WebRTC: full Chrome knows one name, the headless shell the other. nanoodle-js also passes `--headless=new --no-first-run --disable-background-networking --mute-audio`.
- Leave names with a key, token or password out of the environment that Chromium gets. The page gets no key, no address and no path. Its settings are in `start`, and nothing else is told to it.
- Do not put either page on a server that other programs can reach. When a page is too large for your driver to pass on in a message, the driver may fetch it from a random address on `127.0.0.1` that is gone right after. The page still runs at its own address, never from there. Do not pass `--remote-allow-origins`, with which a page could give orders to its own browser.
- When the step ends in any way, close both browsers and delete their profiles. On Ctrl-C, SIGTERM, a step limit or a run limit, do that at once. Do not wait for an answer of a page. Chrome also leaves a folder `org.chromium.Chromium.*` in `TMPDIR`: point `TMPDIR` of Chromium at the profile, if the path of the socket in it stays under 108 characters.

## Talking to the loop page

Everything goes through `Runtime.evaluate`, with `awaitPromise: true`, `returnByValue: true` and `allowUnsafeEvalBlockedByCSP: false`. In Playwright, `context.new_cdp_session(page)` sends it. An answer with `exceptionDetails` is an error. The page never calls out. The driver can call these methods on `window.__makers`.

| Call | Answer |
| --- | --- |
| `checkGameNetworks(start, ports)` | Returns `{}` on success or `{error: {code, message}}` on failure. This synchronous check runs before the first paid request. |
| `start(job)` | Nothing. The step begins. |
| `next(wait = true)` | The new messages, as the text of a JSON list. Waits for the first one. With `false` it answers at once, perhaps with `[]`. Without it, `[]` is a fault of the page. |
| `take(number, from)` | A piece of a long text, from this character on. At most 4 MB. |
| `answer(id, part, last)` | Nothing. `part` is a piece of the JSON text of the answer to question `id`. `last` is `true` with the last piece. |
| `hear(id, text, reasoning)` | Nothing. How far a streamed chat answer has come. |

Use `checkGameNetworks` only for a Game step that will run, with a known local page and at least one
trained input certain to arrive. A blank game wire leaves the saved page in place. A pending game wire
may replace it, so wait for its result. Skip the check unless the decoded page contains both
`<script id="nanoodle-files-networks">` and `;const trained=`. Pass the HTML or its `data:` URL as
`start` and the list of occupied trained port names as `ports`. A new wire replaces the saved network
of the same name. The combined limit is four. Send large values in pieces as described below.
The check reads the page as data. It never opens a URL, runs the saved code or starts a maker job.

1. Load the page and wait until `window.__makers` is there.
2. Call `start`.
3. Call `next`. Do what each message says, in order. Repeat until the message `end`.

Several questions can be open at once. An executor may answer them one after the other or side by side. The result is the same.

**Sizes.** Chromium drops a connection that gets more than 100 MB in one message. Cut the JSON text of an answer into pieces of at most 16 million characters. Pieces of 1 million were the fastest with Playwright. Playwright also takes long over a large page: on a busy computer a second for 10 MB and up to a minute for 70 MB, and all other calls wait behind it. Send such pages one by one, and do not count that time as time that the loop page takes. The other way, the pictures of a chat request come in one message, so allow your DevTools client messages of 100 MB. A long text of the page has the form `{ "text": 7, "length": 83886080 }`. Call `take(7, 0)`, then `take(7, n)` with the `n` characters that you have, until you have `length`. It is always ASCII. `TEXT` in the tables below stands for this form.

**Text.** Write JSON with everything outside ASCII as `\u` escapes when you can, because the text of a model may hold half of a surrogate pair.

**Time.** Fail the step when a call takes longer than 60 seconds, because the page only computes. Only `next` may take longer, while a question is open.

**Cost.** In nanoodle-js, a small game takes 0.3 seconds longer in the loop page than without it. With 60 MB of video it takes 10 seconds longer, and Chromium and Node.js together need 1.3 GB more memory for a moment.

### The job

```json
{ "type": "game", "model": "some/model", "prompt": "a frog crosses a pond", "rounds": null, "effort": null, "sees": true, "ports": ["image", "image2", "mesh", "vid1", "audio", "game"] }
```

| Key | Value |
| --- | --- |
| `type` | `artdirector`, `spellforge`, `livingworlds`, `game`, `draw2d`, `build3d`, `trainnet`, `animated`, `skeleton`, `localskeleton`, `moveset`, `facerig`, `lipsync3d`, `circuit`, `case` or `program` |
| `circuit` | Circuit, Case and Program only. The text that is wired to the port `circuit` |
| `pasted` | Case and Program only. `true` when that wire comes from a step that is no Circuit, such as a Text. Left out otherwise |
| `moves`, `take`, `speed` | Moveset selection, variation and playback speed |
| `model` | The chat model of the step |
| `prompt` | The wired text, else the field, without spaces around it |
| `rounds` | The setting as a number, `null` when it is empty or no number. The page applies the default and the limits |
| `take`, `strength`, `expression`, `blink`, `dialogue`, `cues` | Lip Sync 3D only. The variant, gain, mood, automatic blink setting, optional English dialogue and cue JSON text |
| `training` | Train Network only. The setting as it stands in the step: `quick`, `normal` or `long` |
| `clip`, `duration`, `loop` | Animated only. The requested name, seconds and loop setting, defaulting to `Motion`, 2 and true |
| `effort` | The setting `reasoningEffort` as it stands in the step, or `null` |
| `sees` | Whether the model takes pictures: `false` only when the catalog says so |
| `networks` | Optional for Game. A map from `collision`, `effects`, `steering`, `voice` and `trained`, `trained2`… to the JSON text of the corresponding Network step. They travel in the job: a recipe is short, and a network of Train Network has about 120,000 characters. The loop page holds the generators, validates each text and supplies only the selected helpers in the game's HTML. |
| `ports` | The ports that bring a file: `image`, `image2`…; `mesh`, `mesh2`…; `vid1`, `vid2`…; `audio`, `game`, `drawing`, and `network`, which brings text. A saved game in the field `game` counts as the port `game`, unless one is wired |

### The questions

Each has an `id`, a whole number. Answer with `{ "value": … }` or `{ "error": { "code": "http" } }`. `code` is the code of your error or `null`. The error's words can hold an address or a path, so the page does not get them. Keep your error by the `id`. [Below](#the-end) is what to do with it.

| Message | What it wants | Value |
| --- | --- | --- |
| `{ "type": "file", "port": "vid1" }` | What came in on this port | A list with the file as a base64 `data:` URL, or with all of them when the port brings several. Load a link first. For `game` it may also be the text of the page, when it starts with `<`. For `network` it is the wired text as it is |
| `{ "type": "picture", "port": "image" }` | A picture, made small enough for a request, as for other steps with pictures. The remark calls it "game picture" in a `game` and "reference picture" in the others | A list of prepared data URLs. Send `{ "file": ORIGINAL, "picture": PREPARED }` in place of a URL when the two differ. The page can measure the original and keep it for a game or drawing while the model sees a small view. |
| `{ "type": "open", "three": false, "size": 0 }` | Start the browser for the plays. `size` is the number of characters of the files in a page. Over 78,000,000, fail with `body-too-large`: a page goes to Chromium in base64, and in one message. `three` is `true` when the pages draw in 3D: use `--use-angle=swiftshader --enable-unsafe-swiftshader` instead of `--disable-gpu` then | `null` |
| `{ "type": "stills", "video": TEXT }` | What is in a video, a `data:` URL. Give ffmpeg the bytes as a file | `{ "width", "height", "seconds", "sound", "stills" }`, described [below](#stills-of-a-video) |
| `{ "type": "play", "page": TEXT, "method": "view", "args": ["map"] }` | Play a page | The result, as JSON **text**, or `null` when there is none |
| `{ "type": "chat", "model": "step", "effort": "low", "stream": true, "messages": […] }` | One chat request | The text of the answer |
| `{ "type": "kit", "job": { "do": "circuit", "code": TEXT }, "mesh": TEXT }` | Circuit and Case only. One job for the circuit kit | The answer of the kit, an object |
| `{ "type": "kit", "job": { "do": "parts", "queries": ["pdm microphone"] } }` | Circuit only. A search for parts, before the design | The answer of the kit. When it fails, the step goes on |

**Play.** `page.text` is a number for the page in base64. The same number is the same page: keep the two newest, so that a game travels once. Open the page as described above, wait until `window.__kit` is there, and evaluate `Promise.resolve(__kit[method](...args)).then(JSON.stringify)`, here without `allowUnsafeEvalBlockedByCSP`, as nanoodle-js does. Pass the text on as it is, and do not trust it. After 120 seconds the play has failed: close its context and answer `{ "error": { "code": null, "message": "the page stopped answering (an endless loop?)" } }`. This is the only question whose error has a `message`, because the chat model is told of it. A `code` says that the fault is not in the page, and the loop then asks for no more repairs: send `media-failed` when the browser itself has ended, also for each later play, and `null` for all that a page can do wrong. When the played page throws, the message is `exceptionDetails.exception.description`, or `exceptionDetails.text` without one. It must not hold an address or a path of yours. The page is 1100 × 700, without the bars of a full Chrome (`Emulation.setDeviceMetricsOverride`).

**The circuit kit.** A program outside this folder. Start `node kit.mjs` for each job, in a process without keys in its environment. Write the job as one line of JSON, with `mesh` as its key `mesh` when the message has one, and read one line of JSON. Its README has the jobs. Pass the answer on without its key `error`. With `error`, or without an answer after 5 minutes, fail with `media-failed` and give the words as `message` too. Keep the newest `code` of a job that is not the wired circuit, and before there is one the newest answer of the `step` model. It was paid for, so it goes into the error as `text` when the step is stopped or fails without one. Before the first paid step of a run, ask it `{ "do": "hello", "step": "circuit" }`, or `"case"` for a Case, and end with `missing-tool` when that fails.

**Game assets.** All fields are top-level job properties. Art Director sends one text-only `step` chat, no stream or repair, with low effort and temperature zero. It needs no `file`, `open` or `play` and returns only `plan`. Its target names the corresponding local maker. Local jobs never chat. Their only possible `file` is `image`. Open the rendering host once, with `three` false for Spell Forge and true for Living Worlds. The optional `palette` method precedes `preview`. All return `image`, `sheet`, `report` and `plan`. Spell Forge also returns `layout`. Living Worlds also returns `model` and the JSON text `map`.

**Chat.** `model` is `step` for the model of the step, and `repair` for `tencent/hy4-flash`. The bodies are in `docs/SPEC-engine.md`, "The chat requests of Game, Draw 2D, Build 3D and Animated". `effort` is what to send as `reasoning_effort`, `null` for none: the page has read the setting. For `repair` it does not count. With `stream`, ask for a streamed answer if you can, and call `hear` with all of the text and all of the model's thinking so far, at most five times a second. Call `next(false)` after it when you do one thing at a time: it brings the live reports. Without streaming, only give the answer.

### The remarks

| Message | What to do |
| --- | --- |
| `{ "type": "progress", "message": "playing it…" }` | Report it as `node-progress` |
| `{ "type": "live", "info": { "stage": "write", … } }` | Report it as `node-live`. Pass on the keys that `docs/SPEC-report.md`, "Progress events", lists and no others, and `picture` only as a `data:image/` URL |

### The end

`{ "type": "end", "outputs": { "image": TEXT, "report": "finished: …" } }`: the step is done. Files are long texts, `data:` URLs. `report` and `layout` are plain strings. A picture that did not come out is missing or `null`.

`{ "type": "end", "error": { "message", "code", "from" } }`: the step has failed. Circuit and Case can add `text`, what the model wrote. It belongs in the error of the report. When `from` is the `id` of a question, raise your own error from there, with its status, address and price, and use `message` for its words. Otherwise raise a new one with this `message` and `code`.

The page does not know the words of your errors, and leaves a mark such as `[[error 7]]` for those of question 7. Put them there in two places only, because a model may write such a mark too:

- `message` is this mark and nothing else: all of the words.
- `report` ends with a line `stopped early: [[error 7]]`: the first 240 characters.

## What the executor must refuse

The page is our code. It also reads what models wrote, so do not trust it either. When it breaks one of these rules, fail the step without doing what it asks, and without another chat request. What was paid for stays in the report.

| Rule | |
| --- | --- |
| Messages | Only the types above, with values of these types. Other keys are ignored. At most 100,000 in a step, and each piece of a long text counts as one |
| Files | Only ports from `ports`, each one once. `picture` only for `image`, `image2`… Never an address or a path |
| `open` | Except for Art Director and `program`, which open nothing, once before any play or chat. None of them follows one that failed |
| Methods | Local game assets use `palette` and `preview`. `game`: `info`, `basics`, `view`, `play`, `replay`, `sheet`, `survey`. `draw2d`: `drawing`, `survey`. `build3d`: `sculpture`, `survey`. `trainnet`: `survey`, `examples`, `dataset`. `animated`: `survey`, `animate`. `skeleton`, `localskeleton` and `moveset` use `humanoid`. `facerig`: `preview`. `lipsync3d`: `decode`, `preview`. `circuit`, `case` and `program` play nothing |
| Kit | Only for `circuit` and `case`. `do` is `contract`, once, with the step's own type as `step`, or the step's own type. For `circuit` also `parts`, once, with `do` and `queries` as its only keys: at most 8 texts of at most 60 characters. `hello` is for you alone. Keys of the others: `do`, `step`, `code`, `circuit` and, for `case`, `mesh` |
| Chats | None for the local assets. Art Director accepts at most one. For the other steps, one at a time, and in all at most 1 + 2 × rounds, for `circuit` and `case` 5 more, for `program` 4 more. Rounds are the setting within its limits (default 3 and at most 8 for `game`, 4 and 8 for `circuit`, `case` and `program`, 2 and 6 for the others), and at least 1 here. For `animated`, at most 1 + rounds, allowing 0 rounds, on the step model only. `facerig` permits one on the step model. `skeleton` requests one fit. `lipsync3d`, `localskeleton` and `moveset` run locally with no chat |
| Chat body | Only `messages` and `effort` come from the page. `effort` is the setting of the step as it stands, or one word of at most 20 letters, digits, `-` and `_`. A message has `role` (`system`, `user` or `assistant`) and `content`: text, or a list of `{ "type": "text", "text" }` and `{ "type": "image_url", "image_url": { "url" } }`. The `url` is a `data:` URL, so that nobody is sent to an address |
| Videos | A `data:` URL |
| Long texts | At most 536,870,912 characters, more than a page can hold in one. `take` gives exactly `length` characters |
| Outputs | For the four asset steps see **Game assets** above. `game`: `game`, `image`, `map`, `cast`, `report`. `draw2d`: `image`, `sheet`, `layout`, `report`. `trainnet`: `network`, `preview`, `image`, `sheet`, `guide`, `report`. `build3d`, `skeleton`, `localskeleton`, `moveset` and `animated`: `model`, `image`, `sheet`, `report`. `facerig` also returns `controls`. `lipsync3d` adds `audio` and `cues` to the Face Rig outputs. `circuit`: `board`, `schematic`, `model`, `files`, `parts`, `netlist`, `circuit`, `report`. `case`: `model`, `image`, `files`, `report`. `program`: `program`, `simulation`, `report`. `files` is `application/zip`. Both `controls` and `cues` are strings. Files are base64 `data:` URLs of the type `text/html` (`game`, `preview`, `simulation`), `model/gltf-binary` (`model`), `audio/*` (`audio`) or `image/png` and `image/jpeg` |

## Stills of a video

| Key | Value |
| --- | --- |
| `width`, `height` | The size as a viewer sees it. For a clip that is stored lying down and turned, swap the stored sizes |
| `seconds` | The length of the picture track or of the file, whichever is shorter, with two decimals |
| `sound` | Whether it has a sound track |
| `stills` | 16 JPEG `data:` URLs, fewer when the clip has fewer frames. Each shows the middle of its sixteenth of the clip. The longer side is 480 pixels, and both sides are even |

Refuse a playlist first, with `media-failed`: ffmpeg would open the files and addresses that it lists. It is a text that starts with `#EXTM3U` or `ffconcat`, or has `<MPD` (in any letter case) in its first megabyte, before the first zero byte.

nanoodle-js makes them in one go: `ffmpeg -i FILE -map 0:V:0 -vf "fps=16/SECONDS:round=near,scale=480:480:force_original_aspect_ratio=decrease:force_divisible_by=2" -frames:v 16 -pix_fmt yuvj420p -q:v 4 still-%d.jpg`.
A file without a picture track, without a length or without a readable frame fails the step with `media-failed`.
