//! Wires from a step that finished without what they should carry. The step
//! they lead to must stop before it sends anything: without the input it
//! would be paid for something else.

use crate::engine::Source;
use crate::picture_sets::picture_number;
use crate::preflight::Plan;
use crate::render3d::makes_video;
use crate::values::{is_true, number};
use crate::{ErrorCode, Link, NanoodleError, Result, Status};

/// The steps that make a picture or a video, never both, and what to change to
/// get the video.
fn how_to_get_video(ty: &str) -> Option<&'static str> {
    match ty {
        "render3d" => Some("Render 3D is set to Still image. Set its Output to Video to use its video."),
        "sprite-stack-render" => Some("Sprite stack render made a still picture. Turn on “Record turntable” to use its video."),
        _ => None,
    }
}

/// Is this step sure to make a picture and no video? Not while a wire decides
/// it. A strip with several poses gives a video without a turntable too, and
/// only one that Slice 3D makes with a single pose is sure to have no more.
pub(crate) fn makes_still(plan: &Plan, index: usize) -> bool {
    let node = &plan.nodes[index];
    match node.ty.as_str() {
        "render3d" => !plan.is_pending(index, "mode") && !makes_video(node),
        "sprite-stack-render" if !plan.is_pending(index, "turntable") && !is_true(node.fields.get("turntable")) => {
            let mut strips = plan.bringing(index).filter(|link| link.to_port == "sheet").map(|link| plan.wiring.source(link)).peekable();
            strips.peek().is_some() && strips.all(|strip| {
                let node = &plan.nodes[strip];
                node.ty == "slice-3d" && !plan.is_pending(strip, "frames") && node.fields.get("frames").and_then(number).is_none_or(|poses| poses <= 1.0)
            })
        }
        _ => false,
    }
}

/// A step that is wired to the video of a render stops when that makes a still
/// image, unless the picture of the same render goes to that step too, or
/// another wire fills the port. `wires` are those into one step, each with its
/// source, and `still_of` gives the type of a source that made a picture and
/// no video.
pub(crate) fn check_still_render<'s, S>(
    wires: &'s [(&Link, S)], still_of: impl Fn(&'s S) -> Option<&'s str>, brings: impl Fn(&(&Link, S)) -> bool,
) -> Result<()> {
    for (link, source) in wires.iter().filter(|(link, _)| link.from_port == "video") {
        let Some(message) = still_of(source).and_then(how_to_get_video) else { continue };
        let is_served = || wires.iter().any(|other| {
            if other.0.from_node == link.from_node { other.0.from_port == "image" } else { other.0.to_port == link.to_port && brings(other) }
        });
        if !is_served() {
            return Err(NanoodleError::with_code(ErrorCode::MissingInput, message));
        }
    }
    Ok(())
}

/// The paid steps whose answer decides which of their outputs there are.
pub(crate) const MAY_LACK: [&str; 3] = ["model3d", "splitsong", "videosound"];

/// A paid step can finish without a file that is wired on: it was lost on the
/// way, a 3D model did not return it, or there were fewer pictures. Another
/// wire that fills the same port will do, but not for a picture: the wire says
/// which one is meant.
pub(crate) fn check_missing_files(wires: &[(&Link, &Source)]) -> Result<()> {
    for (link, source) in wires.iter().filter(|(_, source)| source.status == Status::Done) {
        let (port, name) = (&link.from_port, || source.node.display_name());
        if source.gives(port) {
            continue;
        }
        let lost = source.lost_file(port);
        if let Some(number) = picture_number(&source.node.ty, port).filter(|_| lost.is_none()) {
            return Err(NanoodleError::with_code(ErrorCode::MissingInput, format!(
                "There is no picture {number}: {} made {}. Wire another picture or remove the wire.", name(), source.pictures_made()
            )));
        }
        if wires.iter().any(|(other, source)| other.to_port == link.to_port && source.gives(&other.from_port)) {
            continue;
        }
        if let Some(url) = lost {
            return Err(NanoodleError::with_code(
                ErrorCode::Download, format!("the {port} file of \"{}\" could not be downloaded, so this step was not run", name()),
            ).with_url(url));
        }
        if MAY_LACK.contains(&source.node.ty.as_str()) {
            return Err(NanoodleError::with_code(
                ErrorCode::MissingInput, format!("\"{}\" did not return \"{port}\" — change its settings, or remove that wire", name()),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Workflow;
    use serde_json::{json, Value};

    #[test]
    fn a_stack_is_a_still_picture_only_when_it_is_sure_to_have_one_pose() {
        let still = |fields: Value, ty: &str, strip: Value, wire: Option<&str>| {
            let port = if ty == "upload" { "image" } else { "sheet" };
            let link = |from: [&str; 2], to: [&str; 2]| json!({ "from": { "node": from[0], "port": from[1] }, "to": { "node": to[0], "port": to[1] } });
            let wired = wire.map(|wire| link(["w", "text"], wire.split_once('.').unwrap().into()));
            let links: Vec<Value> = [link(["s", port], ["r", "sheet"])].into_iter().chain(wired).collect();
            let workflow = Workflow::from_json(&json!({ "links": links, "nodes": [
                { "id": "r", "type": "sprite-stack-render", "fields": fields }, { "id": "s", "type": ty, "fields": strip }, { "id": "w", "type": "llm" },
            ] }).to_string()).unwrap();
            makes_still(&Plan::unchecked(workflow.graph()), 0)
        };
        assert!(still(json!({}), "slice-3d", json!({}), None));
        assert!(still(json!({}), "slice-3d", json!({ "frames": "1" }), None));
        assert!(!still(json!({ "turntable": "true" }), "slice-3d", json!({}), None));
        assert!(!still(json!({}), "slice-3d", json!({ "frames": "8" }), None));
        assert!(!still(json!({}), "slice-3d", json!({}), Some("s.frames")));
        assert!(!still(json!({}), "slice-3d", json!({}), Some("r.turntable")));
        // The picture can be a strip of poses.
        assert!(!still(json!({}), "upload", json!({ "image": "data:image/png;base64,AAAA" }), None));
    }
}
