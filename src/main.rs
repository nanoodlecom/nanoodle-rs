//! The `nanoodle-rs` command line program. See `cli`.

mod cli;

fn main() -> std::process::ExitCode {
    cli::main()
}
