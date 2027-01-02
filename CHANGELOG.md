# Changelog

## 0.24.4 (2027-01-02)

### Changed
- The shared specs and cases are those of nanoodle-js 0.44.0, where **Program** shows the finished thing in a simulation. This package still has no Circuit, Case or Program, and a graph with one of them still stops with `unknown-node-type` before anything is paid for.

## 0.24.3 (2027-01-02)

### Fixed
- Saved workflows using `wavespeed-ai/magixx` now send `magixx` to the video provider. Both names use the same validation. The saved workflow stays unchanged.
- Changing the selected video model now wins over a stale MAGIXX name in the saved options or an incoming JSON wire. Other model overrides keep their existing behavior.
- When a writer chooses the video model, the executor looks up the catalog once before running the writer. A known MAGIXX step with no listing stops before a writer can spend money preparing options.

## 0.24.2 (2027-01-02)

### Fixed
- Game checks its four trained network inputs before making a paid request. A new wire replaces the saved network at the same input. Both Game and Train Network check locally available network data before an unrelated writer can start.
- Two-speaker avatars use the active speaker setting, including overrides from JSON and individual wires. Missing or incompatible voices stop a job before a paid request. LongCat 1.6 accepts recordings beyond 64 seconds and trims them to its billing limit.
- VEED Fabric 2.0 defaults to 720p. Version and resolution wires now take effect before the first paid step. An unsupported pair or a recording over the selected version’s limit stops the job.
- MAGIXX jobs now send the requested text, first frame, references, edit or extension. Validate the saved and wired inputs together before a paid step, including the prompt length, reference limits, sound and seed.
- Image→Video, Avatar and Video edit refuse a model declared to take text alone. Avatar also stops before a paid step when a required source clip cannot be sent.
- PixVerse v7 checks the selected provider after applying input wires. The fal route takes text or a single starting image and a prompt of up to 2,048 UTF-8 bytes.

## 0.24.1 (2027-01-02)

### Fixed
- A Train Network step could end with "the loop page failed: Promise was collected" in Chrome 151. The browser lost an answer of the page when it freed memory just before the delivery. The page now keeps it, as in nanoodle-js 0.43.2. Chromium 160 was not affected.

## 0.24.0 (2027-01-02)

### Added
- **Train Network** (`trainnet`), as in nanoodle-js 0.43.0. It trains a small neural network for a game: waves, flames, floors, creatures, heights. A chat model writes a program that makes examples, the step checks and improves it, and the network learns from 512 of them in Chromium on your own computer. The training costs nothing.
- Its `network` output goes into the new `trained`, `trained2`… inputs of Game. The Game model is told what the network shows and how to call it, and the finished game runs it offline. Other outputs are a small `preview` page, pictures, a `guide` and a `report`.
- `Live` has `step`, `steps`, `examples`, `closeness`, `fight` and `training` while a network trains.

## 0.23.3 (2027-01-02)

### Changed
- A graph with a Circuit, Case or Program step stops with `unknown-node-type` before anything is paid, as before. These steps are new in nanoodle-js 0.42.0 and run only there and on the website for now. The shared specs describe them.

## 0.23.2 (2027-01-02)

### Fixed
- Game, Draw 2D and Build 3D apply an edit that adds lines in two places and ends with blank lines past the end of the file. They often asked the repair model about such an edit, which cost a second request. The Patchling in the page they run is now 0.4.2.

## 0.23.1 (2027-01-02)

### Fixed
- Speech honors the selected format, speed range and voice instructions, including values from wires and `--set`. Qwen Audio 4 keeps an explicit MP3 choice when the model defaults to WAV.
- Long speech splits on the model's actual limits, including Qwen's double weight for Han characters and Kotoba's UTF-8 byte limit. If a saved input or a known wire cannot fit, the run stops before other steps send requests.
- Transcribe prepares local audio for Qwen Audio 4 ASR, splits long recordings and checks the language, output and minimum duration before upload. It refuses requests for timestamps or speakers on this model.
- A long file path no longer hides a silent video's missing audio stream. Mixing in a soundtrack works, and a damaged file with similar words in its name still fails.

## 0.23.0 (2027-01-02)

### Changed
- The delivery ParticleGAN takes Natural, Upbeat or Gentle as an input. Compare the same character, line and take with different deliveries. Captions and mouth movements follow each reading.
- The English spelling ParticleGAN gets 175 more pronunciations exactly right on 12,633 held-out words. Custom name readings still take precedence.

## 0.22.0 (2027-01-01)

### Changed
- Games with a Voice Network now use eleven conditional ParticleGANs, including pronunciation, timing, accent selection and sound refinement. The same speaker, line and take repeat consistently offline. Existing graphs and cast settings still work.

## 0.21.2 (2027-01-01)

### Changed
- Motion director places edits by the rules of Patchling 0.4.0. It accepts more diffs: mixed line endings, a blank line between two hunks, a hunk that starts with `@@ @@`. It now refuses an edit with a wrong end-of-file mark, a last hunk with too few lines when nothing closes the fence of the diff, and a few edits whose place is in doubt. The rules are in [SPEC-motion-diff](docs/SPEC-motion-diff.md).
- Patchling 0.4.0 now applies the edits of Game, Draw 2D and Build 3D. More edits with slightly wrong lines or old names fit at once, so fewer repairs need a second request. The small model for repairs may also answer with edit blocks.

### Fixed
- In Game, Draw 2D and Build 3D, an edit that is already in the page a few lines from its number no longer goes to a second copy of the same code. This includes an edit that only removes lines.
- When a part of an answer is in the page already, its lines now count for the line numbers of the parts below it. One of those could go to a wrong copy of the same line before.
- Several edit blocks in one fence, each with the name of the file, are now applied.
- A part that the end of the answer cuts off is no longer applied. The next repair request names it, without a request to the small model. This also goes for a part that belongs to another file, which was dropped without a word before.

## 0.21.1 (2027-01-01)

### Fixed
- LLM steps now keep the temperature within the limits the final model declares for automatic routes. A saved number or `--set` override that needs adjustment gives a warning. Wires and the default fit the same range, and the saved graph stays unchanged.

## 0.21.0 (2027-01-01)

### Added
- A game can give a character four readings of a line. Pass `{ take: 2 }` to `prepare` and `say` to use the second reading. Each take has its own timing for captions and mouth movements.

### Changed
- Voice Network games use a new offline English model. The same four speakers can change rhythm and emphasis across repeated phrases. Existing cast assignments and voice wires still work.

## 0.20.2 (2027-01-01)

### Fixed
- In Game, Draw 2D and Build 3D, an edit that fits several places needs a clear line number or more context. Even a single ambiguous edit now gets one repair attempt before it is reported.
- Repeating a numbered change in the same reply no longer sends it to a second copy of the code. A change already visible at its numbered lines can stay in place when the rest of the reply is applied.

## 0.20.1 (2027-01-01)

### Fixed
- Game, Draw 2D and Build 3D keep more of a model’s edit. When one part of it does not fit, every other part that fits still goes in, also one without a line number.
- Line numbers now follow the parts of an edit that went in before. A part with the right number no longer lands in the same lines further up. When the same lines stand in several places and the number is not clearly nearest to one of them, the part is asked for once more instead of guessed.
- A part that the small model leaves out of its answer is named in the next repair request. Before, it was forgotten without a word.
- In a page with Windows line endings, the last line of a part keeps its own when the edit has them too.

## 0.20.0 (2027-01-01)

### Added
- One Voice Network can give a Game up to four persistent characters. Set Cast to one assignment per line, such as `Pip = bright` and `Sol = deep`. Use `kitNetwork.voice("Pip")` for Pip’s speech, captions and mouth. Each character can speak or stop independently.
- Clear and Deep join Bright and Warm. A shared conditional ParticleGAN model speaks English locally. Existing games can keep using `kitNetwork.voice()`.

## 0.19.1 (2027-01-01)

### Fixed
- The default provider's catalog no longer changes a routed model's picture count, input limits, settings or speech language when both run in one workflow.
- Each model uses its own address when checking local inputs. A routed model cannot choose a file for the default provider's key to open.
- Routed chat accepts streamed replies without a progress listener. A converted price fills a missing cost, and failed speech or transcription jobs keep their IDs without polling.
- A connection from routed speech or pictures to a step that only takes public links now fails before either model is called.
- Routed images and speech must arrive inline. An invalid batch still preserves the inline pictures it returned. A refused URL transcription no longer causes a second upload to a routed model.

## 0.19.0 (2027-01-01)

### Added
- Library callers can use `Ctx::set_model_endpoint` to send individual chat, image, speech and transcription steps to a fixed synchronous API. Graphs cannot choose this connection or its headers. The CLI and default client keep their existing behavior.

## 0.18.1 (2026-12-31)

### Fixed
- Game now rejects an object or array saved in `voice`. Lip Sync 3D does the same for `mode`, `expression` and `blink`. These values return `invalid-setting` before any paid request. Blank and null fields remain valid. Lip Sync 3D still uses connected settings in place of saved values.

## 0.18.0 (2026-12-31)

### Added
- **Voice Network** gives a Game an offline English voice. Connect `voicenet.network` to `game.voice` through the same Network input as Collision, Effects and Steering for spoken announcements or character dialogue. Pick Bright or Warm, delivery and pace. Set pronunciations for names and abbreviations. The game uses embedded ParticleGAN models and needs no speech service.
- **Lip Sync 3D** can prepare a fitted face for live dialogue in `game` mode. Wire the model to Game alongside Voice Network. Recording mode still follows one audio file.

### Changed
- **Effects Network** now draws individual particles from its learned ParticleGAN rows. Each event keeps its overall profile, count and forces. Replays are deterministic, though the individual sparks differ from earlier builds.

## 0.17.1 (2026-12-31)

### Fixed
- When a saved setting is an object or list, `--set` and library overrides now validate the replacement even if its text matches the old value’s string representation. Invalid overrides return `invalid-setting` before any request.

## 0.17.0 (2026-12-31)

### Added
- Collision Network, Effects Network and Steering Network make JSON recipes locally. Game accepts each on its own input and embeds the selected networks in the playable page.

## 0.16.1 (2026-12-31)

### Fixed
- Skeleton and Local Skeleton now recognize the same whitespace as the editor when checking fitting notes for inline media. This covers U+FEFF and U+0085.
- Moveset checks the playback speed before asking for a missing mesh. A connected value takes precedence over the saved speed.

## 0.16.0 (2026-12-31)

### Added
- **Local Skeleton** uses a compact model and Patchling in your browser. No key is required.
- **Skeleton** fits a standing GLB with one Patchling edit and shows the joints from two angles.
- Follow long gloves past the wrist, keep material seams together and repair damaged normals on generated meshes.
- Share one skin across compatible Build 3D solids and track the corners of flat boot soles as they roll.
- **Moveset** runs locally. It gives a fitted character 24 moves with eight variations each. Choose one take or export all 192 clips in one model. Wire the resulting GLB to Game.
- Game can blend Moveset clips locally, keeping boots above the floor and guiding arms around the character.
- One-shot clips from Moveset reach the last pose in Render 3D and Slice 3D. Game can select a few moves from a large library.
- Choose a different take for each clip in one **Moveset**. For example, `All, Walk@3, Kick@7` keeps the other 22 clips on the default take. Clip names stay the same for Game.

## 0.15.1 (2026-12-30)

- Resize / crop now keeps the position chosen in the editor with `focusX` and `focusY`. Older workflows still crop the center.
- Overlay video honors `fitInside` when a clip would extend beyond the frame. The default still allows clipping. Half-pixel positions now round the same way as in the editor.
- The Composite images step respects each overlay's size, position and stack order, even with an empty optional upload. Use `--set` to edit individual layers by their picture number.
- The report schema accepts Document inputs and outputs. The conformance runner checks each JSON report against that schema.
- Video edit lists a keyframe time once even when several saved wire names refer to it.
- Choice no longer asks callers for a selection that a wire already supplies.
- Video edit and Avatar accept `size`, `aspect` and `duration` through `--set`. Omitting them still leaves the choice to the source and model.

## 0.15.0 (2026-12-30)

### Changed
- **Build 3D** now creates the reef dragon in `directed-trio.json`. It takes its own prompt and model. The free `lagoon.json` example runs Spell Forge and Living Worlds locally.
- **Art Director** edits plans for Spell Forge (the default) and Living Worlds. Saved workflows with a retired step or target stop before a paid request. Add Build 3D explicitly to generate a custom model.

## 0.14.0 (2026-12-29)

### Added
- **Creature Breeder**, **Spell Forge** and **Living Worlds** run locally in Chromium. Connect a palette image, edit the settings or replay a JSON plan. Feed creature DNA to another breeder, use the spell sheet and layout in Animate 2D, or load the island GLB in Game.
- **Art Director** edits a matching design plan with one paid chat request and Patchling. Checks catch incompatible targets, invalid settings and bad parent DNA before a known failure can cost money.

## 0.13.0 (2026-12-29)

### Added
- **Game** gives the model named references, clip timing and compact previews. Large images keep their resolution in the playable file when space allows. Edits send the new art and a playtest, and repairs reuse the file descriptions. Inline media are restored locally after each patch.
- **Draw 2D** sprite sheets carry their clip layout. Wire a sheet to Game to use the animations by name, including in saved games.
- **Game** exposes local measurements in `window.artInfo`, including visible image bounds and colors, 3D bounds and clip times, audio markers and estimated activity, and changes between sampled video frames.
- **Draw 2D, Build 3D and Animated** share compact reference previews. Repairs keep the current result and the measurements they need. Inline media in editable drawing and model programs stay local.

## 0.12.0 (2026-12-29)

### Added
- **Face Rig** (`facerig`) uses one Patchling edit to place speech and expression controls on an uploaded or built GLB.
- **Lip Sync 3D** (`lipsync3d`) turns a voice into a one-shot morph animation locally. Edit timings, choose a ParticleGAN take and keep the original audio.
- **Game** accepts per-character facial controls and speech timed to an audio clock. The game runs with the assets locally. Its model sees the face interface, with no mesh, voice, trained weights or face screenshots.

## 0.11.0 (2026-12-29)

- **Animated** (`animated`) adds a motion clip to an existing GLB. Describe the move, name the clip and choose its duration. A chat model edits keyframes with Patchling. The step checks the resulting motion and outputs the model, a preview, a pose sheet and a report. It preserves the mesh, materials, skin and existing clips.
- `loop` defaults to true. Turn it off for a motion that ends in a held pose. Render 3D videos play the newest Animated clip by default and honor its loop setting.

## 0.10.1 (2026-12-29)

- Game, Lettering and other Chromium steps can start even when the system temporary directory is too long for a Unix socket. The runner uses a short, private directory and removes it when the browser closes.
- On Linux the runner prefers the installed Chrome over a Playwright download so Game can use its sandbox. An explicit `NANOODLE_CHROME` path still wins and is checked before model calls.

## 0.10.0 (2026-12-28)

- **Transition image** (`transitionimage`) offers Particle morph and Ink transition under one `effect` setting. Existing `particlemorph` and `inktransition` workflows keep their effect, connections and output names. Motion director targets the selected effect.
- **Transition video** (`transitionvideo`) joins two clips with a crossfade or a wipe in any of four directions. `duration` sets the overlap in seconds. Sound fades across the join. If the sound starts before the first picture or ends after the last, the video holds that picture. The step runs locally with FFmpeg.
- **Animate 2D** (`animate2d`) draws a moving picture or a sprite sheet. **Particle backdrop** (`particles`) draws one of seven looping scenes. Both render locally with Chromium and FFmpeg and need no key.
- **Particle morph** turns a picture into sparks that form a word or another picture. **Ink transition** reveals one picture through another. Both make a silent MP4 locally, either one way or in a loop.
- Partial Animate 2D plans keep the card’s path, size and travel unless the plan replaces them. Particle morph can auto-fit both pictures with `morphFit: "auto"`. Existing films keep their original framing.
- **Motion director** (`motiondirector`) edits a motion plan for Animate 2D, Particle morph or Ink transition. Set `target` to `animate2d` or the selected image effect. Only an omitted target defaults to Animate 2D. Invalid targets stop the run before any model request. The director uses one chat request and applies the diff in memory. A rejected edit keeps the reported cost.
- The executor checks wires to these steps and validates known plans, sprite layouts, particle settings and transitions before any paid step runs. A Motion director wired to a setting such as size or picture fit now stops the run early when that setting is certain to read the whole plan as one value. Diagnostics for broken wires name the nodes to reconnect.
- Motion plans and other JSON sent to models match the editor’s number formatting, including ties in the last decimal place.
- Image inputs can draw version 3 texture recipes. MOSS Image accepts up to three LoRAs.
- Saved settings and text wires can trigger a model list lookup before the run. Known invalid settings on wires now stop the run early. Video requests use the sound switch named by the model.

## 0.8.0 (2026-12-27)

The steps `animate2d`, `motiondirector` and `particles` of the editor are not in this version.

### New
- **New step `overlayvideo`**: lays one video over another, such as a cutout or a small picture in a corner. It has the inputs `video` and `top`. `place` or `x` and `y` say where the upper one goes, `scale` how wide it is in percent, `start` when it appears, `ending` whether its last picture stays, it starts again or it goes away, and `sound` which of the two is heard. Clear parts of a WebM or MOV let the lower video through. It is free and runs with ffmpeg. The same videos and settings always give the same file.
- A text on a wire can set `scale`, `x`, `y` and `start` of that step. `30%` counts as 30 there.
- **Words at a place of their own.** `lettering` and `vlettering` have the settings `x` and `y`: where the middle of the words goes, in percent of the picture. 0 is the left or top edge, 100 the right or bottom one. The words stay whole, and beside an edge they get smaller or take more lines. A text on a wire can set both, `30` or `30%`. In a film `y` takes over from `place`. Without them the pictures and films are the same as before.
- **Text wires reach the settings of about 160 more picture models**, which the catalog leaves out: steps, guidance, styles, file formats, upscale factors, reasoning and more. A wired model also keeps those of the saved settings that it has. A run without such wires sends what it sent before.
- **More models make a portrait talk.** `lipsync` works with models that also make plain clips: Seedance 2.6, HappyWan and P-Video 2 Pro. It always asks them for that job, sends no length and no shape, and refuses a sound that is too long for it. Such a step used to get a plain clip when the mode was not saved.
- **New lips for a clip.** `vedit` with the mode `lipsync` gives the people in a clip new lips for the sound at `audio` (P-Video 2 Pro). The run used to be refused.
- **A list of shots in place of the prompt.** Models that take either one, such as Kling 3.0 Turbo, get the list from `multi_prompt` alone. `tvideo` then needs no prompt. The durations of the shots set the length of the clip, and a sum that the model does not make is refused before anything is paid.
- **Several keyframes, each with its time.** `vedit` has `keyframe2`, `keyframe3` and so on, with the settings `keyframeTime2` and `keyframeTime3`, for LTX-2.5 Shot Edit. Two at the same time, a later one without a time, and that model without any are refused.
- **Pictures in the middle.** `ivideo` has `middle1`, `middle2` and so on, for the pictures between the first and the last one (Kling 4.0).
- **A film from a 3D layout.** `vedit` with the mode `layout-to-render` gives the video of a 3D scene the look of the picture at `look` (LTX-2.5 Upscale).
- **Background music.** `tvideo` and `vedit` have the port `background_music` for models that load music from a link (Copycat).
- **A picture or a video for Music.** `music` has the inputs `image` and `video`, for models whose entry in the catalog names a key for one: Lyria 3.5 takes a picture and Mirelo SFX 2.0 a video. Only a public `https` link will do. A file, a picture that an earlier step draws, and a model that takes none are refused before anything is paid.
- **A 3D file that the next step cannot read is refused before anything is paid.** The kind of the file in a 3D input is read from its first bytes, its name, its type or its link, and the message says what the step takes: an STL is no use to `tripo3d/smart-segment/model`, and Render 3D opens GLB and glTF. A file of an unknown kind still goes out.
- **A file for a Tripo model is refused before anything is paid**, because these models open only a public link.
- **A cutout that is sure to be a JPEG is refused before anything is paid**, when a Mask step goes by its see-through parts.

### Changed
- **Drawings in Chromium take turns.** `lettering`, `qr` in a decorated look and Texture maker pictures are drawn one at a time in a process, and the two minutes count from the turn of a step. Several at once could all run out of time on a computer without a graphics chip.
- VP9 without a named matrix is read as BT.601 at any size, as a browser does. It used to be BT.709 from 720 lines on.
- **More than one picture for a 3D model that is not in `--catalog`**: the run asks NanoGPT for its public list of 3D models, which is free, and sends all of them under the names of that model. The same goes for a picture at `reference`. When the list does not come, the run is refused before anything is paid. It used to send the first picture and pay for a result without the others.
- **A `lipsync` step with one of the models above, new lips and a 3D layout need the entry of the model.** Without `--catalog` the run asks NanoGPT for its public list of video models, which is free. When the list does not come, the run is refused: the model would make a plain clip at full price. A step with a list of shots asks for it too.
- **A setting of a 3D model that only counts beside another one** goes out with it alone, such as the animations of a model without its rig. When it was set, the warning `setting-dropped` names it.
- **All pictures of a step go to more steps.** A wire from `images` brings the whole list to `composite`, `game`, `draw2d`, `build3d`, to the references and the middle pictures of a video step, and to a `model3d` model that takes several pictures and names no sides, as views of one object. So one wire is enough for a `composite`. What is over the limit of the model is left out with a warning.
- A model with a place for each picture, such as `google/virtual-try-on`, takes the first picture of such a list in each place. The run used to stop after the pictures were paid for.
- **More graphs that are sure to fail are refused before anything is paid.** Two wires that always bring two values into one input are now found also when a text that nobody knows yet opens both steps at `runIf`, when other parts of the workflow hold more than 8 yes-or-no answers, and when there are more than 8 before the step itself and the two wires always bring something.
- **A known text that is no use to its step stops the run before anything is paid**: a blank one for a prompt, and words where a picture, sound, clip or 3D file belongs. The step used to fail at its turn, after others were paid for.
- **More files are refused before the run where only a public link will do.** The run now looks through a Decide at the pictures that it can hand on, at the text that a wire brings to an input step or to the `start` of a Trim video, and past one that was left empty. When several wires can bring the file, the best of them counts.
- **A picture that Image, Edit or Inpaint makes is refused as the `background` of `vedit`** before anything is paid, because it has no public link. Models of Recraft can answer with a link, so they start.
- A custom endpoint takes any text at `image`, `audio` and `video`, because a server of your own can know a file by a name. It gets a wire from `images` as a list also when there is one picture in it.
- A picture for Bria Upscale Exact is made smaller when more than its 72 megapixels would come out. The factor of an upscaler counts by the size that goes out, no longer by the saved one.
- For `ideogram/v4.5/edit`, `ideogram/v4.6` and `bria/fibo-2`, `inpaint` sends no size and no shape, and warns when one is saved. The result has the size of the picture.
- A `model3d` step without the 3D file that it needs says “Connect a 3D file first.”, no longer “a model”. `composite` with fewer than two pictures says “Connect at least two pictures.” When a mode belongs to another step, the message names that step.
- A `model3d` step whose model comes on a wire runs without the picture or the prompt that only the saved model needs. `inspect` lists the prompt as required until a picture or a 3D file is wired.
- `inspect` and the settings of a graph list a time for each wired keyframe.

### Fixed
- **A sound is as long as its bytes say.** An MP3 with the silence that its encoder added, and an M4A or MP4 with a start or an end that is cut off, had a few hundredths of a second too much. So a recording of exactly 15 minutes went out in two parts, which can cost more, and a cut had silence at its end. A sound that begins later than its clip is cut at the right place.
- The length of a bare AAC file is right. It used to be a guess from its size.
- A sound file that is made to be slow to read no longer holds up a run.
- A part of a recording for which the model sends no text at all is empty, without the warning that the names of the speakers are missing.
- `transcribe` sends a link with a space in it as a link. The file behind it used to be uploaded.
- A recording that is served without a real type, such as `application/octet-stream`, is sent under the type that its first bytes show.
- `game`, `draw2d` and `build3d` are refused before anything is paid when Chromium cannot start its sandbox, as on a new Ubuntu. The steps in front of them used to be paid for nothing. The same goes for a picture in the graph on `drawing` that no `draw2d` step made.
- A PNG with damaged pixels is called damaged. The step used to pass on the words of the library that unpacks it.
- Chromium ends when the command that started it is killed, now also on macOS and when a script starts Chromium. On Windows it can still keep running.
- A Trim video step whose saved `size` is an object makes 720p, as in the other executors. It used to make the file small enough for a request.
- A step that draws in Chromium no longer fails when a network of the computer comes or goes at that moment, such as that of a container.
- **Inpaint works with `ideogram/v4.5/edit`, `ideogram/v4.6` and `bria/fibo-2`.** They read the mask under another name than the one that it was sent under. The two Ideogram models change what is black in the mask, and the step turns it round for them.
- When a wire names another video model, the step no longer asks it for a job that the step cannot do. A `vedit` step could ask for a clip from a picture, which was paid for and was not the edit.
- When a wire names another model for a `model3d` step, the settings of the saved one stay behind. They used to go out with a request that is paid for.
- **No old picture goes out beside a new character.** A picture that is wired to `image` of a `vedit` that puts it into the clip now replaces every picture saved in `modelOpts`, whichever of the five names it has.
- **A paid result is no longer lost when its link has no scheme**, such as `//files.example/a.png`.
- A text on a wire that only begins like a link, such as `https://`, goes on to a custom endpoint, which takes any text. It used to stop the step, after what it needs was paid for.
- A link with a user name or a password in it is not opened, as in the other executors. The name and the password used to go out with the request.
- A link in an answer that is a number or an object fails the step with `empty-result` and its price.
- `splitsong` fails with `empty-result` when the finished job has no sound that can be used. It used to end as `done` without an output or a warning.
- A chat answer that is a list of plain texts is read. It used to be empty.
- An answer of a custom endpoint with half an emoji, or with lists inside each other up to 512 deep, is read. It used to be refused as not JSON, after the server had done the work.
- An Image input that is wired to `images` gets the first picture, not the whole list, and so does an input that reads text.
- **A picture, sound or clip that is wired into a setting is refused**, before the run when an input step holds it. Its base64 could name a shape such as `7x3` by chance.
- The same text wired twice into one setting is checked before anything is paid.
- A wire from `picture3` of a step that is sure to make two pictures is refused before anything is paid also when a known text sets the number and a failure of that step skips it.
- The longest sound that a model takes for a portrait that talks counts in every video step that sends it one, not only in `lipsync`.
- The report names the job of an earlier run that a step went on with, and the event with its id comes too.

## 0.7.0 (2026-12-26)

### New
- **"Run only if".** Almost every step has a new input port, `runIf`. A wire into it decides whether the step runs, and nothing else. The `yes` or `no` of a branching Decide or a Compare opens it for that answer. Any other wire opens it when something comes: a text that is not blank, or a file. Several wires are fine, and one open one is enough. A step that does not run costs nothing and is `skipped` with the reason `branch`. The progress event then has `byRunIf: true`, `by_run_if` in the library.
- **New step `compare`**: yes or no without a model. It reads the one number in a text and says whether it is at least, at most or equal to yours, or looks for a word. The text goes on through `yes` or `no`, as from a branching Decide. It is free. One that is sure to fail is refused before anything is paid.
- **A text on a wire turns a switch**: the switches among the options of a model, `instrumental` of `music` and `showThinking` of `llm`. `yes`, `on`, `true` and `1` are on, `no`, `off`, `false` and `0` are off, a blank text leaves the saved value, and anything else stops the step. The `yes` or `no` of a step cannot turn one, because it brings the text that was judged. Such a graph is refused before anything is paid.
- **A model that needs an input which the step has no port for is refused before anything is paid**, when the catalog has it: a talking picture on Image→Video needs a sound, an upscaler on Generate image needs a picture. The message names the step to use.
- **A 3D model without GLB is asked for glTF** when Render 3D or Slice 3D opens its file. When a model makes only FBX, 3MF, SPLAT or PLY and the next step cannot open that, the step runs with the new warning `file-not-opened`.
- **An `https` link that a text brings to the `model` port of a 3D step is the 3D file**, and no longer the name of a model.
- Some `edit` models need no instruction, such as upscalers and `bria/remove-background-guided`. The models that take none are known without a catalog too.
- **Every picture of a set has an output of its own.** `image`, `edit` and `inpaint` have the outputs `picture1` to `picture99` beside `image` and `images`. A wire from a picture that the step is not set to make stops the run before anything is paid, and one from a picture that the model did not make fails the step that waits for it.
- **`edit` and `inpaint` make variations**, as `image` does. The new setting `variations` is held to what the model makes, and takes a wire.
- **Lettering has a see-through ground and other shapes.** `backing: transparent` gives a PNG of the words and their shadow alone. `shape: background` gives the picture the shape of the wired background, up to 2048 pixels.
- **A QR code can be made of anything.** `codeTexture`, `codeColor`, `backTexture` and `backColor` change the code and what is behind it, and a picture wired to `material` or `background` takes their place. Colors that a camera could not tell apart are moved apart, with the warning `qr-colors`. So is a light code on a dark ground.
- **A text on a wire can set options that the catalog leaves out**: `quality` and `background` of the GPT Image models, and the conversion of `ideogram/vector` into lines.
- **FLUX.3 Klein takes a LoRA on `edit` too.**
- **Long recordings are transcribed.** `transcribe` cuts a recording that its model does not take whole where it is quiet, sends the parts one after another, and makes one text, one list of times, one file of subtitles or one list of speakers of them. An hour takes 5 requests with models that read Opus and 37 with others. It used to be refused.
- **Long texts are spoken.** `tts` cuts a text that is over the limit of its model at the end of a sentence, and joins the sounds. It used to be cut off with an entry in `prompt_trims`.
- **A paid part is never bought twice.** When a part of a recording or a text fails, or the run is stopped, the parts before it are kept. The command line keeps them in `unfinished-parts` in `--out`, with the new warning `parts-kept`, and a library in memory or in a folder, with `PaidParts` in the new field `Ctx::parts`.
- **The Split song step runs.** `splitsong` takes a song by link apart into `vocals`, `drums`, `bass`, `guitar`, `piano` and `other`.
- **The Sound for video step runs.** `videosound` gives a clip by link the sound that you describe, as `video` and as `audio`.
- **`Elevenlabs-STT` gives times and subtitles**, although its entry in the catalog lists only JSON.

### Changed
- **A wire into `temperature` of `llm` and into `width` and `height` of `resize` reads its text as a person would**, like the other settings: `about 1.5` is 1.5, and `800 px` is 800. A number outside the limits is moved into them. It used to fail the step. A chat model with a temperature of its own ignores the wire.
- **A wire into `instrumental` needs the list of sound models**, which a run without `--catalog` asks for, as for the other settings of a song. Another word than yes or no used to count as no, and now stops the step.
- **The number in a text on a wire can start with its point or comma, and a minus can be the real one or a short dash**: `.5` is 0.5, and `−5` and `–5` are -5. They used to be 5.
- When a wire names a chat model with a temperature of its own, the saved temperature is left out.
- **A wired file that the model does not take stops the run before anything is paid.** It used to be left out with the warning `input-dropped`, and the rest was paid for. That goes for a reference, an end frame, a character, a background and a keyframe of a video step, for more of them or more pictures of an `edit` than the model takes, and for a 3D file for a model that builds from scratch. A portrait for an avatar model that needs none is now left out with that warning. It used to stop the run.
- **A saved mode of another step stops the run**, such as `extend` on Text→Video. The model would make a plain clip instead. A saved `task` of `edit` or `extend` is left out there.
- **A file for an input that takes only a public link is refused before the run**, also when a step such as Resize or Mix audio is sure to make one, or a Speech step that joins the parts of a long text. A saved link to your own network counts as a file here. `minimax/music-cover` takes only a link too.
- **A text that brings a link to your own network to a paid step is refused before the run.** The step used to fail, after others were paid for.
- A video model that puts a person into a clip is refused without a picture of that person, and Meshy N1 without a picture.
- An `extend-song` model is refused without lyrics, and so is any song model that needs them on a Speech step.
- A wired sound also turns on the switch that its description asks for: `reference_audios` of `vidu-q4` sets `generate_audio`.
- When an earlier step still writes an option of the model, the run is refused only when every choice of that option would fail.
- An optional `text` that is blank counts as no wire, as an optional input without a file does.
- A step that is wired to the video of a Sprite stack render without a turntable says how to get one.
- A download that is refused because the file is gone says that its link may have expired.
- **An empty required input no longer stops the run when its step may not run**, for example a blank prompt on one side of a Decide. If that side is chosen, the step fails then, and sends nothing.
- **`trim` and `extractaudio` keep the full sound**, whatever they are wired to: the rate of the source, and up to two channels. A step that sends the cut makes a smaller copy for its request. A cut of more than 256 MiB is mono, with the new warning `sound-reduced`.
- **Several sounds in one request share the room.** `remix`, `tvideo`, `ivideo`, `vedit` and `endpoint` send the best copies that fit together, next to their pictures, with the warning `sound-reduced`. Such a run used to be refused.
- **`vframes` keeps the see-through parts of a clip.** Such a picture is a PNG, or a WebP when it is very large. It used to be a JPEG with the parts painted. That needs an ffmpeg with `libvpx` for VP8 and VP9. All other pictures are JPEG as before.
- **A cutout works as a mask for `inpaint`.** A picture with see-through parts and colors is painted over in its shape. Its dark parts used to be kept.
- A run with `variations` above 1, or with a wire from `picture2` or later, asks NanoGPT for its public list of image models first when `--catalog` does not have the model. That is free.
- A run with a `tts` text of more than 200 characters or a large recording asks NanoGPT for its public list of audio models when `--catalog` does not have the model. That is free.
- **A sound that is longer than a video model takes is refused** when the catalog names the limit. It is not sent, and a file in the graph stops the run before anything is paid. `lipsync` used to send it, and cut it when the provider named a limit. It still does that for a model whose entry says nothing.

### Fixed
- The type of a recording in a graph, such as `audio/wav`, can no longer add lines to the request of `transcribe`.
- A connection that was idle for 4 seconds is not used again. Many servers close it after 5, and a paid request that left at that moment failed.
- A cut of an MP3 or an M4A begins with its sound. The first moments, up to a tenth of a second, were silent.
- The sound of a WebM clip that is cut from its start is complete. Its first 20 ms were missing.
- `combine` keeps the level of a clip whose sound has one channel. It was 3 dB quieter than the others.

## 0.6.0 (2026-12-26)

### New
- **The Document input runs.** `dupload` takes a PDF, or a `.txt`, `.md` or `.csv` file, from the graph, from `--input Document=@report.pdf` or from `media_from_file("report.pdf")`. Its output `document` goes into the new port `document` of an LLM step: a PDF as a file, the words of a text file under the prompt. Its output `text` goes anywhere that takes text. A file that cannot be read or is too large, a PDF whose text is wired, a model that cannot read documents, and a request that would be over the limit are refused before anything is paid.
- **The Split text step runs.** `split` takes fields out of a JSON answer, or lines out of a list, and has one output for each name. It is free. A step that is sure to fail is refused before anything is paid, and so is a wire from a name that the step does not have.
- **A text on a wire can set a length, a size, a shape, a voice or an option of the model**, as in the editor. An LLM that answers `about 8 seconds` makes a clip of 8 seconds, and `portrait` takes the upright size that the model lists. A picture or video step has a new port for each option of its model, `modelOpts.<key>`, such as `modelOpts.quality`. A text that fits nothing stops the step before its request, and the message lists the choices. When a Text, a Choice or a Document input holds the text, the whole run is refused before anything is paid.
- **`tts` can copy the voice of a recording**, wired to its new port `audio`. Models that open the recording themselves need a public link. For the others the file goes along, at most its first 30 seconds. A model that cannot copy a voice is refused before anything is paid, and so is F5 without a recording.
- Saved files can end in `.pdf`, `.md` and `.csv`.

### Changed
- **A wire into a setting such as `size`, `duration` or `voice` no longer passes its text on as it is.** It becomes a value that the model offers, or stops the step. A number outside the limits is moved into them. To know what the model offers, a run without a catalog asks NanoGPT for its public list of models first, without the key. That is free. Only a recording for `tts` does the same, when nothing says whether the model can copy a voice.
- **A video model that needs a price quote is refused before anything is paid.** The provider rejects it without the token. A token that is saved in `modelOpts` still goes out.
- `vframes` with a time range takes the pictures of a WebM as a browser shows them at `startSec` and each `gap` after it. Those of an MP4 are counted as before.
- When a wire names the model, an automatic shape stays automatic, also when another wire sets the shape.
- **A model that a wired Text, Choice or Document input names is checked before anything is paid**, like one that is saved in the step. A picture for a chat model that cannot see used to stop the run only after the steps before it were paid.
- **When a wire names another model for a video step, options that this model does not have are left out**, and the others get a value that it lists, as in the editor.

### Fixed
- A text that a branching Decide or a Split text step brings to the `model` of a 3D step picks the model. It used to be taken for a mesh, and the step failed after the Decide was paid for.
- **A time limit that a Text brings to `vlettering` is checked before anything is paid.** A bad one used to stop the step when its turn came.
- A wire into `branch` of a step that is no Decide has the code `invalid-target-port`, like one into any other name that the step does not have. It was `unsupported-target-port`.
- A list or an object that is saved where a choice belongs is read as in the other executors: like a word that is not in the list. `upAxis` of `slice-3d`, `clipAxis` of `render3d` and `finish` of `vlettering` refuse it before the step draws anything. It used to count as not set.
- `false`, `0` and `[null]` in `extraJson` count as not set. They used to stop the step.
- `size` of a custom endpoint goes out as it is saved, so a number stays a number.

## 0.5.0 (2026-12-26)

### New
- **The steps `game`, `draw2d` and `build3d` run.** A chat model writes a browser game, a drawing with a sprite sheet or a 3D model as code. The step runs that in Chromium, shows the model what went wrong, and applies its repairs. Wire in pictures, and for a game also 3D models, videos and a sound. Wire a finished one into another step of its kind to change it. The prompts, checks and repairs are the code of nanoodle-js itself, which runs in a closed page. What a model wrote gets its own Chromium, with the sandbox on and without a network. When the sandbox cannot start, the step ends with `missing-tool` before its model is asked; `NANOODLE_CHROME_NO_SANDBOX=1` turns it off, for a container.
- **`Event::NodeLive` tells how such a step is coming along**: its stage, how many lines are written, the last few of them, and what a playtest sees. The answers are streamed for that. The command prints a line every 15 seconds.
- **The Lettering step runs.** `lettering` cuts words from cloth or from a wired picture and sews them onto cloth or another picture. It is free and local, and needs Chromium like `render3d`. Its pictures are the editor's, because the editor's own module draws them.
- **The Video lettering step runs.** `vlettering` makes a film of your words, alone or over a wired clip or picture, with all 22 finishes and with the beat of a wired song. It is free and local, and needs Chromium and ffmpeg. The pictures are the editor's, because its own modules draw them. Blank words, an unknown finish and words that start after the end are refused before anything is paid. It draws without a graphics chip, which takes time: 5 seconds of cloth letters 10 to 20 seconds, of glowing ones 40 seconds to 2 minutes.
- **An image input can hold a Texture maker recipe in place of a picture.** Such a graph used to end with `missing-input`, for example one from a share link, which carries only the recipe. Now the step draws the picture when it runs. That is free, needs Chromium, and happens once for equal recipes in one run. A saved picture, `--input` and a wire win over the recipe. `inspect` shows the recipe as the input's `def`, and the library as `Input::default`, which is then an object.
- **The Mask step runs.** `mask` makes a black and white picture of what is solid or bright in another one, for `inpaint`. It can swap the colors and grow or narrow the white. It is free and local. A picture that is sure to have no see-through parts is refused before anything is paid.
- **The QR code step runs.** `qr` makes a code from a link or a text, alone or on a picture. Black and white needs no other program, except FFmpeg on a picture that is not a PNG. Six looks such as `snow` and `marble` need Chromium and about half a minute. A picture that is too small for the code is refused before anything is paid when its size is known.
- **The Mix audio step runs.** `mixaudio` puts several sounds together or one after the other, each with its own volume and start.
- **The Trim video step runs.** `trimvideo` takes a part of a clip and makes it small enough to send (at most 3 MB), or fits it into a size you choose. A clip that already fits comes back unchanged. The same clip and settings give the same file every time, so a paid step after it finds a job that is already running.
- **`soundtrack` can keep the video's own sound** with `keepSound`, and has a volume for each of the two. A repeated sound then goes on without a gap. Without `keepSound` the result is the same as before.
- `composite` has a new layout, `layer`: it lays the other pictures on the first one, with `scale`, `x` and `y` in percent.
- **Image, audio and video inputs can hold a public `https` link in `url`**, as the editor saves it. It is used when no file is saved or given. A link that only your own computer or network can open is refused before the run.
- Some settings matter only while another one has a certain value. `inspect` says so with `when: [field, value]`, and the library in `Setting::when`.
- **An SVG works in `resize`, `composite`, `depthshift` and every step that sends a picture to a model.** It is drawn by Chromium, as in the editor. Scripts in it do not run, and nothing is fetched for it.
- **`matchSource: true` on `edit` and `inpaint` keeps the shape of the source picture.** The model gets its automatic shape, or else the listed one that is nearest to the picture.
- **An LLM and a Decide step get every picture of a list wired from `images`.** They used to see only the first.
- **A video can be wired into an LLM step.** An `https` link goes out as it is, any other clip inline, up to about 4 MB. With `--catalog`, a model that cannot watch video is refused before anything is paid.
- **Transcribe takes a public `https` link to a recording**, wired or in its new field `url`. It goes to the model as a link, so it can be longer than an upload allows. If the provider refuses the link, the file is uploaded once instead.
- **Transcribe works with models that answer later.** The job is followed until it is done, for up to `polling.transcribe_timeout`, and is never submitted twice.
- **Transcribe has a new setting, `output`**: the text, lines with times, subtitles (`srt`) or speakers.
- **Remix sends the track as a link to models that list `audio_url`**, together with `music_mode`, `strength` and the part to repaint. Where only a link works, a local file or the result of `trim` or `extractaudio` is refused before anything is paid.
- **A finished 3D job counts when it returns any 3D file, picture or report.** A new output of `model3d`, `text`, holds the report.
- **The views of a 3D model go out with their sides on models that name them**, and work together with a 3D file on models that allow it.
- `model3d` has a new input, `reference`, for a texture, style or mask picture.
- When a step that reads GLB follows, a 3D model is asked for as GLB if it offers that: `render3d`, `slice-3d`, `build3d` or `game`.
- `mupload` takes a public `https` link in `url` when no file is uploaded.
- `--catalog` takes a sixth list, `decision`. A Decide step reads its picture limits there first, then under `chat`. A text-only model in that list is refused before anything is paid.
- **Video steps take every extra input that the model lists**: end frames, reference pictures, clips and sounds, a sound for the lips, a second voice, presenter and guest, and lists of shots, elements or keyframes. Each goes out under the name that the model's catalog entry uses, up to the number the model takes. What is left out is listed as a warning. A wire wins over a value that is saved for the same thing in `modelOpts`.
- **More settings that only some models take reach the model, as in the editor.** Pictures send `negativePrompt`, `steps`, `guidance` and `promptExpansion` beside `aspect`. Video and Music send `num_samples`. A video model with one list of sizes, such as PixVerse v5 or Pika 2.2, gets a `size`. It used to get an `aspect_ratio` that it does not know, and made its default shape. Most need `--catalog`. `inspect` lists them, and `--set` and wires can change them. On `edit` and `inpaint` that holds for `aspect` only, and the others go out as saved.
- **Every setting that the model does not get as chosen is reported** with the warning `setting-dropped`. In 0.4.1 only a language was. The warning names the setting and the model.
- Settings have a new kind, `color` (`Kind::Color`): six hexadecimal digits, with or without `#`.

### Changed
- **Everything that a step returned is saved, not only its main output.** A run used to pay for four variations and keep one. The other pictures, the matte, cutout and maps that come with a video or 3D model, the layout and preview of `slice-3d`, the picture and scores of `decide` and the layer notes of `edit` are now in `extraOutputs`, also without `--json`, and with `--save-step` in `stepFiles`. One that cannot be saved fails the run with `output-save-failed` and its link.
- **With a catalog, a value that the model does not offer goes out as one that it does**, as in the editor. For a video that is the default, for a number of samples and for the length of Music and Remix the nearest one. It used to go out as it was, `fps` too. A blank `resolution` or `fps` of a video goes out as the default. The size and the `aspect` of a picture become the first one that the model offers, `aspect` also when it is blank, and a `reasoningEffort` becomes the model's own default, `medium` or the first one offered. It never becomes `none`: such a model decides for itself.
- **The step's own `fps` and picture `aspect` win over a copy in `modelOpts`**, as its length and resolution did before. In 0.4.1 the copy won. A warning names a copy that is not used.
- **With Show thinking, the model's thoughts are beside the answer**: in `result.nodes[id].out["thinking"]` in the library, and in `nodes.<id>.thinking` in the JSON report. The text is the answer alone, so the next step no longer gets the thoughts.
- **A branching Decide without text to pass on only says whether the next step runs.** A prompt that is typed there is no longer replaced by the word yes or no.
- An optional Text step that is left empty no longer blanks the field it is wired to.
- **When a wire names another model for an LLM, Image, Edit or Inpaint step, settings that this model does not have are left out.** Its size and aspect are held to the lists of the new model, and an effort that it does not list is left to it.
- **A link to your own computer or network is opened for a step at NanoGPT, which gets the file itself**, when you put it into an input step, or when it comes from a custom endpoint that is on your computer or network too. When the file cannot be read, the step stops before it is paid for. Such a link from any other custom endpoint is never opened: a graph from a stranger could otherwise read a camera or a server on your network.
- A graph in which two wires always compete for one input is refused before anything is paid.
- Speech sends its `language` without a catalog too, to the model families that are known to take one. The `ar` that the editor used to fill in for HeyGen still stays out unless somebody picked it. `auto` goes out to a model that lists it and has another default.
- **With a catalog, a LoRA goes only to a video model that lists one**, and a `reasoningEffort` only to a model that reasons, as in the editor.
- **A song model that needs lyrics and has none stops the run before it starts**: Mureka Generate Song and Yue2, in Music and Remix. The provider used to refuse the request, after the steps before it were paid.
- **Wired references ask for the job that uses them**, and a job that the step cannot do is no longer sent.
- **More problems of a video step stop the run before anything is paid**: a missing sound or second voice, an end frame together with references, a file where the model needs a public link, a list that is not valid JSON, and clips and sounds in the graph that are too large together. Sounds saved in `modelOpts` count, so graphs that give them there keep working.
- **`trim` and `extractaudio` keep the sample rate and stereo of the clip.** They write 16 kHz mono only for speech steps, or when the result would not fit in a request.
- **A missing side, too many pictures or too few stop a 3D step before it is paid for.** So do several pictures beside a 3D file, unless the model takes both, and several pictures for a model that takes only a 3D file. Before, pictures were left out.
- A setting of a 3D model with broken JSON is refused before it is paid for.
- A clip that `trim` or `extractaudio` will make is refused for Clean voice before an earlier step is paid for.
- A step that wants the video of a `render3d` set to a still picture stops before it is paid for.
- A missing Chromium is reported in the same words for every step that needs it. One that is there but does not start has the code `missing-tool` too. It was `media-failed`.
- `render3d` tries a busy host of a model three times. A model over 64 MiB has the code `media-failed`, as in JavaScript. It was `body-too-large` or `download`.
- **A download that starts at a public address no longer follows a redirect to your own computer or network.** This applies to every download, also of links that were saved earlier. Downloads now follow up to 20 redirects.
- A web page, JSON or an empty answer in place of a picture, sound or video is a clear `download` error. The step used to say that it cannot read the file. The message about a file that a local step cannot download names its address.
- PNG pictures are smaller: a photo takes about a third less room.
- A video that is too large to send can be given to an input that only feeds `trimvideo`, `extractaudio`, `vframes` or `vlettering`, and a large sound to one that only feeds `trim`, `mixaudio`, `vlettering` or `lipsync`. The message about any other file that is too large says which step helps.
- A saved file that is empty or cut off is refused before anything is paid. It used to go out to the model.
- An Image step asks for as many pictures as its model always makes, such as the four of Midjourney. It used to ask for one, and four were made and billed.
- When the provider refuses a request, the message gives its reason in full, and no longer the start of the JSON around it.

### Fixed
- **A playlist in place of a video, picture or sound is refused with `media-failed`.** ffmpeg opened files of this computer that a DASH, HLS or ffconcat list named, and for DASH also addresses, those on the local network included. A file from an address that ends in `.avs` no longer runs as a script where ffmpeg supports AviSynth.
- **SVG, GIF, AVIF and other pictures are turned into PNG for models, which read only PNG, JPEG and WebP.** When the PNG is too large to send, it goes out as a JPEG of the same size.
- **Pictures larger than a model takes are made smaller before they are sent**, with the warning `image-resized`.
- `edit` and `inpaint` run without a prompt on models that take none, such as background removers.
- Google and Bria virtual try-on and Bria product holding are refused before payment when one of their two pictures is missing.
- When a custom endpoint returns another kind of result than a step is wired to, the step no longer runs, and is not paid for, on its saved prompt.
- **A picture that is made much smaller keeps its thin lines, and a cut-out gets no dark line at its edge.** Every pixel now counts in `resize`, `composite` and `inpaint`, and colors count by their opacity there and in `decide`. The pixels of such a picture differ from those of 0.4.
- **`vframes`, `combine` and `soundtrack` read uneven clips, screen and browser recordings, and clips that do not state their length.** They used to fail, drop or repeat pictures, or take an earlier picture than the last. Counting back from the end takes the picture that is on screen at that time.
- `vframes` and `combine` show clips with wide or narrow pixels, such as DV, in their real shape.
- `combine`, `soundtrack` and `vframes` work with ffmpeg 4.4 to 5.0, as in Ubuntu 22.04, and with ffmpeg 9.
- `vframes` refuses a wired number of pictures of 0 or less. It used to take one picture.
- `trim` and `extractaudio` take a PCM WAV of any length. Above about nine minutes of stereo they used to stop with an error. They leave the samples of a 16-bit WAV as they are, where each pass used to make them a trace quieter.
- `resize` keeps the see-through parts of a WebP, GIF, AVIF or SVG by writing a PNG, as in the editor. They used to show the colors stored under them.
- The first picture of an animated WebP is used in `resize`, `inpaint`, `composite`, `depthshift` and `decide`.
- PNGs with 16 bits a color and plain 32-bit BMPs are read as in a browser.
- An SVG that starts with a document type is recognised.
- FBX, OBJ, STL, USDZ and 3MF models, APNG and icon pictures and more kinds of sound are saved with their own ending instead of `.bin`. Without a usable type from the server, the first bytes count, then the ending of the link. An AVIF picture, MOV clip or M4A sound without a type used to become an `.mp4`.
- An LLM step and a custom endpoint in chat mode are told the real format of a sound, also when its type is missing. The endpoint was told `wav` for every sound, and the LLM step refused a sound without a type.
- A custom endpoint needs no prompt when a picture, sound or clip is wired into it.
- A mesh wired to a 3D model that nobody knows is sent. `hyper3d/lowpoly` also builds from a prompt or a picture. Both were refused or lost the mesh.
- The retired Decide model `perplexity/pplx-decider-v1.1-27b` is replaced by its successor `perplexity/pplx-decider-v1.2`, as in the editor.
- A Lipsync step ignores a LoRA that is left in its fields. It could stop the step with an error about settings that are not shown. A model that needs two separate audio tracks is reported as such.
- An AVIF file given as an input goes out as `image/avif`. It was called a video.
- A `render3d` video with a `transparent` background has soft edges on black. They were jagged.
- `slice-3d` reports animation settings that a Gaussian PLY cannot have with the code `invalid-setting`. It was `media-failed`.
- **Mirelo SFX makes the number of samples that is saved in the step.** Music and video steps used to make, and bill, two. The file type goes out under the name the model knows, and sound effect models no longer get lyrics or `instrumental`.
- `yes`, `on`, `no` and `off`, and a choice in another case such as `END`, now work in every step when they are saved or arrive by wire. Only `--set` read them. A blank one is the default.
- `modelOpts` and `loras` take a wire: the text is read as JSON. It used to be ignored. Text that does not fit ends the step before its request.
- Reference pictures of a video are made smaller when the request would be too large. The step was refused before.
- **3D files whose link does not say what they are, such as NanoGPT's own links, reach the right output.** Before, a depth map or a mesh could be left out without a word.
- A file of a 3D model that cannot be downloaded no longer costs you the others. A step that needs it stops before it is paid for.
- **A NanoGPT link to a finished file works in an image, audio, video or 3D input.** It is opened once, with your key. Saving it used to fail with 401, and each step that used it downloaded it again. One that a custom endpoint wrote is never opened with your key.
- A link to a file may have spaces, umlauts and other letters in it. Such a file could not be opened. A text with a file or a link may have white space around it.
- Text that only starts like a link, such as `http://`, is refused with `invalid-input` before a step sends its request, like other text in place of a file. It was a failed download.
- **A 3D file from your computer works with the Meshy models.** They refused it, because the request named its type.
- An error answer that states your balance and says something else is no longer reported as "out of balance".
- A file whose base64 text is damaged has the code `invalid-input`. It was `media-failed`.
- A `timeoutMs` that is `false` or an empty list is refused with `invalid-timeout`, as every other value that is no time. It used to mean no limit.
- A Decide step in `score` mode reads the chances of its levels also when the answer lists them without names. They all showed as 0. A `pick` whose answers have no chances fails with `empty-result`. It used to choose the first picture.
- An Image step takes pictures only from `data` in the answer, as the other executors do, and no longer hands on `layers`.
- When a request is too large, the message names what takes the room: the 3D file, video, sound, pictures or text.
- Signed links to finished files are used as they are, without your key, and without a download when it is known what they are.
- `render3d` and `slice-3d` say what kind of file they were given and which kinds they open, and say when the file behind a link cannot be read.
- A hosted file over the upload limit is refused by Transcribe without downloading all of it.
- `remaining_balance` is the last balance that the provider told. While a video was being made, it could miss what other steps had spent.
- A result that is no web link is named in `url` of the error, and several bad settings of one step name that step.
- On Linux, a stopped `render3d` with full Chrome could leave a folder named `org.chromium.Chromium.*` or `com.google.Chrome.*` when the path of the temporary folder had more than about 15 characters. Now it takes more than 38.
- `render3d` with full Chrome no longer connects to Google. Chrome did so by itself when it started.
- A `NANOODLE_CHROME` that names a folder, or a file that is not a program, is reported before the run with `missing-tool`. The run used to start, and could pay for other steps first.

## 0.4.1 (2026-12-25)

### Fixed
- **Settings that were saved in a workflow but never sent now go out**, to the models that list them in the `--catalog`:
  - the language of Speech. Auto, an empty one and the model's own default are left out as before. So is the first language of a model that names no default (`ar` for HeyGen), because the editor used to fill that in by itself. A warning says so. It does go out when somebody picked it: the editor now marks that, and a language that comes from a wire counts too. `extraJson` always sends it.
  - the frame rate of all video steps, as `fps` or `frames_per_second`. Some models cost more at 60.
  - the shape of a picture for models that take a size like `2k` and an `aspect_ratio`, in Image, Edit and Inpaint. An `aspect_ratio` in `modelOpts` wins.
- **Avatar no longer cuts the sound to 15 seconds** when it does not fit into the request together with the portrait. The portrait is made smaller instead. If that is not enough, the step fails before anything is sent, and says how many seconds fit. A sound given for the run that no request can carry is still refused before any step is paid for.
- When the provider refuses a sound as too long and names the longest length, the sound is still cut to that and sent once more. The report now has the warning `audio-trimmed`. A refusal that only says "too large" is not answered with another request.
- **A picture that is too large to send keeps its size if it can.** Without see-through pixels it becomes a JPEG at full resolution first, and loses pixels only when that is still too large. A see-through picture stays a PNG. When pixels are lost, the report has the warning `image-resized` with both sizes. JPEG, WebP, AVIF, GIF and BMP pictures no longer need ffmpeg for this.
- **Several pictures that do not fit into one request together share the room**, instead of being refused. So does a picture beside a clip, a sound or a long text. This holds for Edit, LLM, Vision, Image to video with an end frame, Video edit and the views of a 3D model.
- The size limit of a request is the one of the other executors, 4,613,734 bytes. It was 3,400 bytes less.

### Changes for Rust code that uses the library
- `ErrorCode` has the codes of the new warnings: `SettingDropped`, `ImageResized` and `AudioTrimmed`.

## 0.4.0 (2026-12-22)

This lists what changed since 0.3.0 on crates.io, including work that was on `main` under the same number.

### Changes you may notice in the command line
- **`--json` prints the same report as the JavaScript and Python command lines.** With it, media is saved under `--out` (default `./noodle-out`) and the report lists paths. Without `--json`, `run` keeps the report it had: media as `data:` URLs, and the same keys.
- **A run that is certain to fail stops before anything is billed.** Examples are a missing API key, a step with no model, missing media, a Choice without options, a missing `ffmpeg` or Chromium and a folder that cannot be written. Steps behind a Decide, or with `onError: "skip"`, are checked when they run.
- **A catalog that is missing or not usable exits with 1 and a JSON report.** It was 2 without a report. A command that is typed wrong still exits with 2.
- **The key is also read from `NANOGPT_API_KEY`**, and the provider's address from `NANOGPT_BASE_URL`. A blank value counts as none.
- **Ctrl-C, SIGTERM, SIGQUIT and a closed terminal stop the run, print the report and exit with 130.** Before, the process ended at once, and finished outputs, their cost and job ids were lost. Finished files may take five more seconds to download; the report gives the link of one that does not make it. A second signal quits at once. A program started with `nohup` still ignores a closed terminal.
- A log on stderr that is full or that nobody reads no longer ends the run. When the report itself cannot be written to stdout, the files are saved and the command exits with 1.
- **Saved files have names of at most 100 characters** before a port, a number and the ending. It was 200. A name that Windows keeps for a device, such as `CON`, starts with `_`.
- `run` prints one line per step on stderr. `--json` turns these lines off. Job ids are always printed.

### Changes you may notice in a run
- **Video, 3D and audio jobs are waited for**: a video up to an hour, a 3D model 25 minutes, audio 5 minutes, checked every 5 or 3 seconds. Jobs used to be given up after two minutes, although they were billed.
- An empty setting goes out the same way as a missing one, so a video length of `0` asks for the model's default.
- Wires that lead from or to a port that does not exist, and two wires into one input, stop the run before it starts.
- **The API key never follows a redirect to another host.** Neither does a paid request. Within NanoGPT, a paid request that is answered with 301, 302 or 303 is not sent again: its answer is fetched with a GET, as in a browser. A price on the redirect counts.
- Requests to the API carry the key as `x-api-key` too, next to `Authorization`, and name the runner in `User-Agent`. Downloads of finished files carry `Authorization` only.
- Space around the key and the address is ignored. A key with a line break or another character that no header can hold (code `auth`), and an address that is not http(s) (`invalid-setting`), stop the run before it starts.
- **A lipsync job goes out a second time, with its audio as a file, only after a refusal that is certain to be free**: status 400, 413, 415 or 422 without a price, a job id or a redirect. A gateway's 504 could bill twice.
- **A step that ran out of time or was cancelled sends nothing any more.** It could still send its paid request after a slow connection or a redirect.
- `costExact` stays true when nothing was sent, because the host was not found or not reached, or because TLS or a proxy refused.
- A download ends with code `download` when nothing arrives for five minutes. It is not tried again.
- After a redirect, a refusal no longer proves that nothing was billed, so `costExact` is false.
- When a picture of a batch or a file beside the main result cannot be downloaded, the step goes on with the rest and a warning. The first picture that is there stands in for a chosen one that is not. The link of a paid result that could not be downloaded is the `url` of its error or warning in the `--json` report, and never in a message. Without `--json` it is in `lostUrls` of the step.
- **`fields.timeoutMs` limits a step.** It was ignored.
- **A model that cannot see or hear is refused before it is paid** to look at a picture or listen to a recording, when a catalog is given.
- **Links from a custom endpoint stay with that endpoint** and are never read with your NanoGPT key. What an endpoint charges is not part of the cost.
- Settings outside their limits, `extraJson` that is not a JSON object and unusable LoRA links are refused with a reason.
- **What is certain to be refused is found before anything is paid for**: a stored endpoint address that is not allowed, a clip for Clean voice that has no public link, and a stored clip or picture that is too large to send.
- An Edit step sends every picture of a list that is wired to one port, and a custom endpoint gets the list. Other steps use its first picture. Text that is neither a link nor a file is refused on a media port.
- When a wire that sets a field brings nothing, the step uses its stored value or its default.
- A Decide answer without the choice, score or probability that its mode needs is an error (`empty-result`), not a made-up answer.
- Half of an emoji, left where a text was cut, goes to the provider as it was stored. Results show `�` for it.
- With ffmpeg before version 7, Soundtrack no longer drops the last picture of a clip whose file does not say how long it is.
- A saved number that cannot be read, such as `"5s"`, counts as not set. The same on a wire is an error.
- With a catalog, settings and pictures that a model does not take are left out, with a warning for pictures. Prompts are cut to the length a model accepts.
- A finished result is delivered at any size. Only requests have a limit.

### Changes for Rust code that uses the library
- `NanoodleError` is a struct with `message`, `code`, `node_id` and `url`, the link of a file that could not be fetched. `StepError` and `Warning` have `url` too. It and `RunFailure` implement `Error`, so `?` and `unwrap` work.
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
- A text output that is a link stays text. It used to be downloaded and replaced by a file. Text where a file belongs is an `output-save-failed` error.
- A JPEG that is cropped to an odd width or height keeps its last column and row. An Inpaint mask that is not a PNG, or belongs to such a source, has the exact size too, and a source one pixel wide works.
- The digits of a large number are the ones JavaScript writes: 123456789012345680000 could end in 700000.
- A bad `extraJson`, LoRA link or CivitAI id is found before the run also when another setting of the step is wired, and so is a number of poses outside its limits. `--set` refuses a number outside its limits for every step.
- Video edit warns when it leaves out a wired `background` that the model does not take.
- A link to sound that answers with a web page or nothing fails Transcribe with `download`. The page used to be sent in a paid request.
- An answer whose `b64_json` is no base64 is an `empty-result`.
- Pictures on `image` and `image1` go out in the order of their wires. A `.txt` or `.json` file given as media is not labelled as text.
- A wire from a port that does not exist is no longer also reported as a cycle.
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
