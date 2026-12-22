//! Writes a run's results to disk. A result that cannot be written stays in
//! the report: it may have been paid for.

use nanoodle::{CancelToken, ErrorCode, Kind, MediaRef, NanoodleError, Node, NodeRecord, Port, Result, RunResult, Workflow};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const DEFAULT_OUT: &str = "noodle-out";

/// The same in every nanoodle executor. A port, a number and an ending come
/// after it, and the name has to fit in 255 bytes.
const MAX_STEM: usize = 100;

/// Refuse a folder that cannot be used while the run is still free. Creates
/// nothing.
pub fn check_folder(folder: &str) -> Result<()> {
    let refuse = |why: String| NanoodleError::with_code(ErrorCode::OutputSaveFailed, format!("cannot save outputs under {folder:?}: {why}"));
    let absolute = std::path::absolute(folder).map_err(|e| refuse(e.to_string()))?;
    for at in absolute.ancestors() {
        match std::fs::metadata(at) {
            Ok(found) if !found.is_dir() => return Err(refuse(format!("{} is not a folder", at.display()))),
            Ok(_) => return writable(at).map_err(|e| refuse(format!("cannot write to {}: {e}", at.display()))),
            // It will be made inside its parent, unless a dead link is in the way.
            Err(e) if e.kind() == io::ErrorKind::NotFound && std::fs::symlink_metadata(at).is_err() => {}
            Err(e) => return Err(refuse(format!("{}: {e}", at.display()))),
        }
    }
    Err(refuse("no such place".into()))
}

#[cfg(unix)]
fn writable(folder: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(folder.as_os_str().as_bytes())?;
    // SAFETY: `path` is a string that ends in NUL and outlives the call.
    match unsafe { libc::access(path.as_ptr(), libc::W_OK | libc::X_OK) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// Elsewhere only writing can tell.
#[cfg(not(unix))]
fn writable(_folder: &Path) -> io::Result<()> {
    Ok(())
}

/// The steps to keep with `--save-step`.
pub fn select_steps(workflow: &Workflow, ids: &[String]) -> Result<Vec<Node>> {
    let mut seen = HashSet::new();
    ids.iter().filter(|id| seen.insert(*id)).map(|id| {
        workflow.graph().nodes.iter().find(|node| node.id == *id && !node.outputs().is_empty()).cloned().ok_or_else(|| {
            NanoodleError::with_code(ErrorCode::InvalidInput, format!("--save-step: no step with output for ID {id:?}. Check Nodes in inspect."))
        })
    }).collect()
}

/// What a final step made besides its main output: port and media.
pub fn extra_outputs<'a>(node_type: &str, record: &'a NodeRecord) -> Vec<(String, &'a Value)> {
    let ports = match node_type {
        // An animated sheet makes a movie even without the turntable.
        "sprite-stack-render" => vec!["video".to_owned()],
        "vframes" => (2..=record.out.len()).map(|number| format!("frame{number}")).collect(),
        _ => Vec::new(),
    };
    ports.into_iter().filter_map(|port| Some((record.out.get(&port)?, port))).map(|(value, port)| (port, value)).collect()
}

/// Something that was made but not written.
pub struct SaveError {
    pub node_id: String,
    pub name: String,
    pub message: String,
    /// `url` or `text`, and the result itself. A link can be signed, so it
    /// is not in the message, which ends up in logs.
    pub unsaved: (&'static str, String),
}

/// What the report says about files: paths for media, null for what could
/// not be written, text as it is.
#[derive(Default)]
pub struct Saved {
    pub outputs: Map<String, Value>,
    /// By output name: every still of a Video → frames step.
    pub frame_files: Map<String, Value>,
    /// By step id and port.
    pub extra_outputs: Map<String, Value>,
    pub step_files: Map<String, Value>,
    pub errors: Vec<SaveError>,
}

/// Save the final outputs, then the steps asked for with `--save-step`.
/// Downloads end at `deadline` or with `stop`; `say` hears where each file
/// went.
pub fn save_results(
    workflow: &Workflow, result: &RunResult, steps: &[Node], folder: &str,
    deadline: Option<Instant>, stop: &CancelToken, say: &dyn Fn(&str),
) -> Saved {
    let mut folder = Folder { path: folder.into(), deadline, stop, say, names: HashSet::new(), errors: Vec::new() };
    let mut saved = Saved::default();
    // Step and port → its path, so that nothing is downloaded twice.
    let mut paths: HashMap<(String, String), Value> = HashMap::new();

    let outputs = workflow.outputs();
    for output in &outputs {
        let value = result.outputs.get(&output.key);
        let main = result.nodes.get(&output.node_id).and_then(NodeRecord::main_output).map(|(port, _)| port);
        let is_text = carries_text(&output.ports, main);
        let shown = match value.and_then(Value::as_str).filter(|_| !is_text).and_then(MediaRef::new) {
            Some(media) => {
                let path = folder.save(&output.node_id, &output.key, &output.key, "", Content::Media(media));
                if let Some((port, _)) = result.nodes[&output.node_id].main_output() {
                    paths.insert((output.node_id.clone(), port.to_owned()), path.clone());
                }
                path
            }
            None => match value.and_then(Value::as_str).filter(|text| !text.is_empty() && !is_text) {
                // Text that a wire put where a file belongs.
                Some(text) => {
                    if let Some(port) = main {
                        paths.insert((output.node_id.clone(), port.to_owned()), Value::Null);
                    }
                    folder.lost(&output.node_id, &output.key, &output.key, &NO_FILE, ("url", text.to_owned()))
                }
                None => value.cloned().unwrap_or_default(),
            },
        };
        saved.outputs.insert(output.key.clone(), shown);
    }
    // After all main outputs, so that none of these takes a name another
    // output prefers.
    for output in outputs.iter().filter(|output| result.outputs.contains_key(&output.key)) {
        let mut files = Map::new();
        for (port, value) in extra_outputs(&output.node_type, &result.nodes[&output.node_id]) {
            let Some(media) = value.as_str().and_then(MediaRef::new) else { continue };
            let path = folder.save(&output.node_id, &output.key, &output.key, &format!("_{port}"), Content::Media(media));
            paths.insert((output.node_id.clone(), port.clone()), path.clone());
            files.insert(port, path);
        }
        if files.is_empty() {
            continue;
        }
        if output.node_type == "vframes" {
            let first = saved.outputs[&output.key].clone();
            let all = std::iter::once(first).chain(files.into_iter().map(|(_, path)| path)).collect();
            saved.frame_files.insert(output.key.clone(), all);
        } else {
            saved.extra_outputs.insert(output.node_id.clone(), files.into());
        }
    }

    for node in steps {
        let Some(record) = result.nodes.get(&node.id) else { continue };
        let Some((main, value)) = record.main_output().filter(|(_, value)| !value.is_null()) else { continue };
        let main = (main.to_owned(), String::new(), value);
        let extra = extra_outputs(&node.ty, record).into_iter().map(|(port, value)| (port.clone(), format!("_{port}"), value));
        let mut files = Map::new();
        for (port, suffix, value) in std::iter::once(main).chain(extra) {
            let path = paths.remove(&(node.id.clone(), port.clone())).unwrap_or_else(|| {
                let text = value.as_str().unwrap_or_default();
                let label = format!("step-{}", node.id);
                match MediaRef::new(text) {
                    _ if carries_text(&node.outputs(), Some(&port)) => folder.save(&node.id, &node.id, &label, &suffix, Content::Text(text)),
                    Some(media) => folder.save(&node.id, &node.id, &label, &suffix, Content::Media(media)),
                    // An optional file that was left out.
                    None if text.is_empty() => "".into(),
                    None => folder.lost(&node.id, &node.id, &(label + &suffix), &NO_FILE, ("url", text.to_owned())),
                }
            });
            files.insert(port, path);
        }
        saved.step_files.insert(node.id.clone(), files.into());
    }
    // Pictures of a failed step, by their place in what is left of the batch.
    for node in &workflow.graph().nodes {
        let pictures = result.nodes.get(&node.id).map(|record| record.salvaged.as_slice()).unwrap_or_default();
        let mut files = Map::new();
        for (number, picture) in (1..).zip(pictures) {
            let Some(media) = MediaRef::new(picture.as_str()) else { continue };
            let path = folder.save(&node.id, &node.display_name(), &format!("step-{}", node.id), &format!("_image{number}"), Content::Media(media));
            files.insert(format!("image{number}"), path);
        }
        if !files.is_empty() {
            saved.step_files.insert(node.id.clone(), files.into());
        }
    }
    saved.errors = folder.errors;
    saved
}

const NO_FILE: &str = "it is neither a link nor a file";

/// Does this port carry text? An answer that is a link stays an answer: only
/// a media port has files behind its links. Without a name, the first port counts.
fn carries_text(ports: &[Port], name: Option<&str>) -> bool {
    ports.iter().find(|port| Some(port.name.as_str()) == name).or(ports.first()).is_none_or(|port| port.kind == Kind::Text)
}

enum Content<'a> {
    Media(MediaRef<'a>),
    Text(&'a str),
}

struct Folder<'a> {
    path: PathBuf,
    deadline: Option<Instant>,
    stop: &'a CancelToken,
    say: &'a dyn Fn(&str),
    /// Used in this run, in lowercase: some file systems ignore case.
    names: HashSet<String>,
    errors: Vec<SaveError>,
}

impl Folder<'_> {
    /// The path as text, or null after noting why there is none. A long
    /// label is cut before the suffix.
    fn save(&mut self, node_id: &str, name: &str, label: &str, suffix: &str, content: Content) -> Value {
        let stem = file_stem(label) + suffix;
        let label = format!("{label}{suffix}");
        match self.write(&stem, &content) {
            Ok(path) => {
                (self.say)(&format!("{label}: saved {}", path.display()));
                path.to_string_lossy().into()
            }
            Err(why) => self.lost(node_id, name, &label, &why, match content {
                Content::Media(media) => ("url", media.url().to_owned()),
                Content::Text(text) => ("text", text.to_owned()),
            }),
        }
    }

    /// Note what could not be saved, and say null for its path.
    fn lost(&mut self, node_id: &str, name: &str, label: &str, why: &dyn std::fmt::Display, unsaved: (&'static str, String)) -> Value {
        let message = format!("could not save output {label:?} — {why}");
        super::note(&format!("error: {message}"));
        self.errors.push(SaveError { node_id: node_id.to_owned(), name: name.to_owned(), message, unsaved });
        Value::Null
    }

    fn write(&mut self, stem: &str, content: &Content) -> std::result::Result<PathBuf, Box<dyn std::error::Error>> {
        // Read first, then name the file: only a download tells its type.
        let file;
        let (bytes, extension) = match content {
            Content::Media(media) => {
                file = self.fetch(media)?;
                (file.bytes.as_slice(), file.extension())
            }
            Content::Text(text) => (text.as_bytes(), "txt"),
        };
        std::fs::create_dir_all(&self.path)?;
        let (mut path, mut out) = self.claim(stem, extension, matches!(content, Content::Text(_)))?;
        if let Err(e) = out.write_all(bytes) {
            // Half a file would look like the result.
            let _ = std::fs::remove_file(&path);
            return Err(e.into());
        }
        // `./a.png` and `a.png` are one file; the report has the plain form.
        path = path.components().collect();
        Ok(path)
    }

    /// The deadline and the stop are for downloads. A result that is already
    /// here is always written.
    fn fetch(&self, media: &MediaRef) -> Result<nanoodle::MediaFile> {
        let left = self.deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()));
        if media.is_hosted() && left == Some(Duration::ZERO) {
            return Err(NanoodleError::with_code(ErrorCode::Timeout, "the run's time was up before the download"));
        }
        media.read_until(self.stop, left)
    }

    /// Create a file that was not there. An earlier run's output may have
    /// been paid for, so a taken name gets the next number: `Image_2.png`.
    fn claim(&mut self, stem: &str, extension: &str, private: bool) -> io::Result<(PathBuf, std::fs::File)> {
        for number in 1_usize.. {
            let name = if number == 1 { format!("{stem}.{extension}") } else { format!("{stem}_{number}.{extension}") };
            if self.names.contains(&name.to_lowercase()) {
                continue;
            }
            let path = self.path.join(&name);
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(not(unix))]
            let _ = private;
            #[cfg(unix)]
            if private {
                std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            }
            match options.open(&path) {
                Ok(file) => {
                    self.names.insert(name.to_lowercase());
                    return Ok((path, file));
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        unreachable!("some number is free")
    }
}

/// Windows opens a device instead of a file by these names, whatever ending
/// they have.
fn is_device(stem: &str) -> bool {
    let name = stem.split('.').next().unwrap_or_default().to_ascii_lowercase();
    let numbered = |family: &str| name.strip_prefix(family).is_some_and(|number| number.len() == 1 && number.as_bytes()[0].is_ascii_digit());
    matches!(name.as_str(), "con" | "prn" | "aux" | "nul") || numbered("com") || numbered("lpt")
}

/// Runs of anything but letters, digits, `.`, `_` and `-` become one `_`.
fn file_stem(label: &str) -> String {
    let mut stem = String::with_capacity(label.len());
    let mut replaced = false;
    for c in label.chars() {
        let plain = c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
        if plain {
            stem.push(c);
        } else if !replaced {
            stem.push('_');
        }
        replaced = !plain;
    }
    if is_device(&stem) {
        stem.insert(0, '_');
    }
    stem.truncate(MAX_STEM);
    stem
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_safe_on_every_file_system() {
        for (label, stem) in [("Video → frames", "Video_frames"), ("../a b/c", ".._a_b_c"), ("x_1-2.y", "x_1-2.y"), ("🍜", "_"),
            ("CON", "_CON"), ("nul.txt", "_nul.txt"), ("com1", "_com1"), ("com10", "com10"), ("console", "console"),
        ] {
            assert_eq!(file_stem(label), stem);
        }
        assert_eq!(file_stem(&"a".repeat(300)).len(), MAX_STEM);
    }
}
