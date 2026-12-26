//! Wires from a step that finished without what they should carry. The step
//! they lead to must stop before it sends anything: without the input it
//! would be paid for something else.

use crate::engine::Source;
use crate::{ErrorCode, Link, NanoodleError, Result, Status};

/// Render 3D makes a picture or a video, never both. A step that is wired to
/// its video stops when it is set to a still image, unless the picture of the
/// same render goes to that step too, or another wire fills the port. `wires`
/// are those into one step, each with its source.
pub(crate) fn check_still_render<S>(wires: &[(&Link, S)], is_still: impl Fn(&S) -> bool, brings: impl Fn(&(&Link, S)) -> bool) -> Result<()> {
    for (link, source) in wires.iter().filter(|(link, _)| link.from_port == "video") {
        let is_served = || wires.iter().any(|other| {
            if other.0.from_node == link.from_node { other.0.from_port == "image" } else { other.0.to_port == link.to_port && brings(other) }
        });
        if is_still(source) && !is_served() {
            return Err(NanoodleError::with_code(ErrorCode::MissingInput, "Render 3D is set to Still image. Set its Output to Video to use its video."));
        }
    }
    Ok(())
}

/// A paid step can finish without a file that is wired on: it was lost on the
/// way, or a 3D model did not return it. Another wire that fills the same port
/// will do.
pub(crate) fn check_missing_files(wires: &[(&Link, &Source)]) -> Result<()> {
    for (link, source) in wires.iter().filter(|(_, source)| source.status == Status::Done) {
        let (port, name) = (&link.from_port, || source.node.display_name());
        if wires.iter().any(|(other, source)| other.to_port == link.to_port && source.gives(&other.from_port)) {
            continue;
        }
        if let Some(url) = source.lost_file(port) {
            return Err(NanoodleError::with_code(
                ErrorCode::Download, format!("the {port} file of \"{}\" could not be downloaded, so this step was not run", name()),
            ).with_url(url));
        }
        if source.node.ty == "model3d" {
            return Err(NanoodleError::with_code(
                ErrorCode::MissingInput, format!("\"{}\" did not return \"{port}\" — change its settings, or remove that wire", name()),
            ));
        }
    }
    Ok(())
}
