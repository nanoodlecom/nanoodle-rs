//! Which commands and flags there are, how their values read, and what
//! counts as wrong usage.

use std::time::Duration;

/// The command was typed wrong. Nothing has run.
#[derive(Debug, PartialEq)]
pub struct UsageError(pub String);

type Result<T> = std::result::Result<T, UsageError>;

/// The longest time limit, in milliseconds. The JavaScript executor cannot
/// wait longer, so none of them accepts more.
pub const MAX_TIMEOUT_MS: u32 = 2_147_483_647;

pub enum Command {
    Help,
    Version,
    Load(String),
    Inspect(Options),
    Run(Options),
}

/// What follows `run` or `inspect`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    pub graph: String,
    pub inputs: Vec<(String, String)>,
    pub settings: Vec<(String, String)>,
    pub save_steps: Vec<String>,
    pub out: Option<String>,
    pub json: bool,
    pub api_key: Option<String>,
    pub env_file: Option<String>,
    pub base_url: Option<String>,
    /// The spelling of the flag, and the file.
    pub catalog: Option<(String, String)>,
    /// Zero is no limit, here and in `submit_timeout`.
    pub timeout: Option<Duration>,
    pub submit_timeout: Option<Duration>,
    pub poll_interval: Option<Duration>,
    pub max_concurrency: Option<usize>,
}

/// Every flag that takes a value.
const VALUE_FLAGS: [&str; 14] = [
    "--input", "--set", "--save-step", "--out", "--api-key", "--key", "--env-file", "--base-url", "--catalog", "--video-models",
    "--timeout-ms", "--submit-timeout-ms", "--max-concurrency", "--poll-interval-ms",
];

fn is_flag(arg: &str) -> bool {
    VALUE_FLAGS.contains(&arg) || matches!(arg, "--json" | "--help" | "-h" | "--version")
}

fn wrong<T>(message: impl Into<String>) -> Result<T> {
    Err(UsageError(message.into()))
}

pub fn parse(args: Vec<String>) -> Result<Command> {
    let Some((command, rest)) = args.split_first() else {
        return wrong("expected a command and graph file");
    };
    match command.as_str() {
        "--help" | "-h" | "help" => Ok(Command::Help),
        "--version" | "-V" => Ok(Command::Version),
        "load" => match rest {
            [path] if !path.starts_with('-') && !path.trim().is_empty() => Ok(Command::Load(path.clone())),
            [flag] if flag == "--help" || flag == "-h" => Ok(Command::Help),
            [path, _, ..] if !path.starts_with('-') => wrong("load takes no options"),
            _ => wrong("expected a graph file after the command"),
        },
        "run" | "inspect" => {
            let Some(options) = parse_options(rest)? else { return Ok(Command::Help) };
            if options.graph.trim().is_empty() {
                return wrong(format!("{command} needs a graph: a saved graph file or a share link"));
            }
            if command == "run" {
                Ok(Command::Run(options))
            } else if options.save_steps.is_empty() {
                Ok(Command::Inspect(options))
            } else {
                wrong("--save-step is a run option")
            }
        }
        _ => wrong(format!("unknown command {command}: expected run, inspect or load")),
    }
}

/// Flags may stand before or after the graph, as `--flag value` or
/// `--flag=value`, and are never shortened. None when help was asked for.
fn parse_options(args: &[String]) -> Result<Option<Options>> {
    let mut options = Options::default();
    let mut graph = None;
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value)),
            _ => (arg, None),
        };
        if VALUE_FLAGS.contains(&flag) {
            // A flag right after another one means that the value was forgotten.
            let value = inline.or_else(|| args.next().filter(|value| !is_flag(value)));
            let Some(value) = value else { return wrong(format!("{flag} requires a value")) };
            set(&mut options, flag, value)?;
        } else if flag == "--json" {
            if inline.is_some() {
                return wrong("--json takes no value");
            }
            options.json = true;
        } else if arg == "--help" || arg == "-h" {
            return Ok(None);
        } else if arg.starts_with('-') {
            return wrong(format!("unknown option {flag}"));
        } else if graph.is_some() {
            return wrong(format!("unexpected argument after the graph path: {arg}"));
        } else {
            graph = Some(arg);
        }
    }
    options.graph = graph.unwrap_or_default().to_owned();
    Ok(Some(options))
}

fn set(options: &mut Options, flag: &str, value: &str) -> Result<()> {
    let text = value.to_owned();
    let path = || if value.trim().is_empty() { wrong(format!("{flag} requires a value")) } else { Ok(value.to_owned()) };
    match flag {
        "--input" => options.inputs.push(key_value(flag, value)?),
        "--set" => options.settings.push(key_value(flag, value)?),
        "--save-step" => options.save_steps.push(text),
        "--out" => options.out = Some(path()?),
        "--api-key" | "--key" => options.api_key = Some(text),
        "--env-file" => options.env_file = Some(path()?),
        "--base-url" => options.base_url = Some(text),
        "--catalog" | "--video-models" => options.catalog = Some((flag.to_owned(), path()?)),
        "--timeout-ms" => options.timeout = Some(milliseconds(flag, value)?),
        "--submit-timeout-ms" => options.submit_timeout = Some(milliseconds(flag, value)?),
        "--poll-interval-ms" => options.poll_interval = Some(milliseconds(flag, value)?),
        "--max-concurrency" => match value.trim().parse() {
            Ok(steps) if steps > 0 && !value.contains('+') => options.max_concurrency = Some(steps),
            _ => return wrong(format!("{flag} expects a whole number, 1 or more")),
        },
        _ => unreachable!("{flag} is in VALUE_FLAGS"),
    }
    Ok(())
}

fn key_value(flag: &str, value: &str) -> Result<(String, String)> {
    match value.split_once('=') {
        Some((key, value)) if !key.is_empty() => Ok((key.to_owned(), value.to_owned())),
        _ => wrong(format!("{flag} expects key=value, got: {value}")),
    }
}

fn milliseconds(flag: &str, value: &str) -> Result<Duration> {
    let value = value.trim();
    // Text such as "1e-400" is not zero, but rounds to it.
    let mantissa = value.split(['e', 'E']).next().unwrap_or_default();
    let is_zero = !mantissa.contains(|digit| ('1'..='9').contains(&digit));
    match value.parse::<f64>() {
        Ok(ms) if (0.0..=MAX_TIMEOUT_MS.into()).contains(&ms) && (ms == 0.0) == is_zero => Ok(Duration::from_secs_f64(ms / 1000.0)),
        _ => wrong(format!("{flag} expects milliseconds between 0 and {MAX_TIMEOUT_MS}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(line: &str) -> std::result::Result<Options, String> {
        let args = ["run"].into_iter().chain(line.split(' ')).map(str::to_owned).collect();
        match parse(args) {
            Ok(Command::Run(options)) => Ok(options),
            Ok(_) => panic!("{line} is a run"),
            Err(UsageError(message)) => Err(message),
        }
    }

    #[test]
    fn flags_read_the_same_in_either_form_and_place() {
        let expected = Options {
            graph: "g.json".into(),
            inputs: vec![("a".into(), "x=y".into()), ("b".into(), "-1".into())],
            out: Some("dir".into()),
            json: true,
            api_key: Some("k".into()),
            timeout: Some(Duration::from_millis(1500)),
            max_concurrency: Some(2),
            ..Options::default()
        };
        for line in [
            "g.json --input a=x=y --input b=-1 --out dir --json --key k --timeout-ms 1.5e3 --max-concurrency 2",
            "--json --out=dir --input=a=x=y --max-concurrency=2 g.json --api-key=k --timeout-ms=1500 --input=b=-1",
        ] {
            assert_eq!(options(line), Ok(expected.clone()), "{line}");
        }
    }

    #[test]
    fn help_describes_every_flag() {
        let help = super::super::help::help();
        for flag in VALUE_FLAGS.iter().chain(&["--json"]) {
            assert!(help.contains(&format!("  {flag} ")) || help.contains(&format!("({flag} ")), "{flag}");
        }
        assert!(help.lines().last().unwrap().contains("https://"));
    }

    #[test]
    fn limits_take_plain_numbers_in_range() {
        for (value, ms) in [("0", 0), ("0e5", 0), ("+20", 20), (".5e1", 5), ("2147483647", MAX_TIMEOUT_MS.into())] {
            assert_eq!(options(&format!("g --timeout-ms {value}")).unwrap().timeout, Some(Duration::from_millis(ms)), "{value}");
        }
        for value in ["soon", "-1", "inf", "NaN", "2147483648", "1e-400", "5s", "0x10"] {
            assert!(options(&format!("g --timeout-ms {value}")).unwrap_err().contains("--timeout-ms expects milliseconds"), "{value}");
        }
        for value in ["0", "-1", "1.5", "+2", "many"] {
            assert!(options(&format!("g --max-concurrency {value}")).is_err(), "{value}");
        }
    }
}
