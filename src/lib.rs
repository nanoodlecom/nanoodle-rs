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

#![warn(missing_docs)]

mod air;
mod audio;
mod branches;
mod client;
mod endpoint;
mod engine;
mod errors;
mod graph;
mod inputs;
mod io;
mod job_status;
mod local_media;
mod lora;
mod media;
mod model_rules;
mod nodes;
mod preflight;
mod progress;
mod prompt_caps;
mod provider_media;
mod render3d;
mod requirements;
mod result;
mod share;
mod spec;
mod step;
mod stop;
mod unset;
mod values;
mod video;
mod wires;
mod workflow;

pub use client::{Ctx, Polling, DEFAULT_BASE_URL};
pub use engine::DEFAULT_MAX_CONCURRENCY;
pub use errors::{ErrorCode, NanoodleError, Result, RunFailure};
pub use graph::{materialize, topo_sort, Graph, Link, Node, Warning};
pub use io::{Input, Output, Port, Setting};
pub use media::{media_from_file, MediaFile, MediaRef};
pub use progress::{Event, Progress, SkipReason};
pub use result::{Gate, GatedStep, NodeRecord, Outputs, PromptTrim, RunResult, Status, StepError};
pub use spec::{node_type_names, Kind};
pub use stop::CancelToken;
pub use workflow::{run, RunOptions, Workflow};

// Building blocks that earlier versions exported. Not meant for new code.
#[doc(hidden)]
pub use {client::{cat_item, poll_loop, PollStep}, graph::is_input_port, values::value_text};

#[cfg(test)]
mod provider_tests;
