//! The command line. `run` and `inspect` with `--json` print the report that
//! the JavaScript, Python and Rust command lines share. `load`, and `run`
//! without `--json`, print the older reports of this one: see `plain`.

mod args;
mod help;
mod inspect;
mod interrupt;
mod load;
mod plain;
mod report;
mod run;
mod save;
mod values;

use args::{Command, UsageError};
use std::process::ExitCode;

pub fn main() -> ExitCode {
    let command = std::env::args_os().skip(1).map(|arg| arg.into_string()).collect::<Result<Vec<_>, _>>()
        .map_err(|arg| UsageError(format!("this argument is not UTF-8 text: {arg:?}")))
        .and_then(args::parse);
    match command {
        Ok(Command::Help) => _ = print(&help::help()),
        Ok(Command::Version) => _ = print(&format!("nanoodle-rs {}", env!("CARGO_PKG_VERSION"))),
        Ok(Command::Load(path)) => return plain::load(&path),
        Ok(Command::Inspect(options)) => return inspect::inspect(&options),
        Ok(Command::Run(options)) => return run::run(options),
        Err(UsageError(message)) => {
            note(&format!("{message}\n{}", help::USAGE));
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}

/// Write to stdout. A reader that stopped listening, such as `head`, is not
/// a reason to crash. Returns whether all of it was written.
fn print(text: &str) -> bool {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    writeln!(out, "{text}").and_then(|()| out.flush()).is_ok()
}

/// Write to stderr. `eprintln!` panics when that fails, and a log that is
/// full or that nobody reads must not end a run that was paid for.
fn note(text: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr().lock(), "{text}");
}
