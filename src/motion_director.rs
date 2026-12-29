//! Motion director. The host sends one chat request. Its answer is a
//! proposed edit to motion.json, applied and checked entirely in memory.

use crate::nodes::llm::{ask, ChatOptions};
use crate::nodes::{model_of, prompt_of, NodeOutcome};
use crate::step::Step;
use crate::unset::js_space;
use crate::values::{object, pretty_json};
use crate::{motion_diff, motion_plan, stop, ErrorCode, Link, NanoodleError, Node, Result};
use serde_json::{json, Value};

/// The editor's motionBrief, followed by the Patchling instruction and
/// diffToolPrompt. The editor's instructions are specific to the target.
/// Neither an end word nor an image belongs in the director's request.
const ANIMATE: &str = "path is drift (sway and bank), orbit (clockwise), figure8, bounce (vertical), still or custom.
x and y set the center in percent across and down the frame, 0 to 100. size is 1 to 100 percent of the shorter side. Leave room around the subject.
travel is the distance from center in percent, 0 to 45. tilt is clockwise degrees, -360 to 360. cycles is 1 to 6 whole repeats per movie. trail is 0 to 8 whole afterimages.
effect selects particles behind the subject. Use none, fireflies (a twilight meadow), current (silk ribbons of light), stars (star trails), aurora (northern lights over a lake), petals (cherry blossoms), galaxy (spiral galaxy) or rain (neon rain over a city). Change it only when asked.
For custom, keep x, y and travel in the file. Movement comes from points, a list of 2 to 16 [timePercent, xPercent, yPercent] triples. Start time at 0 and increase it strictly below 100. The path returns to the first point at 100. Coordinates range from 0 to 100. For every other path, points must be [].";
const MORPH: &str = "Particle morph. scatter controls the spread of the particles, 0 to 150 percent.";
const INK: &str = "Ink transition. detail controls the roughness of the ink edge, 0 to 150 percent. direction is right, left, up, down or center (spread out from the center).";
const TIMING: &str = "duration is the entire clip length in seconds, 1 to 30. playback is once (first image to last) or loop (there and back).
hold is the percentage of each pass to pause at EACH end, 0 to 40. seed is a whole number from 0 to 9999. Change seed only to request a new pattern. Keep numbers numeric. The artwork is supplied separately.";

fn system(target: &str) -> String {
    let instructions = match target {
        "particlemorph" => format!("{MORPH}\n{TIMING}"),
        "inktransition" => format!("{INK}\n{TIMING}"),
        _ => ANIMATE.to_owned(),
    };
    format!(include_str!("motion-director.txt"), instructions = instructions)
}

/// This select has a default only when omitted. Even a saved null must
/// survive inspection and setting overrides so preflight can reject it.
pub(crate) fn is_target(node: &Node, field: &str) -> bool {
    node.ty == "motiondirector" && field == "target"
}

/// Only strings can name an animation. Use the select's own accepted
/// spelling for saved fields, overrides and both ends of a plan wire.
pub(crate) fn read_target(value: &Value) -> Result<&'static str> {
    value.as_str().and_then(|text| crate::spec::node_spec("motiondirector")?.reading("target")?.word(text))
        .ok_or_else(motion_plan::invalid_target)
}

fn target(node: &Node) -> Result<&'static str> {
    node.fields.get("target").map_or(Ok("animate2d"), read_target)
}

/// Both ends can have their animation changed by a setting override. Only
/// compare certain sources before the run, then check what actually arrived.
pub(crate) fn check_sources<'a>(node: &Node, sources: impl Iterator<Item = (&'a Link, &'a Node)>, effect_known: bool) -> Result<()> {
    let expected = match node.ty.as_str() {
        "motiondirector" => Some(target(node)?),
        "transitionimage" if !effect_known => None,
        "transitionimage" => Some(crate::motion::image_effect(node)?),
        ty => Some(ty),
    };
    let (mut mismatch, mut design) = (false, false);
    for (link, source) in sources {
        if source.ty != "motiondirector" {
            design |= link.to_port == "plan" && link.from_port == "plan" && crate::asset_design::is_step(&source.ty);
            continue;
        }
        match link.to_port.as_str() {
            "word" | "effect" | "layout" | "clip" => {
                return Err(NanoodleError::with_code(ErrorCode::InvalidInput, "Connect Motion director to Motion plan."));
            }
            "plan" if expected.is_some() && Some(target(source)?) != expected => mismatch = true,
            _ => {}
        }
    }
    if design { return Err(crate::asset_design::mismatched_plan()); }
    if mismatch {
        return Err(NanoodleError::with_code(ErrorCode::InvalidSetting, "Choose the matching animation in Motion director before running."));
    }
    Ok(())
}

/// A Join can put the file right after the last word without a space.
pub(crate) fn inline_file(text: &str) -> bool {
    text.as_bytes().windows(5).enumerate().any(|(offset, word)| {
        word.eq_ignore_ascii_case(b"blob:") || word.eq_ignore_ascii_case(b"data:")
            && text[offset + 5..].chars().find(|&c| matches!(c, ',' | ':') || js_space(c)) == Some(',')
    })
}

pub(crate) fn check(node: &Node, known: impl Fn(&str) -> bool) -> Result<()> {
    motion_plan::director(target(node)?, node.fields.get("plan").filter(|_| known("plan")))?;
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
                return Err(NanoodleError::with_code(invalid, "Motion director takes text. Connect the picture to the animation step."));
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
    let target = target(node)?;
    let before = pretty_json(&motion_plan::director(target, node.fields.get("plan"))?);
    let system = system(target);
    let mut user = format!("{}\nFile: motion.json\nContent:\n{before}", prompt_of(node));
    if repeat_system(&model) {
        user = format!("{system}\n{user}");
    }
    let messages = json!([{"role": "system", "content": system}, {"role": "user", "content": user}]);
    let options = ChatOptions { temperature: Some(0.0), ..ChatOptions::default() };
    let answer = ask(step, &model, messages, &options, None)?;
    stop::current().check()?;
    let candidate = motion_diff::apply(&before, answer["text"].as_str().unwrap_or_default());
    stop::current().check()?;
    let after = motion_plan::changed(target, &before, &candidate?)?;
    Ok(NodeOutcome::Done(object("text", after)))
}
