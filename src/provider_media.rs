//! Turn provider content handles into values the next node can actually use.
//! Keep signed file links intact. Only a content route at the configured
//! provider can receive credentials, including after any redirect.

use crate::client::{fetch_file, media_agents, shown_url, Agents, Redirects, Request, Response, MAX_HOPS};
use crate::inputs::{is_provider_path, Inputs, Supplier};
use crate::local_links::Origin;
use crate::media::{bytes_to_data_url, has_inline_bytes, if_expired, is_generic, is_no_file};
use crate::result_files::ResultFiles;
use crate::values::{has_prefix, is_hosted};
use crate::spec::{node_spec, Runs};
use crate::step::{empty_result, Step};
use crate::unset::{js_number, js_trim};
use crate::{Ctx, ErrorCode, NanoodleError, Node, Result};
use serde_json::{Map, Value};
use std::time::{SystemTime, UNIX_EPOCH};
use url::Url;

/// A routed model returns the file itself. Never let its answer choose a
/// download, or resolve a relative path against the default provider.
pub(crate) fn require_inline(file: &str) -> Result<()> {
    if !has_inline_bytes(js_trim(file)) {
        return Err(empty_result("the model endpoint must return media inline"));
    }
    Ok(())
}

/// Fetch what a finished step made, or what an input step holds, when only the
/// provider's key opens it.
///
/// All of it was paid for, so what can be fetched is kept. A picture of a
/// batch or a file beside the result that cannot is left out with a warning,
/// and the first picture that is there stands in for a chosen one that is
/// not. Only without its main result does the step fail. A 3D job without a
/// mesh has no main result: it fails when nothing could be fetched. The links
/// stay in the step's record, and so do pictures that were there when the run
/// was stopped.
pub(super) fn resolve_outputs(files: &ResultFiles, ty: &str, out: &mut Map<String, Value>) -> Result<()> {
    // A Decide step hands on pictures it was given. An input step can hold a
    // link of the provider, and hands on a text that is no link. An endpoint
    // must not choose what the key opens.
    let holds_link = || out.values().filter_map(Value::as_str).any(|file| absolute(files.step, js_trim(file)).is_some_and(|link| Url::parse(&link).is_ok()));
    let has_links = |runs| runs == Runs::Network && ty != "decide" || ty.ends_with("upload") && !files.step.foreign && holds_link();
    let Some(spec) = node_spec(ty).filter(|spec| has_links(spec.runs)) else { return Ok(()) };
    let mut ports: Vec<String> = out.keys().filter(|port| spec.emits_media(port)).cloned().collect();
    ports.sort_by_key(|port| spec.outputs.iter().position(|output| output.name == *port).unwrap_or(usize::MAX));
    let main = ports.first().map(String::as_str).filter(|_| ty != "model3d" || out.contains_key("model"));
    let texts: Vec<String> = ports.iter().flat_map(|port| match &out[port] {
        Value::Array(items) => items.iter().collect(),
        item => vec![item],
    }).filter_map(|item| Some(js_trim(item.as_str()?).to_owned())).collect();

    let result = keep_what_arrives(files, main, &ports, out);
    if result.is_err() {
        let step = files.step;
        if !files.inline_only {
            texts.iter().filter_map(|text| absolute(step, text)).for_each(|link| step.note_unfetched(link));
        }
        let mut pictures = texts;
        let images = ports.iter().any(|port| port == "images");
        pictures.retain(|text| images && if files.inline_only { has_inline_bytes(text) } else { has_prefix(text, "data:") });
        pictures.dedup();
        step.salvage(pictures);
    }
    result
}

fn keep_what_arrives(files: &ResultFiles, main: Option<&str>, ports: &[String], out: &mut Map<String, Value>) -> Result<()> {
    let step = files.step;
    // The outer error is that the step has to stop.
    let fetch = |value: &mut Value| -> Result<std::result::Result<(), NanoodleError>> {
        let Value::String(link) = value else { return Ok(Ok(())) };
        Ok(files.collect(link, false)?.map(|file| *link = file))
    };
    if let Some(Value::Array(pictures)) = out.get_mut("images") {
        let mut arrived = Vec::new();
        let mut lost = Vec::new();
        for (index, picture) in pictures.iter_mut().enumerate() {
            let outcome = fetch(picture)?;
            arrived.push(outcome.is_ok());
            lost.extend(outcome.err().map(|error| (index, error)));
        }
        if !lost.is_empty() {
            let total = arrived.len();
            if lost.len() == total {
                return Err(lost.swap_remove(0).1);
            }
            // `layers` describes the pictures one by one.
            for port in ["images", "layers"] {
                if let Some(Value::Array(items)) = out.get_mut(port) {
                    let mut arrived = arrived.iter();
                    items.retain(|_| arrived.next() == Some(&true));
                }
            }
            if fetch(&mut out["image"])?.is_err() {
                out["image"] = out["images"][0].clone();
            }
            for (index, error) in lost {
                let message = format!("picture {} of {total} could not be collected and is left out ({})", index + 1, error.message);
                step.lost(&format!("picture{}", index + 1), message, error.url);
            }
            return Ok(());
        }
    }
    let mut lost: Vec<(&str, NanoodleError)> = Vec::new();
    for port in ports {
        let Err(error) = fetch(&mut out[port])? else { continue };
        if Some(port.as_str()) == main {
            return Err(error);
        }
        out.shift_remove(port);
        lost.push((port, error));
    }
    // A report that came as a file.
    let report = out.get("text").and_then(|text| text["url"].as_str()).map(str::to_owned);
    if let Some(link) = &report {
        match files.read(link)? {
            Ok(words) => drop(out.insert("text".into(), words.into())),
            Err(error) => {
                out.shift_remove("text");
                lost.push(("text", error));
            }
        }
    }
    // A 3D step also looked into files that have no output of their own.
    let is_new = |error: &NanoodleError| !lost.iter().any(|(_, known)| (&known.url, &known.message) == (&error.url, &error.message));
    let others: Vec<NanoodleError> = files.errors().into_iter().filter(is_new).collect();
    if main.is_none() && lost.len() == ports.len() + usize::from(report.is_some()) && !out.contains_key("text") {
        if let Some(error) = lost.iter().map(|(_, error)| error).chain(&others).next() {
            return Err(error.clone());
        }
    }
    for (port, error) in lost {
        step.lost(port, format!("the {port} file could not be collected and is left out ({})", error.message), error.url);
    }
    for error in others {
        step.lost("", format!("one of the files could not be collected and is left out ({})", error.message), error.url);
    }
    Ok(())
}

/// Which file a content link names, from its id alone: the rest of the query
/// may be a signature.
pub(crate) fn file_id(link: &str) -> Option<String> {
    let url = Url::parse(link).ok().filter(|url| CONTENT_PATHS.contains(&url.path()))?;
    let (_, id) = url.query_pairs().find(|(key, _)| key == "id")?;
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"_.-".contains(&b);
    ((1..=128).contains(&id.len()) && id.bytes().all(plain)).then(|| id.into_owned())
}

/// A link with its site, if it is one.
pub(crate) fn absolute(ctx: &Ctx, link: &str) -> Option<String> {
    if is_hosted(link) {
        return Some(Url::parse(link).map_or_else(|_| link.to_owned(), Into::into));
    }
    let path = Some(link).filter(|link| link.starts_with('/'))?;
    Some(joined(&Url::parse(&ctx.base_url).ok()?, path)?.into())
}

/// The link as a browser on the provider's site reads it: more than two
/// slashes at its start are two.
fn joined(base: &Url, link: &str) -> Option<Url> {
    let slashes = link.bytes().take_while(|b| *b == b'/').count();
    base.join(&link[slashes.saturating_sub(2)..]).ok()
}

/// What the link to a result leads to.
pub(crate) fn resolve_file(ctx: &Ctx, link: &str, json: bool) -> Result<String> {
    // Whatever a provider calls a result, only a web link or the file itself
    // may become an output. "//" names no site.
    let file = if is_hosted(link) || link.starts_with('/') { resolve_url(ctx, link, json)? } else { link.to_owned() };
    if is_hosted(&file) || has_prefix(&file, "data:") { Ok(file) } else { Err(refused("the result is not an http(s) link")) }
}

/// Take what a wire brings to this port of a step. Links that
/// the step's request cannot carry are opened: those that need the provider's
/// key, such as one kept in a Text step, and those to this computer or its
/// network. None that an endpoint wrote is read with the key: the endpoint
/// would choose what the key opens.
pub(super) fn take_wired(step: &Step, node: &Node, port: &str, from: &Supplier, inputs: &mut Inputs) -> Result<()> {
    inputs.connect(node, port, from, step.catalog.as_ref())?;
    let mut opened = Vec::new();
    for (place, link) in inputs.media(port).filter(|(_, link)| is_hosted(link) || is_provider_path(link)) {
        let (reachable, origin) = match from.writers {
            Some(writers) => (link.into(), writers.origin(link)),
            None => (resolve_wired(step, link)?.into(), Origin::Step),
        };
        let file = step.local_files.open(step, &node.ty, port, reachable, origin)?;
        if file != link {
            opened.push((place, file.into_owned()));
        }
    }
    opened.into_iter().for_each(|(place, file)| inputs.replace(port, place, file));
    Ok(())
}

fn resolve_wired(ctx: &Ctx, link: &str) -> Result<String> {
    resolve_url(ctx, link, false).map_err(|error| match absolute(ctx, link) {
        Some(whole) => {
            let named = file_id(&whole).map(|file| format!(" — NanoGPT file id {file}")).unwrap_or_default();
            NanoodleError { message: format!("{}{named}", error.message), ..error }.with_url(whole)
        }
        None => error,
    })
}

/// The exact paths that answer with a file. A prefix is not enough.
const CONTENT_PATHS: [&str; 4] =
    ["/api/generate-video/content", "/api/images/content", "/v1/audio/content", "/v1/media/content"];

pub(crate) fn refused(message: impl Into<String>) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::Download, message)
}

fn check_file_url(url: &Url) -> Result<()> {
    if !matches!(url.scheme(), "https" | "http") || !url.username().is_empty() || url.password().is_some() {
        return Err(refused("provider media needs an HTTP or HTTPS file URL"));
    }
    Ok(())
}

/// Does the link's own signature open the file, until `expires`, in seconds?
/// Picture links always need the key.
fn is_signed(url: &Url) -> bool {
    let path = url.path();
    let given = |name: &str| url.query_pairs().find(|(key, _)| key == name).map(|(_, value)| value).unwrap_or_default();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |time| time.as_secs_f64());
    path.strip_suffix('/').unwrap_or(path).ends_with("/content") && !path.contains("/images/")
        && !given("sig").is_empty() && js_number(&given("expires")) > now
}

/// True for a content path, false for a public or signed link. The rest of the
/// provider's API is refused: its answer would be fetched with the caller's
/// key and end up in an output.
fn needs_key(base: &Url, url: &Url) -> Result<bool> {
    let path = url.path();
    let is_api = ["/api", "/v1"].iter().any(|root| path.strip_prefix(root).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')));
    if url.origin() != base.origin() || !is_api || is_signed(url) {
        return Ok(false);
    }
    if CONTENT_PATHS.contains(&path) {
        return Ok(true);
    }
    Err(refused(format!("{} is not a provider content file, so it was not fetched", shown_url(url))))
}

/// A link anybody can open, or a data: URL that holds the file, which can be
/// JSON only with `json`. Its size does not matter here: only a request body
/// has a limit.
fn resolve_url(ctx: &Ctx, raw: &str, json: bool) -> Result<String> {
    let base = match Url::parse(&ctx.base_url) {
        Ok(base) => base,
        // Local steps work without a provider, and a web link is not its.
        Err(_) if is_hosted(raw) => return Ok(raw.to_owned()),
        Err(_) => return Err(NanoodleError::new("invalid provider base URL")),
    };
    // Not for this step to judge: a custom endpoint can know a file by it.
    let Some(mut current) = joined(&base, raw) else { return Ok(raw.to_owned()) };
    if !needs_key(&base, &current)? {
        return Ok(if raw.starts_with('/') { current.into() } else { raw.to_owned() });
    }
    for _ in 0..MAX_HOPS {
        let request = ctx.authorized_file(Request::get(current.as_str()));
        let response = fetch(Request { redirects: Redirects::Manual, ..request }, &ctx.agents, &current)?;
        if !matches!(response.status, 300..=399) {
            return file_url(response, &current, json, false);
        }
        let next = response.redirect().filter(|to| !to.trim().is_empty()).and_then(|to| current.join(to).ok());
        current = next.ok_or_else(|| refused(format!("{} redirected to no usable location", shown_url(&current))))?;
        check_file_url(&current)?;
        if !needs_key(&base, &current)? {
            // Hand the signed link to the next step. No request to the file host.
            return Ok(current.into());
        }
    }
    Err(refused(format!("{} keeps redirecting and did not lead to a file", shown_url(&current))))
}

/// A sound or clip, or with `page` a web page, as a `data:` URL, for a request
/// that takes no link to it. It is downloaded without any provider
/// credentials, even if the file redirects onto the API origin.
pub(super) fn download_recording(raw: &str, page: bool) -> Result<String> {
    // The link can be signed, so it is no part of the message.
    fetch_recording(raw, page).map_err(|error| if error.code == Some(ErrorCode::Download) { error.with_url(raw) } else { error })
}

fn fetch_recording(raw: &str, page: bool) -> Result<String> {
    let link = Url::parse(raw).map_err(|_| refused("expected a link to a file"))?;
    check_file_url(&link)?;
    file_url(fetch(Request::get(link.as_str()), media_agents(), &link)?, &link, false, page)
}

fn fetch(request: Request, agents: &Agents, url: &Url) -> Result<Response> {
    let shown = shown_url(url);
    fetch_file(&request, agents).map_err(|error| match error.code {
        Some(ErrorCode::Network | ErrorCode::Timeout) => refused(format!("couldn't fetch {shown} (the connection failed three times)")),
        Some(ErrorCode::Download) => refused(format!("couldn't fetch {shown} ({})", error.message)),
        _ => error,
    })
}

/// The file in an answer, as a `data:` URL. It can be JSON only with `json`,
/// and a page only with `page`.
fn file_url(response: Response, url: &Url, json: bool, page: bool) -> Result<String> {
    let shown = shown_url(url);
    // Nothing asked for a part of the file.
    if !response.ok() || response.status == 206 {
        return Err(refused(format!("couldn't fetch {shown} (HTTP {}){}", response.status, if_expired(response.status))));
    }
    let mime = response.mime();
    let bytes = response.body.map_err(|error| refused(format!("couldn't fetch {shown} ({error})")))?;
    if bytes.is_empty() {
        return Err(refused(format!("{shown} answered with an empty file")));
    }
    if is_no_file(&bytes, &mime, json, page) {
        return Err(refused(format!("{shown} answered with a page or message instead of a media file")));
    }
    let usable = !is_generic(&mime) && mime.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-./_".contains(&b));
    Ok(bytes_to_data_url(&bytes, usable.then_some(mime.as_str())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{graph, node, Provider, Reply};
    use crate::spec::node_type_names;
    use crate::ModelEndpoint;
    use serde_json::json;

    const PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
    const SOUND: &str = "data:audio/wav;base64,UklGRiQAAABXQVZF";

    fn model(ty: &str) -> Value {
        node("work", ty, json!({ "model": "m", "prompt": "Hello" }))
    }

    #[test]
    fn routed_media_must_be_inline_and_never_uses_the_default_key() {
        let default = Provider::start(|_| Reply::file("image/png", b"picture"));
        for (ty, answer) in [
            ("image", json!({ "data": [{ "url": "/api/images/content?id=picture" }] })),
            ("image", json!({ "data": [{ "url": format!("{}/picture", default.url) }] })),
            ("tts", json!({ "audioUrl": format!("{}/v1/audio/content?id=sound", default.url) })),
            ("tts", json!({ "data": { "url": "/v1/media/content?id=sound" } })),
        ] {
            let routed = Provider::start(move |_| Reply::from(answer.clone()).header("x-cost", "0.03"));
            let mut ctx = default.ctx();
            ctx.set_model_endpoint("work", ModelEndpoint::new(&format!("{}/model", routed.url)).unwrap());
            let result = default.workflow(graph(&[model(ty)], &[])).with_ctx(ctx).run(Default::default());
            assert!(default.routes().is_empty(), "{ty}: {:?}", default.routes());
            assert_eq!(routed.routes(), ["POST /model"]);
            let failure = result.unwrap_err();
            assert_eq!(failure.code, Some(ErrorCode::EmptyResult));
            assert!(failure.message.contains("inline"), "{failure}");
            let result = failure.result.unwrap();
            assert_eq!((result.cost_usd, result.cost_exact), (0.03, true));
            assert!(result.nodes["work"].unfetched.is_empty());
        }
    }

    #[test]
    fn a_routed_model_must_supply_nonempty_decodable_inline_data() {
        let default = Provider::echo();
        for (ty, answer) in [
            ("image", json!({ "data": [{ "b64_json": "https://files.example.invalid/picture" }] })),
            ("image", json!({ "data": [{ "url": "data:image/png;base64,AA?" }] })),
            ("tts", json!({ "audioUrl": "data:audio/wav;base64," })),
        ] {
            let routed = Provider::start(move |_| Reply::from(answer.clone()).header("x-cost", "0.01"));
            let mut ctx = default.ctx();
            ctx.set_model_endpoint("work", ModelEndpoint::new(&routed.url).unwrap());
            let result = default.workflow(graph(&[model(ty)], &[])).with_ctx(ctx).run(Default::default());
            assert_eq!(routed.routes(), ["POST /"]);
            assert!(default.routes().is_empty());
            let failure = result.unwrap_err();
            assert_eq!(failure.code, Some(ErrorCode::EmptyResult));
            let result = failure.result.unwrap();
            assert_eq!(result.cost_usd, 0.01);
            assert!(result.nodes["work"].salvaged.is_empty());
        }
    }

    #[test]
    fn a_routed_batch_with_a_link_keeps_only_its_inline_pictures_for_recovery() {
        let default = Provider::echo();
        let routed = Provider::start(|_| json!({ "cost": 0.02, "picture": PIXEL }));
        let mut ctx = default.ctx();
        ctx.set_model_endpoint("work", ModelEndpoint::new(&routed.url).unwrap().map_response(|answer| {
            *answer = json!({ "data": [{ "b64_json": answer["picture"] }, { "url": "/api/images/content?id=private" }] });
            Ok(())
        }));
        let failure = default.workflow(graph(&[model("image")], &[])).with_ctx(ctx).run(Default::default()).unwrap_err();
        assert_eq!(failure.code, Some(ErrorCode::EmptyResult));
        assert!(!failure.message.contains("private"));
        let result = failure.result.unwrap();
        assert_eq!(result.nodes["work"].salvaged, [format!("data:image/png;base64,{PIXEL}")]);
        assert!(result.nodes["work"].unfetched.is_empty());
        assert_eq!(routed.routes(), ["POST /"]);
        assert!(default.routes().is_empty());
    }

    #[test]
    fn routed_speech_parts_reject_mapped_links_before_opening_or_buying_more() {
        let default = Provider::start(|_| Reply::file("audio/mpeg", b"ID3"));
        let routed = Provider::start(|_| json!({ "clip": "/v1/audio/content?id=segment", "cost": 0.02 }));
        let mut ctx = default.ctx();
        ctx.catalog = Some(json!({ "audio": [{ "id": "m", "supported_parameters": { "max_chars": 20 } }] }));
        ctx.set_model_endpoint("work", ModelEndpoint::new(&routed.url).unwrap().map_response(|answer| {
            *answer = json!({ "data": { "audioUrl": answer["clip"] } });
            Ok(())
        }));
        let mut voice = model("tts");
        voice["fields"]["prompt"] = "One two three four. Five six seven. Eight nine ten.".into();
        let result = default.workflow(graph(&[voice], &[])).with_ctx(ctx).run(Default::default());
        assert!(default.routes().is_empty());
        assert_eq!(routed.routes(), ["POST /"]);
        let failure = result.unwrap_err();
        assert_eq!(failure.code, Some(ErrorCode::EmptyResult));
        assert_eq!(failure.result.unwrap().cost_usd, 0.02);
    }

    #[test]
    fn routed_inline_images_and_speech_work_before_and_after_response_mapping() {
        let default = Provider::echo();
        let picture = format!("data:image/png;base64,{PIXEL}");
        let routed = Provider::start(|request| match request.path.as_str() {
            "/image" => json!({ "data": [{ "b64_json": PIXEL }] }).into(),
            "/tts" => Reply::file("audio/mpeg", b"ID3"),
            "/map/image" => json!({ "file": format!("data:image/png;base64,{PIXEL}") }).into(),
            "/map/tts" => json!({ "file": SOUND }).into(),
            _ => Reply::status(404),
        });
        for (ty, path, expected) in [
            ("image", "/image", picture.as_str()), ("tts", "/tts", "data:audio/mpeg;base64,SUQz"),
            ("image", "/map/image", picture.as_str()), ("tts", "/map/tts", SOUND),
        ] {
            let mut ctx = Ctx::new(&default.url, "");
            let mut endpoint = ModelEndpoint::new(&format!("{}{path}", routed.url)).unwrap();
            if path.starts_with("/map/") {
                endpoint = endpoint.map_response(move |answer| {
                    *answer = match ty {
                        "image" => json!({ "data": [{ "url": answer["file"] }] }),
                        _ => json!({ "audioUrl": answer["file"] }),
                    };
                    Ok(())
                });
            }
            ctx.set_model_endpoint("work", endpoint);
            let result = default.workflow(graph(&[model(ty)], &[])).with_ctx(ctx).run(Default::default()).unwrap();
            assert_eq!(result.text("work").unwrap(), expected);
        }
        assert_eq!(routed.routes(), ["POST /image", "POST /tts", "POST /map/image", "POST /map/tts"]);
        assert!(default.routes().is_empty());
    }

    #[test]
    fn routing_an_edit_preserves_user_supplied_provider_files() {
        let default = Provider::start(|_| Reply::file("image/png", include_bytes!("../tests/fixtures/media/pixel.png").to_vec()));
        let routed = Provider::start(|_| json!({ "data": [{ "b64_json": PIXEL }] }));
        let mut ctx = default.ctx();
        ctx.set_model_endpoint("work", ModelEndpoint::new(&routed.url).unwrap());
        ctx.set_model_endpoint("in", ModelEndpoint::new(&routed.url).unwrap());
        let input = node("in", "upload", json!({ "image": format!("{}/api/images/content?id=input", default.url) }));
        let graph = graph(&[input, model("edit")], &["in.image > work.image"]);
        let result = default.workflow(graph).with_ctx(ctx).run(Default::default()).unwrap();
        assert_eq!(result.text("work").unwrap(), format!("data:image/png;base64,{PIXEL}"));
        assert_eq!(default.routes(), ["GET /api/images/content?id=input"]);
        assert_eq!(default.requests()[0].header("authorization"), Some("Bearer test-key"));
        assert_eq!(routed.routes(), ["POST /"]);
        let request = &routed.requests()[0];
        assert!(request.body["imageDataUrl"].as_str().unwrap().starts_with("data:image/png;base64,"));
        assert_eq!(request.header("authorization"), None);
    }

    /// A link that needs the key is no use as an output.
    #[test]
    fn every_file_a_provider_step_makes_is_resolved() {
        let mut checked = 0;
        for ty in node_type_names() {
            let spec = node_spec(ty).unwrap();
            let files: Vec<_> = spec.outputs.iter().filter(|port| port.kind.is_media()).map(|port| &port.name).collect();
            if spec.runs != Runs::Network || ty == "decide" {
                continue;
            }
            for port in files {
                let ctx = Ctx::new("http://127.0.0.1:9", "k");
                let step = Step::detached(&ctx);
                let mut out = Map::from_iter([(port.clone(), Value::from("/api/v1/not-a-file"))]);
                let error = resolve_outputs(&ResultFiles::new(&step), ty, &mut out).unwrap_err();
                assert_eq!((error.code, error.url.as_deref()), (Some(ErrorCode::Download), Some("http://127.0.0.1:9/api/v1/not-a-file")), "{ty}.{port}");
                assert_eq!(step.take_unfetched().links[0], "http://127.0.0.1:9/api/v1/not-a-file");
                checked += 1;
            }
        }
        assert!(checked > 12);
    }

    #[test]
    fn a_lost_result_that_is_no_web_link_is_named_too() {
        for link in ["ftp://files.example.test/a", "a.mp3", "//"] {
            let ctx = Ctx::new("http://127.0.0.1:9", "k");
            let mut out = Map::from_iter([("audio".to_owned(), Value::from(link))]);
            let error = resolve_outputs(&ResultFiles::new(&Step::detached(&ctx)), "music", &mut out).unwrap_err();
            assert_eq!((error.code, error.url.as_deref()), (Some(ErrorCode::Download), Some(link)));
        }
    }

    #[test]
    fn a_wired_link_is_read_as_a_browser_reads_it() {
        let ctx = Ctx::new("http://127.0.0.1:9", "k");
        for (link, goes_on) in [
            // No address, but a custom endpoint may know a file by it.
            ("https://", "https://"), ("http://[::1", "http://[::1"), ("//", "//"),
            ("//files.example.test/a.png", "http://files.example.test/a.png"), ("////files.example.test/a.png", "http://files.example.test/a.png"),
            ("/a.png", "http://127.0.0.1:9/a.png"), ("http://user:word@files.example.test/a.png", "http://user:word@files.example.test/a.png"),
        ] {
            assert_eq!(resolve_wired(&ctx, link).unwrap(), goes_on);
        }
        // Who opens it here gives nobody the password.
        let error = download_recording("http://user:word@127.0.0.1:9/a.mp3", false).unwrap_err();
        assert_eq!(error.code, Some(ErrorCode::Download));
        let error = crate::media::download_within("http://user:word@127.0.0.1:9/a.mp3", 9).unwrap_err();
        assert!(error.code == Some(ErrorCode::Download) && error.message.contains("password") && !error.message.contains("word@"), "{error}");
    }
}
