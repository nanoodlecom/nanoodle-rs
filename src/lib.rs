//! Rust executor for nanoodle graphs.
//!
//! Load a saved graph with [`materialize`] and execute it with [`run`]. The
//! JavaScript and Python executors follow the same rules, so a graph makes
//! the same requests and gives the same outputs in each.

pub mod audio;
mod branches;
mod client;
pub mod endpoint;
mod engine;
mod errors;
mod graph;
mod io;
pub mod local_media;
mod nodes;
mod provider_media;
pub mod render3d;
mod unset;
pub mod video;

pub use client::{cat_item, poll_loop, Ctx, PollStep, Polling};
pub use engine::{run, NodeRecord, RunResult};
pub use errors::{NanoodleError, NodeError, Result, RunFailure};
pub use graph::{is_input_port, materialize, topo_sort, Graph, Link, Node, NODE_TYPE_NAMES};
pub use nodes::{input_text, mdl, model_of, prompt_of, value_text, NodeOutcome};

#[cfg(test)]
mod provider_tests;
