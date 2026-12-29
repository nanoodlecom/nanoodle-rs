//! render3d — local 3D rendering node (Edge Styles S2), Rust twin of
//! nanoodle-js `render3d.mjs`.
//!
//! ONE scene implementation (render3d-assets/scene.html, three.js) renders
//! a GLB with the node's fields: camera azimuth/elevation/distance, a
//! clip plane (slice-3D), explode over the GLB's scene-graph parts, part
//! isolation, animation stepping, turntable. Like the JS executor, this
//! drives a single Chromium scene ([`crate::chromium`]) for all frames.
//! Video mode assembles frames with ffmpeg, same as the other local steps.

use crate::chromium::{assets, with_chromium, Page, Session, Site};
use crate::inputs::Inputs;
use crate::local_media::ffmpeg::{ffmpeg_within, h264_args, read_output, Args, Bits, Encode};
use crate::local_media::TempDir;
use crate::media::{b64_decode, bytes_to_data_url, url_bytes_within};
use crate::mesh_file::open_mesh;
use crate::nodes::NodeOutcome;
use crate::unset::js_trim;
use crate::values::{has_prefix, is_true, js_string, number, object, truthy, value_text};
use crate::{ErrorCode, NanoodleError, Node, Result};
use serde_json::{json, Map, Value};

static SCENE: Site = Site {
    assets: assets!("render3d-assets":
        "scene.html", "three.module.js", "addons/loaders/GLTFLoader.js",
        "addons/environments/RoomEnvironment.js", "addons/utils/BufferGeometryUtils.js",
    ),
    page: "/scene.html",
    api: "__render3d",
    failure: "scene did not produce a frame",
};

fn err(msg: impl Into<String>) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::MediaFailed, msg)
}

fn bad_setting(msg: &str) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::InvalidSetting, msg)
}

const SIDES: std::ops::RangeInclusive<f64> = 16.0..=2048.0;
const MAX_FRAMES: f64 = 240.0;
const MAX_VIDEO_PIXELS: f64 = 200_000_000.0;

/// What a step asks for, read and checked without a browser, so that a run
/// can refuse a bad size or length before it pays for the model.
pub(crate) struct Plan {
    /// The fields of scene.html.
    scene: Map<String, Value>,
    size: (u32, u32),
    video: Option<Video>,
}

/// What changes from frame to frame.
struct Video {
    fps: u32,
    seconds: f64,
    frames: u32,
    /// Degrees the camera goes around. Zero is a still camera.
    turntable: f64,
    clip_sweep: bool,
}

pub(crate) fn makes_video(node: &Node) -> bool {
    node.field_str("mode").as_deref() == Some("video")
}

impl Plan {
    pub(crate) fn from_node(node: &Node) -> Result<Plan> {
        let field = |key: &str, unset: f64| node.fields.get(key).and_then(number).unwrap_or(unset);
        let text = |key: &str| node.fields.get(key).map(|value| js_trim(&js_string(value)).to_owned()).filter(|text| !text.is_empty());
        let side = |key: &str, unset: f64| (field(key, unset) + 0.5).floor().max(*SIDES.start());
        let (width, height) = (side("width", 800.0), side("height", 600.0));
        let mut scene = Map::new();
        for (key, unset) in [("azimuth", 35.0), ("elevation", 18.0), ("distance", 1.9), ("explode", 0.0), ("animTime", 0.0)] {
            scene.insert(key.into(), json!(field(key, unset)));
        }
        let background = truthy(node.fields.get("background")).map(|value| js_trim(&value_text(value)).to_owned());
        scene.insert("background".into(), json!(background.unwrap_or_else(|| "dark".into())));
        match text("clipAxis").as_deref() {
            None | Some("none") => {}
            Some(axis @ ("x" | "y" | "z")) => {
                scene.insert("clipAxis".into(), json!(axis));
                scene.insert("clipPos".into(), json!(field("clipPos", 0.0)));
            }
            _ => return Err(bad_setting("render3d clipAxis must be none, x, y or z")),
        }
        // A part or clip goes by number or by name.
        for key in ["isolate", "animClip"] {
            if let Some(name) = text(key) {
                scene.insert(key.into(), name.parse::<i64>().map_or_else(|_| json!(name), |index| json!(index)));
            }
        }
        if width.max(height) > *SIDES.end() {
            return Err(bad_setting("render3d dimensions must be 16–2048 pixels"));
        }
        let size = (width as u32, height as u32);
        scene.insert("width".into(), json!(size.0));
        scene.insert("height".into(), json!(size.1));
        if !makes_video(node) {
            return Ok(Plan { scene, size, video: None });
        }
        // A video has no transparency. Drawn on black, soft edges blend.
        // Dropped later, they would keep their full colour.
        if scene["background"] == "transparent" {
            scene.insert("background".into(), json!("#000000"));
        }
        let (fps, seconds) = ((field("fps", 24.0) + 0.5).floor(), field("duration", 2.0));
        let frames = (fps * seconds + 0.5).floor();
        if !(1.0..=60.0).contains(&fps) || !(0.1..=10.0).contains(&seconds) || frames > MAX_FRAMES
            || width * height * frames > MAX_VIDEO_PIXELS || width % 2.0 != 0.0 || height % 2.0 != 0.0 {
            return Err(bad_setting("render3d video needs even dimensions, 1–60 fps, 0.1–10 seconds, at most 240 frames and 200 million pixels"));
        }
        if fps * seconds < 1.0 {
            return Err(bad_setting("render3d video duration must be at least one frame at the selected fps"));
        }
        let video = Video {
            fps: fps as u32, seconds, frames: frames as u32,
            turntable: field("turntable", 360.0), clip_sweep: is_true(node.fields.get("clipSweep")),
        };
        Ok(Plan { scene, size, video: Some(video) })
    }

    /// The scene of one frame of a video.
    fn frame(&self, video: &Video, index: u32) -> Map<String, Value> {
        // A single-frame clip shows the start of each sweep.
        let part = if video.frames == 1 { 0.0 } else { f64::from(index) / f64::from(video.frames - 1) };
        let mut scene = self.scene.clone();
        if video.turntable != 0.0 {
            let start = scene["azimuth"].as_f64().unwrap_or_default();
            scene.insert("azimuth".into(), json!(start + video.turntable * part));
        }
        scene.insert("animTime".into(), json!(video.seconds * part));
        scene.insert("cycleTime".into(), json!(video.seconds * f64::from(index) / f64::from(video.frames)));
        if video.clip_sweep {
            scene.insert("clipPos".into(), json!(1.05 - 2.1 * part));
        }
        scene
    }
}

fn canvas_png(page: &mut Page, scene: Map<String, Value>, (width, height): (u32, u32)) -> Result<Vec<u8>> {
    let frame = page.evaluate(&format!(
        "(() => {{ window.__render3d.apply({}); return document.getElementById('c').toDataURL('image/png'); }})()", Value::Object(scene)
    ))?;
    let data = frame.as_str().ok_or_else(|| err("render3d: scene did not produce a frame"))?;
    let base64 = data.strip_prefix("data:image/png;base64,")
        .ok_or_else(|| err("render3d: scene did not produce a PNG frame"))?;
    let png = b64_decode(base64)?;
    if png.len() < 24 || !png.starts_with(b"\x89PNG\r\n\x1a\n") ||
        png[16..20] != width.to_be_bytes() || png[20..24] != height.to_be_bytes() {
        return Err(err("render3d: invalid rendered PNG or unexpected dimensions"));
    }
    Ok(png)
}

/// Chromium would fetch what the model links to, and only say that it
/// failed. Models the scene cannot read are left for it to report.
fn check_assets(model: &[u8]) -> Result<()> {
    let json = match model.strip_prefix(b"glTF") {
        Some(_) => model.get(12..16).and_then(|size| model.get(20..20 + u32::from_le_bytes(size.try_into().ok()?) as usize)).unwrap_or_default(),
        None => model,
    };
    let Ok(model) = serde_json::from_slice::<Value>(json) else { return Ok(()) };
    let mut assets = ["buffers", "images"].into_iter().filter_map(|list| model[list].as_array()).flatten();
    if assets.any(|asset| asset["uri"].as_str().is_some_and(|uri| !has_prefix(uri, "data:"))) {
        return Err(err("render3d needs a self-contained model without external assets"));
    }
    Ok(())
}

pub(crate) fn run_render3d(node: &Node, inputs: &Inputs) -> Result<NodeOutcome> {
    let plan = Plan::from_node(node)?;
    let (port, data_url) = with_chromium("render3d", |session| {
        let read = |url: &str| url_bytes_within(url, "render3d model", session.time_left());
        open_mesh(inputs.text("model").unwrap_or_default(), &["glb", "gltf"], read, |model| {
            check_assets(&model)?;
            render(&plan, session, model)
        })
    })?;
    Ok(NodeOutcome::Done(object(port, data_url)))
}

fn render(plan: &Plan, session: &Session, model: Vec<u8>) -> Result<(&'static str, String)> {
    let dir = TempDir::new()?;
    let mut page = session.open(&dir, &SCENE, vec![("/model.glb".into(), "model/gltf-binary", model)], None)?;
    let Some(video) = &plan.video else {
        let png = canvas_png(&mut page, plan.scene.clone(), plan.size)?;
        return Ok(("image", bytes_to_data_url(&png, Some("image/png"))));
    };
    for index in 0..video.frames {
        let png = canvas_png(&mut page, plan.frame(video, index), plan.size)?;
        std::fs::write(dir.path(&format!("frame-{index:03}.png")), png).map_err(|e| err(format!("render3d: {e}")))?;
    }
    drop(page);
    let encoder = h264_args(&Encode { crf: 20, preset: None, size: plan.size, fps: video.fps.into(), bits: Bits::Free })?;
    let out = dir.path("out.mp4");
    let args = Args::new("-framerate").arg(video.fps.to_string()).opts("-i").arg(dir.path("frame-%03d.png"))
        .args(encoder).opts("-pix_fmt yuv420p").arg(&out);
    ffmpeg_within(args, session.time_left())?;
    Ok(("video", bytes_to_data_url(&read_output(&out)?, Some("video/mp4"))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chromium;
    use crate::media::b64_encode;
    use std::net::TcpListener;
    use std::process::Command;

    fn plan(fields: Value) -> Result<Plan> {
        Plan::from_node(&Node { id: "r".into(), ty: "render3d".into(), name: None, fields: fields.as_object().unwrap().clone(), unknown: false })
    }

    #[test]
    fn blank_and_bad_numbers_mean_the_default() {
        let scene = plan(json!({"clipAxis": "y", "clipPos": "0.5", "isolate": " 2 ", "animClip": "Walk", "azimuth": "20deg", "width": ""})).unwrap().scene;
        for (key, want) in [
            ("azimuth", json!(35.0)), ("clipAxis", json!("y")), ("clipPos", json!(0.5)), ("isolate", json!(2)),
            ("animClip", json!("Walk")), ("width", json!(800)), ("background", json!("dark")),
        ] {
            assert_eq!(scene[key], want, "{key}");
        }
        let scene = plan(json!({"clipAxis": "none", "width": 3})).unwrap().scene;
        assert_eq!((scene.get("clipAxis"), scene.get("isolate"), &scene["width"]), (None, None, &json!(16)));
        for axis in [json!("w"), json!({}), json!(["a"])] {
            let error = plan(json!({"clipAxis": axis})).err().unwrap();
            assert_eq!((error.code, error.message.as_str()), (Some(ErrorCode::InvalidSetting), "render3d clipAxis must be none, x, y or z"));
        }

        // A list is none of the choices, also not the one that it holds.
        assert_eq!(plan(json!({"background": ["light"]})).unwrap().scene["background"], r#"["light"]"#);

        // A blank turntable goes around once, and 0 keeps the camera still.
        for (turntable, last) in [(json!(""), 395.0), (json!(0), 35.0), (json!("90"), 125.0)] {
            let plan = plan(json!({"mode": "video", "fps": " ", "turntable": turntable})).unwrap();
            let video = plan.video.as_ref().unwrap();
            assert_eq!((video.fps, video.frames), (24, 48));
            assert_eq!(plan.frame(video, 47)["azimuth"], json!(last));
        }
    }

    #[test]
    fn a_model_that_links_to_other_files_is_refused_before_a_browser_starts() {
        let linked = |uri: &str| json!({"buffers": [{"uri": uri}], "images": [{}]}).to_string().into_bytes();
        let packed = |json: Vec<u8>| [&b"glTF\x02\0\0\0\0\0\0\0"[..], &(json.len() as u32).to_le_bytes(), b"JSON", &json].concat();
        for uri in ["data:application/octet-stream;base64,AAAA", "DATA:,x"] {
            assert_eq!(check_assets(&linked(uri)), Ok(()));
            assert_eq!(check_assets(&packed(linked(uri))), Ok(()));
        }
        for model in [linked("http://127.0.0.1/model.bin"), linked("model.bin"), packed(linked("texture.png"))] {
            assert_eq!(check_assets(&model).unwrap_err().message, "render3d needs a self-contained model without external assets");
        }
        // The scene reports what it cannot read.
        for broken in [&b"glTF"[..], b"glTF\x02\0\0\0\0\0\0\0\xff\xff\xff\xffJSON", b"junk"] {
            assert_eq!(check_assets(broken), Ok(()));
        }
    }

    #[test]
    fn render_budgets_are_checked_before_loading_the_model() {
        let input = std::collections::HashMap::from([("model".into(), json!("file:///unused-model.glb"))]).into();
        for (value, expected) in [
            (json!({"width": 2049}), "dimensions"),
            (json!({"mode": "video", "fps": 60, "duration": 10}), "240 frames"),
            (json!({"mode": "video", "width": 319}), "even dimensions"),
            (json!({"mode": "video", "fps": 1, "duration": 0.1}), "at least one frame"),
        ] {
            let node = Node { id: "r".into(), ty: "render3d".into(), name: None, fields: value.as_object().unwrap().clone(), unknown: false };
            let result = run_render3d(&node, &input);
            match result {
                Err(error) if error.message.contains(expected) => {},
                Err(error) => panic!("expected {expected:?}, got {error}"),
                Ok(_) => panic!("expected {expected:?}, unexpectedly rendered a frame"),
            }
        }
    }

    #[test]
    fn chromium_refuses_a_frame_without_a_completed_canvas() {
        if chromium::missing().is_some() { return; }
        let node = Node { id: "r".into(), ty: "render3d".into(), name: None, fields: Map::new(), unknown: false };
        let bad = std::collections::HashMap::from([("model".into(), json!("data:model/gltf-binary;base64,YmFk"))]).into();
        match run_render3d(&node, &bad) {
            Err(error) if error.message.contains("did not produce a frame") => {}
            Err(error) => panic!("expected malformed model failure, got {error}"),
            Ok(_) => panic!("malformed model unexpectedly produced a frame"),
        }
        let asset = TcpListener::bind("127.0.0.1:0").unwrap();
        asset.set_nonblocking(true).unwrap();
        let glb = two_cube_glb();
        let len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let mut gltf: Value = serde_json::from_slice(&glb[20..20 + len]).unwrap();
        gltf["buffers"][0]["uri"] = json!(format!("http://{}/model.bin", asset.local_addr().unwrap()));
        let model = format!("data:model/gltf+json;base64,{}", b64_encode(gltf.to_string().as_bytes()));
        let external = std::collections::HashMap::from([("model".into(), json!(model))]).into();
        assert!(matches!(run_render3d(&node, &external), Err(e) if e.message.contains("self-contained")));
        assert!(matches!(asset.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
    }

    /// The two-cube GLB from the JS suite (red cube + blue cube, two
    /// scene-graph parts), assembled byte-wise.
    fn two_cube_glb() -> Vec<u8> {
        let faces: [([f32; 3], [[f32; 3]; 4]); 6] = [
            ([1.0, 0.0, 0.0], [[1.0, -1.0, 1.0], [1.0, -1.0, -1.0], [1.0, 1.0, -1.0], [1.0, 1.0, 1.0]]),
            ([-1.0, 0.0, 0.0], [[-1.0, -1.0, -1.0], [-1.0, -1.0, 1.0], [-1.0, 1.0, 1.0], [-1.0, 1.0, -1.0]]),
            ([0.0, 1.0, 0.0], [[-1.0, 1.0, 1.0], [1.0, 1.0, 1.0], [1.0, 1.0, -1.0], [-1.0, 1.0, -1.0]]),
            ([0.0, -1.0, 0.0], [[-1.0, -1.0, -1.0], [1.0, -1.0, -1.0], [1.0, -1.0, 1.0], [-1.0, -1.0, 1.0]]),
            ([0.0, 0.0, 1.0], [[-1.0, -1.0, 1.0], [1.0, -1.0, 1.0], [1.0, 1.0, 1.0], [-1.0, 1.0, 1.0]]),
            ([0.0, 0.0, -1.0], [[1.0, -1.0, -1.0], [-1.0, -1.0, -1.0], [-1.0, 1.0, -1.0], [1.0, 1.0, -1.0]]),
        ];
        let mut pos: Vec<f32> = Vec::new();
        let mut nor: Vec<f32> = Vec::new();
        let mut idx: Vec<u16> = Vec::new();
        for (fi, (n, corners)) in faces.iter().enumerate() {
            for c in corners {
                pos.extend([c[0] * 0.5, c[1] * 0.5, c[2] * 0.5]);
                nor.extend(*n);
            }
            let b = (fi * 4) as u16;
            idx.extend([b, b + 1, b + 2, b, b + 2, b + 3]);
        }
        let mut bin: Vec<u8> = Vec::new();
        for v in pos.iter().chain(nor.iter()) {
            bin.extend(v.to_le_bytes());
        }
        let pos_len = pos.len() * 4;
        let nor_len = nor.len() * 4;
        for v in &idx {
            bin.extend(v.to_le_bytes());
        }
        let gltf = json!({
            "asset": {"version": "2.0"},
            "scene": 0,
            "scenes": [{"nodes": [0, 1]}],
            "nodes": [
                {"mesh": 0, "translation": [-0.75, 0, 0], "name": "cube_red"},
                {"mesh": 1, "translation": [0.75, 0, 0], "name": "cube_blue"}
            ],
            "meshes": [
                {"name": "red", "primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1}, "indices": 2, "material": 0}]},
                {"name": "blue", "primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1}, "indices": 2, "material": 1}]}
            ],
            "materials": [
                {"name": "red", "pbrMetallicRoughness": {"baseColorFactor": [1, 0.1, 0.1, 1], "metallicFactor": 0, "roughnessFactor": 0.8}, "doubleSided": true},
                {"name": "blue", "pbrMetallicRoughness": {"baseColorFactor": [0.1, 0.2, 1, 1], "metallicFactor": 0, "roughnessFactor": 0.8}, "doubleSided": true}
            ],
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [
                {"buffer": 0, "byteOffset": 0, "byteLength": pos_len},
                {"buffer": 0, "byteOffset": pos_len, "byteLength": nor_len},
                {"buffer": 0, "byteOffset": pos_len + nor_len, "byteLength": idx.len() * 2}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 24, "type": "VEC3", "min": [-0.5, -0.5, -0.5], "max": [0.5, 0.5, 0.5]},
                {"bufferView": 1, "componentType": 5126, "count": 24, "type": "VEC3"},
                {"bufferView": 2, "componentType": 5123, "count": 36, "type": "SCALAR"}
            ]
        });
        let mut j = serde_json::to_vec(&gltf).unwrap();
        while j.len() % 4 != 0 {
            j.push(b' ');
        }
        while bin.len() % 4 != 0 {
            bin.push(0);
        }
        let mut out: Vec<u8> = Vec::new();
        out.extend(0x46546c67u32.to_le_bytes());
        out.extend(2u32.to_le_bytes());
        out.extend(((12 + 8 + j.len() + 8 + bin.len()) as u32).to_le_bytes());
        out.extend((j.len() as u32).to_le_bytes());
        out.extend(b"JSON");
        out.extend(&j);
        out.extend((bin.len() as u32).to_le_bytes());
        out.extend(b"BIN\0");
        out.extend(&bin);
        out
    }

    fn render(fields: Map<String, Value>, port: &str) -> Option<Vec<u8>> {
        if chromium::missing().is_some() {
            return None; // skip: no chromium discoverable
        }
        let glb_url = format!("data:model/gltf-binary;base64,{}", b64_encode(&two_cube_glb()));
        let inputs = std::collections::HashMap::from([("model".to_string(), json!(glb_url))]).into();
        let node = Node { id: "r".into(), ty: "render3d".into(), name: None, fields, unknown: false };
        match run_render3d(&node, &inputs).expect("render3d run") {
            NodeOutcome::Done(m) => {
                let url = m.get(port).and_then(|v| v.as_str()).expect("render output port");
                Some(b64_decode(url.split_once(',').unwrap().1).unwrap())
            }
            _ => panic!("unexpected gated outcome"),
        }
    }

    fn png_dims(png: &[u8]) -> (u32, u32) {
        assert_eq!(&png[0..8], b"\x89PNG\r\n\x1a\n");
        (u32::from_be_bytes(png[16..20].try_into().unwrap()), u32::from_be_bytes(png[20..24].try_into().unwrap()))
    }

    fn color_counts(png: &[u8]) -> (usize, usize) {
        let image = crate::local_media::decode_png(png).expect("decode Chromium canvas PNG");
        let (mut red, mut blue) = (0usize, 0usize);
        for px in image.rgba.chunks_exact(4) {
            let (r, g, b) = (px[0] as i32, px[1] as i32, px[2] as i32);
            if r > g + 40 && r > b + 40 {
                red += 1;
            }
            if b > r + 30 && b > g + 15 {
                blue += 1;
            }
        }
        (red, blue)
    }

    #[test]
    fn render3d_renders_parts_and_clip_cuts() {
        let mut fields = Map::new();
        fields.insert("width".into(), json!("320"));
        fields.insert("height".into(), json!("240"));
        fields.insert("azimuth".into(), json!("0"));
        fields.insert("elevation".into(), json!("0"));
        let Some(png) = render(fields.clone(), "image") else { return };
        assert_eq!(png_dims(&png), (320, 240));
        let (red, blue) = color_counts(&png);
        assert!(red > 500, "red cube visible: {red}");
        assert!(blue > 500, "blue cube visible: {blue}");

        let mut clip_fields = fields;
        clip_fields.insert("clipAxis".into(), json!("x"));
        clip_fields.insert("clipPos".into(), json!("0"));
        let clipped = render(clip_fields, "image").expect("chromium present");
        let (cr, cb) = color_counts(&clipped);
        assert!(cr + cb < (red + blue) * 3 / 4, "clip cuts: {} vs {}", cr + cb, red + blue);
    }

    fn has_video_encoder() -> bool {
        let Ok(encoders) = Command::new("ffmpeg").args(["-hide_banner", "-encoders"]).output() else {
            return false;
        };
        String::from_utf8_lossy(&encoders.stdout).split_whitespace().any(|s| s == "libx264")
    }

    #[test]
    fn render3d_video_quantizes_duration_to_whole_frames() {
        if !has_video_encoder() || Command::new("ffprobe").arg("-version").output().is_err() { return; }
        let dir = TempDir::new().unwrap();
        let output = dir.path("short.mp4");
        for (fps, requested, frames, duration) in [(1, 1.0, "1", 1.0), (4, 0.25, "1", 0.25), (4, 0.375, "2", 0.5)] {
            let fields = json!({"mode": "video", "width": 96, "height": 64,
                "fps": fps, "duration": requested, "turntable": 180, "clipSweep": true, "clipAxis": "x"});
            let Some(mp4) = render(fields.as_object().unwrap().clone(), "video") else { return };
            std::fs::write(&output, mp4).unwrap();
            let probe = Command::new("ffprobe").args(["-v", "error", "-select_streams", "v:0",
                "-count_frames", "-show_entries", "stream=nb_read_frames,duration", "-of", "json"])
                .arg(&output).output().unwrap();
            assert!(probe.status.success(), "{}", String::from_utf8_lossy(&probe.stderr));
            let info: Value = serde_json::from_slice(&probe.stdout).unwrap();
            let stream = &info["streams"][0];
            assert_eq!(stream["nb_read_frames"], frames, "{requested}s at {fps} fps");
            let measured: f64 = stream["duration"].as_str().unwrap().parse().unwrap();
            assert!((measured - duration).abs() < 1e-6, "{requested}s at {fps} fps: measured {measured}, expected {duration}");
        }
    }

    #[test]
    fn render3d_video_contains_successive_turntable_frames() {
        if !has_video_encoder() { return; }
        let fields = json!({"mode": "video", "width": 96, "height": 64,
            "fps": 12, "duration": 1, "turntable": 180});
        let Some(mp4) = render(fields.as_object().unwrap().clone(), "video") else { return };
        assert_eq!(&mp4[4..8], b"ftyp");
        let dir = TempDir::new().unwrap();
        let clip = dir.path("turntable.mp4");
        std::fs::write(&clip, mp4).unwrap();
        let result = Command::new("ffmpeg").args(["-loglevel", "error", "-i"])
            .arg(clip).args(["-f", "framehash", "-"]).output().unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        let output = String::from_utf8(result.stdout).unwrap();
        let hashes: Vec<_> = output.lines().filter(|line| !line.starts_with('#'))
            .filter_map(|line| line.rsplit_once(',').map(|(_, hash)| hash.trim())).collect();
        assert_eq!(hashes.len(), 12);
        assert_ne!(hashes.first(), hashes.last(), "turntable frames should change");
    }
}
