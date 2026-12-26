//! What `--help` prints, and the short form that follows a usage error.

use super::args::MAX_TIMEOUT_MS;
use nanoodle::DEFAULT_MAX_CONCURRENCY;
use std::path::Path;

pub const USAGE: &str = "\
usage: nanoodle-rs run <graph.json|share-url> [--input k=v]... [--set k=v]... [--out dir] [--json] [flags]
       nanoodle-rs inspect <graph.json|share-url> [--json] [--catalog file]
       nanoodle-rs load <graph.json>
       nanoodle-rs --help | --version";

const DOCS_URL: &str = "https://github.com/nanoodlecom/nanoodle-rs#readme";
/// Where this program was built from. `cargo install` keeps that folder.
const DOCS_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/docs");

pub fn help() -> String {
    let local = if Path::new(DOCS_DIR).is_dir() { format!("{DOCS_DIR} and ") } else { String::new() };
    format!("\
nanoodle-rs — run nanoodle.com visual AI workflows from the terminal

{USAGE}

commands:
  run       execute a workflow (local steps are free, provider calls can cost money)
  inspect   show inputs, outputs and settings without running models. Short links need a connection
  load      count the steps and list problems, as JSON

what to run:
  --input k=v   set a workflow input (\"Text=hello\", \"n2.system=@notes.txt\"). @path reads a file:
                text for a text input, the bytes for a picture, sound, video, 3D file or document.
                To send text that starts with @, double it: \"Text=@@home\" is the text @home
  --set k=v     override a setting (\"n3.sep=, \", \"n3.size=2k\"). @path and @@ work here too
  --catalog file
                a saved model list, so that a step uses what its model supports, such as resolution,
                duration and reference images. Either a saved /api/v1/video-models response, or the lists
                you have as {{ \"chat\": [...], \"image\": [...], \"video\": [...], \"audio\": [...], \"model3d\": [...],
                \"decision\": [...] }}
  --video-models file   the same as --catalog

results:
  --json        print one report with the same keys as the JavaScript and Python command lines, and no
                progress lines. Media is saved under --out and listed by path.
                Without it, the report holds media as data: URLs and keeps its older keys
  --out dir     folder for images, sprite videos and all extracted frames (with --json, default
                ./noodle-out). A folder that cannot be written is reported before anything is paid for
  --save-step ID  keep this step's result under --out, even if another step uses it
                (repeat for more steps. Find IDs under Nodes in inspect)

account:
  --api-key K   NanoGPT API key (--key is the same)
  --env-file p  read NANOGPT_API_KEY from a .env-style file
                The first of --api-key, --env-file and the NANOGPT_API_KEY variable counts
  --base-url U  API address (default NANOGPT_BASE_URL, then https://nano-gpt.com)

limits:
  --timeout-ms N  stop the run and its media downloads after N milliseconds
                (0 is no limit, the default; at most {MAX_TIMEOUT_MS})
  --submit-timeout-ms N  how long one paid request may take to answer (default 1800000, 0 is no limit).
                It may still be billed after that
  --max-concurrency N  steps that work at the same time (default {DEFAULT_MAX_CONCURRENCY})
  --poll-interval-ms N  wait between two status checks of a video, 3D or audio job

Every flag can also be written as --flag=value.

examples:
  # Free. Download https://nanoodle.com/guide/greeting.json, then try the saved file.
  nanoodle-rs inspect greeting.json
  nanoodle-rs run greeting.json --input \"n2.text=reader!\"

  # Paid, with NANOGPT_API_KEY set. Save the pictures under ./renders and print the report.
  nanoodle-rs run poster.json --input Text=\"a cozy ramen shop on a rainy night\" --out ./renders --json

Full #g=, #j= and #a= share links decode locally; quote them, and include https:// at the start.
Short links need a lookup. For #library=, #field= and #example=, open the link in the editor and
use Save to get the JSON file.

Exit codes: 0 success, 1 the run or the graph failed, 2 wrong usage, 130 stopped with Ctrl-C
(finished outputs and job ids are still reported; a second Ctrl-C quits at once).
Docs: {local}{DOCS_URL}")
}
