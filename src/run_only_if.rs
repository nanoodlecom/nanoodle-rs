//! What is known before a run about the wires into "run only if" that are no
//! yes or no. How a run reads them: `branches.rs`.

use crate::branches::takes_run_if;
use crate::missing_outputs::MAY_LACK;
use crate::planned_settings::{sure_text, Brought};
use crate::preflight::skips_failure;
use crate::requirements::held_media;
use crate::spec::Kind;
use crate::values::is_blank;
use crate::wires::always_emits;
use crate::{Link, Node};

/// Does this wire open "run only if"? None when only the run can tell.
/// `is_filled`: a wire fills the step at its start.
pub(crate) fn opens(link: &Link, source: &Node, is_filled: bool) -> Option<bool> {
    let port = link.from_port.as_str();
    if skips_failure(source) {
        return None;
    }
    if takes_run_if(&source.ty) {
        // Most files are there when their step has finished. A text can be
        // blank.
        let main = source.spec()?.outputs.first()?;
        let is_sure = main.name == port && main.kind != Kind::Text && always_emits(&source.ty, port) && !MAY_LACK.contains(&source.ty.as_str());
        return is_sure.then_some(true);
    }
    if is_filled {
        return None;
    }
    match held_media(&source.ty).filter(|_| port != "text") {
        Some((field, _)) => Some(!is_blank(source.fields.get(field))),
        None => match sure_text(source, port, false) {
            Brought::Later => None,
            Brought::Nothing => Some(false),
            Brought::Text(text) => Some(!is_blank(Some(&text.into()))),
        },
    }
}
