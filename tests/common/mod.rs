//! For tests that run whole workflows.
#![allow(dead_code, unused_imports)] // Each test file uses its own part of this.

mod provider;

pub use provider::*;
use std::path::PathBuf;
use std::process::Command;

/// The command line program, unable to spend: it knows no key, and the
/// address it falls back to answers nothing. A test that forgets
/// `--base-url` must not reach NanoGPT with the developer's own key.
pub fn cli() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_nanoodle-rs"));
    command.env_remove("NANOGPT_API_KEY").env("NANOGPT_BASE_URL", "http://127.0.0.1:9");
    command
}

pub fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|folder| folder.join(name)).find(|file| file.is_file())
}

pub fn chromium() -> Option<PathBuf> {
    std::env::var_os("NANOODLE_CHROME").map(PathBuf::from).or_else(|| on_path("chromium"))
}
