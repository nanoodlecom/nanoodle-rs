//! Reading the status answers of the job queue: video, 3D and audio.

use crate::values::{has_word, js_string, object, truthy, value_text};
use serde_json::{json, Map, Value};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Stage {
    Pending,
    Done,
    Failed,
    /// A word nobody knows. It is waited for, but not forever.
    Unknown,
}

/// The status word of an answer in capitals, empty when it has none.
pub(crate) fn status_of(answer: &Value) -> String {
    ["/data/status", "/status"].iter().filter_map(|place| answer.pointer(place)).map(value_text)
        .map(|status| status.trim().to_uppercase()).find(|status| !status.is_empty()).unwrap_or_default()
}

pub(crate) fn stage(status: &str) -> Stage {
    match status {
        "COMPLETED" | "SUCCEEDED" => Stage::Done,
        "FAILED" | "ERROR" | "CANCELED" | "CANCELLED" | "CONTENT_POLICY_VIOLATION" => Stage::Failed,
        "PENDING" | "QUEUED" | "IN_QUEUE" | "WAITING" | "SCHEDULED" | "SUBMITTED" | "CREATED" | "ACCEPTED" | "NOT_STARTED"
        | "STARTING" | "STARTED" | "INITIALIZING" | "PREPARING" | "PROCESSING" | "IN_PROGRESS" | "RUNNING" | "ACTIVE"
        | "GENERATING" | "RENDERING" | "UPLOADING" | "FINALIZING" => Stage::Pending,
        _ => Stage::Unknown,
    }
}

/// Why a job failed, in the provider's words.
pub(crate) fn failure_reason(answer: &Value) -> Option<&str> {
    ["/data/error", "/data/error/message", "/error", "/error/message", "/message"].iter()
        .filter_map(|place| answer.pointer(place)?.as_str()).find(|why| !why.trim().is_empty())
}

/// Text that is not blank. A blank link is no link, and must not hide the
/// next place to look.
fn js_str(value: &Value) -> Option<String> {
    value.as_str().filter(|text| !text.trim().is_empty()).map(str::to_owned)
}

/// The output of a finished job, beside its status or one level up. An empty
/// one does not hide the other.
pub(crate) fn status_output(answer: &Value) -> Value {
    ["/data/output", "/output"].iter().filter_map(|place| answer.pointer(place)).find(|output| output.is_object()).cloned().unwrap_or_default()
}

/// A file that a job returned.
pub(crate) struct Asset {
    pub label: String,
    pub url: String,
    /// model3d, image, video, audio, text or file.
    pub kind: &'static str,
}

impl Asset {
    pub fn new(label: String, url: String, content_type: &str) -> Self {
        Asset { kind: asset_kind(content_type, &url), label, url }
    }

    /// Is this in its label?
    pub fn is_called(&self, what: &str) -> bool {
        self.label.to_ascii_lowercase().contains(what)
    }

    /// The ending of its link, in lowercase.
    pub fn ending(&self) -> String {
        ending(&self.url)
    }
}

fn ending(url: &str) -> String {
    url.split(['?', '#']).next().unwrap_or_default().rsplit('.').next().unwrap_or_default().to_ascii_lowercase()
}

/// What kind of file it is, by its type, else by the end of its link.
pub(crate) fn asset_kind(content_type: &str, url: &str) -> &'static str {
    let mime = content_type.to_ascii_lowercase();
    if let Some(kind) = ["image", "video", "audio"].into_iter().find(|kind| mime.strip_prefix(kind).is_some_and(|rest| rest.starts_with('/'))) {
        return kind;
    }
    if mime.contains("gltf") || mime.contains("model/") {
        return "model3d";
    }
    match ending(url).as_str() {
        "glb" | "gltf" | "fbx" | "obj" | "stl" | "ply" | "usdz" | "3mf" => "model3d",
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "avif" => "image",
        "mp4" | "mov" | "webm" | "mkv" => "video",
        "mp3" | "wav" | "ogg" | "flac" | "m4a" => "audio",
        "json" | "txt" => "text",
        _ if has_word(&mime, &["json"]) || mime.starts_with("text/") => "text",
        _ => "file",
    }
}

/// The files that came beside the result of a finished job. The provider lists
/// them in two places.
pub(crate) fn parse_status_assets(answer: &Value) -> Vec<Asset> {
    let output = status_output(answer);
    ["model3d_assets", "processing_assets"].iter().filter_map(|key| output[*key].as_array()).flatten().filter_map(|asset| {
        let label = ["label", "filename"].iter().find_map(|key| truthy(asset.get(*key))).map(js_string).unwrap_or_default();
        Some(Asset::new(label, js_str(&asset["url"])?, &value_text(&asset["contentType"])))
    }).collect()
}

/// Gives the files of a job their ports.
pub(crate) struct Roles<'a> {
    assets: &'a [Asset],
    taken: Vec<bool>,
    pub out: Map<String, Value>,
}

impl<'a> Roles<'a> {
    /// The port `assets` has the full list as JSON. The order of its keys is
    /// the shared one.
    pub fn new(assets: &'a [Asset]) -> Self {
        let list: Value = assets.iter().map(|asset| json!({ "label": asset.label, "url": asset.url, "kind": asset.kind })).collect();
        Roles { assets, taken: vec![false; assets.len()], out: if assets.is_empty() { Map::new() } else { object("assets", list.to_string()) } }
    }

    /// The first file that fits and has no port yet gets this one. False when
    /// there is none.
    pub fn claim(&mut self, port: &str, fits: impl Fn(&Asset) -> bool) -> bool {
        let Some(place) = (0..self.assets.len()).find(|&place| !self.taken[place] && fits(&self.assets[place])) else { return false };
        self.taken[place] = true;
        self.out.insert(port.to_owned(), self.assets[place].url.as_str().into());
        true
    }
}
