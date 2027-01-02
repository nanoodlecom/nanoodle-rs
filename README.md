# nanoodle (Rust)

**Run visual AI workflows from Rust or the command line.** Draw a workflow in the
[nanoodle](https://nanoodle.com) editor, save it as `noodle-graph.json`, and run
the same file here, from code or as one binary. Models run at
[NanoGPT](https://nano-gpt.com) with your own key. Many steps are local and free.

The same file runs unchanged with
**[JavaScript](https://github.com/nanoodlecom/nanoodle-js)** and
**[Python](https://github.com/nanoodlecom/nanoodle-py)**.

## At a glance

| | |
|---|---|
| **Package** | `nanoodle` on [crates.io](https://crates.io/crates/nanoodle), with a library and the command `nanoodle-rs` |
| **Needs** | Rust 1.95 or newer and a C compiler to build. Some local steps need FFmpeg or Chromium. |
| **Not in Rust** | Cost estimates and x402 payments. A video job is given up after 60 minutes; the library can change that. [All differences](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-report.md#known-differences) |
| **Siblings** | [JavaScript](https://github.com/nanoodlecom/nanoodle-js) and [Python](https://github.com/nanoodlecom/nanoodle-py): same files, same behaviour |
| **Editor** | [nanoodle.com](https://nanoodle.com) |

To change language, change the command. The rest stays the same:

```sh
npx nanoodle run greeting.json --input "n2.text=reader!" --json
nanoodle-py  run greeting.json --input "n2.text=reader!" --json
nanoodle-rs  run greeting.json --input "n2.text=reader!" --json
```

## Install

The command:

```sh
cargo install nanoodle --locked
nanoodle-rs --help
```

The library, in your project:

```sh
cargo add nanoodle
```

This page describes 0.19.1. `nanoodle-rs --version` shows which version you have, and the
[changelog](https://github.com/nanoodlecom/nanoodle-rs/blob/main/CHANGELOG.md) says what each one added. For work that is not on crates.io
yet, install the current source:

```sh
cargo install --git https://github.com/nanoodlecom/nanoodle-rs --locked
```

The crate changes how `serde_json` orders keys in your whole program.
[Effects on your build](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/DESIGN.md#effects-on-your-build).

## Quickstart (library)

[Download greeting.json](https://nanoodle.com/guide/greeting.json) into your project.
It joins two texts to `Hello, world!`. This program changes the second text and
prints `Hello, reader!`. It uses no key and no model.

```rust
use nanoodle::{RunOptions, Workflow};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let workflow = Workflow::load("greeting.json")?;
    let result = workflow.run(RunOptions::new().input("n2.text", "reader!"))?;
    println!("{}", result.text("Greeting")?);
    Ok(())
}
```

A [longer program](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/DESIGN.md#use-it-in-a-program) shows settings, a time limit, progress
and what to do when a run fails.

## Quickstart (CLI)

```sh
nanoodle-rs inspect greeting.json
nanoodle-rs run greeting.json --input "n2.text=reader!" --json
```

`inspect` lists the inputs, outputs, settings and steps, and never costs anything.
`run --json` prints one report on stdout, which is the same in all three languages.
Without `--json` it prints an older report, with files as `data:` URLs inside it.

| Flag | Meaning |
|---|---|
| `--input KEY=VALUE` | Set an input. `KEY=@FILE` reads a file. |
| `--set KEY=VALUE` | Change a setting, such as `n3.model=flux-pro`. |
| `--json` | Print the shared report, and no progress lines. |
| `--out DIR` | Where files go. With `--json` the default is `./noodle-out`. Nothing is ever overwritten. |
| `--save-step ID` | Also keep the results of a step in the middle. |
| `--env-file FILE` | Read `NANOGPT_API_KEY` from a `.env` file. |
| `--timeout-ms N` | Stop after this time. |
| `--catalog FILE` | A saved list of models, for better checks and for settings that only some models take. |

Exit codes: `0` success, `1` failed, `2` typed wrong, `130` stopped with Ctrl-C. After
Ctrl-C the report still has every finished output and the ids of accepted jobs, which
go on at NanoGPT and are billed.
[All flags, the report and every error code](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-report.md).

A quoted [share link](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-format.md#share-links) works in place of the file.

## API key and cost

By default, models need a key from [nano-gpt.com](https://nano-gpt.com) with balance. **Every run
with model steps spends money.** Loading, inspecting and local steps are free. Nothing
is collected about you, and the key goes only to the provider.

- `costUsd` in the report, `cost_usd` in the library, is what NanoGPT said the run cost.
- `costExact` is `false` when a price is missing, so that the total is a minimum.
- `runId` of a step is the job id of a video, 3D or audio step, also after a failure.
- What is certain to fail is refused before anything is sent.

Library applications can route individual chat, image, speech or transcription
steps to a synchronous API with `Ctx::set_model_endpoint`. The application sets
the HTTPS address and headers and supplies any request or response conversions
with `ModelEndpoint`. Supply any needed model rows in `Ctx::catalog`. Workflows
and CLI flags cannot set these connections. Each endpoint handles only its own
step, without redirects, polling or a fallback to the default provider.
Rows fetched for other steps describe only the default provider, even if
the two providers use the same model ID.

Return the full response in the same request. Chat accepts JSON or a standard
chat completion stream, even without a progress listener. Images accept
`b64_json` or a `data:` URL. Speech accepts bytes or a `data:` URL. Use
`map_response` for other JSON layouts. The executor rejects a media link
from a routed model and never retries a refused transcription as an upload.
An explicit price in the original answer or headers takes precedence over
a converted price. Without either, the total stays a lower bound.

## Try a saved example

[Pick a workflow](https://nanoodle.com/guide/examples/), or use **Save** in the editor.
Look at its inputs and models first. This is free:

```sh
nanoodle-rs inspect workflow.json
```

Each video model has its own names for length, resolution and frame rate. When a saved
setting needs the model’s entry, the run [asks NanoGPT for the list](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-engine.md#when-a-run-asks-for-a-list)
before the first paid request. This lookup is free and sends no key. It also covers
picture and sound settings such as `aspect` and the language of speech.

You can supply a list yourself. For the example below, save
[NanoGPT’s video list](https://nano-gpt.com/api/v1/video-models) as `video-models.json`,
or omit `--catalog video-models.json` to use the automatic lookup. Your entries take
precedence. If a model is missing from both lists, watch for `setting-dropped` warnings.
The model may use a more expensive default.

With the list, a model that cannot work with what you wired is also refused before anything is
paid: one that takes no reference, fewer pictures, or only a public link, or one that
[needs a sound or a picture](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-engine.md#what-a-model-needs)
which the step has no input for.

A wire that brings a text, from a `text`, `split` or `llm` step for example, can set a
length, a shape, a voice or an option of the model, such as `duration`, `size` or
`modelOpts.quality`, and turn a switch such as `instrumental`. The text is [read as a person would](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-engine.md#text-wires-into-settings):
`about 8 seconds` is 8. A run without the list gets it from NanoGPT first, which is free.

**The next command pays for every model step, each time you run it.** It takes the key from
`NANOGPT_API_KEY`. In Bash, the first line reads it without showing it.

```bash
read -rsp 'NanoGPT API key: ' NANOGPT_API_KEY && export NANOGPT_API_KEY
nanoodle-rs run workflow.json --catalog video-models.json --out ./results --json
```

## Supported nodes

| runs | node types |
|---|---|
| local | text, upload (image/audio/video), mupload (3D asset), dupload (PDF or text file), choice, join, split, compare, comment, collisionnet, effectsnet, steeringnet, voicenet |
| local 3D rendering | slice-3d, sprite-stack-render, render3d, lipsync3d, livingworlds |
| local media† | localskeleton, moveset, resize, composite, mask, depthshift, qr, lettering, vlettering, particles, spellforge, animate2d, transitionimage, transitionvideo, vframes, combine, trimvideo, overlayvideo, soundtrack, trim, extractaudio, mixaudio |
| NanoGPT | llm (incl. picture, sound, video and document input), image, edit, inpaint* (all three also make several pictures at once), vision, decide‖, tvideo and ivideo (also from a list of shots), model3d‡, vedit (also new lips for a clip and films from a 3D layout), lipsync, music (also from a picture or a video by public link), remix, tts (also in the voice of a recording), transcribe, cleanvoice§, splitsong§, videosound§, game¶, draw2d¶, build3d¶, trainnet¶, animated¶, skeleton, facerig¶, motiondirector, artdirector |
| custom URL | endpoint (POST to a URL in the graph; no NanoGPT key) |

**composite** joins several pictures into one, **mask** makes a black and white one for inpaint, and
**depthshift** makes a moving video from a picture and its depth map. **qr**, **lettering** and
**vlettering** draw codes and words, as shown below. **split** takes fields out of a JSON answer, or
lines out of a list, and has one output for each. **compare** answers yes or no without a model:
is the number in a text high enough, or is a word in it. Wire its `yes` or `no` into `runIf`, a
port of almost every step, and that step
[only runs](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-engine.md#run-only-if)
for that answer. **dupload** hands a document to an `llm` step: `--input Document=@report.pdf`, or
a `.txt`, `.md` or `.csv` file.

Files travel inside the request, which holds about 4.4 MB (3.5 MB for Transcribe). Larger
pictures are compressed, and made smaller only when that is not enough. The report then has a
warning with both sizes. Other files are refused before paying. A Trim video step makes a video
small enough, and sounds go out in smaller copies. Transcribe sends a public `https` link directly
when the model accepts links. For upload-only models, the executor downloads the recording first.

A saved graph can name a file that is online in the `url` of an image, audio or video input.
The link has to start with `https://`, and it must not lead to your own computer or network.

[Every step with its ports, fields and needs](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-format.md#node-types-and-ports).

- † **Local media:** PNG pictures, trimming of PCM WAV and joining of matching MP4 files
  with `dedup: false` work without FFmpeg. Other files, and steps that make a film or mix
  sounds, need `ffmpeg` and `ffprobe` on your `PATH`. An SVG needs Chromium.
- \* **inpaint:** white in the mask is painted, black is kept, whatever the model expects. A cutout,
  a picture without its background, is painted over in its shape.
- ‖ **decide:** picks a picture, chooses a label, scores, or answers yes or no.
  [It can also stop or route a workflow](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-engine.md#gates-and-routes).
- ‡ **model3d:** turns pictures or a prompt into a 3D file, or works on a file you have.
  The output port is `model`, and models that also give depth, masks, points or a report
  have [ports for those](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-engine.md#what-a-3d-job-returns).
- § **cleanvoice**, **splitsong** (a song into voice, drums, bass and more) and **videosound** (a clip
  gets the sounds you describe) need a public `http(s)` link to the sound or video.
- **localskeleton** fits a static standing humanoid GLB in the browser. A bundled model writes
  a Patchling edit from the measurements and short notes such as `lower wrists 2 points` or
  `wrists=41`. Check the joint sheet before animating. For a chat or vision model, choose
  **skeleton** instead. Each run of **skeleton** uses one model request. **moveset** runs
  locally on its saved rig. Pick a pack or list clips such as `Idle, Walk, Jump, Punch, Flinch`.
  For a **build3d** input, ask for a standing character with separate feet, hands clear
  of the waist, no ground and `clips: {}`. Pass the model to **localskeleton**, then **moveset**.
  Connect the resulting GLB to Game. All three steps use Chromium. See the [catalog](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-engine.md#skeleton-and-moveset).
- ¶ **game, draw2d, build3d, trainnet:** a chat model writes a browser game, a drawing, a 3D model or
  the examples for a network as code.
  The step runs it in Chromium and lets the model improve it. See below.
- ¶ **animated** adds a motion clip to a GLB. A chat model edits keyframes with Patchling.
  Chromium previews and checks the result locally.

**render3d**, **lettering**, **vlettering**, **particles**, **animate2d**, **transitionimage**, **qr** in another `look` than `plain`, **game**,
**draw2d**, **build3d**, **trainnet**, **animated**, **livingworlds**, **spellforge**, **artdirector**
and an image input that holds a recipe of the editor's Texture maker need
Chromium. Set `NANOODLE_CHROME` when it is not found.

### Animate a picture

These four steps make a silent MP4 on the `video` output. They use Chromium and FFmpeg
with an H.264 encoder. No model or key is needed. Set `duration` to 1–30 seconds.

- **Animate 2D** (`animate2d`) moves an `image` along a `path` such as `orbit`. Set `size`
  to 1–100% of the shorter side and `travel` to 0–45% of each axis. A partial `plan`
  such as `{"size":65}` keeps your path and travel. A Motion director supplies all three.
  For a moving sprite, connect `sheet` and `layout` from the same Draw 2D step to
  `image` and `layout`.
- **Particle backdrop** (`particles`) draws a looping scene such as fireflies, petals or rain.
  Both `particles` and `animate2d` can draw lights over an optional `background` picture.

**Transition image** (`transitionimage`) offers two choices for `effect`.

- **Particle morph** (`particlemorph`, the default) turns the first picture (`image`) into sparks that form
  a word (`word`) or a second picture (`image2`). With no inputs a butterfly becomes BLOOM.
  With an end picture, set `morphFit` to `auto` to center the visible subjects and trim transparent
  margins. Leave `morphFit` out or use `original` to keep the pictures’ framing.
  For just the first picture breaking apart or coming together, set `mode` to `scatter` or
  `gather` and leave `image2` disconnected.
- **Ink transition** (`inktransition`) reveals `image2` through `image`. Try `direction` set to
  `center` to spread from the middle and `fit` set to `contain` to keep the whole picture in view.
  Empty inputs show cherry blossoms and an aurora.

Both image effects return to the start by default. Set `playback` to `once` for a one-way
film. A partial JSON `plan` overrides just the settings it names. For example,
`{"hold":15,"playback":"once"}` holds each end for 15% of the film.

Old `particlemorph` and `inktransition` steps still run. They load as `transitionimage` with
the matching `effect` and keep their original output names.

To edit [a motion plan](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-motion-diff.md#the-plan)
with **Motion director** (`motiondirector`), set its `target` to `animate2d` (the default),
`particlemorph` or `inktransition` and wire `text` to `plan` on the step with the matching effect.
Omit `target` to use Animate 2D. A blank, `null` or unrecognized target stops the run
before any model request. You can correct a saved target with `--set d.target=particlemorph`
if the director’s node ID is `d`.
The director sends your instructions and starting plan in one paid chat request.
Rust applies the edit in memory. If it fails, the report keeps the cost and the step
makes no second request.

**Transition video** (`transitionvideo`) joins clips on `video` and `video2`. Set `effect` to
`crossfade` (default), `wipeleft`, `wiperight`, `wipeup` or `wipedown`. The sound fades over the
same overlap. Set `duration` to 0.1 through 10 seconds (default 1). Short clips reduce the
overlap automatically. Two 3-second clips with a 1-second overlap make a 5-second MP4.
This step runs locally with FFmpeg. Use `combine` for straight cuts.

### Long recordings and texts

`transcribe` takes a recording of an hour and more, and `tts` a text of any length up to 40 times the
limit of its model. What a model does not take whole goes out in parts, one paid request each, and
you get one result. Converting other audio formats to WAV requires `ffmpeg`.

For `qwen-audio-4-asr`, set `language` to `auto` and `output` to `text`. Each upload needs 1 to 300 seconds
of PCM WAV audio. The executor converts other formats to mono 16 kHz PCM and splits recordings as
needed to fit the 4 MiB request limit. Each part counts as a separate paid request.

When a part fails or you stop the run, nothing that you paid for is lost: run the same command again,
with the same `--out`. It sends only what is missing. The parts wait in `unfinished-parts` in that folder.
In code, the next `run` of the same `Workflow` does that. To keep parts for another process, set
[`Ctx::parts`](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/DESIGN.md#client-options).

### Make a 3D model, a spell and an island

Try [lagoon.json](https://github.com/nanoodlecom/nanoodle-rs/blob/main/examples/lagoon.json).
It grows an island, then uses the island preview as the palette for a portal.
Both steps run locally in Chromium without a key.

```sh
nanoodle-rs run examples/lagoon.json --set n1.seed=17 --save-step n1 --out ./lagoon --json
```

| Step | Try changing | What to connect |
|---|---|---|
| Spell Forge (`spellforge`) | `spell`, `blendWith`, `blend`, `intensity`, `frames` and `duration` | Connect `sheet` to Animate 2D’s `image` and `layout` to its `layout`. Use `image` for a single pose. |
| Living Worlds (`livingworlds`) | `biome`, `relief`, `forest`, `village` and `river` | Send `model` to a GLB input. Read the island map from the `map` text output. |

Each step accepts a `seed` from 0 to 9999 and a hex `color` like `#48c4ab`. An optional
picture on `image` supplies the accent color locally. A JSON `plan` like
`{"spell":"frost","frames":12}` overrides the controls it names. Keep the complete
`plan` output to replay those settings on the same kind of step.
Use the same release to reproduce the art, since new ParticleGAN
weights can change what a seed produces.

To edit by text, wire the `plan` output of **Art Director** (`artdirector`) to the asset’s `plan` input.
Set `target` to `spellforge` (the default) or `livingworlds`. For example, these fields
edit a spell with Google Helium.

```json
{
  "model": "google/gemini-4-helium",
  "target": "spellforge",
  "plan": {"spell": "portal", "duration": 1.75},
  "prompt": "Mix in 40% tide and keep the loop length."
}
```

Art Director sends the brief and starting settings in one paid chat request. Patchling
applies the edit in memory. The palette picture stays on the local steps.
If the edit fails, the report keeps the charge and the director makes no repair request.

For a custom 3D model, add **Build 3D** (`build3d`) with its own `prompt` and chat
`model`. Send its `model` output to a GLB input such as `animated.mesh` or `game.mesh`.

[directed-trio.json](https://github.com/nanoodlecom/nanoodle-rs/blob/main/examples/directed-trio.json)
builds a reef dragon while two Art Directors edit a spell and an island. The inputs are
`Model brief`, `Spell brief` and `Island brief`. **This example makes three paid chat
requests** with Google Helium. It sets Build 3D’s `rounds` to zero to disable repairs.
Run it with the included briefs and save both design plans alongside the assets.

```sh
nanoodle-rs run examples/directed-trio.json --max-concurrency 3 --save-step n2 --save-step n3 --out ./directed --json
```

### Build a game

The `game` step asks a chat model for a whole browser game. Then it plays the game in
Chromium, shows the model what went wrong, and applies the repairs. It stops when every
check holds. Save this as `game.json`:

```json
{
  "nodes": [{ "id": "game", "type": "game", "fields": { "model": "google/gemini-4-helium", "prompt": "" } }],
  "links": []
}
```

```sh
nanoodle-rs run game.json --input "Game idea=A frog crosses a pond at night" --out ./frog --json
```

This costs money, about 0.10 to 2 USD, and few models can do it. `frog/Game.html` is the finished
game, one file that plays in any browser. Beside it are pictures of the start, the whole map and
every character. The report is in `extraOutputs`, and says on its first line whether the game is
finished. To change a game, wire it into another `game` step, or give a saved one to the same step:

```sh
nanoodle-rs run game.json --input "Game to change=@./frog/Game.html" --input "Game idea=Add ice" --out ./frog2 --json
```

Wire pictures into `image`, `image2` and so on, 3D models (GLB files) into `mesh`, `mesh2`, and a
sound into `audio`. Videos go into `vid1`, `vid2`, and need FFmpeg.

To add a local network, connect its `network` output to the matching input on Game.
For example, connect `effectsnet.network` to `game.effects`, choose `bloom` and ask
Game to show a burst of petals whenever the frog lands.

| Local step | Game input | Settings, default first |
| --- | --- | --- |
| `collisionnet` | `collision` | `rubber`, `stone`, `gel` |
| `effectsnet` | `effects` | `sparks`, `dust`, `bloom` |
| `steeringnet` | `steering` | `seek`, `orbit`, `evade` |
| `voicenet` | `voice` | speaker, delivery, pace, pronunciations and optional cast |

The first three networks accept a whole-number `strength` from 0 to 100 (default 70) and a `seed`
from 0 to 9999 (default 1). Running just these steps makes repeatable JSON recipes
without a browser or API key. Game still uses paid chat for the build. The saved
page runs the selected networks locally through `window.kitNetwork`.

For a network of your own, add `trainnet` with a `prompt`, such as “the sea from above, from calm
to a storm”, and connect its `network` output to `game.trained`. A chat model writes a program that
makes examples. The network then learns from 512 of them in Chromium on your computer, which takes
one to five minutes and costs nothing. `preview` is a small page that runs it, `guide` explains it,
and `report` says how close it came to real examples. It draws 32 × 32 pixels, so large, soft
shapes come out best. To change it, connect `network` to another `trainnet` step. See
[A network trained for a game](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-engine.md#a-network-trained-for-a-game).

`draw2d` gives a picture with a see-through background and a sprite sheet with every clip.
`build3d` gives a GLB file with named parts and animations. Both can change what they made too.

What the model wrote runs in Chromium's sandbox and reaches no network. If the sandbox cannot
start, the run stops before anything is paid. Set `NANOODLE_CHROME_NO_SANDBOX=1` only inside a
container of its own.

### Give a character a voice

1. **Voice.** Connect `voicenet.network` to `game.voice`. This is enough for a narrator, even in a 2D game. Select `speaker` (`bright`, `warm`, `clear` or `deep`), `delivery` (`natural`, `upbeat` or `gentle`) and an integer `pace` from 75 to 125 percent. The defaults are Bright, Natural and 100%.
2. **Optional face.** Connect a fitted GLB to `lipsync3d.mesh`. Set `fields.mode` to `"game"` and connect `lipsync3d.model` to `game.mesh`. For an unfitted face with named parts or shape keys, run `facerig` first, inspect the pose sheet and save the GLB. Fitting uses one chat edit. A vision model sees four small views.
3. **When to speak.** In the Game prompt, try “Each time I catch a star, say how many stars are left. Show captions and offer a mute button.” Use `game.audio` for other sounds.

Voice Network runs locally and gives the player settings for a built-in ParticleGAN voice. The finished game synthesizes short English lines on the device. No recording, network call or system speech service is needed during play. Lip Sync 3D runs locally in Chromium. Generating the game can cost money.

With Voice Network connected, game code creates `const host = kitNetwork.voice()` once and calls `host.say("Score " + score)` after player input. For a speaking face, create `const pip = kitNetwork.voice(hero)`, draw the actor with `{ model: hero, speech: pip }` each frame and use `pip.text` for captions. Each Game needs its own Voice Network connection, including edits. Disconnect it to leave speech out of the next build.

For **several characters**, set `cast` in the same Voice Network. Use one assignment per line.

```text
Pip = bright
Sol = warm
Lux = clear
Moss = deep
```

Ask Game to use the names, for example “Pip asks which door to open. Sol replies with the number on the key.” The saved graph keeps these assignments. Each name has its own captions, timing and mouth shapes. Repeating `kitNetwork.voice("Pip")` in the same game returns the same speaker. Bind a fitted model on the first call with `kitNetwork.voice("Pip", hero)`. Names ignore case. `kitNetwork.voice.names` lists the available IDs.

```js
const pip = kitNetwork.voice("Pip")
const sol = kitNetwork.voice("Sol")
pip.say("Which door?", { delivery: "upbeat" })
sol.prepare("The third door.")
// On a later game event
sol.say("The third door.")
pip.stop() // Sol keeps speaking
```

For a **recording**, keep the default mode and wire a recording or `tts.audio` to `lipsync3d.audio`. Use 0.05 to 60 seconds of speech up to 12 MiB. Optionally supply the exact English words in `dialogue` or edit `cues`. Connect both `model` and `audio` to Game. Set `speech: voice.currentTime` to follow pauses and seeks. See [Face Rig and Lip Sync 3D](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-engine.md#face-rig-and-lip-sync-3d).

### Animate a 3D model

Wire the `model` output of a 3D input, `build3d` or another `animated` step to `mesh`.
Describe a movement in `prompt`, for example “Lean forward, lift one foot, and settle back
on both feet.” Optional pose references go to `image`, `image2` and so on with a vision model.

```json
{"id":"bow","type":"animated","fields":{"model":"google/gemini-4-helium","prompt":"Bow slowly and hold the bow","clip":"Bow","duration":1.5,"loop":false}}
```

- `loop` defaults to `true`. A cycle returns to its starting pose. With `false` the preview
  plays once and holds the last pose. Other GLB viewers may set their own playback mode.
- `duration` is 0.25–30 seconds (default 2). `clip` defaults to `Motion`. A number is added
  if the name is already taken.
- The step moves existing joints and parts. It can move a solid mesh as a whole.
  It needs a self-contained GLB. It does not add a skeleton.
- One chat request makes the edit. `rounds` sets a limit of 0–6 additional paid attempts
  if a check fails (default 2). Set it to 0 for a single request.

The `model` output is the original GLB with the new clip first. The step also gives a
preview `image`, a `sheet` of poses and a text `report`. Wire `model` to `render3d` in video
mode, set `turntable` to 0 and match the clip length to film it from a fixed camera.

## Local examples

These need no key and cost nothing. The first two need FFmpeg and download sample clips.
Run them in a checkout of this repository.

### Join two shots

```sh
nanoodle-rs run examples/join-two-shots.json --out ./joined --json
```

`joined/Both_shots.mp4` shows two camera angles, each with its own sound. The second clip
is fitted into the frame of the first.

### Look at four stills

```sh
nanoodle-rs run examples/inspect-four-frames.json --out ./stills --json
```

You get four JPEGs, 2.5 seconds apart. `frameFiles` in the report lists them in order. For
four pictures in a row, add `--set frames.stride=1`.

Without `--json` and `--out`, the first picture is in `outputs.frames` and the others are in
`extraOutputs.frames`, as `data:` URLs. From code, read the ports of the step:
[this program](https://github.com/nanoodlecom/nanoodle-rs/blob/main/examples/four_frames.rs) puts them on a page.

```sh
cargo run --locked --example four_frames > stills.html
```

### Draw words and textures

`qr` makes a code out of a link or a text. With `"look": "plain"` it is black and white and
needs no other program, except FFmpeg to lay it on a picture that is not a PNG. The other looks,
such as `snow` and `marble`, need Chromium and about half a minute. So does a code that has a color
or texture of its own, or one behind it (`codeColor`, `backTexture`), or a picture wired to
`material` or `background`.

`lettering` sews words onto cloth. Wire a picture to `material` or `background` to make the
letters or the ground from it. `"backing": "transparent"` gives the words alone, as a PNG, and
`"shape": "background"` a picture in the shape of the wired background. `x` and `y` put the middle
of the words somewhere else, in percent of the picture: `"x": 30, "y": 80` is left of the middle and
low. An image input can hold a recipe of the editor's Texture maker in place of a file, and draws it
when it runs. Both need Chromium. Save this as `sign.json`:

```json
{
  "nodes": [{ "id": "sign", "type": "lettering", "fields": { "text": "Corner Café" } }],
  "links": []
}
```

```sh
nanoodle-rs run sign.json --input Words="Open late" --set sign.finish=thread --out ./sign --json
```

`vlettering` makes a film in which the words arrive, move and leave: titles over a clip that you
wire to `video`, a lyric video for a song wired to `audio`, or a film of the words alone. It
needs FFmpeg too. Change `lettering` to `vlettering` in `sign.json` and try

```sh
nanoodle-rs run sign.json --set sign.finish=neon --set sign.duration=3 --out ./sign --json
```

Glowing letters take their time to draw: this film about a minute. An empty line starts a new
page, and `[0:12]` before a line shows it at that moment. `x` and `y` work here too.
[All settings](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-engine.md#video-lettering).

### Watch a fox walk

Save this [workflow](https://nanoodle.com/examples/gallery/slice-3d/graph.json) as
`fox-walk.json`. It downloads a fox and turns it into a sprite animation, without FFmpeg.

```sh
nanoodle-rs run fox-walk.json --out ./walk --json
```

Open `walk/Sprite_stack_render_video.mp4`. `Sprite_stack_render.png` is the first pose. For
another movement, add `--set slice.clip=Run`. For your own model, add `--input fox.model=@FILE.glb`.
[All settings](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-engine.md#local-media).

## Docs

| Document | What is in it |
|---|---|
| [SPEC-format](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-format.md) | The file, all steps and their ports, share links |
| [SPEC-io](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-io.md) | Names and values of inputs, settings and outputs |
| [SPEC-engine](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-engine.md) | Order, failures, cost, requests, local media |
| [SPEC-report](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-report.md) | Command line, report, error codes, differences between the languages |
| [report.schema.json](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/report.schema.json) | The report as a JSON Schema |
| [DESIGN](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/DESIGN.md) | Library options, how a run works inside, how to add a step type |
| [AGENTS](https://github.com/nanoodlecom/nanoodle-rs/blob/main/AGENTS.md) | Change this crate, for people and coding agents |
| [API reference](https://docs.rs/nanoodle) | Every public type |

These files are also in the crate. `nanoodle-rs --help` prints the folder when it is on your computer.

In a checkout, `cargo test --locked` runs everything against a local mock. No key is needed.

## License

MIT, see [LICENSE](https://github.com/nanoodlecom/nanoodle-rs/blob/main/LICENSE). Not affiliated with NanoGPT. The packaged AVIF decoder includes
libavif, dav1d and libyuv with their own licenses. See
[codec notices and revisions](https://github.com/nanoodlecom/nanoodle-rs/blob/main/vendor/avif/README.md).
The pages for Chromium include [three.js](https://github.com/nanoodlecom/nanoodle-rs/blob/main/src/render3d-assets/LICENSE.three), under MIT, and
[fonts, drawing code and Patchling with their own licenses](https://github.com/nanoodlecom/nanoodle-rs/blob/main/src/page-assets/README.md#licences).
