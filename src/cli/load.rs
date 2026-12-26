//! What `run` and `inspect` need before a workflow exists: the key, the
//! model list and the graph.

use super::args::{Options, MAX_TIMEOUT_MS};
use nanoodle::{Ctx, ErrorCode, NanoodleError, PaidParts, Result, Workflow, DEFAULT_BASE_URL};
use serde_json::{json, Map, Value};
use std::io;
use std::time::Duration;

const KEY_VARIABLE: &str = "NANOGPT_API_KEY";

/// A blank value counts as not given.
fn given(value: Option<String>) -> Option<String> {
    value.map(|value| value.trim().to_owned()).filter(|value| !value.is_empty())
}

fn from_env(name: &str) -> Option<String> {
    given(std::env::var(name).ok())
}

/// A file named on the command line cannot be read.
pub fn unreadable(what: &str, path: &str, cause: &io::Error) -> NanoodleError {
    let code = if cause.kind() == io::ErrorKind::NotFound { ErrorCode::FileNotFound } else { ErrorCode::FileUnreadable };
    NanoodleError::with_code(code, format!("cannot read {what} {path:?}: {cause}"))
}

/// `parts`: where the paid parts of a long text or recording are kept.
pub fn load_workflow(options: &Options, parts: PaidParts) -> Result<Workflow> {
    let base_url = given(options.base_url.clone()).or_else(|| from_env("NANOGPT_BASE_URL"));
    let mut ctx = Ctx::new(base_url.as_deref().unwrap_or(DEFAULT_BASE_URL), &api_key(options)?.unwrap_or_default());
    ctx.catalog = options.catalog.as_ref().map(|(flag, path)| read_catalog(flag, path)).transpose()?;
    ctx.parts = parts;
    if let Some(limit) = options.submit_timeout {
        ctx.request_timeout = if limit.is_zero() { Duration::from_millis(MAX_TIMEOUT_MS.into()) } else { limit };
    }
    if let Some(interval) = options.poll_interval {
        ctx.polling.video_interval = interval;
        ctx.polling.audio_interval = interval;
        ctx.polling.transcribe_interval = interval;
    }
    Ok(Workflow::load(&options.graph)?.with_ctx(ctx))
}

/// The flag, then the file that was asked for, then the environment.
fn api_key(options: &Options) -> Result<Option<String>> {
    if let Some(key) = given(options.api_key.clone()) {
        return Ok(Some(key));
    }
    let ambient = from_env(KEY_VARIABLE);
    let Some(path) = &options.env_file else { return Ok(ambient) };
    let text = std::fs::read(path).map_err(|e| unreadable("--env-file", path, &e))?;
    let missing = |why: &str| NanoodleError::with_code(ErrorCode::NoKey, format!("--env-file: {why} in {path}"));
    let key = env_file_key(&String::from_utf8_lossy(&text)).ok_or_else(|| missing("no NANOGPT_API_KEY entry"))?;
    let key = given(Some(key)).ok_or_else(|| missing("NANOGPT_API_KEY is empty"))?;
    if ambient.is_some_and(|ambient| ambient != key) {
        super::note(&format!("warning: using the key from {path}, not the different one in the {KEY_VARIABLE} variable"));
    }
    Ok(Some(key))
}

/// The key in .env text, read as dotenv does: an optional `export`, quotes,
/// a ` #` comment after an unquoted value, and the last entry wins.
fn env_file_key(text: &str) -> Option<String> {
    let value = |line: &str| {
        let line = line.trim();
        let line = line.strip_prefix("export").filter(|rest| rest.starts_with(char::is_whitespace)).unwrap_or(line);
        let raw = line.trim_start().strip_prefix(KEY_VARIABLE)?.trim_start().strip_prefix('=')?.trim();
        let quoted = raw.chars().next().filter(|quote| matches!(quote, '"' | '\'' | '`'))
            .and_then(|quote| Some(raw[1..].split_once(quote)?.0));
        let comment = raw.char_indices().find(|&(at, c)| c == '#' && (at == 0 || raw[..at].ends_with(char::is_whitespace)));
        Some(quoted.unwrap_or_else(|| &raw[..comment.map_or(raw.len(), |(at, _)| at)]).trim().to_owned())
    };
    text.trim_start_matches('\u{feff}').lines().filter_map(value).last()
}

const SECTIONS: [&str; 6] = ["chat", "image", "video", "audio", "model3d", "decision"];

/// Model lists by kind, or a saved /api/v1/video-models response or its
/// rows. An error never repeats what is in the file: it may be the wrong one.
fn read_catalog(flag: &str, path: &str) -> Result<Value> {
    let bytes = std::fs::read(path).map_err(|e| unreadable(flag, path, &e))?;
    let text = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let mut data: Value = serde_json::from_slice(text)
        .map_err(|e| NanoodleError::with_code(ErrorCode::InvalidJson, format!("invalid JSON in {flag} {path:?}: {e}")))?;
    let invalid = |why: &str| NanoodleError::with_code(ErrorCode::InvalidInput, format!("invalid {flag} {path:?}: {why}"));

    // Each list may still be wrapped in the response it came in.
    let rows = |list: Value| match list {
        Value::Object(mut wrapper) => wrapper.remove("data").unwrap_or_default(),
        list => list,
    };
    if SECTIONS.iter().any(|name| data.get(name).is_some()) {
        let mut catalog = Map::new();
        for name in SECTIONS {
            let Some(list) = data.get_mut(name) else { continue };
            let list = rows(list.take());
            if !list.is_array() {
                return Err(invalid(&format!("catalog section '{name}' must be an array")));
            }
            catalog.insert(name.to_owned(), list);
        }
        return Ok(catalog.into());
    }
    let video = rows(data);
    let models = video.as_array().map(Vec::as_slice).unwrap_or_default();
    let named = models.iter().all(|model| model["id"].as_str().is_some_and(|id| !id.trim().is_empty()));
    if !named || !models.iter().any(|model| model["supported_parameters"]["parameters"].is_object()) {
        return Err(invalid("expected a JSON object with lists under chat, image, video, audio, model3d or decision, or a saved /api/v1/video-models response"));
    }
    Ok(json!({ "video": video }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_files_read_as_dotenv_reads_them() {
        for (text, key) in [
            ("NANOGPT_API_KEY=abc", Some("abc")),
            ("A=1\r\n export  NANOGPT_API_KEY = \"a b\" # note\r\nB=2", Some("a b")),
            ("NANOGPT_API_KEY='x#y'", Some("x#y")),
            ("NANOGPT_API_KEY=x#y # z", Some("x#y")),
            ("NANOGPT_API_KEY=one\nNANOGPT_API_KEY=two\n", Some("two")),
            ("NANOGPT_API_KEY=\"open", Some("\"open")),
            ("NANOGPT_API_KEY= # later", Some("")),
            ("\u{feff}NANOGPT_API_KEY=é\t# ü", Some("é")),
            ("# NANOGPT_API_KEY=x\nNANOGPT_API_KEY_2=y\nexportNANOGPT_API_KEY=z", None),
        ] {
            assert_eq!(env_file_key(text).as_deref(), key, "{text}");
        }
    }
}
