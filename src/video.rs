//! Video family: tvideo, ivideo, vedit, lipsync and model3d. Each submits a
//! job to POST /api/generate-video and polls GET /api/video/status.

use crate::inputs::Inputs;
use crate::local_media::{self, MEDIA_INLINE_MAX};
use crate::nodes::{model_of, prompt_of, NodeOutcome};
use crate::step::{job_id, Step};
use crate::unset::is_unset;
use crate::values::{is_hosted, json_number, number, value_text};
use crate::{cat_item, Ctx, ErrorCode, Event, NanoodleError, Node, PollStep, Result};
use serde_json::{json, Map, Value};

fn model_opts(node: &Node) -> Map<String, Value> {
    match node.fields.get("modelOpts") {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    }
}

/// JS videoDims, catalog included: with a catalog, the model's declared
/// param names win (aspect → aspect_ratio | orientation | resolution_ratio,
/// duration → duration | seconds) and blank fields backfill from the catalog
/// default. Resolution forwards only when the model declares it. Without a
/// catalog (or a catalog miss) the param table is empty: resolution is
/// omitted, aspect takes the most-common spelling, and tvideo/ivideo
/// soft-send aspect+duration while vedit/lipsync forward only declared dims.
pub(crate) fn video_dims(ctx: &Ctx, node: &Node) -> Map<String, Value> {
    let mut out = Map::new();
    let empty = Map::new();
    let p = ctx
        .catalog
        .as_ref()
        .and_then(|c| cat_item(c, "video", &node.field_str("model").unwrap_or_default()))
        .and_then(|m| m.pointer("/supported_parameters/parameters"))
        .and_then(|v| v.as_object())
        .unwrap_or(&empty);
    let (a_param, a_wire) = if p.contains_key("aspect_ratio") {
        (p.get("aspect_ratio"), "aspect_ratio")
    } else if p.contains_key("orientation") {
        (p.get("orientation"), "orientation")
    } else if p.contains_key("resolution_ratio") {
        (p.get("resolution_ratio"), "resolution_ratio")
    } else {
        (None, "aspect_ratio")
    };
    let (d_param, d_wire) = if p.contains_key("duration") {
        (p.get("duration"), "duration")
    } else if p.contains_key("seconds") {
        (p.get("seconds"), "seconds")
    } else {
        (None, "duration")
    };
    let soft = node.ty != "vedit" && node.ty != "lipsync";
    // An empty, false or zero dim (is_unset: 0, "0", " ", a list, …) is no
    // setting: it backfills the catalog default like a blank one, and never
    // goes out. Only a default that is itself set fills it.
    let set = |v: Option<&Value>| v.filter(|v| !is_unset(Some(v))).cloned();
    let default_of = |param: Option<&Value>| set(param.and_then(|x| x.get("default")));
    let asp = set(node.fields.get("aspect")).or_else(|| default_of(a_param));
    let dur = set(node.fields.get("duration")).or_else(|| default_of(d_param));
    if p.contains_key("resolution") {
        if let Some(r) = set(node.fields.get("resolution")) {
            out.insert("resolution".into(), r);
        }
    }
    if a_param.is_some() || soft {
        if let Some(a) = asp {
            out.insert(a_wire.into(), a);
        }
    }
    if d_param.is_some() || soft {
        if let Some(d) = dur {
            out.insert(d_wire.into(), d);
        }
    }
    out
}

/// JS refMaxFor(model, pricing=None): family caps, default 4.
fn ref_max_for(model: &str) -> usize {
    let id = model.to_ascii_lowercase();
    if id.contains("seedance") {
        return 9;
    }
    if id.contains("minimax-h3") {
        return 9;
    }
    if id.contains("gemini-omni-flash/v1.2") {
        return 6;
    }
    if id.contains("luma") || id.contains("ray") {
        return 4;
    }
    4
}

// ---- LoRA (JS loraParams chain, video kind) ----

fn lora_family(model: &str) -> Option<&'static str> {
    let m = model.to_ascii_lowercase();
    if m.contains("spicy") {
        return None;
    }
    if m.contains("p-h3-image") {
        return Some("ph3");
    }
    if m.contains("p-image") {
        return Some("pimage");
    }
    if m.contains("klein") {
        return Some("flux2klein");
    }
    if m.contains("flux-2") {
        return Some("flux2dev");
    }
    if m.contains("z-image") {
        return Some("zimage");
    }
    if m.contains("ltx") {
        return Some("ltx");
    }
    if m.contains("minimax-h3") {
        return Some("h3");
    }
    if m.contains("anima") && m.contains("lora") {
        return Some("anima");
    }
    if m.contains("qwen-image-2.1") && m.contains("lora") {
        return Some("qwen21");
    }
    if m.contains("lora") {
        return Some(if m.contains("krea") { "krea" } else { "flux" });
    }
    None
}

fn lora_cap(family: &str) -> usize {
    match family {
        "flux2dev" => 4,
        "flux2klein" | "zimage" | "ltx" | "krea" | "h3" | "anima" | "qwen21" | "ph3" => 3,
        _ => 1,
    }
}

/// JS normalizeLoraUrl: CivitAI refused, HF blob→resolve + .safetensors check,
/// bare repo ids refused, https required.
fn normalize_lora_url(raw: &str) -> Result<String> {
    let mut u = raw.trim().to_string();
    if u.is_empty() {
        return Ok(u);
    }
    let low = u.to_ascii_lowercase();
    if low.contains("civitai.com") || low.contains("civitai.red") || low.contains("civit.ai") {
        return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, "CivitAI links can't be fetched directly — download the .safetensors and re-host it (e.g. on HuggingFace), then paste that URL."));
    }
    if low.contains("huggingface.co/") {
        u = u.replace("/blob/", "/resolve/");
        let ok = match u.find("/resolve/") {
            Some(i) => {
                let rest = &u[i + "/resolve/".len()..];
                match rest.find(".safetensors") {
                    Some(j) => {
                        let after = &rest[j + ".safetensors".len()..];
                        after.is_empty() || after.starts_with('?')
                    }
                    None => false,
                }
            }
            None => false,
        };
        if !ok {
            return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, "Link the .safetensors file on HuggingFace: open it and use Copy download link (…/resolve/main/your-lora.safetensors)."));
        }
        return Ok(u);
    }
    let bare_repo = {
        let parts: Vec<&str> = u.split('/').collect();
        parts.len() == 2
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.chars().all(|c| c.is_alphanumeric() || c == '.' || c == '_' || c == '-'))
    };
    if bare_repo {
        return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, "That looks like a HuggingFace repo id — open the .safetensors file and copy its download link (…/resolve/main/your-lora.safetensors)."));
    }
    if !(low.starts_with("https://") || low.starts_with("http://")) {
        return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, "LoRA must be a direct https URL to a .safetensors file (HuggingFace or any host)."));
    }
    Ok(u)
}

/// JS loraParams(n) for a video node: {} unless the model takes LoRAs and at
/// least one row carries a URL.
pub(crate) fn lora_params(node: &Node, model: &str) -> Result<Map<String, Value>> {
    let mut out = Map::new();
    let family = match lora_family(model) {
        Some(f) if !model.is_empty() => f,
        _ => return Ok(out),
    };
    // nodeLoras: fields.loras rows, else the legacy single-slot fields.
    let mut rows: Vec<(String, f64)> = Vec::new();
    if let Some(Value::Array(arr)) = node.fields.get("loras") {
        for r in arr {
            if let Value::Object(o) = r {
                let url = o
                    .get("url")
                    .map(value_text)
                    .unwrap_or_default();
                if url.trim().is_empty() {
                    continue;
                }
                let scale = match o.get("strength") {
                    None | Some(Value::Null) => 1.0,
                    Some(Value::String(s)) if s.is_empty() => 1.0,
                    Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
                    Some(Value::String(s)) => s.trim().parse::<f64>().unwrap_or(f64::NAN),
                    _ => f64::NAN,
                };
                rows.push((url, scale));
            }
        }
    } else {
        let url = node.field_str("loraUrl").unwrap_or_default();
        let strength = node.field_str("loraStrength").unwrap_or_default();
        if !url.trim().is_empty() || !strength.is_empty() {
            if !url.trim().is_empty() {
                let scale = if strength.is_empty() {
                    1.0
                } else {
                    strength.trim().parse::<f64>().unwrap_or(f64::NAN)
                };
                rows.push((url, scale));
            }
        }
    }
    if rows.is_empty() {
        return Ok(out);
    }
    let sc = |v: f64| if v.is_nan() { 1.0 } else { v };
    let items: Vec<(String, f64)> = rows
        .into_iter()
        .take(lora_cap(family))
        .map(|(u, s)| Ok((normalize_lora_url(&u)?, sc(s))))
        .collect::<Result<Vec<_>>>()?;
    match family {
        "pimage" => {
            out.insert("lora_weights".into(), json!(items[0].0));
            out.insert("lora_scale".into(), json_number(items[0].1));
        }
        "flux2dev" | "flux2klein" | "zimage" | "ltx" | "krea" | "h3" | "anima" | "qwen21"
        | "ph3" => {
            for (i, (u, s)) in items.iter().enumerate() {
                out.insert(format!("lora_url_{}", i + 1), json!(u));
                out.insert(format!("lora_scale_{}", i + 1), json_number(*s));
            }
        }
        _ => {
            if items.len() == 1 {
                out.insert("lora_url".into(), json!(items[0].0));
                out.insert("lora_strength".into(), json_number(items[0].1));
            } else {
                let arr: Vec<Value> = items
                    .iter()
                    .map(|(u, s)| json!({ "path": u, "scale": json_number(*s) }))
                    .collect();
                out.insert("loras".into(), Value::Array(arr));
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- submit + poll

/// The parts of a video request that differ between steps.
#[derive(Default)]
struct VideoJob<'a> {
    model: String,
    prompt: String,
    dims: Map<String, Value>,
    lora: Map<String, Value>,
    extra: Map<String, Value>,
    image: Option<&'a str>,
    /// The end frame.
    last_image: Option<&'a str>,
    /// The source clip or sound: `videoUrl`, `videoDataUrl` and so on.
    source: Option<(&'static str, &'a str)>,
    refs: Vec<&'a str>,
    keyframes: Option<Value>,
    is3d: bool,
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// First non-empty string at a JSON pointer-ish path (JS `a || b` chains skip
/// empty strings and nulls alike).
fn js_str(v: Option<&Value>) -> Option<String> {
    match v {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

/// (s.data && s.data.output) || s.output || {} — nulls fall through, as in JS.
fn status_output(s: &Value) -> Value {
    if let Some(d) = s.get("data") {
        if let Some(o) = d.get("output") {
            if !o.is_null() {
                return o.clone();
            }
        }
    }
    s.get("output").cloned().unwrap_or_else(|| json!({}))
}

/// JS model3dStatusUrl(s, model): a completed 3D job must yield a real model
/// URL (kind "3d" or format "glb"); a bare video URL is not a model.
fn model3d_status_url(s: &Value, model: &str) -> String {
    let out = status_output(s);
    let kind = out
        .get("kind")
        .map(value_text)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let format = out
        .get("format")
        .map(value_text)
        .unwrap_or_default()
        .to_ascii_lowercase();
    if kind != "3d" && format != "glb" {
        return String::new();
    }
    if model == "speridlabs/idol" {
        return js_str(out.get("model_mesh").and_then(|m| m.get("url"))).unwrap_or_default();
    }
    let from_list = match out.get("videoUrls") {
        Some(Value::Array(list)) => match list.first() {
            Some(Value::String(u)) => {
                if u.is_empty() {
                    None
                } else {
                    Some(u.clone())
                }
            }
            Some(Value::Object(o)) => js_str(o.get("url")),
            _ => None,
        },
        _ => None,
    };
    js_str(out.get("model_url"))
        .or_else(|| js_str(out.get("model").and_then(|m| m.get("url"))))
        .or_else(|| js_str(out.get("video").and_then(|m| m.get("url"))))
        .or(from_list)
        .unwrap_or_default()
}

/// S1: one labeled companion asset from a completed job's payload.
struct StatusAsset {
    label: String,
    url: String,
    kind: String,
}

fn asset_kind(content_type: &str, url: &str) -> String {
    let ct = content_type.to_ascii_lowercase();
    if ct.starts_with("image/") {
        return "image".into();
    }
    if ct.starts_with("video/") || ct == "video/quicktime" {
        return "video".into();
    }
    if ct.starts_with("audio/") {
        return "audio".into();
    }
    if ct.contains("gltf") || ct.contains("model/") {
        return "model3d".into();
    }
    let path = url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    let ext = path.rsplit('.').next().unwrap_or("");
    match ext {
        "glb" | "gltf" | "fbx" | "obj" | "stl" | "ply" | "usdz" | "3mf" => "model3d".into(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "avif" => "image".into(),
        "mp4" | "mov" | "webm" | "mkv" => "video".into(),
        "mp3" | "wav" | "ogg" | "flac" | "m4a" => "audio".into(),
        _ => "file".into(),
    }
}

/// JS parseStatusAssets: normalize output.model3d_assets[] +
/// output.processing_assets[] to [{label, url, kind}].
fn parse_status_assets(s: &Value) -> Vec<StatusAsset> {
    let out = status_output(s);
    let mut assets = Vec::new();
    for key in ["model3d_assets", "processing_assets"] {
        if let Some(Value::Array(list)) = out.get(key) {
            for a in list {
                let url = match js_str(a.get("url")) {
                    Some(u) => u,
                    None => continue,
                };
                let label = js_str(a.get("label"))
                    .or_else(|| js_str(a.get("filename")))
                    .unwrap_or_default();
                let ct = a.get("contentType").map(value_text).unwrap_or_default();
                let kind = asset_kind(&ct, &url);
                assets.push(StatusAsset { label, url, kind });
            }
        }
    }
    assets
}

/// The assets JSON in the JS/Py shape — fixed key order (label, url, kind),
/// no spaces — built by hand because serde_json::Map sorts its keys.
fn assets_json(assets: &[StatusAsset]) -> String {
    let parts: Vec<String> = assets
        .iter()
        .map(|a| {
            format!(
                "{{\"label\":{},\"url\":{},\"kind\":{}}}",
                serde_json::to_string(&a.label).unwrap_or_default(),
                serde_json::to_string(&a.url).unwrap_or_default(),
                serde_json::to_string(&a.kind).unwrap_or_default()
            )
        })
        .collect();
    format!("[{}]", parts.join(","))
}

/// JS assetOutputs: role ports for companion assets. The `assets` port
/// always carries the full list as JSON; canonical roles surface as URLs.
/// First match wins per role; the primary never reappears as model2..N.
fn asset_outputs(assets: &[StatusAsset], primary_url: &str, is3d: bool) -> Map<String, Value> {
    let mut out = Map::new();
    if assets.is_empty() {
        return out;
    }
    out.insert("assets".into(), json!(assets_json(assets)));
    let mut taken: Vec<bool> = vec![false; assets.len()];
    let mut claim = |role: &str, out: &mut Map<String, Value>, test: &dyn Fn(&StatusAsset) -> bool| {
        for (i, a) in assets.iter().enumerate() {
            if !taken[i] && test(a) {
                taken[i] = true;
                out.insert(role.into(), json!(a.url));
                return;
            }
        }
    };
    if is3d {
        claim("depth", &mut out, &|a: &StatusAsset| a.kind == "image" && a.label.to_ascii_lowercase().contains("depth"));
        claim("normals", &mut out, &|a: &StatusAsset| a.kind == "image" && a.label.to_ascii_lowercase().contains("normal"));
        claim("mask", &mut out, &|a: &StatusAsset| a.kind == "image" && a.label.to_ascii_lowercase().contains("mask"));
        claim("points", &mut out, &|a: &StatusAsset| {
            a.kind == "model3d" && (a.label.to_ascii_lowercase().contains("point")
                || a.url.to_ascii_lowercase().split(['?', '#']).next().unwrap_or("").ends_with(".ply"))
        });
        let mut n = 2;
        for (i, a) in assets.iter().enumerate() {
            if a.kind != "model3d" || taken[i] || a.url == primary_url {
                continue;
            }
            taken[i] = true;
            out.insert(format!("model{}", n), json!(a.url));
            n += 1;
        }
    } else {
        claim("matte", &mut out, &|a: &StatusAsset| a.kind == "video" && a.label.to_ascii_lowercase().contains("matte"));
        claim("cutout", &mut out, &|a: &StatusAsset| {
            a.kind == "video" && a.url != primary_url
                && (a.label.to_ascii_lowercase().contains("cutout") || a.label.to_ascii_lowercase().contains("alpha"))
        });
    }
    out
}

/// JS completed-video URL: (out.video && out.video.url) || out.url ||
/// (Array.isArray(out.video) ? out.video[0].url : null).
fn video_status_url(out: &Value) -> Option<String> {
    if let Some(v) = out.get("video") {
        if let Value::Object(o) = v {
            if let Some(u) = js_str(o.get("url")) {
                return Some(u);
            }
        }
    }
    if let Some(u) = js_str(out.get("url")) {
        return Some(u);
    }
    if let Some(Value::Array(list)) = out.get("video") {
        if let Some(Value::Object(o)) = list.first() {
            return js_str(o.get("url"));
        }
    }
    None
}

/// Submit a job and wait for it. Returns its URL and the companion assets.
fn gen_video(step: &Step, job: VideoJob) -> Result<(String, Map<String, Value>)> {
    let mut body = Map::from_iter([("model".to_owned(), json!(job.model))]);
    // 3D omits an empty prompt; video always sends it, blank included.
    if !(job.is3d && job.prompt.is_empty()) {
        body.insert("prompt".into(), json!(job.prompt));
    }
    for (key, url) in [("imageDataUrl", job.image), ("last_image", job.last_image)].into_iter()
        .filter_map(|(key, url)| Some((key, url?))).chain(job.source)
    {
        body.insert(key.into(), json!(url));
    }
    body.extend(job.lora);
    body.extend(job.extra);
    // The step's own size and length win over stale copies in modelOpts.
    body.extend(job.dims);
    if !job.refs.is_empty() {
        // Without a catalog: the most common spelling, and the family's cap.
        body.insert("reference_images".into(), json!(&job.refs[..job.refs.len().min(ref_max_for(&job.model))]));
    }
    if let Some(keyframes) = job.keyframes {
        body.insert("keyframes".into(), keyframes);
    }
    let submitted = step.post_json("/api/generate-video", &Value::Object(body))?;
    let id = job_id(&submitted).ok_or_else(|| NanoodleError::new("no runId returned"))?;

    let (label, cap) = if job.is3d { ("3D", Some(step.polling.model3d_timeout)) } else { ("video", step.polling.video_timeout) };
    let path = format!("/api/video/status?requestId={}", url_encode(&id));
    let status_of = |answer: &Value| {
        let status = |place: &str| answer.pointer(place).map(value_text).filter(|status| !status.is_empty());
        status("/data/status").or_else(|| status("/status")).unwrap_or_default().to_uppercase()
    };
    step.poll_job(label, &id, &path, (step.polling.video_interval, cap), status_of, |status, answer| match status {
        "COMPLETED" | "SUCCEEDED" => {
            let url = if job.is3d {
                Some(model3d_status_url(&answer, &job.model)).filter(|url| !url.is_empty())
            } else {
                video_status_url(&status_output(&answer))
            };
            match url {
                Some(url) => {
                    let assets = asset_outputs(&parse_status_assets(&answer), &url, job.is3d);
                    PollStep::Done((url, assets))
                }
                None => PollStep::Failed(format!("completed but no {} url", if job.is3d { "model" } else { "video" })),
            }
        }
        "FAILED" | "ERROR" | "CANCELED" | "CANCELLED" | "CONTENT_POLICY_VIOLATION" => {
            let why = ["/data/error", "/error"].iter().filter_map(|place| answer.pointer(place)).map(value_text).find(|why| !why.is_empty());
            PollStep::Failed(format!("{label} failed: {}", why.as_deref().unwrap_or(status)))
        }
        _ => PollStep::Pending,
    })
}

fn run_job(port: &str, step: &Step, job: VideoJob) -> Result<NodeOutcome> {
    let (url, mut out) = gen_video(step, job)?;
    out.insert(port.into(), json!(url));
    Ok(NodeOutcome::Done(out))
}

/// The fields every video step reads.
fn video_job<'a>(node: &Node, step: &Step) -> Result<VideoJob<'a>> {
    let model = model_of(node);
    Ok(VideoJob {
        dims: video_dims(step, node),
        lora: lora_params(node, &model)?,
        extra: model_opts(node),
        prompt: prompt_of(node),
        model,
        ..VideoJob::default()
    })
}

// ---------------------------------------------------------------- runners

pub(crate) fn run_tvideo(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    run_job("video", step, VideoJob { refs: inputs.numbered("ref"), ..video_job(node, step)? })
}

pub(crate) fn run_ivideo(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let job = VideoJob { image: inputs.text("image"), last_image: inputs.text("endframe"), ..video_job(node, step)? };
    run_job("video", step, job)
}

/// JS vEditTakesKeyframes: true when the catalog entry declares a
/// `keyframes` array param (LTX-2.5 Shot Edit — REQUIRED there). Catalog
/// miss → true (the wire was authored deliberately, like the character still).
fn vedit_takes_keyframes(ctx: &Ctx, model: &str) -> bool {
    let Some(catalog) = &ctx.catalog else { return true };
    let Some(item) = cat_item(catalog, "video", model) else { return true };
    let sp = item.get("supported_parameters");
    let pp = sp.and_then(|s| s.get("parameters")).or(sp);
    pp.and_then(|p| p.get("keyframes"))
        .and_then(|k| k.get("type"))
        .and_then(Value::as_str)
        == Some("array")
}

/// The node's keyframe timestamp in seconds (fields.keyframeTime; default 0).
fn keyframe_time(node: &Node) -> Value {
    json_number(node.fields.get("keyframeTime").and_then(number).unwrap_or(0.0).max(0.0))
}

pub(crate) fn run_vedit(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let ctx: &Ctx = step;
    let model = model_of(node);
    let video = inputs.text("video").unwrap_or_default();
    // Keyframe still (models whose catalog declares a `keyframes` array param —
    // LTX-2.5 Shot Edit REQUIRES one): the wired still + fields.keyframeTime
    // ride as keyframes=[{time, image_url}], applied after modelOpts in
    // gen_video so the wire wins over any stored copy. Catalog-gated like the
    // JS twin: a stale wire on a model without the param is never sent.
    let keyframes = match inputs.text("keyframe") {
        Some(url) if vedit_takes_keyframes(ctx, &model) => Some(json!([{
            "time": keyframe_time(node),
            "image_url": url,
        }])),
        _ => None,
    };
    // A model the catalog KNOWS lacks the param never receives one — a stored
    // modelOpts copy from an earlier keyframes model is dropped too. Catalog
    // miss: unknowable, the blob rides as authored.
    let mut extra = model_opts(node);
    let item = ctx.catalog.as_ref().and_then(|c| cat_item(c, "video", &model));
    if item.is_some() && !vedit_takes_keyframes(ctx, &model) {
        extra.shift_remove("keyframes");
    }
    // A wired background takes precedence over saved model options. A known
    // model that lacks this input must receive neither value after a switch.
    let accepts_background = item.is_none_or(|entry| {
        entry.get("supported_parameters")
            .and_then(|sp| sp.get("parameters").unwrap_or(sp).get("background_image"))
            .is_some_and(|v| !v.is_null() && v != false)
    });
    if !accepts_background {
        extra.shift_remove("background_image");
    } else if let Some(url) = inputs.text("background") {
        if !matches!(extra.get("output_format").and_then(Value::as_str), None | Some("" | "mp4")) {
            return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, "Choose MP4 to use a background image."));
        }
        if !url.split_once("://").is_some_and(|(scheme, rest)| {
            scheme.eq_ignore_ascii_case("https") && !rest.is_empty() && !rest.contains(char::is_whitespace)
        }) {
            return Err(NanoodleError::with_code(
                ErrorCode::InvalidInput, "Use the sample background or connect an image with a public HTTPS URL.",
            ));
        }
        extra.insert("background_image".into(), json!(url));
    }
    run_job("video", step, VideoJob {
        // A character still (Wan Animate family).
        image: inputs.text("image"),
        source: Some((if is_hosted(video) { "videoUrl" } else { "videoDataUrl" }, video)),
        refs: inputs.numbered("ref"),
        keyframes,
        extra,
        ..video_job(node, step)?
    })
}

/// The model a 3D step uses. A blank field means the default, as in the
/// editor.
pub(crate) fn model3d_model(node: &Node) -> String {
    Some(model_of(node)).filter(|model| !model.is_empty()).unwrap_or_else(|| "tripo3d/v2.5".into())
}

/// What a 3D model reads: a picture, text, or a mesh to work on. Without a
/// catalog, the models that take no text or that need a mesh are known by
/// name.
pub(crate) fn model3d_input_mods(catalog: Option<&Value>, model: &str) -> (bool, bool, bool) {
    if let Some(item) = catalog.and_then(|catalog| cat_item(catalog, "model3d", model)) {
        let listed = ["/modalities", "/architecture/input_modalities"].iter().find_map(|place| item.pointer(place)?.as_array());
        let has = |kind: &str| listed.is_some_and(|listed| listed.iter().any(|entry| entry == kind));
        let kinds = (has("image"), has("text"), has("3d"));
        if kinds != (false, false, false) {
            return kinds;
        }
    }
    match model {
        "tripo3d/v2.5" => (true, false, false),
        "hyper3d/rigging" => (true, false, true),
        "hyper3d/lowpoly" => (true, true, true),
        "tripo3d/segment" => (false, false, true),
        _ => (true, true, false),
    }
}

/// How a model takes several views of one object: the parameter, and how
/// many it takes. Only a catalog can tell, so nothing is guessed without.
struct ViewSpec {
    key: &'static str,
    min: usize,
    max: usize,
}

fn view_spec(ctx: &Ctx, model: &str) -> Option<ViewSpec> {
    let supported = ctx.cat_item("model3d", model)?.get("supported_parameters")?;
    let parameters = supported.get("parameters").unwrap_or(supported);
    let key = ["images", "image_urls"].into_iter().find(|key| parameters[*key]["type"] == "array")?;
    let count = |name: &str| parameters[key][name].as_u64().map(|count| count as usize);
    let spec = ViewSpec { key, min: count("minItems").map_or(2, |min| min.max(1)), max: count("maxItems").unwrap_or(4) };
    (spec.max >= spec.min.max(2)).then_some(spec)
}

fn note(step: &Step, message: impl Into<String>) {
    step.report(Event::NodeProgress { message: message.into() });
}

pub(crate) fn run_model3d(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let model = model3d_model(node);
    let (takes_image, takes_text, takes_mesh) = model3d_input_mods(step.catalog.as_ref(), &model);
    let prompt = prompt_of(node);
    for (ignored, message) in [
        (!takes_image && inputs.contains_key("image"), "This model takes text only — the image wire stays, but this run ignores it."),
        (!takes_mesh && inputs.contains_key("model"), "This model generates from scratch — the model wire stays, but this run ignores it."),
        (!takes_text && !prompt.is_empty(), "This model takes an image only — the prompt stays, but this run ignores it."),
    ] {
        if ignored {
            step.dropped(message);
        }
    }
    let mut extra = model_opts(node);
    let mesh = inputs.text("model").filter(|_| takes_mesh);
    if let Some(mesh) = mesh {
        extra.insert("model_url".into(), json!(mesh)); // the wire wins over a static modelOpts copy
    }
    let stored = node.field_str("image").unwrap_or_default();
    let mut image = if inputs.contains_key("image") { inputs.text("image") } else { Some(&*stored).filter(|url| !url.is_empty()) }
        .filter(|_| takes_image);
    // image2, image3, … are further views of the same object, in order.
    // Models that take several get them in place of the single picture.
    let views = inputs.numbered("image");
    if mesh.is_none() && takes_image && views.len() > 1 {
        match view_spec(step, &model) {
            Some(spec) if views.len() >= spec.min => {
                let sent = &views[..views.len().min(spec.max)];
                if sent.iter().map(|url| url.len()).sum::<usize>() > MEDIA_INLINE_MAX {
                    return Err(NanoodleError::with_code(
                        ErrorCode::BodyTooLarge, "reference images too large (~4 MB combined limit) — use fewer or smaller images",
                    ));
                }
                // Do not mix these with a picture saved under another model.
                for key in ["images", "image_urls", "imageDataUrl", "image_url"] {
                    extra.shift_remove(key);
                }
                extra.insert(spec.key.into(), json!(sent));
                image = None;
                if views.len() > spec.max {
                    step.dropped(format!("dropped {} view image(s) over this model's limit of {}", views.len() - spec.max, spec.max));
                }
            }
            Some(spec) => step.dropped(format!("this model needs at least {} views for multi-view — using the first image only", spec.min)),
            None => step.dropped("extra view image(s) ignored — this model takes a single image"),
        }
    }
    let prompt = if takes_text { prompt } else { String::new() };
    run_job("model", step, VideoJob { model, prompt, extra, image, is3d: true, ..VideoJob::default() })
}

// ---------------------------------------------------------------- lipsync

/// Animate a portrait, or a preset avatar, to a recording.
///
/// Models cap the length of the sound, and the catalog does not always say
/// where. So the sound goes out as it is, and when the model refuses it, a
/// trimmed copy goes out once. A refused request started no job. Once a job
/// was accepted, its failure is final: another submit would bill twice.
pub(crate) fn run_lipsync(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let portrait = crate::requirements::needs_portrait(step.catalog.as_ref(), &model_of(node));
    let image = inputs.text("image").filter(|_| portrait).map(local_media::fit_image_inline).transpose()?;
    let audio = inputs.text("audio").unwrap_or_default();
    let submit = |audio: &str| -> Result<NodeOutcome> {
        let source = Some((if is_hosted(audio) { "audioUrl" } else { "audioDataUrl" }, audio));
        let job = VideoJob { image: image.as_deref(), source, lora: Map::new(), ..video_job(node, step)? };
        let (url, _) = gen_video(step, job)?;
        Ok(NodeOutcome::Done(crate::values::object("video", url)))
    };
    let refusal = match submit(audio) {
        Err(e) if step.ledger().run_id.is_none() && e.code == Some(ErrorCode::Http) => e,
        done => return done,
    };
    let said = refusal.message.to_lowercase();
    let seconds = if let Some(cap) = parse_duration_cap(&said) {
        (cap - 0.1).clamp(1.0, 60.0)
    } else if ["large", "media_inline", "~4 mb", "inline"].iter().any(|word| said.contains(word)) {
        15.0
    } else if has_left_right_audio(&said) {
        return Err(NanoodleError::with_code(
            ErrorCode::UnsupportedModelInput,
            "this clip has different voices on the left and right channels — the model can't tell who's speaking. Use a mono or single-speaker clip.",
        ));
    } else {
        return Err(refusal);
    };
    note(step, format!("trimming audio to {}s…", seconds.round()));
    let trimmed = local_media::trim_audio_to_wav(audio, 0.0, seconds, 24000, false).map_err(|e| {
        if is_hosted(audio) {
            NanoodleError::new("the audio is too long for this model and the trim fallback can't fetch remote audio in this runtime — host the audio as a data URL or pre-trim it to under a minute")
        } else {
            e
        }
    })?;
    submit(&trimmed)
}

/// JS /up to\s+(\d+(?:\.\d+)?)\s*second/i AND /INVALID_AUDIO_DURATION|audio.{0,15}duration/i
fn parse_duration_cap(msg: &str) -> Option<f64> {
    let low = msg.to_lowercase();
    let durationish = low.contains("invalid_audio_duration") || window_match(&low, "audio", "duration", 15);
    if !durationish {
        return None;
    }
    let bytes = low.as_bytes();
    let mut search = 0usize;
    while let Some(pos) = low[search..].find("up to").map(|p| p + search) {
        let mut i = pos + 5;
        while i < bytes.len() && (bytes[i] as char).is_whitespace() {
            i += 1;
        }
        let num_start = i;
        let mut dot = false;
        while i < bytes.len() && (bytes[i].is_ascii_digit() || (bytes[i] == b'.' && !dot)) {
            if bytes[i] == b'.' {
                dot = true;
            }
            i += 1;
        }
        if i > num_start {
            let mut j = i;
            while j < bytes.len() && (bytes[j] as char).is_whitespace() {
                j += 1;
            }
            if low[j..].starts_with("second") {
                if let Ok(v) = low[num_start..i].parse::<f64>() {
                    return Some(v);
                }
            }
        }
        search = pos + 5;
    }
    None
}

/// "a" followed within `gap` chars by "b" (the JS regex /a.{0,N}b/).
fn window_match(hay: &str, a: &str, b: &str, gap: usize) -> bool {
    let mut search = 0usize;
    while let Some(pos) = hay[search..].find(a).map(|p| p + search) {
        let after = pos + a.len();
        let window_end = (after + gap + b.len()).min(hay.len());
        if hay[after..window_end].contains(b) {
            // ensure b starts within the gap
            if let Some(bp) = hay[after..].find(b) {
                if bp <= gap {
                    return true;
                }
            }
        }
        search = pos + 1;
    }
    false
}

fn has_left_right_audio(msg: &str) -> bool {
    let low = msg.to_lowercase();
    low.contains("left and right") || window_match(&low, "left", "audio", 6) || window_match(&low, "right", "audio", 6)
}

#[cfg(test)]
mod tests {
    use super::*;

    // S1 fixtures: trimmed copies of REAL 2026-11-21 NanoGPT payloads
    // (Edge Styles Lab probes: moge3, alphagen, convert) — same fixtures as
    // the JS assets-surfacing and Py test_assets_surfacing suites.
    fn moge() -> Value {
        json!({"data": {"status": "COMPLETED", "output": {
            "kind": "3d", "format": "glb",
            "model_url": "https://v3b.fal.media/files/b/0ab36d09/GLB_mesh.glb",
            "model3d_assets": [
                {"label": "Textured GLB", "filename": "mesh.glb", "url": "https://v3b.fal.media/files/b/0ab36d09/GLB_mesh.glb", "contentType": "model/gltf-binary"},
                {"label": "Colored point cloud PLY", "filename": "pointcloud.ply", "url": "https://v3b.fal.media/files/b/0ab36d09/PC_pointcloud.ply", "contentType": "application/octet-stream"},
                {"label": "Colorized depth map PNG", "filename": "depth.png", "url": "https://v3b.fal.media/files/b/0ab36d09/DEPTH.png", "contentType": "image/png"},
                {"label": "Surface normals PNG", "filename": "normals.png", "url": "https://v3b.fal.media/files/b/0ab36d09/NORMALS.png", "contentType": "image/png"},
                {"label": "Validity mask PNG", "filename": "mask.png", "url": "https://v3b.fal.media/files/b/0ab36d09/MASK.png", "contentType": "image/png"}
            ]}}})
    }

    fn alphagen() -> Value {
        json!({"data": {"status": "COMPLETED", "output": {
            "video": {"url": "https://nano-gpt.com/v1/media/content?rid=abc"},
            "processing_assets": [
                {"label": "Alpha matte MP4", "filename": "matte.mp4", "url": "https://v3b.fal.media/files/b/0ab36d6e/MATTE_matte.mp4", "contentType": "video/mp4"},
                {"label": "Straight-alpha ProRes 4444 MOV", "filename": "cutout.mov", "url": "https://v3b.fal.media/files/b/0ab36d6e/CUT_cutout.mov", "contentType": "video/quicktime"}
            ]}}})
    }

    #[test]
    fn parse_moge_assets_normalizes_kinds() {
        let assets = parse_status_assets(&moge());
        assert_eq!(assets.len(), 5);
        let kinds: Vec<&str> = assets.iter().map(|a| a.kind.as_str()).collect();
        assert_eq!(kinds, ["model3d", "model3d", "image", "image", "image"]);
        assert_eq!(assets[1].label, "Colored point cloud PLY");
        assert!(parse_status_assets(&json!({"data": {"output": {}}})).is_empty());
    }

    #[test]
    fn moge_roles_land_and_primary_never_duplicates() {
        let primary = "https://v3b.fal.media/files/b/0ab36d09/GLB_mesh.glb";
        let out = asset_outputs(&parse_status_assets(&moge()), primary, true);
        assert_eq!(out["depth"], json!("https://v3b.fal.media/files/b/0ab36d09/DEPTH.png"));
        assert_eq!(out["normals"], json!("https://v3b.fal.media/files/b/0ab36d09/NORMALS.png"));
        assert_eq!(out["mask"], json!("https://v3b.fal.media/files/b/0ab36d09/MASK.png"));
        assert_eq!(out["points"], json!("https://v3b.fal.media/files/b/0ab36d09/PC_pointcloud.ply"));
        assert!(!out.contains_key("model2"));
        let parsed: Value = serde_json::from_str(out["assets"].as_str().unwrap()).unwrap();
        assert_eq!(parsed.as_array().unwrap().len(), 5);
        // JS/Py byte shape: label,url,kind order, no spaces
        assert!(out["assets"].as_str().unwrap().starts_with("[{\"label\":"));
    }

    #[test]
    fn number_extra_meshes_and_ignore_preview_images_for_point_clouds() {
        let assets = parse_status_assets(&json!({"output": {"model3d_assets": [
            {"url": "https://cdn.example/main.glb"},
            {"url": "https://cdn.example/preview.png", "label": "point cloud preview"},
            {"url": "https://cdn.example/second.gltf"},
            {"url": "https://cdn.example/third.glb"}
        ]}}));
        let out = asset_outputs(&assets, &assets[0].url, true);
        assert_eq!(out["model2"], assets[2].url);
        assert_eq!(out["model3"], assets[3].url);
        assert!(!out.contains_key("points"));
    }

    #[test]
    fn alphagen_matte_and_cutout() {
        let out = asset_outputs(
            &parse_status_assets(&alphagen()),
            "https://nano-gpt.com/v1/media/content?rid=abc",
            false,
        );
        assert_eq!(out["matte"], json!("https://v3b.fal.media/files/b/0ab36d6e/MATTE_matte.mp4"));
        assert_eq!(out["cutout"], json!("https://v3b.fal.media/files/b/0ab36d6e/CUT_cutout.mov"));
        assert!(asset_outputs(&[], "x", false).is_empty());
    }
}
