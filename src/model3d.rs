//! The 3D model step. What a model is asked with: `model3d_request.rs`. What
//! comes back: `model3d_result.rs`.

use crate::inputs::Inputs;
use crate::media::Sizes;
use crate::model3d_request::{
    check_json_settings, glb_setting, mesh_readers, model3d_input_mods, model3d_model, place_pictures, plan_pictures, row_of, settings_in_use,
    unopened_mesh, Changed, Wired,
};
use crate::model3d_result::{nothing_usable, outputs, Finished, Returns};
use crate::model_settings::Settings;
use crate::nodes::pictures::{inline_length, send_pictures, text_length, Named};
use crate::nodes::{prompt_of, NodeOutcome};
use crate::result_files::ResultFiles;
use crate::spec::port_number;
use crate::step::Step;
use crate::unset::{js_space, js_trim};
use crate::values::{has_prefix, quoted_start, value_text};
use crate::video::{model_opts, note, run_job, VideoJob};
use crate::{ErrorCode, Node, Result};
use serde_json::json;
use std::borrow::Cow;
use std::collections::BTreeMap;

/// The wired 3D file as this model takes it. Meshy refuses a `data:` URL that
/// names a 3D type.
fn mesh_for<'m>(model: &str, mesh: &'m str) -> Cow<'m, str> {
    let is_data = has_prefix(mesh.trim_start_matches(js_space), "data:");
    match mesh.split_once(',').filter(|_| is_data && model.starts_with("meshy/")) {
        Some((head, data)) => {
            let base64 = if head.to_ascii_lowercase().ends_with(";base64") { ";base64" } else { "" };
            format!("data:application/octet-stream{base64},{data}").into()
        }
        None => mesh.into(),
    }
}

pub(crate) fn run_model3d(node: &Node, inputs: &Inputs, step: &Step, files: &ResultFiles) -> Result<NodeOutcome> {
    let catalog = step.catalog.as_ref();
    let model = model3d_model(node);
    let (takes_image, takes_text, _) = model3d_input_mods(catalog, &model);
    let prompt = prompt_of(node);
    let mesh = inputs.text("model").map(|mesh| mesh_for(&model, mesh));
    if !takes_text && !prompt.is_empty() {
        note(step, "This model takes an image only — the prompt stays, but this run ignores it.");
    }
    if !takes_image && inputs.text("image").is_some() {
        step.dropped("This model takes a 3D file only — the image wire stays, but this run ignores it.");
    }
    // The pictures at each port. A blank wire counts as none, and one from
    // `images` can bring several.
    let stored = node.field_str("image").filter(|_| !inputs.contains_key("image"));
    let mut wired: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
    let ports = inputs.filled().into_iter().filter_map(|(port, url)| Some((port_number(port, "image")?.max(1) as usize, url)));
    for (port, url) in ports.chain(stored.as_deref().map(|url| (1, url))).filter(|(_, url)| !js_trim(url).is_empty()) {
        wired.entry(port).or_default().push(url);
    }
    let reference = inputs.text("reference");
    let plan = plan_pictures(catalog, &model, &Wired {
        counts: wired.iter().map(|(port, urls)| (*port, urls.len())).collect(), mesh: mesh.is_some(), reference: reference.is_some(),
    })?;
    if plan.left > 0 {
        step.dropped(format!("dropped {} reference image(s) over this model's limit of {}", plan.left, plan.views.len()));
    }
    let mut out = Settings::of_model(model.clone());
    let mut settings = settings_in_use(model_opts(node), catalog, &model, mesh.is_some(), |key, beside| out.idle(key, beside));
    out.send(step);
    if let Some(mesh) = &mesh {
        settings.insert("model_url".into(), json!(mesh)); // the wire wins over a static modelOpts copy
    }
    let readers = mesh_readers(&step.leads_to);
    if let Some(message) = unopened_mesh(&settings, &model, &readers) {
        step.warn(ErrorCode::FileNotOpened, message);
    }
    if let Some(Changed { key, value, was, opens }) = glb_setting(&settings, row_of(catalog, &model), &model, &readers) {
        if settings.insert(key.clone(), value).is_some_and(|chosen| !chosen.is_null()) && !was.is_array() {
            let was = quoted_start(&value_text(&was));
            step.warn(ErrorCode::SettingDropped, format!("{key} {was} was not sent, because the next step opens only {opens}. Remove its wire to get {was}."));
        }
    }
    check_json_settings(&settings, &plan, catalog, &model)?;

    // The wired pictures go out in this order: the single one or the views,
    // then the reference.
    let sent: Vec<_> = plan.image.into_iter().chain(plan.views.iter().map(|(picture, _)| *picture)).collect();
    let what = if plan.views.is_empty() { "source image" } else { "view image" };
    let pictures: Vec<Named> = sent.iter().map(|(port, nth)| (Some(wired[port][*nth]), what)).chain(reference.map(|url| (Some(url), "reference image"))).collect();
    let returns = Returns::of(row_of(catalog, &model));
    let finished = send_pictures(step, node, &pictures, Sizes { model: mesh.as_deref().map_or(0, inline_length), text: text_length(&prompt), ..Sizes::default() }, |images| {
        let image = |picture| json!(images[sent.iter().position(|sent| *sent == picture).expect("a planned picture")]);
        run_job(step, VideoJob {
            model: model.clone(),
            prompt: Some(prompt.clone()).filter(|prompt| takes_text && !prompt.is_empty()),
            extra: place_pictures(&settings, &plan, image, json!(images.get(sent.len()))),
            wires: plan.image.map(|picture| ("imageDataUrl", image(picture))).into_iter().collect(),
            is3d: true,
            ..VideoJob::default()
        }, |answer| Finished::read(answer, &model, &returns).ok_or_else(nothing_usable))
    }, |_| None)?;
    let out = outputs(finished.with_kinds(files, &returns)?, &returns);
    if out.keys().all(|port| port == "assets") {
        step.warn(ErrorCode::OutputMissing, "the job returned no 3D model. The assets output lists what it did return".into());
    }
    Ok(NodeOutcome::Done(out))
}
