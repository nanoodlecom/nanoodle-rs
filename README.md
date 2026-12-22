# Run Nanoodle workflows in Rust

Start with a graph that joins two pieces of text. Then try a file from the
[example library](https://nanoodle.com/examples/library/) or export your own
graph from [Nanoodle](https://nanoodle.com/). The same JSON opens in the
editor and in the JavaScript and Python runners.

The Rust runner executes independent steps in parallel. It supports chat,
image, video, audio, 3D, Decide gates and custom endpoints. Local tools can
resize images, cut and combine video, extract frames, add a soundtrack or
render a sprite stack.

## Install

Install the `nanoodle-rs` command from [crates.io](https://crates.io/crates/nanoodle).

```sh
cargo install nanoodle --locked
```

Then run `nanoodle-rs --version`. The commands and examples on this page need
0.4.0 or newer. [What changed](CHANGELOG.md).

To use the library in a Rust project, see the
[complete Rust example](https://nanoodle.com/guide/run-headless#rust).
It uses `cargo add nanoodle serde_json`. Building needs a C compiler, because
the AVIF and WebP decoders are C code. `cargo add nanoodle --no-default-features`
leaves out what only the command needs.

The crate turns on the `preserve_order` and `unbounded_depth` features of
`serde_json`, and Cargo shares features within a program. Your own
`serde_json::Map` values then keep the order of insertion instead of sorting
their keys.

## Run your first workflow

Save [greeting.json](https://nanoodle.com/guide/greeting.json) to an empty
folder and open a terminal there. A checkout of this repository includes
the [same file](examples/greeting.json) in `examples/`. This exercise runs
locally without an account, API key or model charge.

```sh
nanoodle-rs load greeting.json
nanoodle-rs run greeting.json
```

1. **Check the graph.** The load report should show three nodes and no warnings.
   Two Text nodes feed one Join node.
2. **Find the result.** Look for `"Greeting":"Hello, world!"` under `outputs`.
   The comma and space come from the Join node. The cost is zero.
3. **Make one change.** In `greeting.json`, replace `world!` in node `n2` with
   `reader!`. Save the file and run the second command again. You should get
   `Hello, reader!`.

## Command line

```sh
nanoodle-rs inspect greeting.json
nanoodle-rs run greeting.json --input "n2.text=reader!"
```

`inspect` lists what a workflow asks for, what it makes and which settings
you can change. Those names go into `--input name=value` and
`--set name=value`. Write `@photo.png` as the value to read a file, and `@@`
for text that starts with `@`. A quoted nanoodle share link works in place
of the file.

| Option of `run` | What it does |
| --- | --- |
| `--json` | Print the report that the JavaScript and Python command lines print too. Media is saved and listed by path |
| `--out dir` | Folder for media. Files that are there already are never replaced. With `--json` the default is `./noodle-out` |
| `--save-step ID` | Also keep the result of this step |
| `--env-file file` | Read `NANOGPT_API_KEY` from a file |
| `--catalog file` | Model lists, so that each model gets what it supports |
| `--timeout-ms N` | Stop the run after this time |
| `--submit-timeout-ms N` | How long one paid request may take to answer, 30 minutes unless you set it |
| `--max-concurrency N` | How many steps work at once, 32 unless you set it |
| `--poll-interval-ms N` | Wait between two status checks of a job |

`nanoodle-rs --help` lists everything. Without `--json`, `run` prints an
older report that holds media as `data:` URLs. The examples below use it.

| Exit code | Meaning |
| --- | --- |
| 0 | The run finished |
| 1 | The graph or the run failed. The report says why |
| 2 | The command was typed wrong. Nothing on stdout |
| 130 | Stopped with Ctrl-C or by another signal. The report holds what was finished |

## Run a workflow from Rust

`Workflow` loads a graph file, JSON text or a nanoodle share link. It lists
what the workflow asks for and makes, and runs it.

```rust
use nanoodle::{RunOptions, Workflow};
use std::time::Duration;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let workflow = Workflow::load("greeting.json")?;
    for input in workflow.inputs() {
        println!("{} ({})", input.key, input.kind.as_str());
    }
    let options = RunOptions::new()
        .input("n2", "Ada!") // by its name or node id
        .timeout(Duration::from_secs(600))
        .on_progress(|progress| eprintln!("{}: {}", progress.name, progress.event.kind()));
    let result = workflow.run(options)?;
    println!("{} for ${}", result.text("Greeting")?, result.cost_usd);
    Ok(())
}
```

- `media_from_file("photo.png")?` turns a file into an input value, and
  `result.media("Poster")?.save("poster")?` writes a media output. `save`
  picks the file extension.
- `setting("Poster.model", "…")` overrides a stored choice.
  `workflow.settings()` lists them.
- `cancel(&token)` lets a `CancelToken` stop the run from another thread.
  `max_concurrency` limits how many steps work at once, 32 unless you set it.
- `cost_exact` is false when a request that can bill returned no price. Then
  `cost_usd` is the least the run cost.
- Errors have a `code`, such as `ErrorCode::MissingInput`, with the same
  spelling in the JavaScript and Python runners. When a run fails after it
  started, `RunFailure::result` holds the finished outputs, the cost and each
  provider job's id. When it is `None`, nothing was sent. `?` turns the
  failure into a `NanoodleError`, which has no room for that result.
- `Workflow::from_file(path)` takes any `Path`.
- `NodeRecord::unfetched` lists links to paid results that could not be
  downloaded, and `salvaged` the pictures a stopped run already had. The JSON report
  has the links as `unfetched` of the step and `url` of the error.
- `MediaRef::read_until(&token, limit)` stops a download. Any download ends
  when nothing arrives for five minutes; three tries are made.

A run whose failure is certain is refused before it sends anything: an
unknown input, a missing picture, model or key, two wires into one input, or
a missing `ffmpeg`. A step with `onError: "skip"` or behind a Decide is
checked when it runs. Set a step's `timeoutMs` field to limit that step alone.

## Edit video without a model

These examples download public sample clips and process them locally.
You need `ffmpeg` and `ffprobe` on your path. From a checkout of this
repository, run the commands below. Neither example needs an API key.

### Join two shots

[First shot and Second shot](examples/join-two-shots.json) use different
frame sizes and audio sample rates. The **Combine** step fits the second
shot into the first shot’s frame and keeps the sound from each camera.
To repeat a shot, connect it to another numbered video port. The first
frame of each later shot is trimmed only when **Trim duplicate seam frame**
is on. This example has it off so you keep every frame.

Without `--json`, the CLI returns the finished movie as a data URL. In Bash with `jq` and
`base64` installed, save the report and extract the MP4.

```sh
cargo run --locked --bin nanoodle-rs -- run examples/join-two-shots.json > shots.json
jq -er '.outputs.combine | split(",")[1]' shots.json | base64 --decode > shots.mp4
```

Play `shots.mp4`. You should see two angles over 10.2 seconds and hear
sound through the last shot. Try reversing the two wires in the
[editor](https://nanoodle.com/#library=join-two-shots) after choosing
**Use sample**. The opening shot now sets a slightly wider frame.

### Look at four stills

The [lighthouse workflow](examples/inspect-four-frames.json) samples a video
every 2.5 seconds. From this repository, save the four pictures as JPEGs
with Bash, `jq` and `base64`.

```sh
cargo run --locked --bin nanoodle-rs -- run examples/inspect-four-frames.json > frames.json
jq -er '.outputs.frames | split(",")[1]' frames.json | base64 --decode > frame1.jpg
for i in 2 3 4; do
  jq -er --arg key "frame$i" '.extraOutputs.frames[$key] | split(",")[1]' frames.json | base64 --decode > "frame$i.jpg"
done
```

Here `frames` is the last step’s ID. The CLI puts the first still in
`outputs.frames` and the remaining stills in `extraOutputs.frames`, keyed by
port name. With a shorter source you might get fewer pictures. A single
still has no extra outputs.

To see all four together, the [Rust example](examples/four_frames.rs) reads
the same ports and makes a page you can view offline.

```sh
cargo run --locked --example four_frames > stills.html
```

Open `stills.html` in a browser. The four frames show the lighthouse
before and after the cat turns on the light. To change the interval,
[open the graph](https://nanoodle.com/#library=inspect-four-frames), choose
**Use sample**, change the gap and select **Run**.

### Watch a fox walk

Save the [fox workflow](https://nanoodle.com/examples/gallery/slice-3d/graph.json)
as `fox-walk.json`. The runner fetches the
public Fox model and renders the poses locally, without an API key. Use Bash
with `jq` and `base64` to save the video.

```sh
nanoodle-rs run fox-walk.json > walk.json
jq -er '.extraOutputs.render.video | split(",")[1]' walk.json | base64 --decode > walk.mp4
```

Watch the paws change places in `walk.mp4`. The camera stays still for
all 12 poses. The report keeps a PNG of the first pose in `outputs.render`.
Here `render` is the ID of the last step. To compare the movement, change
`Walk` to `Run` in `fox-walk.json` and repeat both commands. With 12 poses
in each, the full Run clip lasts about 1.16 seconds and Walk about 0.71.

## Try a saved example

In the [field notes](https://nanoodle.com/guide/field-notes/), pick an
example and choose **Download graph JSON**. Save it as `workflow.json`.
Run `nanoodle-rs load workflow.json` before using a provider. Open the JSON
or the editor to check which models the file selects and where your text
and files will go. The load report lists node types and wiring warnings.

For a video model, download the public [video model list](https://nano-gpt.com/api/v1/video-models).
Save its `data` array under the key `video` in a new file. You can do this
with `curl` and `jq`.

```sh
curl -fsSL https://nano-gpt.com/api/v1/video-models | jq '{video: .data}' > catalog.json
```

Use `--catalog catalog.json` so the runner knows which models accept a
background, a still at a specific time or an audio track without a portrait.
The fox example needs a public HTTPS background image and MP4 output.
Only connect media you want to share with the provider.

**Running a model can spend NanoGPT balance.** When you're ready, use a
[NanoGPT API key](https://nano-gpt.com/) in Bash. The runner reads it from
`NANOGPT_API_KEY`, as the JavaScript CLI does, so the key stays out of the
process list. `NANOGPT_BASE_URL` sets another provider address the same way.

```bash
read -rsp 'NanoGPT API key: ' NANOGPT_API_KEY
printf '\n'
export NANOGPT_API_KEY
nanoodle-rs run workflow.json --catalog catalog.json
unset NANOGPT_API_KEY
```

`--api-key <key>` overrides the variable, but other users of the machine
can see a key passed as an argument. Every option also accepts the
`--name=value` form. Run `nanoodle-rs --help` for the options and
`nanoodle-rs --version` for the installed version.

The run report includes outputs, node statuses, cost and errors. The cost
adds up the prices the provider reported. A negative, infinite or blank
figure, or text that isn't a plain decimal number (`0x10`, `12abc`), counts
as unknown and is never subtracted from the total. So does a cost header
sent on more than one line. If the run
fails, it includes any results produced so far.

The runner checks a video, 3D or avatar job every 5 seconds and audio
every 3 seconds. It waits for a video up to an hour, for a 3D model up to
25 minutes and for audio up to 5 minutes, and stops after 60 status checks
in a row that get no answer or an error status. When a job is submitted
the command line prints `nanoodle: <node> submitted <kind> job <request ID>` on stderr. A job
keeps running at NanoGPT after the runner stops waiting, so that error
names its request ID too. In the library, change these limits with
`Ctx::polling` (a `video_timeout` of `None` waits until the job ends). Use
`--base-url` for a compatible provider. A catalog can also contain arrays
such as `chat`, `image` and `audio`.

## Sprite stacking

Connect the 3D model or upload node’s `model` output to `slice-3d.model`, then connect `slice-3d.sheet` to `sprite-stack-render.sheet`. Slice 3D accepts static and rigged triangle GLB, self-contained glTF and uncompressed Gaussian PLY. With the default fields, it slices the rest pose and produces a transparent PNG strip, a preview and JSON layout.

For a moving character, set `preset` to `character`, `clip` to the exact glTF animation name (for example, `Walk`), and `frames` to the number of poses (2–64). A blank clip selects the first animation when requesting multiple poses. An unnamed animation uses its one-based index, such as `Animation 1`. A named clip with `frames: 1` gives its starting pose. Every pose uses the same world bounds and ground height. The character preset supplies 128-pixel tiles, 80 layers, source colors and an outline. Individual fields override the preset.

The animated sheet is an APNG that carries one complete horizontal strip per pose. The layout includes the clip name, duration and sampled times in seconds. Sprite stack render plays the sheet as an H.264 MP4 at the selected yaw and clip timing. Enable `turntable` to rotate the camera while the poses loop over the configured video duration. Its `image` port returns the first view in either mode.

The Rust executor reads PNG, JPEG, GIF, WebP, BMP, ICO, CUR and AVIF textures and palettes. glTF materials can select WebP images with `EXT_texture_webp`. The crate includes the codecs for slicing, projection and video generation. These two nodes need only the installed executor.

## Build from source

```sh
git clone https://github.com/nanoodlecom/nanoodle-rs.git
cd nanoodle-rs
cargo build --release --locked
```

The binary is at `target/release/nanoodle-rs`.

## Compatibility

The Rust runner reads the same saved graphs as the editor. Use
`nanoodle-rs load` to check a graph without running it. A clean report
doesn't guarantee that a model is available or a media file can be decoded.

To check the runner after a change, run `cargo test --locked` in this
repository. The tests include both versions of the greeting and verify
the video inputs against a local server. For the model checks across
all three languages, see the
[example testing instructions](https://github.com/nanoodlecom/nanoodle/blob/main/CONTRIBUTING.md).

### Follow a file from one step to the next

In [Trace a dragon sticker as an SVG](https://nanoodle.com/guide/field-notes/#dragon-svg),
the first model draws the sticker. **Vectorize (SVG)** traces those pixels.
Its prompt is empty on purpose. The `ideogram/vector` model takes
`vector_operation: "convert"` from `modelOpts`. Upscalers can also work
from an image alone. Other Edit steps need an instruction.

In [Extend a five-second take twice](https://nanoodle.com/guide/field-notes/#extend-a-shot),
each extension needs the video returned by the previous step. The runner
resolves provider content links before passing the clip on. If the provider
redirects to a file, the next step receives its URL. If the provider sends
the file directly, the runner keeps it as a data URL of any size. A download
that fails for a passing reason, such as a busy server, is tried up to three
times. If it still fails, the job has already been charged. The error names
the file and the job ID, so the result isn't lost. When only a picture of a
batch or a file beside a 3D model can't be downloaded, the step goes on with
the rest and a warning.

A request to NanoGPT holds up to about 4.4 MiB (4,610,334 bytes) including
the encoding. The runner makes a larger picture smaller so that it fits, and
refuses any other request over the limit before sending it. For longer
clips, use a hosted file.

Both workflows use paid models. `cargo test --locked` exercises these
requests with local responses and needs no NanoGPT account.

### How the runner handles connections

- A malformed node record stops loading. The error identifies its position in
  the nodes array and the required shape of the record, ID, or type.
- Loading a workflow reports wires with missing nodes or undeclared source or
  destination ports. The run stops before any node executes if a wire is invalid.
- An input accepts one active source. Two wires that are certain to compete
  stop the run before any step starts. Mutually exclusive Decide routes, and
  sources that may leave the port empty, can share an input.
- Connect a recording to an LLM’s `audio` input to let the model listen.
  In [Draw a scene from its sound](https://nanoodle.com/examples/library/#hear-it-paint-it),
  listen for the first sound and find its source in the final illustration.
  The runner downloads hosted recordings without a provider key and sends
  the bytes to the selected chat model. Use **Trim audio** for long clips.
  When the model is in your `chat` catalog, the runner checks its
  `audio_input` capability. With no catalog entry, check the model yourself.
- A direct video wire to an LLM is a warning when the graph loads and stops
  the run before any step starts.
  Use [Video to frames](examples/inspect-four-frames.json) and connect
  `frame1` and `frame2` to `img1` and `img2` on a model that accepts images.
- A node whose upstream errored is itself recorded `error`
  (`upstream failed: <name>`), and the error continues down the chain. A closed
  Decide gate skips the steps that depend on it without billing them.
- `fields.onError: "skip"` records a failure as `skipped` and lets
  dependents run on their remaining inputs.
- Video → frames uses `ffmpeg` and `ffprobe` on `PATH` and exposes up to 48
  image ports (`frame1` through `frame48`). A saved wire to a higher frame
  raises the requested count up to that limit. Set `startSec` or `endSec`
  for an inclusive range measured from the first video frame. Within the
  range, `stride` selects every Nth frame in the chosen direction. If you
  leave stride blank, `gap` is the minimum time between selected frames.
  The node can return fewer frames than requested when the range runs out.
- Set `fields.model` for model steps. The `model3d` step defaults to Tripo
  and `cleanvoice` has a default model. A step with no model stops the run
  before any step runs, so earlier steps aren't billed. A model on a wire, a
  step with `onError: "skip"` and a step behind a Decide route are checked
  when they run.

### How local steps work

Resize, Composite, Trim audio, Extract audio, Video → frames, Combine,
Soundtrack, Depth shift, Render 3D and the sprite steps run on your computer.

- PNG pictures, common WAV files and matching MP4 clips (with **Trim
  duplicate seam frame** off) need no other program. Everything else uses
  `ffmpeg` and `ffprobe` on `PATH`. Render 3D also needs Chromium. It looks
  for one from Playwright, on `PATH` and where Chrome is usually installed.
  Point `NANOODLE_CHROME` at another one.
- A program that a step is sure to need is looked for before the run sends
  anything. Steps that encode video try out which H.264 encoder works on this
  computer: `libx264` first, then `libopenh264`, then the ones built into
  graphics cards and operating systems. The other encoders give a slightly
  different picture and file size.
- Camera orientation counts, as it does in a browser. A resized PNG stays a
  PNG, and any other picture becomes a JPEG. A resized or combined picture can
  be up to 8192 pixels on each side.
- A step's `timeoutMs`, the run's time limit, a `CancelToken`, Ctrl-C,
  SIGTERM and a closed terminal all stop the programs a step started and
  remove its temporary files. After Ctrl-C the command line tool still prints
  its report, with finished outputs, their cost and the ids of submitted
  jobs, and exits with 130. Finished files may take five more seconds to
  download. The report gives the link of one that doesn't make it. Press
  Ctrl-C again to quit at once.
- Numbers are read as JavaScript reads them. A blank or unreadable one, such
  as `"5s"`, counts as not set.

### How the runner sends settings

A setting that is blank, `false` or zero (`0`, `"0"`, `" 0 "`, `"00"`) is
empty. So is a value that isn't text or a number, such as a list (`[0]`,
`["5"]`), an object or `true`. The runner sends an empty setting the same
way as a missing one.

- An empty video `duration` or `aspect` goes out as the catalog default.
  Without a default, the runner leaves it out. An empty `resolution` is
  always left out.
- An empty image `size` goes out as `1024x1024`. A size that is set goes
  out as written.
- An empty Music or Remix `duration` is left out. So is a length that
  doesn't read as a number, such as `"30s"`.
- An empty LLM `maxTokens` sends no cap. A cap that is set goes out as its
  whole-number part, so `"0.5"` sends `0`.

Other text in a video setting, such as `"5s"` or `"auto"`, goes out as
written. A video `duration` of `0` therefore asks for the default length,
not the shortest one. These rules match the JavaScript runner.

With a catalog, the runner also follows what it says about the model:

- A chat model that can't see or hear is refused before it is paid to look
  at a picture or listen to a recording. JSON format is left out for a model
  without structured output.
- An Image step asks for no more pictures than the model returns. An Edit
  step sends no more sources than the model takes. `result.warnings`
  says what was left out.
- Speech, Music and Remix steps leave out a voice, length or file format
  that the model doesn't list.

A model that isn't in the catalog gets every setting.

LoRAs go out on image steps as on video steps, for the models that take
them. Use a direct link to a `.safetensors` file. The `custom-civitai` model
takes an AIR such as `civitai:12@34`, or a CivitAI page link with a version,
in `customCivitaiAir`.

A prompt that is longer than an image, video or audio model accepts is cut
at the end of a sentence or word. The `prompt_trims` of a result
list each cut. When a model refuses a prompt and names its limit, the
same `Workflow` keeps to that limit from then on. It never sends the refused
request again by itself.

### Where the API key goes

The key goes only to the provider address you set. A redirect to another
host is not followed with the key or with a paid request, and downloads and
custom endpoints never get it.

### Conditional Decide

Use the `decide-branch` type to select a Yes or No route. The active port forwards the
input text or, without text, the answer. Inactive routes skip without provider charges,
joins receive active inputs, and an invalid decision opens neither route. Existing
`decide` gates keep their previous behavior.

In the [three-writer example](tests/fixtures/decider-branches.json), follow **Request**
to the first decision. Only a No from **Technical topic?** reaches the
**Creative topic?** step.

| Try this request | Expected decisions | Writer |
| --- | --- | --- |
| How does a phone know which way is up? | Yes | Technical answer |
| Tell a tiny story about a lost mitten. | No → Yes | Playful answer |
| Make a grocery list for a picnic. | No → No | Direct answer |

Each writer keeps its own instructions. The chosen writer gets the original request
and one point from **Shared context**. **Answer** receives just that writer’s reply.

Live decisions can vary and use balance. From this checkout, test all three routes
with simulated responses for free.

```sh
cargo test --locked --test decider_branches
```

## License

MIT — see [LICENSE](LICENSE).

The packaged AVIF decoder includes libavif, dav1d and libyuv source with their upstream licenses. See [codec notices and revisions](vendor/avif/README.md).
