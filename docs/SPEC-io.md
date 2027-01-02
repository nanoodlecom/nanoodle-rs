# Inputs, settings and outputs

A workflow has inputs (the content of a run), settings (how a step works) and outputs (the results). `inspect` lists them. This page says which there are, how they are named, and how their values are read. It holds for the JavaScript, Python and Rust executors.

The examples use the JavaScript command `nanoodle` and the file [`greeting.json`](SPEC-format.md#a-complete-local-example). In Python the command is `nanoodle-py`, in Rust `nanoodle-rs`. The arguments are the same.

```sh
nanoodle inspect greeting.json
nanoodle run greeting.json --input "n2.text=reader!" --set "n3.sep= — "
```

The second command gives `Hello — reader!`. Overrides last for one run. The file does not change.

| What you want | List | In `greeting.json` |
| --- | --- | --- |
| Give the run its content | inputs | `Text` (`n1.text`) and `Text 2` (`n2.text`) |
| Change how a step works | settings | `n3.sep` |
| Read the result | outputs | `Greeting` (`n3`) |

## Which inputs there are

A field is an input when callers are meant to fill it and no wire feeds it. A wire to or from a step that does not exist counts too, here and for the outputs: `inspect` warns about it, and the graph does not run. Inspection sorts all steps, including notes, with the saved wires to assign output keys. Only valid frame port numbers from 1 to 48 can raise the minimum frame count. Steps marked `locked` have no inputs.

| Step | Inputs |
| --- | --- |
| `text`, `lettering`, `vlettering`, `qr` | `text` |
| `choice` | `selected` is one of the lines in `options`. When a wire supplies `selected`, there is no input. When a wire only brings the lines, the input is optional, lists no options and shows the saved choice. |
| `upload`, `aupload`, `vupload`, `mupload` | `image`, `audio`, `video`, `model`. The `url` of a `mupload` is the default of its `model`. |
| `dupload` | `document` |
| `llm` | `prompt`, and `system`, which is optional |
| `skeleton` | `prompt` (optional fitting notes) |
| `localskeleton` | `prompt` (optional short fitting notes or exact joint values) |
| `image`, `music`, `remix`, `tts`, `draw2d`, `build3d`, `trainnet`, `circuit`, `case`, `program`, `animated`, `motiondirector`, `artdirector` | `prompt` |
| `tvideo` | `prompt`. Optional when `multi_prompt` is wired and the catalog says that the model takes the [shots in place of the prompt](SPEC-engine.md#a-list-of-shots). |
| `facerig` | `prompt` with optional placement notes |
| `game` | `prompt`, and `game`, the text of a saved game to change, which is optional |
| `inpaint` | `prompt`, `image` and `mask`. White in the mask marks what to repaint. `prompt` is optional when the catalog says that the model takes none. |
| `model3d` | `prompt` or `image` or both, depending on the model. The picture is optional when the model also takes a prompt or a mesh, or when another picture port is wired, the prompt when it also takes a picture and one is wired to any of its picture ports or stored in the step. Both are when a wire goes into `model`: it brings a mesh, or names a model that may need something else. |
| `endpoint` | `prompt`. Optional when `text`, `image`, `audio` or `video` is wired, in every mode. |

An input is required unless the list says otherwise or the step has `optional: true`. A saved value fills a required input, so you only have to supply what is empty. The [public link](SPEC-format.md#public-links) in the `url` of an `upload`, `aupload` or `vupload` is a saved value too, and so is a [Texture maker recipe](SPEC-format.md#texture-maker-recipes) in an `upload`. A required input with no value stops the run with `missing-input` before anything is sent, unless its step [may not run](SPEC-engine.md#checks-before-a-run). Such a step fails when its turn comes.

## Input names

The key in the list is:

- the step's custom name, when the step has exactly one required input, or exactly one input in all;
- otherwise the label of the field, such as `Text` or `System prompt`.

Equal keys get a number: `Text`, `Text 2`, `Text 3`.

You can address an input in these ways. The first that fits wins. Case and outer spaces do not matter, except to tell apart two ids that differ only in case.

1. The key from the list: `Text 2`.
2. Step id and field, `n2.text`, or the step id alone when the step has one input.
3. The step's custom name.
4. The label or field name, when only one input has it.

In a script, use `nodeId.field`. It stays the same when somebody renames a step.

| Problem | Code |
| --- | --- |
| Nothing has that name | `unknown-input`. The message lists the names. |
| The name fits several inputs | `ambiguous-name` |
| A wire supplies that field | `wired` |
| The step is locked | `locked` |

If one input is given twice, the last one counts.

## Setting names

Video edit lists each keyframe time once. The ports `keyframe`, `keyframe0`
and `keyframe1` share `keyframeTime`. Any leading zeros on later numbers
are dropped, so `keyframe02` and `keyframe2` both use `keyframeTime2`.

Composite images keeps `scale`, `x` and `y` as shared defaults. With multiple
overlays it also lists the placement and numeric stack order for each overlay
port, for example `scale3`, `x3`, `y3` and `z3` for `image3`. The stack
order defaults to the port number minus one. Smaller numbers go behind
larger ones. One overlay still uses the shared controls unless the file
already has a separate value. A wire supplying a shared value hides inherited
controls for that axis. See [placement and order](SPEC-engine.md#pictures-on-the-first-one).

Settings are listed as `nodeId.field`. You can also use the step's name and field (`Poster.size`), its title and field (`Image.size`) when it has no name, or the field alone when only one step has it. A wired setting is not in the list. `x` and `y` of `overlayvideo` are listed only when the workflow holds a value for them that is not blank, and its `place` only while one of the two is neither set nor wired, because an exact position takes over from the place. For the same reason the `place` of `vlettering` is listed only while its `y` is neither set nor wired. `x` and `y` of `lettering` are listed with `when: ["backing", "color"]`, and without it when `background` is wired. A `mixaudio` step has a volume and a start for each port with a sound: `volume` and `start` for `audio`, `volume2` and `start2` for `audio2`. Each `start` is listed with `when: ["mode", "together"]`. A `vedit` step has a time for each wired keyframe: `keyframeTime` for `keyframe`, `keyframeTime2` for `keyframe2`. A locked step's settings are listed with `locked: true` and cannot be changed.

On `animate2d`, `plan`, `layout` and `clip` come from the file or a wire. The settings list includes `path`, `size` and `travel` as [fallbacks for a partial plan](SPEC-engine.md#motion-plans). A saved plan or a text wire keeps all three available. A wire into the setting itself hides it as usual.

- When every wire into `plan` comes from a Motion director, hide all three controls. Each director writes a complete plan.
- Also hide `path` when all the sources of `plan` are directors or Choice steps offering only paths. Each such Choice must have at least one option and all its options must be `drift`, `orbit`, `figure8`, `bounce` or `still`, ignoring case, outer spaces and empty lines.

`morphFit` is available only with a wire to `image2`. For older Particle morph scripts, `--set film.fit=auto` and `--set film.fit=original` still target `film.morphFit`. On `transitionimage` the `effect` menu selects `particlemorph` (default) or `inktransition`. The settings list includes both effects’ controls so that a run can change the effect and its controls together. The `when` entries identify which controls each effect uses. Ink defaults to `hold` 6, `seed` 42 and `color` `#0a1320`. Explicit values, including zero, survive switching effects. Particle morph uses `word` only in Morph mode and `color` only with a solid background. A picture on `image2` hides `word` unless an optional Image input can leave that port empty.

A [transition plan](SPEC-motion-diff.md#transition-plans) can replace individual controls. Those controls stay in the list unless wired. The `plan` field is a text area. A saved object appears as compact JSON. A director's `target` must match the selected effect. Set it with `--set` or in the file.

On `transitionvideo`, `effect` selects a crossfade or the direction in which a wipe moves. The `duration` setting is the [overlap](SPEC-engine.md#video-transitions) in seconds.

The codes are `unknown-setting`, `ambiguous-name`, `wired` and `locked`. An input cannot be set with `--set`.

## How values are read

These rules hold for saved values, for `--input` and `--set`, and for values that arrive by wire. A text on a wire into a [setting that a model offers](SPEC-engine.md#text-wires-into-settings), the `start` or `length` of a cut, the size of a `resize`, a place in percent or the `temperature` of an `llm`, is read in another way, and so are the saved and wired settings of [`particles` and `animate2d`](SPEC-engine.md#particle-backdrops-and-animate-2d) and [`transitionimage`](SPEC-engine.md#particle-morph-and-ink-transition) and [`transitionvideo`](SPEC-engine.md#video-transitions).

| Kind | Rule |
| --- | --- |
| Text | Kept exactly, with spaces and line breaks. A saved number or yes/no value is written as JavaScript does: `0` is `"0"`, `5.0` is `"5"`, `true` is `"true"`. A saved or supplied list or object is refused with `invalid-input`. One that arrives by wire becomes compact JSON. |
| Number | JavaScript number syntax. Outer spaces are fine. `0.5`, `.5`, `1e-1` and `0x10` are numbers. `50px`, `0,5`, `1_000`, `Infinity` and `NaN` are not. |
| Color | `#` and six hexadecimal digits, as in `#efe6d2`, in any case. The `#` may be missing, and outer spaces are fine. |
| Yes/no | `true`, `1`, `yes`, `on` and `false`, `0`, `no`, `off`, in any case. Outer spaces are fine. The [`gate`](SPEC-engine.md#gates-and-routes) of a `decide` step is stricter in the file and on a wire. |
| Choice from a fixed list | One of the options, in any case. Outer spaces are fine. The step gets the option as the list spells it. Lists marked "suggested" accept other values too, and nothing is changed about them. |
| `modelOpts`, `loras` | A JSON object, and a list. By wire they arrive as JSON text, and blank text means not set. In the file, text in their place sends nothing. A text with [too many](SPEC-format.md#what-the-loader-refuses) lists and objects inside each other is no JSON, here and at `extraJson`. |
| Option of a `choice` step | Exactly one of its lines. Case and spaces count. |
| File | A `data:` URL, an `http(s)` URL, or a file read with `@`. Other text is refused with `invalid-input`. |
| Document | A [saved document](SPEC-format.md#documents), or a file read with `@`, whose [name says what it is](SPEC-engine.md#documents). An `http(s)` URL and other text are refused with `invalid-input`. |

What happens to a value that cannot be used:

| Where it comes from | Number, color, yes/no or choice that cannot be read | Number outside its limits |
| --- | --- | --- |
| Saved in the file | A number or color counts as not set, and the default applies. A word that is neither yes nor no is a no. A choice that is not in the list stays as it is, see below. | Refused with `invalid-setting` |
| `--set` or the library | Refused with `invalid-setting` before anything is sent | The same |
| A wire | A number, a color, `modelOpts` or `loras` fails the step with `invalid-setting` before it sends anything. A yes/no or a choice is treated as if it were saved. | The same |

A caller may repeat the text of a saved scalar setting, ignoring outer spaces. The step still checks that value. Director targets always go through their override checks. A list or object in a saved setting cannot qualify as a repeated scalar. Check its replacement on its own, even when it matches the list or object written as text or JSON. For example, a saved `["warm"]` cannot make `--set w.temperature=warm` valid.

A choice that is not in the list goes to the step unchanged, whether it was saved or wired. `clipAxis` of `render3d`, `upAxis` of `slice-3d` and `output` of `transcribe` are then refused with `invalid-setting`. `background` of `render3d` and `composite` can be a color such as `#ff8800`. An unknown `mode` of `decide` is `pick`, and with an unknown `dir` a `vframes` step begins at the start.

For `moveset`, the `moves` choice also accepts a comma-separated list of packs and clips.
A clip can carry its own take as in `Starter, Walk@3, Kick@7` when the card's `take` is
1 through 8. A saved take must resolve to an integer from 0 through 8. Blank uses 1.
Reject malformed takes and lists in any of these three fields with `invalid-setting`
before the first request when the value is known. See [Skeleton and Moveset](SPEC-engine.md#skeleton-and-moveset) for ordering and conflicts.

Any other wired number is checked against the limits as it arrived. `0`, `-1`, `49` or `100` on `frames` of a `vframes` step fails the step. It is not moved into the range first.

`--set` accepts the value that is already saved except for an invalid Motion director `target`. A valid override can repair the saved target before a run.

`inspect` shows a saved value as it is written. What depends on it follows these rules: the outputs of a `render3d` step with the `mode` `VIDEO`, the defaults of a `slice-3d` step with the `preset` `Character`, and the check for [two wires into one input](SPEC-format.md#a-wire) behind a `decide` step with the `mode` `YesNo`.

### Blank values

- A Motion director defaults to `animate2d` only when `target` is missing. Inspection keeps an explicit blank or `null` visible. A blank, a non-string or an unknown target is [refused before any paid request](SPEC-motion-diff.md#before-the-request).
- For other settings a blank means "not set". The default applies. That holds for a yes/no and a choice too: a blank `outline` of `slice-3d` is a yes, because that is its default.
- A blank value for a required input keeps the saved one. A blank value for an optional input clears it.
- A saved `system` message that is missing or `""` becomes `You are a helpful, concise assistant.` A message of spaces, or a blank value from a caller or a wire, means no system message, unless the wire comes from an [optional Text or Document input](SPEC-engine.md#wires-that-leave-a-field-alone).
- For lengths, sizes and token limits, zero also means "not set": the empty text, `false`, `0`, `"0"`, and anything that is not text or a number. The step then uses its default or sends nothing. See [requests](SPEC-engine.md#empty-lengths-and-sizes).

### Files and the `@` sign

| Written | Meaning |
| --- | --- |
| `--input Photo=@cat.jpg` | Read the file. |
| `--input Text=@notes.txt` | Read the file as UTF-8 text. |
| `--input "Text=@@home"` | The text `@home`. |

The input decides how the file is read, not the file's name: text for a text input, bytes for a picture, sound, video, 3D or document input. A name with the ending of a picture, sound, video or 3D file says which type it is. Otherwise its first bytes do. The lists are the ones for [saved files](SPEC-report.md#file-endings). `--set` reads files in the same way.

A missing file has the code `file-not-found`. A folder or an unreadable file has `file-unreadable`. A file for a text input that is not UTF-8 has `invalid-input`, and for a text setting `invalid-setting`.

## Outputs

An output is a step with output ports whose result nothing uses: no wire starts there, or all of them lead to [`runIf`](SPEC-engine.md#run-only-if) and none is the `yes` or `no` of a step that [answers](SPEC-engine.md#gates-and-routes). A comment is never an output.

- Its key is the step's custom name, or the title of its type: `Greeting`, `Image`. Equal keys get a number, in the order of the run.
- The library also finds an output by step id.
- The value is the step's first output port. For some steps, such as `compare`, it is [the one that was filled](SPEC-report.md#all-results-of-a-step). Text is always a string. Everything else that the step returned, such as more pictures, a matte, the frames of `vframes` or the other names of `split`, is reported beside it. See [all results of a step](SPEC-report.md#all-results-of-a-step).
- For the results of a step in the middle of the workflow, use `--save-step ID`.
- An output behind a closed gate or on a route that was not taken has no value. That is not an error.

## Defaults and limits

`blank` is an empty text. "Suggested" lists are open: the model decides which values work. A `—` under Default means that nothing is set.

The aspect of a picture, the size of a video, `negativePrompt`, `steps`, `guidance`, `promptExpansion`, `resolution`, `fps`, `num_samples`, `language` of `tts` and the mode, strength and repainting range of `remix` go out only to a model that is known to take them. The catalog also holds their real defaults and limits. See [which settings go out](SPEC-engine.md#settings-that-only-some-models-take). `promptExpansion` is read as yes/no wherever it comes from, so a wired `false` turns it off, although the editor ignores a wired text there.

`model` has no default, except `tripo3d/v2.5` for `model3d`, `elevenlabs/audio-isolation` for `cleanvoice`, `demucs` for `splitsong`, `mmaudio-v2` for `videosound` and `local` for `endpoint`.

| Step | Setting | Kind | Default | Allowed |
| --- | --- | --- | --- | --- |
| `animate2d` | path | select | `drift` | drift, orbit, figure8, bounce, still |
| `animate2d` | size | number | `42` | 1 to 100 |
| `animate2d` | travel | number | `18` | 0 to 45 |
| `animate2d` | duration | number | `5` | 1 to 30 |
| `animate2d` | aspect | select | `16:9` | 16:9, 9:16, 1:1 |
| `animate2d` | backdrop | select | `auto` | auto, sea, solid |
| `animate2d` | color | color | `#101522` | — |
| `animate2d` | effect | select | `plan` | suggested: plan, none, fireflies, current, stars, aurora, petals, galaxy, rain |
| `animate2d` | density | select | `medium` | light, medium, dense |
| `animate2d` | cycles | number | `1` | 1 to 4 |
| `animate2d` | seed | number | `1` | 0 to 9999 |
| `animated` | clip | text | `Motion` | — |
| `animated` | duration | number | `2` | 0.25 to 30 |
| `animated` | loop | boolean | `true` | true, false |
| `animated` | rounds | number | `2` | 0 to 6 |
| `animated` | reasoningEffort | select | `low` | suggested: default, low, medium, high |
| `artdirector` | target | select | `spellforge` | spellforge, livingworlds |
| `artdirector` | plan | textarea | — | — |
| `build3d` | rounds | number | `2` | — |
| `build3d` | reasoningEffort | select | `low` | suggested: default, low, medium, high |
| `case` | rounds | number | `4` | — |
| `case` | reasoningEffort | select | `low` | suggested: default, low, medium, high |
| `circuit` | rounds | number | `4` | — |
| `circuit` | reasoningEffort | select | `low` | suggested: default, low, medium, high |
| `cleanvoice` | url | text | — | — |
| `collisionnet` | style | select | `rubber` | rubber, stone, gel |
| `collisionnet` | strength | number | `70` | 0 to 100 |
| `collisionnet` | seed | number | `1` | 0 to 9999 |
| `combine` | dedup | boolean | `true` | true, false |
| `compare` | op | select | `at least` | at least, at most, equals, contains |
| `compare` | value | text | — | — |
| `composite` | layout | select | `over` | layer, over, row, grid |
| `composite` | scale | number | `50` | — (when layout is layer) |
| `composite` | x | number | `50` | — (when layout is layer) |
| `composite` | y | number | `50` | — (when layout is layer) |
| `composite` | gap | number | `0` | — |
| `composite` | background | select | `transparent` | transparent, dark, light |
| `composite` | scale* | number | `50` | — (when the overlay has a separate size) |
| `composite` | x* | number | `50` | — (when the overlay has a separate horizontal position) |
| `composite` | y* | number | `50` | — (when the overlay has a separate vertical position) |
| `composite` | z* | number | — | — (when there are multiple overlay ports) |
| `decide` | mode | select | `pick` | pick, choose, score, yesno |
| `decide` | question | textarea | — | — |
| `decide` | options | textarea | — | — |
| `decide` | levels | textarea | `poor\nokay\ngood\ngreat` | — |
| `decide` | gate | boolean | — | true, false |
| `depthshift` | shiftX | number | `24` | — |
| `depthshift` | shiftY | number | `0` | — |
| `depthshift` | frames | number | `24` | — |
| `depthshift` | fps | number | `24` | — |
| `draw2d` | rounds | number | `2` | — |
| `draw2d` | reasoningEffort | select | `low` | suggested: default, low, medium, high |
| `edit` | prompt | textarea | — | — |
| `edit` | size | select | `1024x1024` | suggested: 1024x1024, 1024x1536, 1536x1024, auto |
| `edit` | aspect | select | blank | — |
| `edit` | variations | number | `1` | — |
| `edit` | seed | number | — | — |
| `effectsnet` | style | select | `sparks` | sparks, dust, bloom |
| `effectsnet` | strength | number | `70` | 0 to 100 |
| `effectsnet` | seed | number | `1` | 0 to 9999 |
| `endpoint` | url | text | `http://127.0.0.1:8787/v1/chat/completions` | — |
| `endpoint` | mode | select | `chat` | suggested: chat, image, video, audio, json |
| `endpoint` | model | text | `local` | — |
| `endpoint` | auth | text | blank | — |
| `extractaudio` | start | number | `0` | — |
| `extractaudio` | length | number | — | — |
| `facerig` | reasoningEffort | select | `low` | suggested: default, low, medium, high |
| `game` | rounds | number | `3` | — |
| `game` | reasoningEffort | select | `default` | suggested: default, low, medium, high |
| `image` | size | select | `1024x1024` | suggested: 1024x1024, 1024x1536, 1536x1024, auto |
| `image` | aspect | select | blank | — |
| `image` | variations | number | `1` | — |
| `image` | seed | number | — | — |
| `image` | negativePrompt | textarea | — | — |
| `image` | steps | number | — | — |
| `image` | guidance | number | — | — |
| `image` | promptExpansion | boolean | — | true, false |
| `image` | customCivitaiAir | text | blank | — (when model is custom-civitai) |
| `inpaint` | size | select | `1024x1024` | suggested: 1024x1024, 1024x1536, 1536x1024, auto |
| `inpaint` | aspect | select | blank | — |
| `inpaint` | variations | number | `1` | — |
| `inpaint` | seed | number | — | — |
| `ivideo` | prompt | textarea | — | — |
| `ivideo` | size | select | blank | — |
| `ivideo` | resolution | select | blank | — |
| `ivideo` | aspect | select | `16:9` | suggested: 16:9, 9:16, 1:1, 4:3, 3:4 |
| `ivideo` | duration | select | `5` | suggested: 5, 10 |
| `ivideo` | fps | select | blank | — |
| `ivideo` | num_samples | number | — | — |
| `join` | sep | text | ` ` | — |
| `lettering` | font | select | `rounded` | rounded, varsity, slab, serif, script, western, blackletter, retro |
| `lettering` | finish | select | `patch` | patch, thread, inlay |
| `lettering` | x | number | `50` | — (when backing is color or background is wired) |
| `lettering` | y | number | `50` | — (when backing is color or background is wired) |
| `lettering` | color | color | `#efe6d2` | — |
| `lettering` | backing | select | `color` | color, transparent |
| `lettering` | backgroundColor | color | `#27456b` | — (when backing is color) |
| `lettering` | shape | select | `square` | background, square |
| `lipsync` | prompt | textarea | — | — |
| `lipsync` | size | select | blank | — |
| `lipsync` | resolution | select | blank | — |
| `lipsync` | aspect | select | — | suggested: 16:9, 9:16, 1:1, 4:3, 3:4 |
| `lipsync` | duration | select | — | suggested: 5, 10 |
| `lipsync` | fps | select | blank | — |
| `lipsync` | num_samples | number | — | — |
| `lipsync3d` | mode | select | `recording` | recording, game |
| `lipsync3d` | take | number | `1` | 1 to 8 |
| `lipsync3d` | strength | number | `1` | 0.25 to 1.5 |
| `lipsync3d` | expression | select | `neutral` | neutral, happy, worried, surprised, focused |
| `lipsync3d` | blink | boolean | `true` | true, false |
| `lipsync3d` | dialogue | textarea | — | — |
| `lipsync3d` | cues | textarea | — | — |
| `livingworlds` | biome | select | `meadow` | meadow, alpine, sakura, ember, lagoon, frost |
| `livingworlds` | seed | number | `1` | 0 to 9999 |
| `livingworlds` | relief | number | `55` | 0 to 100 |
| `livingworlds` | forest | number | `55` | 0 to 100 |
| `livingworlds` | village | number | `55` | 0 to 100 |
| `livingworlds` | river | number | `55` | 0 to 100 |
| `livingworlds` | color | text | blank | — |
| `livingworlds` | plan | textarea | — | — |
| `llm` | temperature | number | `0.8` | — |
| `llm` | maxTokens | number | — | — |
| `llm` | format | select | `Text` | Text, JSON |
| `llm` | reasoningEffort | select | `default` | suggested: default, low, medium, high |
| `llm` | showThinking | boolean | — | true, false |
| `mask` | from | select | `transparency` | transparency, brightness |
| `mask` | level | number | `50` | — |
| `mask` | grow | number | `0` | — |
| `mask` | invert | boolean | `false` | true, false |
| `mixaudio` | mode | select | `together` | together, sequence |
| `mixaudio` | volume* | number | `100` | — (when the audio port with that number is wired) |
| `mixaudio` | start* | number | `0` | — (when the audio port with that number is wired, and listed with when: [mode, together]) |
| `motiondirector` | target | select | `animate2d` | animate2d, particlemorph, inktransition |
| `motiondirector` | plan | textarea | — | — |
| `moveset` | moves | select | `All` | suggested: All, Starter, Travel, Combat, Reactions, Gestures, Idle, Walk, Run, Jump, Punch, Kick, Slash, Block, Dodge, Flinch, Jab, Duck, Sneak, Limp, Backpedal, Sidestep, Look, Wave, Recoil, Stagger, Throw, Taunt, Laugh, Bow |
| `moveset` | take | select | `1` | 1, 2, 3, 4, 5, 6, 7, 8, 0 |
| `moveset` | speed | number | `1` | 0.25 to 3 |
| `music` | lyrics | textarea | — | — |
| `music` | instrumental | boolean | — | true, false |
| `music` | duration | number | — | — |
| `music` | num_samples | number | — | — |
| `music` | negative_prompt | textarea | — | — |
| `music` | seed | number | — | — |
| `overlayvideo` | place | select | `bottom right` | top left, top, top right, left, middle, right, bottom left, bottom, bottom right (unless x and y are set) |
| `overlayvideo` | x | number | — | — (when the workflow sets it) |
| `overlayvideo` | y | number | — | — (when the workflow sets it) |
| `overlayvideo` | scale | number | `30` | — |
| `overlayvideo` | fitInside | boolean | `false` | true, false |
| `overlayvideo` | start | number | `0` | — |
| `overlayvideo` | ending | select | `stay` | stay, loop, leave |
| `overlayvideo` | sound | select | `below` | below, top, both |
| `particles` | effect | select | `fireflies` | suggested: fireflies, current, stars, aurora, petals, galaxy, rain |
| `particles` | density | select | `medium` | light, medium, dense |
| `particles` | cycles | number | `1` | 1 to 4 |
| `particles` | seed | number | `1` | 0 to 9999 |
| `particles` | aspect | select | `16:9` | 16:9, 9:16, 1:1 |
| `particles` | duration | number | `5` | 1 to 30 |
| `program` | rounds | number | `4` | — |
| `program` | reasoningEffort | select | `low` | suggested: default, low, medium, high |
| `qr` | look | select | `snow` | snow, lawn, marble, walnut, velvet, cotton, plain |
| `qr` | codeTexture | select | blank | plain, hedge, grass, moss, snow, ice, sand, slate, blackMarble, whiteMarble, paving, concrete, brick, terracotta, plaster, walnut, oak, paleWood, cork, velvet, linen, cotton, denim, wool, leather, rust |
| `qr` | codeColor | color | blank | — |
| `qr` | backTexture | select | blank | plain, hedge, grass, moss, snow, ice, sand, slate, blackMarble, whiteMarble, paving, concrete, brick, terracotta, plaster, walnut, oak, paleWood, cork, velvet, linen, cotton, denim, wool, leather, rust |
| `qr` | backColor | color | blank | — |
| `qr` | place | select | `bottom right` | bottom right, bottom left, top right, top left, center |
| `remix` | lyrics | textarea | — | — |
| `remix` | duration | number | — | — |
| `remix` | music_mode | select | blank | — |
| `remix` | strength | number | — | — |
| `remix` | repainting_start | number | — | — |
| `remix` | repainting_end | number | — | — |
| `render3d` | mode | select | `image` | image, video |
| `render3d` | azimuth | number | `35` | — |
| `render3d` | elevation | number | `18` | — |
| `render3d` | distance | number | `1.9` | — |
| `render3d` | width | number | `800` | — |
| `render3d` | height | number | `600` | — |
| `render3d` | background | select | `dark` | dark, light, transparent |
| `render3d` | clipAxis | select | `none` | none, x, y, z |
| `render3d` | clipPos | number | `0` | — |
| `render3d` | clipSweep | boolean | — | true, false |
| `render3d` | explode | number | `0` | — |
| `render3d` | isolate | text | — | — |
| `render3d` | animClip | text | — | — |
| `render3d` | animTime | number | `0` | — |
| `render3d` | turntable | number | `360` | — |
| `render3d` | duration | number | `2` | — |
| `render3d` | fps | number | `24` | — |
| `resize` | mode | select | `fit` | fit, fill, exact |
| `resize` | width | number | — | — |
| `resize` | height | number | — | — |
| `resize` | focusX | number | `50` | 0 to 100 (when mode is fill) |
| `resize` | focusY | number | `50` | 0 to 100 (when mode is fill) |
| `slice-3d` | preset | select | `default` | default, character |
| `slice-3d` | clip | text | blank | — |
| `slice-3d` | frames | number | `1` | 1 to 64 |
| `slice-3d` | slices | number | `48` | 8 to 128 |
| `slice-3d` | resolution | number | `48` | 16 to 128 |
| `slice-3d` | palette | number | `16` | 0 to 64 |
| `slice-3d` | outline | boolean | `true` | true, false |
| `slice-3d` | upAxis | select | `auto` | auto, x, y, z |
| `soundtrack` | loop | boolean | `false` | true, false |
| `soundtrack` | keepSound | boolean | `false` | true, false |
| `soundtrack` | videoVolume | number | `100` | — (when keepSound is true) |
| `soundtrack` | audioVolume | number | `100` | — (when keepSound is true) |
| `spellforge` | spell | select | `portal` | portal, fireball, lightning, bloom, frost, nova, void, tide |
| `spellforge` | blendWith | select | `void` | portal, fireball, lightning, bloom, frost, nova, void, tide |
| `spellforge` | blend | number | `0` | 0 to 100 |
| `spellforge` | intensity | number | `65` | 0 to 100 |
| `spellforge` | seed | number | `1` | 0 to 9999 |
| `spellforge` | duration | number | `2` | 0.5 to 8 |
| `spellforge` | frames | number | `16` | 4 to 32 |
| `spellforge` | color | text | blank | — |
| `spellforge` | plan | textarea | — | — |
| `split` | missing | select | `stop` | stop, empty |
| `sprite-stack-render` | yaw | number | `35` | — |
| `sprite-stack-render` | pitch | number | `30` | 0 to 90 |
| `sprite-stack-render` | spacing | number | `1` | 0 to 4 |
| `sprite-stack-render` | scale | number | `3` | 1 to 8 |
| `sprite-stack-render` | turntable | boolean | `false` | true, false |
| `sprite-stack-render` | duration | number | `3` | 0.25 to 30 |
| `sprite-stack-render` | fps | number | `24` | 1 to 60 |
| `sprite-stack-render` | yawStart | number | `0` | — |
| `sprite-stack-render` | yawEnd | number | `360` | — |
| `steeringnet` | style | select | `seek` | seek, orbit, evade |
| `steeringnet` | strength | number | `70` | 0 to 100 |
| `steeringnet` | seed | number | `1` | 0 to 9999 |
| `trainnet` | rounds | number | `2` | — |
| `trainnet` | reasoningEffort | select | `low` | suggested: default, low, medium, high |
| `trainnet` | training | select | `normal` | quick, normal, long |
| `transcribe` | language | text | `auto` | — |
| `transcribe` | output | select | `text` | text, times, srt, speakers |
| `transcribe` | url | text | — | — |
| `transitionimage` | effect | select | `particlemorph` | particlemorph, inktransition |
| `transitionimage` | mode | select | `morph` | morph, scatter, gather (when effect is particlemorph) |
| `transitionimage` | morphFit | select | `original` | auto, original (when effect is particlemorph) (when image2 is wired) |
| `transitionimage` | word | text | `BLOOM` | — (when effect is particlemorph) |
| `transitionimage` | scatter | number | `83` | 0 to 150 (when effect is particlemorph) |
| `transitionimage` | backdrop | select | `night` | night, solid (when effect is particlemorph) |
| `transitionimage` | direction | select | `right` | right, left, up, down, center (when effect is inktransition) |
| `transitionimage` | detail | number | `74` | 0 to 150 (when effect is inktransition) |
| `transitionimage` | fit | select | `cover` | cover, contain (when effect is inktransition) |
| `transitionimage` | color | color | `#101522` | — |
| `transitionimage` | playback | select | `loop` | loop, once |
| `transitionimage` | hold | number | `10` | 0 to 40 |
| `transitionimage` | duration | number | `8` | 1 to 30 |
| `transitionimage` | aspect | select | `16:9` | 16:9, 9:16, 1:1 |
| `transitionimage` | seed | number | `1` | 0 to 9999 |
| `transitionimage` | plan | textarea | — | — |
| `transitionvideo` | effect | select | `crossfade` | crossfade, wipeleft, wiperight, wipeup, wipedown |
| `transitionvideo` | duration | number | `1` | 0.1 to 10 |
| `trim` | start | number | `0` | — |
| `trim` | length | number | `30` | — |
| `trimvideo` | start | number | `0` | — |
| `trimvideo` | length | number | — | — |
| `trimvideo` | size | select | `send` | send, keep, 1920, 1280, 854, 640 |
| `tts` | voice | text | — | — |
| `tts` | language | text | — | — |
| `tts` | speed | number | `1` | — |
| `tts` | instructions | textarea | — | — |
| `tts` | response_format | select | — | — |
| `tvideo` | size | select | blank | — |
| `tvideo` | resolution | select | blank | — |
| `tvideo` | aspect | select | `16:9` | suggested: 16:9, 9:16, 1:1, 4:3, 3:4 |
| `tvideo` | duration | select | `5` | suggested: 5, 10 |
| `tvideo` | fps | select | blank | — |
| `tvideo` | num_samples | number | — | — |
| `vedit` | prompt | textarea | — | — |
| `vedit` | size | select | blank | — |
| `vedit` | resolution | select | blank | — |
| `vedit` | aspect | select | — | suggested: 16:9, 9:16, 1:1, 4:3, 3:4 |
| `vedit` | duration | select | — | suggested: 5, 10 |
| `vedit` | fps | select | blank | — |
| `vedit` | num_samples | number | — | — |
| `vedit` | keyframeTime* | number | `0` | — (when the keyframe port with that number is wired. Only the first one has the default) |
| `vframes` | dir | select | `end` | end, start |
| `vframes` | frames | number | `1` | 1 to 48 |
| `vframes` | gap | number | `0.5` | — |
| `vframes` | stride | number | — | 1 or more |
| `vframes` | startSec | number | — | — |
| `vframes` | endSec | number | — | — |
| `vision` | q | textarea | `Describe this image.` | — |
| `vlettering` | finish | select | `patch` | suggested: patch, thread, inlay, neon, marquee, lightpen, fireflies, fire, fireworks, stardust, aurora, cloud, snow, koi, petals, train, candycane, swings, tiles, chrome, gold, glitch |
| `vlettering` | font | select | blank | rounded, varsity, slab, serif, script, western, blackletter, retro |
| `vlettering` | place | select | `middle` | top, middle, bottom (unless y is set) |
| `vlettering` | ending | select | `leave` | leave, stay, loop |
| `vlettering` | size | select | `medium` | large, medium, small |
| `vlettering` | start | select | `arrive` | arrive, there |
| `vlettering` | x | number | `50` | — |
| `vlettering` | y | number | — | — |
| `vlettering` | aspect | select | blank | 16:9, 9:16, 1:1, 4:5 |
| `vlettering` | duration | number | — | — |
| `vlettering` | color | color | `#efe6d2` | — |
| `vlettering` | backgroundColor | color | `#101522` | — |
| `voicenet` | speaker | select | `bright` | bright, warm, clear, deep |
| `voicenet` | delivery | select | `natural` | natural, upbeat, gentle |
| `voicenet` | pace | number | `100` | 75 to 125 |
| `voicenet` | pronunciations | textarea | — | — |
| `voicenet` | cast | textarea | — | — |

Voice Network reads `pace` as a whole percentage of the usual speaking rate. Its optional `pronunciations` holds up to eight [respellings](SPEC-engine.md#voice-network) such as `Nyx = nicks`.

With `preset` set to `character`, `slice-3d` uses resolution 128, 80 slices, palette 0 (all source colours) and an outline. Values that you set still win over the preset.

[`conformance/nodes.json`](../conformance/nodes.json) has this table for programs. A test keeps the two equal.
