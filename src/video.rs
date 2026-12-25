//! Video family: tvideo, ivideo, vedit, lipsync and model3d. Each submits a
//! job to POST /api/generate-video and polls GET /api/video/status.

use crate::inputs::Inputs;
use crate::lora::lora_params;
use crate::local_media::{self, INLINE_IMAGE_BUDGET};
use crate::nodes::pictures::{inline_length, send_pictures, Named};
use crate::nodes::{model_of, prompt_of, NodeOutcome};
use crate::requirements::{needs_portrait, sound_too_long, Portrait};
use crate::step::{empty_result, job_id, Step};
use crate::unset::is_unset;
use crate::values::{is_hosted, json_number, number, value_text};
use crate::{cat_item, Ctx, ErrorCode, Event, NanoodleError, Node, Result};
use serde_json::{json, Map, Value};
use std::borrow::Cow;
use std::cell::RefCell;

fn model_opts(node: &Node) -> Map<String, Value> {
    match node.fields.get("modelOpts") {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    }
}

/// The settings that the catalog lists for a node's model.
fn listed_parameters<'c>(ctx: &'c Ctx, node: &Node) -> Option<&'c Map<String, Value>> {
    ctx.cat_item("video", &node.field_str("model").unwrap_or_default())?.pointer("/supported_parameters/parameters")?.as_object()
}

/// The frame rate, as given, under the name that the model lists. Any other
/// model gets none, and a blank one leaves the choice to the provider.
fn frame_rate(ctx: &Ctx, node: &Node) -> Option<(&'static str, Value)> {
    let listed = listed_parameters(ctx, node)?;
    let key = ["fps", "frames_per_second"].into_iter().find(|key| listed.get(*key).is_some_and(|value| !value.is_null() && *value != false))?;
    let rate = node.fields.get("fps").filter(|rate| !is_unset(Some(rate)))?;
    Some((key, rate.clone()))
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
    let p = listed_parameters(ctx, node).unwrap_or(&empty);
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

/// How a model takes reference pictures: the parameter, and how many.
struct RefSpec {
    key: &'static str,
    max: usize,
}

/// The parameters a catalog row lists for a model.
fn parameters(item: &Value) -> &Value {
    let supported = &item["supported_parameters"];
    supported.get("parameters").unwrap_or(supported)
}

/// The most reference pictures of a model whose parameters do not say: what
/// its family takes, or the number its price includes.
fn ref_limit(model: &str, pricing: &Value) -> usize {
    let id = model.to_ascii_lowercase();
    if id.contains("seedance") || id.contains("minimax-h3") {
        return 9;
    }
    if id.contains("gemini-omni-flash/v1.2") {
        return 6;
    }
    if id.contains("luma") || id.contains("ray") {
        return 4;
    }
    number(&pricing["included_reference_images"]).filter(|included| *included >= 1.0).map_or(4, |included| included as usize)
}

/// Does the price list charge for reference pictures? Some models name them
/// nowhere else. A model that ignores them would still charge for them, so
/// without any sign nothing is sent.
fn prices_refs(pricing: &Value) -> bool {
    let states = |pointer: &str| pricing.pointer(pointer).is_some_and(|price| !price.is_null());
    ["/included_reference_images", "/extra_reference_image", "/per_second_by_mode/reference_to_video",
        "/per_second_by_mode_and_resolution/reference_to_video"].into_iter().any(states)
}

/// None when the catalog knows the model and nothing says it takes any.
/// Without a catalog row, the most common spelling goes out.
fn ref_spec(ctx: &Ctx, model: &str) -> Option<RefSpec> {
    const KEY: &str = "reference_images";
    let Some(item) = ctx.cat_item("video", model) else { return Some(RefSpec { key: KEY, max: ref_limit(model, &Value::Null) }) };
    let (parameters, pricing) = (parameters(item), &item["pricing"]);
    let has_reference_mode = || parameters["mode"]["options"].as_array().is_some_and(|options| options.iter().any(|option| {
        let mode = value_text(&option["value"]).to_ascii_lowercase();
        mode.strip_prefix("reference").is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_'))
    }));
    let key = [KEY, "reference_image_urls", "referenceImages"].into_iter().find(|key| parameters.get(*key).is_some())
        .or_else(|| (has_reference_mode() || prices_refs(pricing)).then_some(KEY))?;
    let stated = ["max", "maxItems", "max_items"].iter().map(|name| &parameters[key][*name]).find(|max| !max.is_null())
        .and_then(number).filter(|max| *max >= 1.0);
    Some(RefSpec { key, max: stated.map_or_else(|| ref_limit(model, pricing), |max| max as usize) })
}

/// The reference pictures to send, and the parameter that takes them.
fn references<'a>(step: &Step, model: &str, inputs: &'a Inputs) -> Option<(&'static str, Vec<&'a str>)> {
    let mut refs = inputs.numbered("ref");
    if refs.is_empty() {
        return None;
    }
    let Some(spec) = ref_spec(step, model) else {
        step.dropped("reference image(s) ignored — this model doesn't support them");
        return None;
    };
    if refs.len() > spec.max {
        step.dropped(format!("dropped {} reference image(s) over this model's limit of {}", refs.len() - spec.max, spec.max));
        refs.truncate(spec.max);
    }
    Some((spec.key, refs))
}

// ---------------------------------------------------------------- submit + poll

/// The parts of a video request that differ between steps.
#[derive(Default)]
struct VideoJob<'a> {
    model: String,
    prompt: String,
    dims: Map<String, Value>,
    frame_rate: Option<(&'static str, Value)>,
    lora: Map<String, Value>,
    extra: Map<String, Value>,
    image: Option<Cow<'a, str>>,
    /// The end frame.
    last_image: Option<Cow<'a, str>>,
    /// The source clip or sound: `videoUrl`, `videoDataUrl` and so on.
    source: Option<(&'static str, &'a str)>,
    refs: Option<(&'static str, Vec<&'a str>)>,
    keyframes: Option<Value>,
    is3d: bool,
}

pub(crate) fn url_encode(s: &str) -> String {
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

/// Text that is not blank. A blank link is no link, and must not hide the
/// next place to look.
fn js_str(v: Option<&Value>) -> Option<String> {
    match v {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
        _ => None,
    }
}

/// The output of a finished job, beside its status or one level up. An empty
/// one does not hide the other.
fn status_output(s: &Value) -> Value {
    ["/data/output", "/output"].iter().filter_map(|place| s.pointer(place)).find(|output| output.is_object()).cloned().unwrap_or_default()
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
                if u.trim().is_empty() {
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

/// The assets as JSON text. The order of the keys is the shared one.
fn assets_json(assets: &[StatusAsset]) -> String {
    let list: Vec<_> = assets.iter().map(|asset| json!({ "label": asset.label, "url": asset.url, "kind": asset.kind })).collect();
    Value::from(list).to_string()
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
    for (key, url) in [("imageDataUrl", job.image), ("last_image", job.last_image)] {
        if let Some(url) = url {
            body.insert(key.into(), json!(url));
        }
    }
    if let Some((key, url)) = job.source {
        body.insert(key.into(), json!(url));
    }
    // The frame rate alone gives way to a copy in modelOpts: for long that was
    // the only way to set one, while the step's own holds the model's default
    // until somebody changes it.
    body.extend(job.frame_rate.map(|(key, rate)| (key.to_owned(), rate)));
    body.extend(job.lora);
    body.extend(job.extra);
    // The step's own size and length win over stale copies in modelOpts.
    body.extend(job.dims);
    if let Some((key, refs)) = job.refs {
        body.insert(key.into(), json!(refs));
    }
    if let Some(keyframes) = job.keyframes {
        body.insert("keyframes".into(), keyframes);
    }
    let submitted = step.post_json("/api/generate-video", &Value::Object(body))?;
    let id = job_id(&submitted).ok_or_else(|| empty_result("no runId returned"))?;

    let (label, cap) = if job.is3d { ("3D", Some(step.polling.model3d_timeout)) } else { ("video", step.polling.video_timeout) };
    let path = format!("/api/video/status?requestId={}", url_encode(&id));
    step.poll_job(label, &id, &path, (step.polling.video_interval, cap), |answer| {
        let url = if job.is3d {
            Some(model3d_status_url(answer, &job.model)).filter(|url| !url.is_empty())
        } else {
            video_status_url(&status_output(answer))
        };
        let url = url.ok_or_else(|| empty_result(format!("completed but no {} url", if job.is3d { "model" } else { "video" })))?;
        let assets = asset_outputs(&parse_status_assets(answer), &url, job.is3d);
        Ok((url, assets))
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
        frame_rate: frame_rate(step, node),
        lora: lora_params(node)?,
        extra: model_opts(node),
        prompt: prompt_of(node),
        model,
        ..VideoJob::default()
    })
}

// ---------------------------------------------------------------- runners

pub(crate) fn run_tvideo(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    run_job("video", step, VideoJob { refs: references(step, &model_of(node), inputs), ..video_job(node, step)? })
}

pub(crate) fn run_ivideo(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let pictures = [(inputs.text("image"), "source image"), (inputs.text("endframe"), "end frame")];
    send_pictures(step, &pictures, 0, |images| {
        let [image, last_image] = pair(images);
        run_job("video", step, VideoJob { image, last_image, ..video_job(node, step)? })
    }, |_| None)
}

/// The two pictures that were asked for.
fn pair<T>(pictures: Vec<Option<T>>) -> [Option<T>; 2] {
    let mut pictures = pictures.into_iter();
    std::array::from_fn(|_| pictures.next().flatten())
}

/// Does this edit model take keyframes? A wire to one that is not in the
/// catalog was made on purpose.
fn takes_keyframes(ctx: &Ctx, model: &str) -> bool {
    ctx.cat_item("video", model).is_none_or(|item| parameters(item)["keyframes"]["type"] == "array")
}

/// The kinds of input that the catalog states for a video model. None when it
/// says nothing about them.
pub(crate) fn video_input_mods<'c>(catalog: Option<&'c Value>, model: &str) -> Option<Vec<&'c str>> {
    let architecture = &cat_item(catalog?, "video", model)?["architecture"];
    match architecture["input_modalities"].as_array() {
        Some(listed) => Some(listed.iter().filter_map(Value::as_str).collect()),
        None => Some(architecture["modality"].as_str()?.split("->").next()?.split('+').collect()),
    }
}

/// Does this edit model put a character into the clip? Those that also take
/// text would make a new video from the picture and forget the clip.
fn takes_character(ctx: &Ctx, model: &str) -> bool {
    ctx.cat_item("video", model).is_none() || {
        let mods = video_input_mods(ctx.catalog.as_ref(), model).unwrap_or_default();
        mods.contains(&"image") && mods.contains(&"video") && !mods.contains(&"text")
    }
}

/// The node's keyframe timestamp in seconds (fields.keyframeTime; default 0).
fn keyframe_time(node: &Node) -> Value {
    json_number(node.fields.get("keyframeTime").and_then(number).unwrap_or(0.0).max(0.0))
}

pub(crate) fn run_vedit(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let ctx: &Ctx = step;
    let model = model_of(node);
    let video = inputs.text("video").unwrap_or_default();
    // Some models require a keyframe. Its wire wins over a stored list, and a
    // model known to take none gets neither.
    let mut extra = model_opts(node);
    let mut still = inputs.text("keyframe");
    if !takes_keyframes(ctx, &model) {
        extra.shift_remove("keyframes");
        if still.take().is_some() {
            step.dropped("keyframe image ignored — this model doesn't take keyframes");
        }
    }
    let mut character = inputs.text("image");
    if character.is_some() && !takes_character(ctx, &model) {
        step.dropped("character image ignored — this model would make a new video from it instead of editing the clip");
        character = None;
    }
    // A wired background takes precedence over saved model options. A known
    // model that lacks this input must receive neither value after a switch.
    let accepts_background = ctx.cat_item("video", &model)
        .is_none_or(|item| parameters(item).get("background_image").is_some_and(|v| !v.is_null() && v != false));
    if !accepts_background {
        extra.shift_remove("background_image");
        if inputs.text("background").is_some_and(|url| !url.is_empty()) {
            step.dropped("background image ignored — this model doesn't take one");
        }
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
    let refs = references(step, &model, inputs);
    let other = inline_length(video) + refs.iter().flat_map(|(_, refs)| refs).map(|url| inline_length(url)).sum::<usize>();
    send_pictures(step, &[(character, "character image"), (still, "keyframe image")], other, |images| {
        let [image, still] = pair(images);
        run_job("video", step, VideoJob {
            image,
            source: Some((if is_hosted(video) { "videoUrl" } else { "videoDataUrl" }, video)),
            refs: refs.clone(),
            keyframes: still.map(|url| json!([{ "time": keyframe_time(node), "image_url": url }])),
            extra: extra.clone(),
            ..video_job(node, step)?
        })
    }, |_| None)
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
    let parameters = parameters(ctx.cat_item("model3d", model)?);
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
    if !takes_mesh && inputs.contains_key("model") {
        step.dropped("This model generates from scratch — the model wire stays, but this run ignores it.");
    }
    if !takes_text && !prompt.is_empty() {
        note(step, "This model takes an image only — the prompt stays, but this run ignores it.");
    }
    let mut extra = model_opts(node);
    let mesh = inputs.text("model").filter(|_| takes_mesh);
    if let Some(mesh) = mesh {
        extra.insert("model_url".into(), json!(mesh)); // the wire wins over a static modelOpts copy
    }
    let stored = node.field_str("image").unwrap_or_default();
    let image = if inputs.contains_key("image") { inputs.text("image") } else { Some(&*stored).filter(|url| !url.is_empty()) }
        .filter(|_| takes_image);
    let mut pictures: Vec<Named> = vec![(image, "source image")];
    let mut views_key = None;
    // image2, image3, … are further views of the same object, in order.
    // Models that take several get them in place of the single picture.
    let views = inputs.numbered("image");
    if mesh.is_none() && takes_image && views.len() > 1 {
        match view_spec(step, &model) {
            Some(spec) if views.len() >= spec.min => {
                // Do not mix these with a picture saved under another model.
                for key in ["images", "image_urls", "imageDataUrl", "image_url"] {
                    extra.shift_remove(key);
                }
                views_key = Some(spec.key);
                pictures = views.iter().take(spec.max).map(|url| (Some(*url), "view image")).collect();
                if views.len() > spec.max {
                    step.dropped(format!("dropped {} view image(s) over this model's limit of {}", views.len() - spec.max, spec.max));
                }
            }
            Some(spec) => step.dropped(format!("this model needs at least {} views for multi-view — using the first image only", spec.min)),
            None => step.dropped("extra view image(s) ignored — this model takes a single image"),
        }
    }
    let prompt = if takes_text { prompt } else { String::new() };
    send_pictures(step, &pictures, mesh.map_or(0, inline_length), |mut images| {
        let mut extra = extra.clone();
        let image = match views_key {
            Some(key) => {
                extra.insert(key.into(), json!(images));
                None
            }
            None => images.remove(0),
        };
        run_job("model", step, VideoJob { model: model.clone(), prompt: prompt.clone(), extra, image, is3d: true, ..VideoJob::default() })
    }, |_| None)
}

// ---------------------------------------------------------------- lipsync

/// Most seconds of mono sound at 24 kHz that ride in one request beside a
/// picture.
const MAX_TRIM_SECONDS: f64 = 60.0;

/// The first part of a sound, just under the longest that the provider said
/// this model takes.
fn trim_sound(step: &Step, audio: &str, cap: f64) -> Result<String> {
    let seconds = (cap - 0.1).clamp(1.0, MAX_TRIM_SECONDS);
    note(step, format!("trimming audio to {}s…", seconds.round()));
    let trimmed = local_media::cut_sound(audio, 0.0, Some(seconds), 24000).map_err(|e| {
        if is_hosted(audio) {
            NanoodleError::with_code(ErrorCode::Download, format!(
                "this model takes about {}s of audio, and the track could not be downloaded to shorten it — make it shorter where it comes from",
                seconds.round()
            )).with_url(audio)
        } else {
            e
        }
    })?;
    let limit = if seconds < cap - 0.1 { format!(", and about {MAX_TRIM_SECONDS} s fit into a request") } else { String::new() };
    step.warn(ErrorCode::AudioTrimmed, format!(
        "only the first {} s of the audio were used: the provider takes at most {cap} s for this model{limit}", (seconds * 10.0).round() / 10.0
    ));
    Ok(trimmed)
}

/// Animate a portrait, or a preset avatar, to a recording.
///
/// An inline sound and the picture share one request. The picture gives way.
/// The sound is never cut to make it fit, because the video would end in the
/// middle of a sentence and be paid for.
///
/// Models cap the length of the sound, and the catalog does not always say
/// where. So the sound goes out as it is, and when the model refuses it and
/// says how much it takes, a trimmed copy goes out once. A refused request
/// started no job. Once a job was accepted, its failure is final: another
/// submit would bill twice. So is any answer that does not prove that the
/// request was refused for free.
pub(crate) fn run_lipsync(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let mut picture = inputs.text("image");
    if !needs_portrait(step.catalog.as_ref(), &model_of(node)) && picture.take().is_some() {
        step.dropped("portrait image ignored — the catalog doesn't say this model animates one");
    }
    let audio = inputs.text("audio").unwrap_or_default();
    // The picture as it went out last.
    let portrait = RefCell::new(None);
    let post = |audio: &str| -> Result<NodeOutcome> {
        let source = Some((if is_hosted(audio) { "audioUrl" } else { "audioDataUrl" }, audio));
        let image = portrait.borrow().as_deref().map(|url: &str| Cow::Owned(url.to_owned()));
        let job = VideoJob { image, source, lora: Map::new(), ..video_job(node, step)? };
        let (url, _) = gen_video(step, job)?;
        Ok(NodeOutcome::Done(crate::values::object("video", url)))
    };
    let submit = |audio: &str, refused: &dyn Fn(Option<NanoodleError>) -> Option<NanoodleError>| {
        send_pictures(step, &[(picture, "portrait image")], inline_length(audio), |images| {
            portrait.replace(images.into_iter().next().flatten().map(Cow::into_owned));
            post(audio)
        }, refused)
    };
    let too_long = |cause| Some(sound_too_long(picture.map_or(Portrait::None, Portrait::Known), cause));
    let refusal = match submit(audio, &too_long) {
        // Any other status can come from a gateway after the job started,
        // and a refusal with a price was billed.
        Err(e) if e.code == Some(ErrorCode::Http) && matches!(step.free_refusal(), Some(400 | 413 | 415 | 422)) => e,
        done => return done,
    };
    let said = refusal.message.to_lowercase();
    let Some(cap) = duration_cap(&said) else {
        return Err(if is_about_two_voices(&said) {
            NanoodleError::with_code(
                ErrorCode::UnsupportedModelInput,
                "this clip has different voices on the left and right channels — the model can't tell who's speaking. Use a mono or single-speaker clip.",
            )
        } else {
            refusal
        });
    };
    let trimmed = trim_sound(step, audio, cap)?;
    // The same picture again, unless this sound leaves less room for it than
    // the first did.
    let taken = portrait.borrow().as_deref().map_or(0, inline_length);
    if taken + inline_length(&trimmed) <= INLINE_IMAGE_BUDGET { post(&trimmed) } else { submit(&trimmed, &|_| Some(refusal.clone())) }
}

/// Every place where `word` stands in the text and no letter or digit
/// touches it: "enlarge" is not "large", but "PAYLOAD_TOO_LARGE" has it.
fn places<'t>(text: &'t str, word: &'t str) -> impl Iterator<Item = (usize, usize)> + 't {
    let is_part = |b: Option<&u8>| b.is_some_and(u8::is_ascii_alphanumeric);
    text.match_indices(word).map(|(start, word)| (start, start + word.len())).filter(move |(start, end)| {
        !is_part(start.checked_sub(1).and_then(|before| text.as_bytes().get(before))) && !is_part(text.as_bytes().get(*end))
    })
}

/// Does `first` begin a word, and `second` end one at most `gap` characters
/// after it, on the same line?
fn follow(text: &str, first: &str, second: &str, gap: usize) -> bool {
    let starts_word = |at: usize| !text[..at].ends_with(|c: char| c.is_ascii_alphanumeric());
    let ends_word = |at: usize| !text[at..].starts_with(|c: char| c.is_ascii_alphanumeric());
    text.match_indices(first).filter(|(at, _)| starts_word(*at)).any(|(at, _)| {
        let rest = at + first.len();
        text[rest..].match_indices(second).any(|(distance, _)| {
            let between = &text[rest..rest + distance];
            between.chars().count() <= gap && !between.contains('\n') && ends_word(rest + distance + second.len())
        })
    })
}

/// The longest sound a refusal says the model takes, in seconds. `said` is
/// in lowercase.
fn duration_cap(said: &str) -> Option<f64> {
    if !follow(said, "audio", "duration", 15) {
        return None;
    }
    said.match_indices("up to").filter(|(at, _)| !said[..*at].ends_with(|c: char| c.is_ascii_alphanumeric())).find_map(|(at, _)| {
        let rest = &said[at + 5..];
        let number = rest.trim_start();
        let length = number.find(|c: char| !c.is_ascii_digit() && c != '.')?;
        let unit = number[length..].trim_start().strip_prefix("second")?;
        let unit = unit.strip_prefix('s').unwrap_or(unit);
        let whole = number.len() < rest.len() && !unit.starts_with(|c: char| c.is_ascii_alphanumeric());
        number[..length].parse().ok().filter(|_| whole)
    })
}

fn is_about_two_voices(said: &str) -> bool {
    places(said, "left and right").next().is_some() || ["left", "right"].iter().any(|side| follow(said, side, "audio", 6))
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
