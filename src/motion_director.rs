//! Motion director. The host sends one chat request. Its answer is a
//! proposed edit to motion.json, applied and checked entirely in memory.

use crate::nodes::llm::{ask, ChatOptions};
use crate::nodes::{model_of, prompt_of, NodeOutcome};
use crate::step::Step;
use crate::unset::js_space;
use crate::values::{object, pretty_json};
use crate::{motion_diff, motion_plan, stop, ErrorCode, NanoodleError, Node, Result};
use serde_json::json;

/// motionBrief in the editor's director.mjs, the Patchling diff instruction,
/// and diffToolPrompt. provider/motion-request checks all three verbatim.
const SYSTEM: &str = include_str!("motion-director.txt");

/// A Join can put the file right after the last word without a space.
fn inline_file(text: &str) -> bool {
    text.as_bytes().windows(5).enumerate().any(|(offset, word)| {
        word.eq_ignore_ascii_case(b"blob:") || word.eq_ignore_ascii_case(b"data:")
            && text[offset + 5..].chars().find(|&c| matches!(c, ',' | ':') || js_space(c)) == Some(',')
    })
}

pub(crate) fn check(node: &Node, known: impl Fn(&str) -> bool) -> Result<()> {
    if known("plan") {
        motion_plan::read(node.fields.get("plan"))?;
    }
    for (key, missing, message, invalid) in [
        ("prompt", ErrorCode::MissingInput, "Describe how the subject should move.", ErrorCode::InvalidInput),
        ("model", ErrorCode::NoModel, "Choose a chat model for Motion director.", ErrorCode::InvalidSetting),
    ] {
        if known(key) {
            let text = crate::nodes::trimmed(node, key);
            if text.is_empty() {
                return Err(NanoodleError::with_code(missing, message));
            }
            if inline_file(&text) {
                return Err(NanoodleError::with_code(invalid, "Motion director takes text. Connect the picture to Animate 2D."));
            }
        }
    }
    Ok(())
}

fn repeat_system(model: &str) -> bool {
    ["gemini", "google/gemini", "models/gemini"].iter().any(|id| {
        model.strip_prefix(id).is_some_and(|suffix| suffix.is_empty() || suffix.starts_with('-'))
    })
}

pub(crate) fn run(node: &Node, step: &Step) -> Result<NodeOutcome> {
    let model = model_of(node);
    let before = pretty_json(&motion_plan::read(node.fields.get("plan"))?);
    let mut user = format!("{}\nFile: motion.json\nContent:\n{before}", prompt_of(node));
    if repeat_system(&model) {
        user = format!("{SYSTEM}\n{user}");
    }
    let messages = json!([{"role": "system", "content": SYSTEM}, {"role": "user", "content": user}]);
    let options = ChatOptions { temperature: Some(0.0), ..ChatOptions::default() };
    let answer = ask(step, &model, messages, &options, None)?;
    stop::current().check()?;
    let candidate = motion_diff::apply(&before, answer["text"].as_str().unwrap_or_default());
    stop::current().check()?;
    let after = motion_plan::changed(&before, &candidate?)?;
    Ok(NodeOutcome::Done(object("text", after)))
}
