//! Writes a run's results to disk. A result that cannot be written stays in
//! the report: it may have been paid for.

use nanoodle::{value_text, CancelToken, ErrorCode, Kind, MediaRef, NanoodleError, Node, NodeRecord, Output, Result, RunResult, Workflow};
use serde_json::{json, Map, Value};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const DEFAULT_OUT: &str = "noodle-out";

/// The most characters of a label, and of the port after it, in the name of a
/// file. The same in every nanoodle executor. A number and an ending follow,
/// and the name has to fit in 255 bytes.
const MAX_NAME: usize = 100;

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

/// One result of a step.
pub struct StepResult<'a> {
    pub port: String,
    /// The text, or where the file is. Empty for a file that was left out.
    pub value: Cow<'a, Value>,
    pub is_text: bool,
    /// That text is JSON.
    pub is_json: bool,
    /// The one a workflow output shows. The others stand beside it.
    pub is_main: bool,
}

/// Everything a step returned, its main output first. The rules are in
/// SPEC-report, "All results of a step".
pub fn step_results<'a>(node: &Node, record: &'a NodeRecord) -> Vec<StepResult<'a>> {
    let Some((main, main_value)) = record.main_output().filter(|(_, value)| !value.is_null()) else { return Vec::new() };
    let filled = |port: &str| record.out.get(port).filter(|value| !matches!(value, Value::Null | Value::Bool(false)) && *value != "");
    let file = |port: &str, value| StepResult { port: port.to_owned(), value: Cow::Borrowed(value), is_text: false, is_json: false, is_main: false };

    let ports = node.outputs();
    let kind = ports.iter().find(|port| port.name == main).map(|port| port.kind);
    // The mode of a custom endpoint can change its port.
    let is_text = kind.map_or(main == "text", |kind| kind == Kind::Text);
    let is_json = matches!((node.ty.as_str(), main),
        ("artdirector", "plan") | ("collisionnet" | "effectsnet" | "steeringnet" | "voicenet", "network"));
    let mut results = vec![StepResult { is_text, is_json, is_main: true, ..file(main, main_value) }];
    if node.ty == "split" {
        let others = ports.iter().filter(|port| port.name != main);
        results.extend(others.filter_map(|port| Some(StepResult { is_text: true, ..file(&port.name, record.out.get(&port.name)?) })));
        return results;
    }

    // Some steps have as many ports as there are files.
    let family = match node.ty.as_str() {
        "vframes" => Some("frame"),
        "model3d" => Some("model"),
        _ => None,
    };
    let is_numbered = |port: &str| {
        family.and_then(|family| port.strip_prefix(family)).is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
    };
    let named = ports.iter().filter(|port| port.kind.is_media()).map(|port| port.name.as_str()).filter(|port| !is_numbered(port));
    let numbered = record.out.keys().map(String::as_str).filter(|port| is_numbered(port));
    // Except for pick, the picture of a Decide is only the one that it was
    // asked about.
    let was_asked = |port: &str| node.ty == "decide" && port == "image" && record.out.get("decision").is_none_or(|decision| decision["mode"] != "pick");
    let media = named.chain(numbered).filter(|port| *port != main && !was_asked(port));
    results.extend(media.filter_map(|port| Some(file(port, filled(port)?))));

    let mut pictures: Vec<&Value> = record.out.get("images").and_then(Value::as_array).into_iter().flatten().collect();
    if let Some(shown) = pictures.iter().position(|picture| *picture == main_value) {
        pictures.remove(shown);
    }
    results.extend((2..).zip(pictures).map(|(number, picture)| file(&format!("image{number}"), picture)));

    // Both Living Worlds and Game return a map. Only the island map is text.
    let texts = ["text", "guide", "layout", "report", "layers", "assets", "decision", "controls", "cues", "plan", "map"]
        .into_iter().filter(|port| *port != main && (*port != "map" || node.ty == "livingworlds"));
    results.extend(texts.filter_map(|port| {
        let text = Cow::Owned(value_text(filled(port)?).into());
        Some(StepResult { port: port.to_owned(), value: text, is_text: true, is_json: !matches!(port, "text" | "guide" | "report"), is_main: false })
    }));
    results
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

    let outputs = workflow.outputs();
    let finals: Vec<(&Output, Vec<StepResult>)> = outputs.iter().map(|output| {
        let node = workflow.graph().nodes.iter().find(|node| node.id == output.node_id);
        (output, node.map(|node| step_results(node, &result.nodes[&node.id])).unwrap_or_default())
    }).collect();
    // Step and port → what became of the file, so that nothing is downloaded
    // twice, even after a failure.
    let mut kept: HashMap<(String, String), Value> = HashMap::new();
    let mut keep = |output: &Output, found: &StepResult| {
        if found.is_text {
            return found.value.clone().into_owned();
        }
        let path = folder.save(&output.node_id, &output.key, &output.key, found);
        kept.insert((output.node_id.clone(), found.port.clone()), path.clone());
        path
    };
    // The main results come first, so that no other takes the name of one.
    for (output, results) in &finals {
        saved.outputs.insert(output.key.clone(), results.first().map(|main| keep(output, main)).unwrap_or_default());
    }
    for (output, results) in &finals {
        for other in results.iter().skip(1) {
            let shown = keep(output, other);
            if other.port == "report" || output.node_type == "split" {
                say(&format!("{} {}: {}", output.key, other.port, value_text(&shown)));
            }
            if output.node_type == "vframes" {
                let first = &saved.outputs[&output.key];
                let frames = saved.frame_files.entry(&*output.key).or_insert_with(|| json!([first]));
                frames.as_array_mut().expect("a list of frames").push(shown);
            } else {
                saved.extra_outputs.entry(&*output.node_id).or_insert_with(|| json!({}))[&other.port] = shown;
            }
        }
    }

    for node in steps {
        let mut files = Map::new();
        for found in result.nodes.get(&node.id).map(|record| step_results(node, record)).unwrap_or_default() {
            let path = kept.remove(&(node.id.clone(), found.port.clone()))
                .unwrap_or_else(|| folder.save(&node.id, &node.id, &format!("step-{}", node.id), &found));
            files.insert(found.port, path);
        }
        if !files.is_empty() {
            saved.step_files.insert(node.id.clone(), files.into());
        }
    }
    // Pictures of a failed step, by their place in what is left of the batch.
    for node in &workflow.graph().nodes {
        let pictures = result.nodes.get(&node.id).map(|record| record.salvaged.as_slice()).unwrap_or_default();
        let mut files = Map::new();
        for (number, picture) in (1..).zip(pictures) {
            let port = format!("image{number}");
            let found = StepResult { port: port.clone(), value: Cow::Owned(picture.as_str().into()), is_text: false, is_json: false, is_main: false };
            files.insert(port, folder.save(&node.id, &node.display_name(), &format!("step-{}", node.id), &found));
        }
        if !files.is_empty() {
            saved.step_files.insert(node.id.clone(), files.into());
        }
    }
    saved.errors = folder.errors;
    saved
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
    /// label is cut before the port.
    fn save(&mut self, node_id: &str, name: &str, label: &str, found: &StepResult) -> Value {
        let content = value_text(&found.value);
        // An optional file that was left out.
        if content.is_empty() && !found.is_text {
            return "".into();
        }
        // The author of a Split text step chose the name of the port.
        let suffix = if found.is_main { String::new() } else { format!("_{}", short(plain_name(&found.port))) };
        let stem = file_stem(label) + &suffix;
        let label = format!("{label}{suffix}");
        match self.write(&stem, &content, found) {
            Ok(path) => {
                (self.say)(&format!("{label}: saved {}", path.display()));
                path.to_string_lossy().into()
            }
            Err(why) => {
                let message = format!("could not save output {label:?} — {why}");
                super::note(&format!("error: {message}"));
                let unsaved = (if found.is_text { "text" } else { "url" }, content);
                self.errors.push(SaveError { node_id: node_id.to_owned(), name: name.to_owned(), message, unsaved });
                Value::Null
            }
        }
    }

    fn write(&mut self, stem: &str, content: &str, found: &StepResult) -> std::result::Result<PathBuf, Box<dyn std::error::Error>> {
        // Read first, then name the file: only a download tells its type.
        let file;
        let (bytes, extension) = if found.is_text {
            (content.as_bytes(), if found.is_json { "json" } else { "txt" })
        } else {
            // A wire can put any text where a file belongs.
            file = self.fetch(&MediaRef::new(content).ok_or("it is neither a link nor a file")?)?;
            (file.bytes.as_slice(), file.extension())
        };
        std::fs::create_dir_all(&self.path)?;
        let (mut path, mut out) = self.claim(stem, extension, found.is_text)?;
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
fn plain_name(label: &str) -> String {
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
    stem
}

fn short(mut name: String) -> String {
    name.truncate(MAX_NAME);
    name
}

fn file_stem(label: &str) -> String {
    let stem = plain_name(label);
    short(if is_device(&stem) { format!("_{stem}") } else { stem })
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
        assert_eq!(file_stem(&"a".repeat(300)).len(), MAX_NAME);
    }
}
