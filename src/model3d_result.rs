//! Reading a finished 3D job. It need not return a mesh: a print check
//! returns a report, and a relief can return its height map alone. All of it
//! was paid for, so only a job that returned nothing usable has failed.

use crate::job_status::{asset_kind, js_str, parse_status_assets, status_output, Asset, Roles};
use crate::result_files::ResultFiles;
use crate::step::empty_result;
use crate::values::{has_prefix, has_word, is_hosted, object, pretty_json, value_text};
use crate::{NanoodleError, Result};
use serde_json::{Map, Value};

/// What a 3D model returns, as its catalog row says.
#[derive(Default)]
pub(crate) struct Returns {
    /// "3d", "image", "json". None when the catalog does not say.
    kinds: Option<Vec<Value>>,
    /// The port of its only picture. Its description names what the pictures
    /// show.
    picture: Option<&'static str>,
}

impl Returns {
    pub fn of(row: Option<&Value>) -> Self {
        let Some((row, kinds)) = row.and_then(|row| Some((row, row["architecture"]["output_modalities"].as_array()?))) else { return Returns::default() };
        let mut returns = Returns { kinds: Some(kinds.clone()), picture: None };
        let description = value_text(&row["description"]);
        let mut named = [("depth", &["depth"][..]), ("normals", &["normals"]), ("mask", &["mask", "validity"])].into_iter()
            .filter(|(_, words)| has_word(&description, words)).map(|(port, _)| port);
        if returns.lists("image") == Some(true) {
            returns.picture = named.next().filter(|_| named.next().is_none());
        }
        returns
    }

    fn lists(&self, kind: &str) -> Option<bool> {
        Some(self.kinds.as_ref()?.iter().any(|listed| listed == kind))
    }
}

/// A finished job. `mesh` is empty without one.
pub(crate) struct Finished {
    mesh: String,
    assets: Vec<Asset>,
    report: String,
}

impl Finished {
    /// The last answer to a status check. None when it has nothing usable.
    pub fn read(answer: &Value, model: &str, returns: &Returns) -> Option<Self> {
        let reply = status_output(answer);
        let mut mesh = mesh_url(&reply, model);
        let mut assets = parse_status_assets(answer);
        if mesh.is_empty() && !assets.iter().any(|asset| is_link(&asset.url)) {
            // No list of files, so every link counts, under the name of its
            // field.
            assets = reply.as_object().into_iter().flatten().flat_map(|(field, value)| {
                items(value).iter().filter_map(|file| Some(Asset::new(field.replace('_', " "), link_of(file)?, &value_text(&file["contentType"]))))
            }).collect();
        }
        let kind = asset_kind("", &mesh);
        if !mesh.is_empty() && (returns.lists("3d") == Some(false) || matches!(kind, "image" | "text")) {
            assets.insert(0, Asset { label: "result".into(), url: std::mem::take(&mut mesh), kind });
        }
        let has_report = returns.lists("json").unwrap_or(mesh.is_empty() && assets.is_empty());
        let report = if has_report { report_in(&reply) } else { String::new() };
        let is_usable = !mesh.is_empty() || !report.is_empty() || assets.iter().any(|asset| is_link(&asset.url) && is_usable(asset));
        is_usable.then_some(Finished { mesh, assets, report })
    }

    /// The same with the kind of every file, which decides the output that it
    /// goes to. Links need not tell it: the provider's own have no ending, and
    /// a reply may name no type. Those files are opened.
    pub fn with_kinds(mut self, files: &ResultFiles, returns: &Returns) -> Result<Self> {
        // The link of a mesh is handed on as it stands, so the file behind it
        // is only looked at when it came from the provider itself.
        if !self.mesh.is_empty() && asset_kind("", &self.mesh) == "file" && files.kind_unopened(&self.mesh)? == "image" {
            let url = std::mem::take(&mut self.mesh);
            if !self.assets.iter().any(|asset| asset.url == url) {
                self.assets.insert(0, Asset { label: "result".into(), url, kind: "image" });
            }
        }
        for asset in self.assets.iter_mut().filter(|asset| asset.kind == "file") {
            let told = if asset.url == self.mesh { "model3d" } else { files.kind_of(&asset.url, returns.lists("json") != Some(false))? };
            asset.kind = if matches!(told, "" | "file") { kind_by_label(&asset.label) } else { told };
        }
        // Nothing tells what the rest is. The job was for a 3D file, so
        // without one that is what it is given out as.
        if self.mesh.is_empty() && self.assets.iter().all(|asset| asset.kind != "model3d") {
            if let Some(asset) = self.assets.iter_mut().find(|asset| asset.kind == "file") {
                asset.kind = "model3d";
            }
        }
        if self.mesh.is_empty() && self.report.is_empty() && !self.assets.iter().any(is_usable) {
            return Err(nothing_usable());
        }
        Ok(self)
    }
}

pub(crate) fn nothing_usable() -> NanoodleError {
    empty_result("completed but no model url, other file or report")
}

fn is_usable(asset: &Asset) -> bool {
    !matches!(asset.kind, "video" | "audio")
}

/// The items of a list, or the value by itself.
fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(std::slice::from_ref(value), Vec::as_slice)
}

fn is_link(url: &str) -> bool {
    is_hosted(url) || has_prefix(url, "/api/") || has_prefix(url, "/v1/")
}

/// The link that a value is, or has as its `url`.
fn link_of(file: &Value) -> Option<String> {
    file.as_str().or_else(|| file["url"].as_str()).filter(|url| is_link(url)).map(str::to_owned)
}

/// The report in the reply: a single field by itself, several as an object,
/// each as JSON unless it is text. Fields that describe or name its files are
/// no part of it.
fn report_in(reply: &Value) -> String {
    let about_files = ["kind", "format", "model", "model_url", "model_mesh", "video", "videoUrls", "model3d_assets", "processing_assets"];
    let said: Map<String, Value> = reply.as_object().into_iter().flatten()
        .filter(|(key, value)| !value.is_null() && **value != "" && !about_files.contains(&key.as_str()) && !items(value).iter().any(|item| link_of(item).is_some()))
        .map(|(key, value)| (key.clone(), value.clone())).collect();
    match said.len() {
        0 => String::new(),
        1 => said.into_iter().next().map(|(_, value)| if let Value::String(text) = value { text } else { pretty_json(&value) }).unwrap_or_default(),
        _ => pretty_json(&said.into()),
    }
}

/// The mesh in the reply of a job. It has one only when its kind is "3d" or
/// its format "glb": the link of a video is not a model. Idol's `model_url` is
/// only a preview of the points. Its splat is in `model_mesh`.
fn mesh_url(reply: &Value, model: &str) -> String {
    let is = |key: &str, word: &str| value_text(&reply[key]).eq_ignore_ascii_case(word);
    if !is("kind", "3d") && !is("format", "glb") {
        return String::new();
    }
    if model == "speridlabs/idol" {
        return js_str(&reply["model_mesh"]["url"]).unwrap_or_default();
    }
    let first = &reply["videoUrls"][0];
    [&reply["model_url"], &reply["model"]["url"], &reply["video"]["url"], first, &first["url"]].into_iter().find_map(js_str).unwrap_or_default()
}

/// What the label of a file says about its kind, for a file that does not
/// tell. The first line that fits decides.
fn kind_by_label(label: &str) -> &'static str {
    let label = label.replace('_', " ");
    let words: [(&'static str, &[&str]); 6] = [
        ("image", &["png", "jpg", "jpeg", "webp"]),
        ("model3d", &["glb", "gltf", "fbx", "obj", "stl", "ply", "usdz", "3mf"]),
        ("text", &["json", "txt"]),
        ("image", &["depth", "normal", "normals", "mask", "map", "image", "picture", "preview", "thumbnail"]),
        ("model3d", &["mesh", "model", "point", "points", "splat"]),
        ("text", &["report"]),
    ];
    words.iter().find(|(_, words)| has_word(&label, words)).map_or("file", |(kind, _)| kind)
}

/// The outputs of the step. `assets` always has the full list, so nothing is
/// ever dropped. The files with a role get a port of their own, the first that
/// fits, and the mesh never appears again as a further one. Without a mesh the
/// first other 3D file is `model`. A file with a report is `text`, as
/// `{ "url": … }`.
pub(crate) fn outputs(finished: Finished, returns: &Returns) -> Map<String, Value> {
    let Finished { mesh, assets, report } = finished;
    let mut out = if mesh.is_empty() { Map::new() } else { object("model", mesh.as_str()) };
    let mut roles = Roles::new(&assets);
    roles.claim("depth", |asset| asset.kind == "image" && asset.is_called("depth"));
    roles.claim("normals", |asset| asset.kind == "image" && asset.is_called("normal"));
    roles.claim("mask", |asset| asset.kind == "image" && asset.is_called("mask"));
    if let Some(picture) = returns.picture.filter(|picture| !roles.out.contains_key(*picture)) {
        roles.claim(picture, |asset| asset.kind == "image" && !asset.is_called("thumb") && !asset.is_called("preview"));
    }
    roles.claim("points", |asset| asset.kind == "model3d" && (asset.is_called("point") || asset.ending() == "ply"));
    let mut number = if mesh.is_empty() { 1 } else { 2 };
    while roles.claim(&if number > 1 { format!("model{number}") } else { "model".into() }, |asset| asset.kind == "model3d" && asset.url != mesh) {
        number += 1;
    }
    if !report.is_empty() {
        roles.out.insert("text".into(), report.into());
    } else if mesh.is_empty() || returns.lists("json") == Some(true) {
        if let Some(file) = assets.iter().find(|asset| asset.kind == "text") {
            roles.out.insert("text".into(), object("url", file.url.as_str()).into());
        }
    }
    out.extend(roles.out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{Provider, Reply};
    use crate::step::Step;
    use crate::{Ctx, ErrorCode};
    use serde_json::json;

    fn read(output: Value, model: &str, returns: &Returns) -> Option<Map<String, Value>> {
        Some(outputs(Finished::read(&json!({ "data": { "status": "COMPLETED", "output": output } }), model, returns)?, returns))
    }

    // A shortened copy of a real answer of NanoGPT.
    #[test]
    fn the_files_with_a_role_get_a_port_and_the_mesh_is_there_once() {
        let file = |name: &str| format!("https://v3b.fal.media/files/b/0ab36d09/{name}");
        let out = read(json!({
            "kind": "3d", "format": "glb", "model_url": file("GLB_mesh.glb"),
            "model3d_assets": [
                { "label": "Textured GLB", "filename": "mesh.glb", "url": file("GLB_mesh.glb"), "contentType": "model/gltf-binary" },
                { "label": "Colored point cloud PLY", "filename": "pointcloud.ply", "url": file("PC_pointcloud.ply"), "contentType": "application/octet-stream" },
                { "label": "Colorized depth map PNG", "filename": "depth.png", "url": file("DEPTH.png"), "contentType": "image/png" },
                { "label": "Surface normals PNG", "filename": "normals.png", "url": file("NORMALS.png"), "contentType": "image/png" },
                { "label": "Validity mask PNG", "filename": "mask.png", "url": file("MASK.png"), "contentType": "image/png" },
            ],
        }), "moge3", &Returns::default()).unwrap();
        let ports = [("model", "GLB_mesh.glb"), ("depth", "DEPTH.png"), ("normals", "NORMALS.png"), ("mask", "MASK.png"), ("points", "PC_pointcloud.ply")];
        for (port, name) in ports {
            assert_eq!(out[port], file(name));
        }
        assert_eq!(out.len(), ports.len() + 1);
        // The order of the keys is the same in every executor.
        let assets = out["assets"].as_str().unwrap();
        assert!(assets.starts_with(r#"[{"label":"Textured GLB","url":"https:"#), "{assets}");
        let kinds: Vec<Value> = serde_json::from_str::<Vec<Value>>(assets).unwrap().iter().map(|asset| asset["kind"].clone()).collect();
        assert_eq!(kinds, ["model3d", "model3d", "image", "image", "image"]);
    }

    #[test]
    fn further_meshes_are_numbered_and_a_preview_is_no_point_cloud() {
        let assets = json!([
            { "url": "https://cdn.example/main.glb" }, { "url": "https://cdn.example/preview.png", "label": "point cloud preview" },
            { "url": "https://cdn.example/second.gltf" }, { "url": "https://cdn.example/third.glb" },
        ]);
        let out = read(json!({ "kind": "3d", "model_url": "https://cdn.example/main.glb", "model3d_assets": assets }), "m", &Returns::default()).unwrap();
        assert_eq!((&out["model2"], &out["model3"]), (&json!("https://cdn.example/second.gltf"), &json!("https://cdn.example/third.glb")));
        assert!(!out.contains_key("points") && !out.contains_key("model4"));
        // Without a mesh they are counted from the first.
        let out = read(json!({ "model3d_assets": assets }), "m", &Returns::default()).unwrap();
        assert_eq!((&out["model"], &out["model3"]), (&json!("https://cdn.example/main.glb"), &json!("https://cdn.example/third.glb")));
    }

    #[test]
    fn idol_returns_its_splat_or_else_the_preview_that_was_paid_for() {
        let idol = "speridlabs/idol";
        let (preview, splat) = ("https://cdn.example/preview.glb", "https://cdn.example/output.ply");
        let output = json!({ "kind": "3d", "format": "glb", "model_url": preview, "model_mesh": { "url": splat } });
        assert_eq!(read(output.clone(), idol, &Returns::default()).unwrap()["model"], splat);
        assert_eq!(read(output, "another", &Returns::default()).unwrap()["model"], preview);
        assert_eq!(read(json!({ "kind": "3d", "model_url": preview }), idol, &Returns::default()).unwrap()["model"], preview);
        let row = json!({ "architecture": { "output_modalities": ["3d"] } });
        assert!(read(json!({ "kind": "3d", "format": "glb" }), idol, &Returns::of(Some(&row))).is_none());
    }

    #[test]
    fn a_link_of_the_provider_that_leads_to_a_picture_is_no_mesh() {
        for (leads_to, mesh) in [("https://files.example.test/height.jpg", false), ("https://files.example.test/1", true)] {
            let provider = Provider::start(move |_| Reply::redirect(302, leads_to));
            let ctx = Ctx::new(&provider.url, "test-key");
            let step = Step::detached(&ctx);
            let link = "/api/generate-video/content?id=1";
            let job = Finished { mesh: link.into(), assets: Vec::new(), report: String::new() }.with_kinds(&ResultFiles::new(&step), &Returns::default()).unwrap();
            let kinds: Vec<_> = job.assets.iter().map(|asset| (asset.kind, asset.url.as_str())).collect();
            assert_eq!((!job.mesh.is_empty(), kinds), (mesh, if mesh { vec![] } else { vec![("image", link)] }), "{leads_to}");
        }
    }

    #[test]
    fn a_finished_job_of_which_only_sound_is_left_has_no_usable_result() {
        let ctx = Ctx::new("https://nano-gpt.com", "test-key");
        let step = Step::detached(&ctx);
        let job = |url: &str| Finished { mesh: String::new(), assets: vec![Asset::new("Result".into(), url.into(), "")], report: String::new() };
        let kinds = |url: &str| job(url).with_kinds(&ResultFiles::new(&step), &Returns::default());
        assert_eq!(kinds("data:audio/mpeg;base64,SUQz").err().unwrap().code, Some(ErrorCode::EmptyResult));
        // Nothing tells what this is, and the job was for a 3D file.
        assert_eq!(kinds("data:;base64,AAE=").ok().unwrap().assets[0].kind, "model3d");
    }
}
