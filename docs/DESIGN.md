# How the Rust executor works

For people who change this crate or build it into a program. How to use it is in the [README](../README.md). What all three executors must do is in the specs: [file format](SPEC-format.md), [inputs and settings](SPEC-io.md), [running](SPEC-engine.md), [command line and report](SPEC-report.md).

## Follow one run

Use [greeting.json](../examples/greeting.json). It needs no key and costs nothing.

```sh
nanoodle-rs inspect greeting.json
nanoodle-rs run greeting.json --input "n2.text=reader!" --json
```

| Stage | What happens | Code |
| --- | --- | --- |
| Load | Read the file or link, turn old forms into new ones, check the wires, collect warnings. | [`share.rs`](../src/share.rs), [`graph.rs`](../src/graph.rs), [`spec.rs`](../src/spec.rs) |
| List | Work out inputs, outputs and settings: `n1.text`, `n2.text`, `n3.sep` and the output `Greeting`. | [`io.rs`](../src/io.rs) |
| Prepare | Put the values in, order the steps, and refuse what is certain to fail. | [`workflow.rs`](../src/workflow.rs), [`preflight.rs`](../src/preflight.rs), [`requirements.rs`](../src/requirements.rs) |
| Run | Start each step when everything it depends on has settled, at most 32 at a time, on threads. | [`engine.rs`](../src/engine.rs), [`branches.rs`](../src/branches.rs) |
| Work | `dispatch` calls the runner of the step type. Join puts the two words together in `basic.rs`. | [`nodes/mod.rs`](../src/nodes/mod.rs), [`nodes/basic.rs`](../src/nodes/basic.rs) |
| Result | Collect outputs, errors and cost, and decide whether the run failed. | [`result.rs`](../src/result.rs) |
| Report | Save files and print JSON (command line only). | [`cli/save.rs`](../src/cli/save.rs), [`cli/report.rs`](../src/cli/report.rs) |

## Use it in a program

```sh
cargo add nanoodle
```

Building needs Rust 1.95 or newer and a C compiler. The library blocks the calling thread until the run is over. In an async program, call it from a blocking task.

This is a whole program. It is also in [examples/embed.rs](../examples/embed.rs). Start it in the folder with `greeting.json`.

```rust
use nanoodle::{CancelToken, RunOptions, Workflow};
use std::{error::Error, process::exit, time::Duration};

fn main() -> Result<(), Box<dyn Error>> {
    let path = std::env::args().nth(1).unwrap_or("greeting.json".into());
    let workflow = Workflow::load(path)?;
    for input in workflow.inputs() {
        println!("input {:?} is {}.{}", input.key, input.node_id, input.field);
    }

    let stop = CancelToken::new(); // clone it into another thread and call cancel()
    let options = RunOptions::new()
        .input("n2.text", "reader!")
        .setting("n3.sep", " — ")
        .timeout(Duration::from_secs(600))
        .cancel(&stop)
        .on_progress(|progress| eprintln!("{} {}", progress.event.kind(), progress.node_id));

    match workflow.run(options) {
        Ok(result) => {
            println!("{}", result.text("Greeting")?);
            println!("cost: ${}{}", result.cost_usd, if result.cost_exact { "" } else { " or more" });
        }
        Err(failure) => {
            eprintln!("{}: {failure}", failure.code.map_or("error", |code| code.as_str()));
            if let Some(result) = failure.result {
                eprintln!("cost so far: ${}", result.cost_usd);
                for (id, step) in &result.nodes {
                    if let Some(job) = &step.run_id {
                        eprintln!("{id}: look for job {job} before you run this again");
                    }
                }
            }
            exit(1);
        }
    }
    Ok(())
}
```

It prints this on stdout, and one line per event on stderr:

```text
input "Text" is n1.text
input "Text 2" is n2.text
Hello — reader!
cost: $0
```

### Load a workflow

| Call | Takes |
| --- | --- |
| `Workflow::load(source)` | A path or a share link. Following a short link sends a request to the address in it. |
| `Workflow::from_file(path)` | A path only. Use it when strangers choose the name. |
| `Workflow::from_json(text)` | JSON text |
| `Workflow::from_graph(graph)` | A graph from `materialize` |

`warnings()`, `inputs()`, `outputs()` and `settings()` describe it. `find_input(name)` and `find_setting(name)` look up one name.

### Client options

`Workflow` uses the key in `NANOGPT_API_KEY` and the address `https://nano-gpt.com`. The command line reads `NANOGPT_BASE_URL`; the library does not. `workflow.api_key(key)` changes only the key. For the rest, make a `Ctx` and pass it with `workflow.with_ctx(ctx)`:

```rust,ignore
let mut ctx = Ctx::new("https://nano-gpt.com", "my key"); // an empty key is no key
ctx.polling.video_timeout = None;
let workflow = Workflow::load("film.json")?.with_ctx(ctx);
```

| Field of `Ctx` | Default | Meaning |
| --- | --- | --- |
| `base_url`, `api_key` | the arguments of `Ctx::new` | Provider address and key |
| `catalog` | `None` | JSON object with [lists of models](SPEC-engine.md#catalogs). If a model is missing and a saved setting, wire, job or long input [needs its entry](SPEC-engine.md#when-a-run-asks-for-a-list), the run requests that public list without a key. Entries supplied here take precedence. |
| `request_timeout` | 30 minutes | Longest wait for the answer to one request that can bill, or to a custom endpoint |
| `parts` | in memory | Where the [paid parts](SPEC-engine.md#paid-parts) of a long text or recording wait for the next run. `PaidParts::in_folder(path, on_failure)` keeps them for other processes too. `sending()` counts the parts whose answer is still awaited after a stop: a program that ends before that loses them. |
| `polling.video_interval` | 5 s | Wait between two status checks of a video or 3D job |
| `polling.video_timeout` | 60 minutes | Longest wait for a video job. `None` is no limit. |
| `polling.model3d_timeout` | 25 minutes | Longest wait for a 3D job |
| `polling.audio_interval` | 3 s | Wait between two status checks of an audio job |
| `polling.audio_timeout` | 5 minutes | Longest wait for an audio job |
| `polling.transcribe_interval` | 3 s | Wait between two status checks of a transcription |
| `polling.transcribe_timeout` | 30 minutes | Longest wait for a transcription |
| `polling.max_failed_polls` | 60 | Status checks in a row that may fail before a job is given up |

A job that is given up goes on at the provider and is billed.

### Run options

Methods of `RunOptions`. All are optional.

| Method | Default | Meaning |
| --- | --- | --- |
| `input(name, value)` | the saved values | Set an [input](SPEC-io.md#input-names): text, a number, a link, or `media_from_file(path)?`. |
| `setting(name, value)` | the saved values | Change a [setting](SPEC-io.md#setting-names). |
| `timeout(duration)` | no limit | For the whole run. Zero is no limit. |
| `cancel(&token)` | none | A `CancelToken` that can stop the run from another thread. |
| `max_concurrency(n)` | 32 | Steps that work at the same time. |
| `on_progress(function)` | none | Gets [events](SPEC-report.md#progress-events), one at a time. The steps wait for it, so return quickly. |
| `defaults(bool)` | `true` | `false` uses the graph's fields as they are, without filling in defaults. |

### The result

| Part of `RunResult` | Meaning |
| --- | --- |
| `text(name)?`, `media(name)?`, `get(name)?` | One output, by name or step id |
| `outputs` | All outputs, by name and by step id. Files are `data:` URLs or links. |
| `nodes` | Every step by id: `status`, `out` (values by port), `error`, `code`, `cost`, `ms`, `run_id`, `skip_reason`, `gated_by`, `gate`, `unfetched`, `salvaged` |
| `errors`, `gated`, `prompt_trims`, `warnings`, `cost_usd`, `cost_exact`, `remaining_balance` | As in [the report](SPEC-report.md#the-run-report) |

`warnings` is what the run went ahead without. Warnings about the graph itself are in `workflow.warnings()`.

`media` returns a `MediaRef` with `url()`, `mime()`, `bytes()?`, `read()?` and `save(path)?`. `save` adds the file ending when the path has none, replaces a file that is there, and returns the path it used. A link is downloaded first.

`unfetched` has the links of results that were paid for but could not be downloaded, and `salvaged` the pictures that a stopped run already had. Such links can be signed, so keep them private.

### When it fails

`run` returns a `RunFailure`:

- `result` is `None`: the run was refused. Nothing was sent and nothing was billed. `node_id` names the step, when one is to blame.
- `result` is `Some`: an output failed or the run was stopped. It has what finished, what it cost and the ids of jobs that are still going.

`code` is an `ErrorCode`. `code.as_str()` is the word from [this list](SPEC-report.md#error-codes). Rust has no `short-link`, `x402`, `x402-expired` and `aborted`. A failure without a more exact code is `None`, and the report writes `error`.

`?` can turn a `RunFailure` into a `NanoodleError`. That drops the result, so look at it first when the workflow costs money.

### Effects on your build

- The crate turns on the features `preserve_order`, `unbounded_depth` and `float_roundtrip` of `serde_json` for your whole program. A `serde_json::Map` then keeps the order of insertion instead of sorting its keys.
- `default-features = false` leaves out the feature `cli`, which only the command needs.

All types are on [docs.rs](https://docs.rs/nanoodle).

## Files

Source, by task:

| Files in `src/` | Task |
| --- | --- |
| `lib`, `main` | What the crate exports, and the program |
| `workflow`, `preflight`, `engine`, `branches`, `run_only_if`, `result`, `progress`, `stop` | Prepare a run, schedule steps, routes, gates and "run only if", results, events, time limits |
| `graph`, `share`, `spec`, `wires`, `shared_inputs`, `picture_lists` | Load graphs and links, the step types, check wires, find two that always bring a value into one input, and say which inputs take a whole list of pictures |
| `quiet_wires`, `wired_model` | Wires that leave a typed field alone, and what of a saved step fits a model on a wire |
| `setting_ports`, `setting_kit`, `wired_settings`, `planned_settings`, `model_lists` | Which settings accept text wires, how to read the text, and when saved or wired settings need a model list before the run |
| `io`, `inputs`, `values`, `unset`, `errors` | Inputs, outputs, settings, how values are read, error codes |
| `requirements`, `known_picture`, `model_settings`, `source_shape`, `image_options`, `more_image_settings`, `own_mask`, `music_files`, `model_rules`, `prompt_caps`, `air`, `lora` | What a step needs, and what single models need |
| `model_needs`, `link_only`, `open_options` | What stops a step before anything is paid: an input that the model needs and the step has no port for, more files than it takes, a file where only a public link will do, and all of this while an earlier step still writes an option of the model |
| `asset_design` | Check design settings, compatible plans and the Art Director brief before a paid step runs |
| `game_networks`, `game_networks/` | Validate behavior recipes, check Train Network records and count the saved and wired network slots in a Game before a writer starts |
| `motion_director`, `motion-director.txt`, `motion_diff` | [Motion director](SPEC-motion-diff.md) sends one chat request, then applies the reply to one file in memory |
| `motion_plan`, `motion` | Validate animation and transition plans, sprite pairs, particle settings and the end word before a run |
| `makers`, `makers/`, `chat_stream` | [Game, Draw 2D and Build 3D](#game-draw-2d-and-build-3d), and streamed answers of chat models |
| `nodes/` | Text, choice, join, chat, pictures and Decide, and how the pictures of a step share a request |
| `documents`, `split_text`, `compare` | Reading and checking the file of a Document input, what a Split text step takes out of a text, and what a Compare answers |
| `audio`, `audio_params`, `voice_sample`, `transcribe`, `video`, `model3d`, `model3d_request`, `endpoint`, `endpoint/` | Sound, and the recording whose voice a Speech step copies; transcriptions; video and lipsync jobs; 3D jobs, and what a 3D model is given; custom endpoints |
| `reply`, `transcript`, `model3d_result`, `result_files`, `missing_outputs`, `picture_sets` | What comes back: which value in an answer is a link and what a chat model said, lines, subtitles and speakers of a transcription, the outputs of a 3D job, files that have to be opened to know what they are, and outputs that a next step waits for in vain |
| `video_reference/` | Select the MAGIXX job or PixVerse provider. Check its media, options and prompt before a request |
| `video_reference`, `video_jobs`, `shot_list`, `wording` | What a video model takes besides its picture or clip, and which job it does: how a portrait that talks, new lips and a film from a layout are asked for, and a list of shots in place of the prompt; what the English texts of the catalog say about that |
| `paid_parts`, `parts_folder` | [Paid parts](SPEC-engine.md#paid-parts): sends them one after another, and keeps them in memory or in a folder until the step has its result |
| `speech_parts`, `long_recording`, `fitted_sound`, `linked_sound`, `sound_limit` | Where a long text and a long recording are cut and how the answers become one, smaller copies of sounds that share a request, the steps Split song and Sound for video, and the longest sound that a video model takes |
| `step`, `client`, `model_endpoint`, `json_text`, `job_status`, `provider_media` | Talk to the provider: requests, polling, prices, downloads |
| `local_links`, `local_links/` | Which links lead to this computer or its network, and which of them are opened, and for whom |
| `public_link` | The public link of an Image, Audio or Video input |
| `once` | What several steps need and one of them makes |
| `media`, `local_media`, `local_media/` | Read files, fit pictures to model limits and process pictures, sound, video and sprites locally. Stream frames from the bundled editor to FFmpeg for Animate 2D, Particle backdrop, Particle morph, Ink transition and Video lettering |
| `render3d`, `render3d-assets/`, `mesh_file` | Render 3D, and telling the kinds of 3D files apart |
| `chromium`, `chromium/` | Opens one of our pages in a local Chromium, for `render3d`, `page_drawing` and local films, and passes on what the page sends. Pages for `makers` reach nothing |
| `page_drawing`, `lettering`, `texture_recipe`, `page-assets/` | Lettering, QR codes in a material and Texture maker recipes, drawn by the website's own modules, and SVG as pixels |
| `drawing_turns` | Lets the pictures of `page_drawing` be drawn [one at a time](SPEC-engine.md#local-media) |
| `saved_drawing` | Whether a picture is one of Draw 2D, which holds its code |
| `qr_code`, `qr_code/` | What the code of a QR step holds, and its squares |
| `provider_tests`, `cpu_time` | Tests that need private parts, and how long a test has worked |

In `src/cli/`, `mod` starts the command, `args` reads flags, `help` prints them, `load` finds the key and the graph, `values` reads `@` files, `run` and `inspect` do the work, `interrupt` handles signals, `save` writes files and `report` builds the JSON. `plain` prints the older report without `--json`.

[`model_rules.rs`](../src/model_rules.rs) and [`prompt_caps.rs`](../src/prompt_caps.rs) carry the same tables as nanoodle-js. `vendor/avif/` is the C source of the AVIF decoder, which `build.rs` compiles. [`src/page-assets`](../src/page-assets/README.md) and `src/render3d-assets` are part of the program. Their originals are in nanoodle-js, and `conformance/sync.mjs` copies and checks them. `more_image_settings.rs` reads `image-settings.json` there when it compiles.

## Game, Draw 2D and Build 3D

The prompts, checks, repairs and finished files of these steps are nanoodle-js's own code. It runs in a page, and this crate answers its questions. The [protocol](../src/page-assets/makers/README.md) says what is asked and what must be refused.

- [`makers.rs`](../src/makers.rs) makes the job and answers with files, pictures, plays and chat requests. [`makers/loop_page.rs`](../src/makers/loop_page.rs) drives the page and refuses what it may not ask for. [`makers/plays.rs`](../src/makers/plays.rs) plays pages, up to four side by side.
- There are two Chromiums, both from [`chromium/closed.rs`](../src/chromium/closed.rs): one for the page, and one for what a model wrote. That one is hostile. It has a sandbox, no network and none of our keys, and nothing it returns is trusted. Once it is gone, a play fails with the code `media-failed`, and the page asks for no more repairs.
- Spell Forge and Living Worlds can open the local renderer, read the wired palette image and call `palette` and `preview`. They cannot ask for a model. Living Worlds returns its map as text. Game returns a picture on the same port name.
- Art Director only uses the sealed loop page. It can send one non-streaming text request at low reasoning effort. Patchling edits `design.json` in memory. The input and output plans are checked against the settings of Spell Forge (the default) or Living Worlds. Build 3D takes its own prompt and model.
- The driver stays on the thread of the step. While it waits for the first browser, a play or a chat answer, a stop is noticed at once, and dropping the browsers ends them and deletes their folders.
- A model's text can hold half of an emoji. [`json_text.rs`](../src/json_text.rs) keeps it, and all JSON for the page is ASCII.
- The steps cannot be changed here. Change nanoodle-js, make the page there with `node scripts/makers-page.mjs`, and sync.

## Money and keys in the code

- `Step::send_billed` in [`step.rs`](../src/step.rs) sends every request that can bill. It counts the request before it leaves, and from then on a missing price makes `cost_exact` false. A new paid request must go through `submit`, `post`, `post_json` or `post_chat`, which use it.
- Nothing sends such a request twice, but for the [two refusals in the spec](SPEC-engine.md#sent-once). Only status checks and downloads are repeated.
- [`client.rs`](../src/client.rs) follows redirects by hand, so that the key stays on the provider's address.
- A step that needs several paid requests for one result sends them with `in_parts` in [`paid_parts.rs`](../src/paid_parts.rs). Then a stop or a failure in the middle does not lose what is paid for. Each part has a thread of its own, so that its answer can come after the step has ended.
- `Step::poll_job` records a job id before the first status check. It must survive every later failure.
- A step that has to stop finds out from [`stop.rs`](../src/stop.rs). Long local work asks `stop::current().check()` now and then.

## Add a step type

The step must exist in nanoodle-js first, because the specs, the node table and the conformance cases come from there. [Its guide](https://github.com/nanoodlecom/nanoodle-js/blob/main/docs/DESIGN.md#add-a-step-type) lists the work. Then, here:

1. Copy the shared files: in nanoodle-js, run `node conformance/sync.mjs --to ../nanoodle-rs`. [`spec.rs`](../src/spec.rs) reads [`conformance/nodes.json`](../conformance/nodes.json) when it compiles. Loading, `inspect`, inputs, settings, defaults, number limits, wire checks and the need for a model or key now work.
2. `cargo test --locked --lib spec::` fails until lists in the code agree with the table. The number of types and the programs of local steps are in the tests of `spec.rs`. Ports that carry text are named in [`inputs.rs`](../src/inputs.rs), ports that can stay empty in [`wires.rs`](../src/wires.rs). A setting whose text a wire brings as a person would write it goes into [`setting_ports.rs`](../src/setting_ports.rs), and a type with a list of models into `list_of` in [`model_lists.rs`](../src/model_lists.rs).
3. [`requirements.rs`](../src/requirements.rs): what must be there. Ports that must carry a value go into `required_ports`, the rest into `check_requirements`. The check runs before anything is paid for, and again when the step's wires have delivered.
4. For a local step, [`local_media.rs`](../src/local_media.rs): `needed_tools` for the programs it cannot do without, `draws` for its ports whose picture may be an SVG, and `settings_check` when settings alone can make it fail.
5. The runner, in the file of its closest relative. It gets the `Node`, whose `fields` already have inputs, settings and wired fields, and `Inputs`, the values on its ports. A step that calls the provider also gets the `Step`, and sends only through that. It returns `NodeOutcome::Done` with the values by port name.
6. Its line in `dispatch` in [`nodes/mod.rs`](../src/nodes/mod.rs). Without one, the step fails with "is not implemented in nanoodle-rs".
7. The kit: `node conformance/run.mjs --cmd "target/release/nanoodle-rs" --lacks x402,estimate --filter THE_NAME`, then all of it. A missing case goes into nanoodle-js, not here. It should have the request that the step sends, the output, a missing input and a failure. [How to write one](../conformance/README.md#a-case).
8. A test in `tests/`, when something is special to Rust, and a line in the [changelog](../CHANGELOG.md).

Media that a model returns needs no extra code. `resolve_outputs` in [`provider_media.rs`](../src/provider_media.rs) downloads what only the key can open.
