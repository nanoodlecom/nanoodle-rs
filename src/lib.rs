//! Rust executor for nanoodle graphs.
//!
//! [`Workflow`] loads a graph that the nanoodle editor saved, tells what it
//! takes and makes, and runs it. The JavaScript and Python executors follow
//! the same rules, so a graph makes the same requests and gives the same
//! outputs in each.
//!
//! ```no_run
//! use nanoodle::{media_from_file, CancelToken, RunOptions, Workflow};
//! use std::time::Duration;
//!
//! let workflow = Workflow::load("poster.json")?.api_key("sk-nano-…");
//! let stop = CancelToken::new(); // clone it into a signal handler or another thread
//! let result = workflow.run(
//!     RunOptions::new()
//!         .input("Photo", media_from_file("photo.jpg")?)
//!         .setting("Poster.model", "flux-pro/v1/vto")
//!         .timeout(Duration::from_secs(900))
//!         .cancel(&stop)
//!         .on_progress(|progress| eprintln!("{} {}", progress.event.kind(), progress.name)),
//! )?;
//! result.media("Poster")?.save("poster")?;
//! println!("${} {}", result.cost_usd, if result.cost_exact { "" } else { "or more" });
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Good to know before adding it
//!
//! - Building needs a C compiler: the AVIF and WebP decoders are C code.
//! - The crate turns on the `preserve_order`, `unbounded_depth` and
//!   `float_roundtrip` features of `serde_json`. Cargo shares features in a build, so
//!   `serde_json::Map` keeps the order of insertion in your whole program
//!   instead of sorting its keys. Sort them yourself where you sign, hash or
//!   compare JSON text.
//! - The default feature `cli` is for the `nanoodle-rs` command. Turn it off
//!   with `default-features = false`.
//! - The library prints nothing. [`Event::NodeRunId`] tells the id of a paid
//!   job as soon as it is known, and [`NodeRecord::run_id`] keeps it.
//!
//! # More to read
//!
//! These files are also in the crate, in the folder `docs`.
//!
//! - [All options in tables, a whole program, and how a run works inside](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/DESIGN.md)
//! - [The workflow file and every type of step](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-format.md)
//! - [How inputs and settings are named and read](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-io.md)
//! - [Order, failures, cost and requests](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-engine.md)
//! - [Command line, report and error codes](https://github.com/nanoodlecom/nanoodle-rs/blob/main/docs/SPEC-report.md)

#![warn(missing_docs)]

mod air;
mod asset_design;
mod audio;
mod audio_params;
mod branches;
mod chat_stream;
mod chromium;
mod client;
mod compare;
mod documents;
mod drawing_turns;
mod endpoint;
mod engine;
mod errors;
mod fitted_sound;
mod game_networks;
mod graph;
mod image_options;
mod inputs;
mod io;
mod job_status;
mod json_text;
mod known_picture;
mod lettering;
mod link_only;
mod linked_sound;
mod local_links;
mod local_media;
mod long_recording;
mod lora;
mod makers;
mod media;
mod mesh_file;
mod missing_outputs;
mod model_lists;
mod model_needs;
mod model3d;
mod model3d_request;
mod model3d_result;
mod model_endpoint;
mod model_rules;
mod model_settings;
mod more_image_settings;
mod motion;
mod motion_diff;
mod motion_director;
mod motion_plan;
mod music_files;
mod nodes;
mod once;
mod open_options;
mod own_mask;
mod page_drawing;
mod paid_parts;
mod parts_folder;
mod picture_lists;
mod picture_sets;
mod planned_settings;
mod preflight;
mod progress;
mod prompt_caps;
mod provider_media;
mod public_link;
mod qr_code;
mod quiet_wires;
mod render3d;
mod reply;
mod requirements;
mod result;
mod result_files;
mod run_only_if;
mod saved_drawing;
mod setting_kit;
mod setting_ports;
mod share;
mod shared_inputs;
mod shot_list;
mod sound_limit;
mod source_shape;
mod spec;
mod speech_parts;
mod split_text;
mod step;
mod stop;
mod texture_recipe;
mod transcribe;
mod transcript;
mod unset;
mod values;
mod video;
mod video_jobs;
mod video_reference;
mod voice_sample;
mod wired_settings;
mod wired_model;
mod wires;
mod wording;
mod workflow;

pub use client::{Ctx, Polling, DEFAULT_BASE_URL};
pub use engine::DEFAULT_MAX_CONCURRENCY;
pub use errors::{ErrorCode, NanoodleError, Result, RunFailure};
pub use graph::{materialize, topo_sort, Graph, Link, Node, Warning};
pub use io::{Input, Output, Port, Setting};
pub use media::{media_from_file, MediaFile, MediaRef};
pub use model_endpoint::ModelEndpoint;
pub use paid_parts::PaidParts;
pub use progress::{Event, Live, Progress, SkipReason};
pub use result::{Gate, GatedStep, NodeRecord, Outputs, PromptTrim, RunResult, Status, StepError};
pub use spec::{node_type_names, Kind};
pub use stop::CancelToken;
pub use workflow::{run, RunOptions, Workflow};

// Building blocks that earlier versions exported. Not meant for new code.
#[doc(hidden)]
pub use {client::{cat_item, poll_loop, PollStep}, graph::is_input_port, values::value_text};

#[cfg(test)]
extern crate self as nanoodle;
#[cfg(test)]
#[allow(dead_code)] // the other tests use the rest
#[path = "../tests/common/provider.rs"]
mod mock;
#[cfg(test)]
mod provider_tests;
#[cfg(test)]
mod cpu_time;
