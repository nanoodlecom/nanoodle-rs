# The workflow file

A nanoodle workflow is one JSON object: a list of steps (`nodes`) and a list of wires (`links`). The [editor](https://nanoodle.com) saves it as `noodle-graph.json`. The JavaScript, Python and Rust executors read the same file.

This page describes the file. The other shared pages are [inputs, settings and outputs](SPEC-io.md), [how a run works](SPEC-engine.md) and [the command line and its report](SPEC-report.md). They are identical in all three repositories.

## A complete local example

Save this as `greeting.json`, or [download it](https://nanoodle.com/guide/greeting.json). It needs no key and calls no model.

```json
{
  "v": 1,
  "nid": 4,
  "lid": 3,
  "nodes": [
    {"id": "n1", "type": "text", "x": 40, "y": 40, "fields": {"text": "Hello"}},
    {"id": "n2", "type": "text", "x": 40, "y": 400, "fields": {"text": "world!"}},
    {"id": "n3", "type": "join", "name": "Greeting", "x": 400, "y": 220, "fields": {"sep": ", "}}
  ],
  "links": [
    {"id": "l1", "from": {"node": "n1", "port": "text"}, "to": {"node": "n3", "port": "a"}},
    {"id": "l2", "from": {"node": "n2", "port": "text"}, "to": {"node": "n3", "port": "b"}}
  ]
}
```

Two Text steps feed a Join step. Join puts `sep` between the two values. The output is called `Greeting` and reads `Hello, world!`.

## File shape

| Key | Read by the executors | Rules |
| --- | --- | --- |
| `nodes` | yes | Required list. An empty list is a valid, empty workflow. |
| `links` | yes | List of wires. Missing or `null` means none. Anything else that is not a list is refused. |
| `v`, `nid`, `lid`, `view`, `sizes` | no | Written by the editor: format version, id counters, canvas position and card sizes. |

The file is UTF-8 JSON. A byte-order mark is accepted. `NaN` and `Infinity` are not JSON and are refused.

A graph wrapped in another object is refused. It is never run as an empty success.

### A step

| Key | Rules |
| --- | --- |
| `id` | Required. Non-empty text, unique in the file. A finite number is read as text, so `1` and `"1"` are the same id. Case and spaces count. |
| `type` | Required. One of the [types below](#node-types-and-ports), with exactly this spelling. |
| `name` | Optional. The name people see, and the key of the step's input or output. A number is read as text. Other values and blank names are ignored. |
| `fields` | Optional object with the step's settings. A list or text is refused. |
| `x`, `y`, `w` | Ignored. Position and width in the editor. |

### Fields that every step accepts

| Field | Effect |
| --- | --- |
| `optional` | `true` or `"true"`: the step's input may be left out. The step then passes on nothing. |
| `locked` | `true` or `"true"`: callers cannot change the step's inputs or settings. Wires still work. |
| `timeoutMs` | Time limit of this step in milliseconds. `0` or blank is no limit. See [time limits](SPEC-engine.md#time-limits). |
| `onError` | `"skip"`: a failure of this step does not stop the steps after it. See [failures](SPEC-engine.md#failures). |

### A wire

A wire goes from an output port to an input port:

```text
{"from": {"node": "n1", "port": "text"}, "to": {"node": "n3", "port": "a"}}
```

- `id` is optional and ignored.
- The target can be an input port or a field. A wire into a field replaces the saved value for the run. A blank value that arrives by wire counts as blank. The saved value does not come back. [Two kinds of wire](SPEC-engine.md#wires-that-leave-a-field-alone) leave the field alone. A text for a [setting of a model](SPEC-engine.md#text-wires-into-settings) is read as a person would read it. When the wire brings nothing at all, because its step was skipped, the saved value is read as if there were no wire. One that cannot be read then counts as unset.
- One input takes one wire. Two wires into one input are refused when both are sure to deliver. They are allowed when a [route or gate](SPEC-engine.md#gates-and-routes) can switch one of them off, or when a source port can stay empty.
- `runIf` is an input port of every type but `text`, `choice`, `upload`, `aupload`, `vupload`, `mupload`, `dupload` and `comment`. It only decides [whether the step runs](SPEC-engine.md#run-only-if), so it takes any number of wires, from any output port but the `document` of a `dupload`. It is no field.
- `onError`, `branch` and the Motion director's `target` cannot be wired.

### Files in the graph

A field that holds a picture, sound, video or 3D file takes a `data:` URL or an `http(s)` URL. For a [document](#documents) only a `data:` URL counts.

- A path such as `examples/fox.png` is read as `https://nanoodle.com/examples/fox.png`.
- Anything else, such as a local path or a note, or a link to a document, is emptied on load with the warning `media-placeholder`. Leave the field `""` and supply the file when you run.
- A saved graph can contain private files as `data:` URLs. Look before you share it.

### Public links

An `upload`, `aupload` or `vupload` can name a file that is already online in the field `url`. When `image`, `audio` or `video` is blank, or holds the same text as `url`, the link is the saved value of the step. Any other value there wins, and `url` is then not looked at. The link wins over a [Texture maker recipe](#texture-maker-recipes).

The link is read as a browser reads an address (the WHATWG URL standard), after the white space around it is taken off. So the host counts in the spelling a browser gives it: in lower case, and `2130706433`, `0x7f.1` and `0177.0.0.1` are all `127.0.0.1`. Two things are refused with `invalid-input`:

| Problem | Message |
| --- | --- |
| It is no complete address, or does not start with `https:` | `Use a full link that starts with https://.` |
| Only [your own computer or network](SPEC-engine.md#links-to-this-computer-or-its-network) can open it | `Only your own computer or network can open this link. Use a public one.` |

The [step hands the link on](SPEC-engine.md#files-from-links) in the browser's spelling. `url` is no input and no setting, and takes no wire. These rules are for `url` only: `image`, `audio` and `video` still take any `http(s)` address.

### Texture maker recipes

The editor's Texture maker saves how it drew a picture in the field `texture` of an `upload` step, beside the picture in `image`. A share link carries only the recipe. When `image` is blank and the recipe is valid, the recipe's picture is the saved picture of the step. It is [drawn when the step runs](SPEC-engine.md#lettering-and-texture-maker-recipes).

| Key | `v: 1` | `v: 2` and `v: 3` |
| --- | --- | --- |
| `a` | a material: a whole number from 0 to 1023 | the same, or a code |
| `b` | a second material, or `-1` for none | the same, or a code |
| amounts of `b` | `mix`, 0 to 1 | `pattern` and `surface`, 0 to 1 |
| `wear` | — | 0 to 3 |
| `seed` | a whole number from 0 to 4294967295 | the same |
| `size` | `256`, `512` or `1024` | the same |

- Every key is required. Numbers are JSON numbers, not text. `5.0` is a whole number.
- A code is text: once or twice 42 characters from `A-Z`, `a-z`, `0-9`, `-` and `_` followed by one of `AEIMQUYcgkosw048`.
- `v: 3` has the keys of `v: 2`, and a network of its own that draws it. The same number or code is another material there, so the three are never changed into each other.
- When `b` is equal to `a`, it counts as `-1`. Other keys are ignored.
- A recipe that is not valid is ignored, without a warning. The step then has no picture.
- `texture` is no input and no setting, and takes no wire.

### Documents

A `dupload` step keeps its file in the field `document`, as a `data:` URL with the name of the file in it:

```text
data:text/plain;name=notes%20of%20May.txt;base64,SGVsbG8=
```

- The part before the first comma is split at every `;`. The first piece is the type, in any case: `application/pdf`, `text/plain`, `text/markdown` or `text/csv`. The last piece is `base64`, in any case. The name is the first other piece that starts with `name=`, in any case. Other pieces are ignored.
- The name is percent-decoded as UTF-8, and then cut like the [name of a new file](SPEC-engine.md#documents). When that is not possible, or nothing is left, it is `document.` and the ending: `pdf`, `txt`, `md` or `csv`.
- What follows the comma is base64 as a browser's `atob` reads it: spaces, tabs, line feeds, form feeds and carriage returns are ignored, and the `=` at the end may be missing. Anything else that is no base64 makes the document unreadable, also `-` and `_`, and so does an empty one.
- A share link leaves the document out.

### Split text

The field `names` of a `split` step says what it takes out of a text. Each line is one name, and each name is an output port. So a wire starts at a port that the author named, and a name may have dots, spaces and any other characters:

```text
{"from": {"node": "s", "port": "scenes.0.prompt"}, "to": {"node": "i", "port": "prompt"}}
```

- `"` and `\` are taken out of a line, and then the white space around it. Blank lines and repeated names do not count. The first eight that are left are the names, and the first one is the main output.
- Without `names`, they are `title` and `prompt`. A saved blank has no names.
- `names` is no input and no setting, and takes no wire: it decides which wires exist. A list or an object there is refused with `invalid-input` when you run it.

## What the loader refuses

These end with exit code 1 and one of these [codes](SPEC-report.md#error-codes).

| Problem | Code |
| --- | --- |
| No such file | `file-not-found` |
| A folder, or no permission to read | `file-unreadable` |
| Not JSON, or not UTF-8 | `invalid-json` |
| More than 512 lists and objects inside each other (Python: 300) | `invalid-json` |
| No `nodes` list, `links` that is not a list, two steps with one id, a damaged share link | `invalid-graph` |
| A step without a usable `id` or `type`, or with `fields` that is not an object | `invalid-node-record` |

These problems are warnings on load, so that you can inspect and repair the file. A run is refused with the same code.

| Problem | Code |
| --- | --- |
| Unknown type | `unknown-node-type` |
| The wires form a loop | `cycle` |
| A wire to or from a step that does not exist | `missing-wire-node` |
| A wire from a port that the type does not have | `invalid-source-port` |
| A wire to a port that the type does not have | `invalid-target-port` |
| A wire from `document` of a `dupload` to a port that is not called `document`, or one to `document` of an `llm` from anything else | `invalid-target-port` |
| A wire from `files` of a `circuit` or `case` or from `simulation` of a `program`, or one to the port `circuit` of these and of `program` from another output of a `circuit` or from a step that asks a provider | `invalid-target-port` |
| A wire of the wrong kind into `motiondirector`, `animate2d`, `particles`, `transitionimage` or `transitionvideo`. Their `image`, `image2` and `background` ports require pictures. The `video` and `video2` ports require video. The other ports require text, including `yes`, `no` and `decision`. A wire to `runIf` may bring anything | `invalid-target-port` |
| A wire into `onError`, into `branch` of a Decide or into `target` of a Motion director or Art Director | `unsupported-target-port` |
| Two wires that are sure to compete for one input | `competing-input-wires` |

The messages for a wire that leads nowhere have the ids of both steps, `{from}` and `{to}`, and `(missing)` for a name that is not there:

| Problem | Message |
| --- | --- |
| No step at the start | `Wire to node "{to}" references missing source node "{from}". Reconnect or remove the wire.` |
| No step at the end | `Wire from node "{from}" references missing target node "{to}". Reconnect or remove the wire.` |
| No such output | `Node "{from}" has no output port "{port}". Reconnect its wire to node "{to}".` |
| No such input | `Node "{to}" has no input port "{port}". Reconnect its wire from node "{from}".` |

## Older files

| In the file | Read as |
| --- | --- |
| type `audio` | `tts` |
| type `decide-branch` | `decide` with `branch: true` |
| type `particlemorph` | `transitionimage` with `effect: "particlemorph"`. Move the `fit` setting and any wire to it to `morphFit`. An unnamed step keeps the output key `Particle morph` |
| type `inktransition` | `transitionimage` with `effect: "inktransition"`. An unnamed step keeps the output key `Ink transition` |
| model `perplexity/pplx-decider-v1.1-27b` on `decide` | `perplexity/pplx-decider-v1.2`, its successor. Also when it comes from a wire or a setting. |
| port `text` on `music` and `tts` | `prompt` |
| `vid1…` on `combine` | the same as `clip1…` |
| type `draw` | unknown. Use `image` or `edit`. |

## Share links

The CLI and the library accept a nanoodle link in place of a file.

| Link | What happens |
| --- | --- |
| `…#g=`, `…#j=` | The graph is in the link. It is decoded offline. The part from `#` on is enough. |
| `…#a=` | A shared app. The graph inside it is used. |
| `…#ga=` | Internal editor format. Refused. |
| any other web address | A short link. Its redirects are followed without your key until one contains a graph. |

A damaged link opens when the steps can still be read, with the warning `share-link-recovered`. Otherwise the code is `invalid-graph`. Following a short link makes your computer request the address that the link names, so do not do it for links from strangers.

## Node types and ports

[`conformance/nodes.json`](../conformance/nodes.json) has the same facts for programs, with defaults and limits. A test keeps the two equal.

How to read the tables:

- `img1…` stands for `img1`, `img2`, `img3` and so on. The number decides the order. Gaps are fine. The number may be missing for the first one (`img`).
- `image2…` starts at 2. The first port is `image`.
- `modelOpts.<key>` stands for one option of the model, such as `modelOpts.quality`. It is a target for wires only. The file keeps the option inside `modelOpts`.
- Every name under **Fields** can also be the target of a wire, except `branch`, `keyframeTime*`, `matchSource`, `names`, `op` and the Motion director's `target`.
- [`runIf`](#a-wire), an input port of almost every type, is not in the tables.
- A model may return fewer files than there are output ports.
- **Needs** says what must be wired or filled in. A run without it is refused with `missing-input`.

### Local steps

These run on your computer and cost nothing. Some need [another program](SPEC-engine.md#programs-that-local-steps-need).

| Type | Title | Input ports | Output ports | Fields | Needs |
| --- | --- | --- | --- | --- | --- |
| `text` | Text | — | text | text | text |
| `choice` | Choice | — | text | options, selected | one option |
| `join` | Join | a, b | text | sep | — |
| `upload` | Image input | — | image | image | image or url |
| `aupload` | Audio input | — | audio | audio | audio or url |
| `vupload` | Video input | — | video | video | video or url |
| `mupload` | 3D input | — | model | model | model or url |
| `dupload` | Document input | — | document, text | document | document |
| `split` | Split text | text | one for each [name](#split-text) | names, missing | text, and a name |
| `compare` | Compare | text | yes, no | op, value | text, value |
| `resize` | Resize / crop | image | image | mode, width, height, focusX, focusY | image |
| `vframes` | Video → frames | video | frame1…frame48 | frames, gap, dir, startSec, endSec, stride | video |
| `combine` | Combine videos | clip1…, vid1… | video | dedup | two clips |
| `soundtrack` | Soundtrack | video, audio | video | loop, keepSound, videoVolume, audioVolume | video, audio |
| `mixaudio` | Mix audio | audio, audio2… | audio | mode, volume*, start* | one sound |
| `trimvideo` | Trim video | video | video | start, length, size | video |
| `overlayvideo` | Overlay video | video, top | video | place, x, y, scale, fitInside, start, ending, sound | video, top |
| `trim` | Trim audio | audio | audio | start, length | audio |
| `extractaudio` | Extract audio | video | audio | start, length | video |
| `slice-3d` | Slice 3D | model, paletteImage | sheet, layout, image | preset, clip, frames, slices, resolution, palette, outline, upAxis | model |
| `sprite-stack-render` | Sprite stack render | sheet | image, video | yaw, pitch, spacing, scale, turntable, duration, fps, yawStart, yawEnd | sheet |
| `collisionnet` | Collision Network | — | network | style, strength, seed | — |
| `effectsnet` | Effects Network | — | network | style, strength, seed | — |
| `steeringnet` | Steering Network | — | network | style, strength, seed | — |
| `voicenet` | Voice Network | — | network | speaker, delivery, pace, pronunciations, cast | — |
| `spellforge` | Spell Forge | image | image, sheet, layout, plan, report | spell, blendWith, blend, intensity, seed, duration, frames, color, plan | Chromium |
| `livingworlds` | Living Worlds | image | model, image, sheet, map, plan, report | biome, seed, relief, forest, village, river, color, plan | Chromium |
| `localskeleton` | Local Skeleton | mesh | model, image, sheet, report | prompt | mesh, [Chromium](SPEC-engine.md#programs-that-local-steps-need) |
| `moveset` | Moveset | mesh | model, image, sheet, report | moves, take, speed | mesh, [Chromium](SPEC-engine.md#programs-that-local-steps-need) |
| `lipsync3d` | Lip Sync 3D | mesh, audio | model, image, sheet, controls, report, audio, cues | mode, take, strength, expression, blink, dialogue, cues | mesh (fitted GLB), audio in recording mode, [Chromium](SPEC-engine.md#programs-that-local-steps-need) |
| `render3d` | Render 3D | model | image, video | mode, width, height, background, azimuth, elevation, distance, turntable, duration, fps, clipAxis, clipPos, clipSweep, explode, isolate, animClip, animTime | model |
| `composite` | Composite images | image, image2… | image | layout, scale, x, y, scale*, x*, y*, z*, gap, background | two pictures |
| `mask` | Mask | image | image | from, level, grow, invert | image |
| `qr` | QR code | image, material, background | image | text, look, codeTexture, codeColor, backTexture, backColor, place | text |
| `lettering` | Lettering | material, background | image | text, font, finish, x, y, color, backing, backgroundColor, shape | text |
| `vlettering` | Video lettering | video, background, audio, material | video | text, finish, font, color, backgroundColor, size, place, x, y, start, ending, aspect, duration | text |
| `particles` | Particle backdrop | background | video | effect, density, cycles, seed, aspect, duration | — |
| `transitionimage` | Transition image | image, image2 | video | effect, mode, word, scatter, backdrop, direction, detail, fit, morphFit, color, playback, hold, duration, aspect, seed, plan | — |
| `transitionvideo` | Transition video | video, video2 | video | effect, duration | video, video2 |
| `animate2d` | Animate 2D | image, background | video | path, size, travel, plan, layout, clip, duration, aspect, backdrop, color, effect, density, cycles, seed | — |
| `depthshift` | Depth Shift | image, depth | video | shiftX, shiftY, frames, fps | image, depth |
| `comment` | Comment | — | — | — | — |

A comment never runs. The editor does not have `depthshift`.

An `upload` can hold a [Texture maker recipe](#texture-maker-recipes) in place of a picture. The `url` of an `upload`, `aupload` or `vupload` is a [public link](#public-links).

### Model calls

These call NanoGPT and can cost money. Except for `model3d`, `cleanvoice`, `splitsong` and `videosound`, each needs a `model`.

| Type | Title | Input ports | Output ports | Fields | Needs |
| --- | --- | --- | --- | --- | --- |
| `llm` | LLM | img1…, audio, video, document | text | model, prompt, system, temperature, maxTokens, format, reasoningEffort, showThinking | prompt |
| `game` | Game | image, image2…, mesh, mesh2…, vid1, vid2…, trained, trained2…, audio, game, collision, effects, steering, voice | game, image, map, cast, report | model, prompt, rounds, reasoningEffort, game | prompt, [Chromium](SPEC-engine.md#programs-that-local-steps-need) |
| `draw2d` | Draw 2D | image, image2…, drawing | image, sheet, layout, report | model, prompt, rounds, reasoningEffort | prompt, [Chromium](SPEC-engine.md#programs-that-local-steps-need) |
| `skeleton` | Skeleton | mesh | model, image, sheet, report | model, prompt | mesh, [Chromium](SPEC-engine.md#programs-that-local-steps-need) |
| `build3d` | Build 3D | image, image2…, mesh | model, image, sheet, report | model, prompt, rounds, reasoningEffort | prompt, [Chromium](SPEC-engine.md#programs-that-local-steps-need) |
| `circuit` | Circuit | image, image2…, circuit | board, schematic, model, files, parts, netlist, circuit, report | model, prompt, rounds, reasoningEffort | prompt, [the circuit kit](SPEC-engine.md#a-circuit-board-and-its-case) |
| `case` | Case | circuit, mesh, image, image2… | model, image, files, report | model, prompt, rounds, reasoningEffort | circuit, prompt, [the circuit kit](SPEC-engine.md#a-circuit-board-and-its-case) |
| `program` | Program | circuit, image, image2…, mesh | program, simulation, report | model, prompt, rounds, reasoningEffort | circuit, prompt |
| `trainnet` | Train Network | image, image2…, network | network, preview, image, sheet, guide, report | model, prompt, rounds, reasoningEffort, training | prompt, [Chromium](SPEC-engine.md#programs-that-local-steps-need) |
| `facerig` | Face Rig | mesh | model, image, sheet, controls, report | model, prompt, reasoningEffort | mesh (GLB), [Chromium](SPEC-engine.md#programs-that-local-steps-need) |
| `animated` | Animated | mesh, image, image2… | model, image, sheet, report | model, prompt, clip, duration, loop, rounds, reasoningEffort | mesh (GLB), prompt, [Chromium](SPEC-engine.md#programs-that-local-steps-need) |
| `artdirector` | Art Director | — | plan | model, prompt, target, plan | prompt, Chromium in Python and Rust |
| `motiondirector` | Motion director | — | text | model, prompt, target, plan | prompt |
| `vision` | Vision | image | text | model, q | image |
| `decide` | Decide | text, img1… | text, image, yes, no, decision | model, mode, question, options, levels, gate, branch | see [Decide](SPEC-engine.md#decide) |
| `image` | Image | — | image, images, picture1…picture99 | model, prompt, size, variations, seed, sel, aspect, negativePrompt, steps, guidance, promptExpansion, customCivitaiAir, loraUrl, loraStrength, loras, modelOpts, modelOpts.<key> | prompt |
| `edit` | Edit | image, image2… | image, images, picture1…picture99, layers | model, prompt, size, variations, seed, aspect, matchSource, negativePrompt, customCivitaiAir, loraUrl, loraStrength, loras, modelOpts, modelOpts.<key> | image, and a prompt for most models |
| `inpaint` | Inpaint | image, mask | image, images, picture1…picture99, layers | model, prompt, image, mask, size, variations, seed, aspect, matchSource, negativePrompt, customCivitaiAir, loraUrl, loraStrength, loras, modelOpts, modelOpts.<key> | image, mask, prompt |
| `tvideo` | Text→Video | ref1…, refvideo1…, refaudio1…, presenter_image, presenter_audio, guest_image, guest_audio, multi_prompt, keyframes, background_music | video, matte, cutout, assets | model, prompt, duration, aspect, size, resolution, fps, num_samples, loraUrl, loraStrength, loras, modelOpts, modelOpts.<key> | prompt, or multi_prompt for [some models](SPEC-engine.md#a-list-of-shots) |
| `ivideo` | Image→Video | image, endframe, ref1…, refvideo1…, refaudio1…, middle1…, multi_prompt, element_list, keyframes | video, matte, cutout, assets | model, prompt, duration, aspect, size, resolution, fps, num_samples, loraUrl, loraStrength, loras, modelOpts, modelOpts.<key> | image |
| `vedit` | Video edit | video, image, keyframe, keyframe2…, look, background, endframe, audio, ref1…, refvideo1…, refaudio1…, presenter_image, presenter_audio, guest_image, guest_audio, background_music | video, matte, cutout, assets | model, prompt, duration, aspect, size, resolution, fps, num_samples, keyframeTime*, loraUrl, loraStrength, loras, modelOpts, modelOpts.<key> | video, and what the catalog says: audio, keyframe, look with a prompt |
| `lipsync` | Avatar / lipsync | image, audio, audio2 | video | model, prompt, duration, aspect, size, resolution, fps, num_samples, modelOpts, modelOpts.<key> | audio, and image unless the catalog says otherwise. audio2 for a model with two voices |
| `model3d` | 3D model | image, image2…, model, reference | model, model2…, depth, normals, mask, points, text, assets | model, prompt, image, modelOpts | what the model takes: image, prompt or model |
| `music` | Music | image, video | audio | model, prompt, lyrics, instrumental, duration, num_samples, negative_prompt, seed, response_format, extraJson | prompt, lyrics for [some models](SPEC-engine.md#sound), and a file for [some](SPEC-engine.md#a-picture-or-a-video-for-music) |
| `remix` | Remix audio | audio | audio | model, prompt, lyrics, duration, music_mode, strength, repainting_start, repainting_end, response_format, extraJson | audio, prompt, and lyrics for [some models](SPEC-engine.md#sound) |
| `tts` | Speech | audio | audio | model, prompt, voice, language, speed, instructions, response_format, extraJson | prompt, and audio for [some models](SPEC-engine.md#a-voice-sample) |
| `transcribe` | Transcribe | audio | text | model, language, output, url | audio or url |
| `cleanvoice` | Clean voice | audio, video | audio | model, url | audio, video or url |
| `splitsong` | Split song | audio | vocals, drums, bass, guitar, piano, other | model | audio, as [a public link](SPEC-engine.md#split-song-and-sound-for-video) |
| `videosound` | Sound for video | video | video, audio | model, prompt | prompt, and video as [a public link](SPEC-engine.md#split-song-and-sound-for-video) |

- A video model takes some of the ports of its step, not all. [The catalog says which](SPEC-engine.md#the-extra-inputs-of-a-video-step).
- On `model3d`, a text wire into `model` picks the model, also one from a `split`, a `compare` or a `decide`, whatever its port is called. A 3D wire into `model` supplies a mesh to work on.
- A model takes only some of these fields. [Which ones go out](SPEC-engine.md#settings-that-only-some-models-take) is up to its row in the catalog, which can also give `num_samples` another name.
- `picture1` to `picture99` are the pictures of [a set](SPEC-engine.md#picture-sets) one by one.
- `edit` and `inpaint` may hold `sel`, `steps`, `guidance` and `promptExpansion` too. They count like those of `image`, but they are no settings and take no wire.
- `assets` is JSON text that lists every companion file with its label, link and kind.
- `modelOpts` is an object and `loras` a list. By wire they arrive [as JSON text](SPEC-io.md#how-values-are-read).

### Custom service

This step posts to the URL in the graph. The provider key is never sent there. See [custom endpoints](SPEC-engine.md#custom-endpoints).

| Type | Title | Input ports | Output ports | Fields | Needs |
| --- | --- | --- | --- | --- | --- |
| `endpoint` | Custom endpoint | text, image, audio, video | text, image, images, video, audio | url, mode, model, prompt, system, auth, size | prompt, or a wire into any input port |

`mode` decides which output port is filled.
