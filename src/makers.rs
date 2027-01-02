//! Game, Draw 2D and Build 3D play and repair a generated program. Animated
//! edits and checks keyframes. Train Network repairs a program that makes
//! examples, from which a small network then learns in the page. Art Director edits a design plan. Two
//! local makers use that plan to draw a spell or island.
//! The shared loop is Nanoodle's code, which runs
//! in a page of its own ([`loop_page`]). What it needs from outside, it asks
//! for here.

mod loop_page;
mod plays;
#[cfg(test)]
mod tests;

use crate::chat_stream::Hear;
use crate::client::chat_model_can;
use crate::inputs::Inputs;
use crate::json_text::readable;
use crate::nodes::llm::{ask, ChatOptions};
use crate::nodes::pictures::picture_for_model;
use crate::nodes::{model_of, prompt_of, NodeOutcome};
use crate::provider_media::download_recording;
use crate::spec::port_number;
use crate::step::Step;
use crate::unset::{js_space, js_trim};
use crate::values::{has_prefix, number, value_text};
use crate::{local_media, Event, Live, Node, Result};
pub(crate) use loop_page::check_game_networks;
use loop_page::{Host, Play, Tell};
use plays::Plays;
use serde_json::{json, Value};
use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::BTreeMap;

/// Writes the repairs that the step's own model leaves open.
const REPAIR_MODEL: &str = "tencent/hy4-flash";

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Maker {
    Game,
    Draw2d,
    Build3d,
    TrainNetwork,
    Animated,
    Skeleton,
    LocalSkeleton,
    Moveset,
    FaceRig,
    LipSync3d,
    SpellForge,
    LivingWorlds,
    ArtDirector,
}

impl Maker {
    /// What messages call the step.
    fn step(self) -> &'static str {
        match self {
            Maker::Game => "game",
            Maker::Draw2d => "Draw 2D",
            Maker::Build3d => "Build 3D",
            Maker::TrainNetwork => "Train Network",
            Maker::Animated => "Animated",
            Maker::Skeleton => "Skeleton",
            Maker::LocalSkeleton => "Local Skeleton",
            Maker::Moveset => "Moveset",
            Maker::FaceRig => "Face Rig",
            Maker::LipSync3d => "Lip Sync 3D",
            Maker::SpellForge => "Spell Forge",
            Maker::LivingWorlds => "Living Worlds",
            Maker::ArtDirector => "Art Director",
        }
    }

    fn draws_asset(self) -> bool {
        matches!(self, Maker::SpellForge | Maker::LivingWorlds)
    }

    /// The rounds of a step that sets none, and the most.
    fn rounds(self) -> (f64, f64) {
        if self == Maker::Game { (3.0, 8.0) } else { (2.0, 6.0) }
    }
}

/// The reasoning effort that a setting asks for, empty when it leaves that
/// open.
struct Effort(String);

impl Effort {
    fn of(setting: Option<&Value>) -> Self {
        let text = setting.filter(|value| !value.is_object() && !value.is_array()).map(value_text).unwrap_or_default();
        Effort(if text == "default" { String::new() } else { text })
    }
}

/// What the loop page has to make.
struct Job {
    maker: Maker,
    /// The job as the page gets it.
    value: Value,
    /// The ports that bring a file.
    ports: Vec<String>,
    effort: Effort,
    /// The build, and for each round a diff and its repair.
    most_chats: usize,
}

/// A step's side of the talk.
struct StepHost<'a> {
    step: &'a Step<'a>,
    node: &'a Node,
    maker: Maker,
    model: String,
    files: BTreeMap<&'a str, Vec<&'a str>>,
    plays: OnceCell<Plays>,
}

/// Is this a port of these steps that brings a file?
fn brings_file(port: &str) -> bool {
    matches!(port, "audio" | "game" | "drawing" | "network") || ["image", "mesh", "vid"].iter().any(|family| port_number(port, family).is_some())
}

/// The game that a step keeps to change it, when none is wired in: a `data:`
/// URL, or the text of a saved page.
fn kept_game<'a>(node: &'a Node, inputs: &Inputs) -> Option<&'a str> {
    let kept = node.fields.get("game").and_then(Value::as_str);
    kept.filter(|game| node.ty == "game" && inputs.text("game").is_none() && !js_trim(game).is_empty())
}

pub(crate) fn run(maker: Maker, node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    if matches!(maker, Maker::Game | Maker::TrainNetwork) {
        crate::game_networks::trained::check(&node.ty, inputs.filled().into_iter().map(|(port, text)| (port, Some(text))))?;
    }
    let (job, host) = prepare(maker, node, inputs, step);
    loop_page::run(&job, &host, loop_page::PAGE, loop_page::COMPUTE_LIMIT).map(NodeOutcome::Done)
}

fn prepare<'a>(maker: Maker, node: &'a Node, inputs: &'a Inputs, step: &'a Step) -> (Job, StepHost<'a>) {
    let wired = inputs.filled().into_iter().filter(|(port, _)| match maker {
        Maker::ArtDirector => false,
        m if m.draws_asset() => *port == "image",
        _ => brings_file(port),
    });
    let (mut files, mut ports) = (BTreeMap::<_, Vec<_>>::new(), Vec::new());
    for (port, file) in wired.chain(kept_game(node, inputs).map(|game| ("game", game))) {
        let own = files.entry(port).or_default();
        if own.is_empty() {
            ports.push(port.to_owned());
        }
        own.push(file);
    }
    let model = model_of(node);
    let effort = node.fields.get("reasoningEffort");
    let rounds = node.fields.get("rounds").and_then(number);
    let (usual, most) = maker.rounds();
    let mut value = json!({
        "type": node.ty, "model": model, "prompt": prompt_of(node), "rounds": rounds, "effort": effort,
        "sees": chat_model_can(step.catalog.as_ref(), &model, "vision"), "ports": ports,
    });
    // Recipes travel as text, outside the ports a page can ask us to fetch.
    if maker == Maker::Game {
        for (port, text) in inputs.filled().into_iter().filter(|(port, _)| crate::game_networks::is_network_port(port)) {
            value["networks"][port] = Value::from(text);
        }
    }
    if let Some(training) = node.fields.get("training").filter(|_| maker == Maker::TrainNetwork) {
        value["training"] = training.clone();
    }
    let most_chats = match maker {
        Maker::SpellForge | Maker::LivingWorlds | Maker::ArtDirector => {
            // Only registered settings belong in this job. The director gets no palette image.
            for field in node.spec().into_iter().flat_map(|spec| &spec.settings).map(|item| item.field) {
                if field != "model" {
                    if let Some(setting) = node.fields.get(field) { value[field] = setting.clone(); }
                }
            }
            usize::from(maker == Maker::ArtDirector)
        }
        Maker::FaceRig => 1,
        Maker::LipSync3d => {
            for field in ["mode", "take", "strength", "expression", "blink", "dialogue", "cues"] {
                if let Some(setting) = node.fields.get(field) { value[field] = setting.clone(); }
            }
            0
        }
        Maker::Animated => {
            for field in ["clip", "duration", "loop"] {
                if let Some(setting) = node.fields.get(field) { value[field] = setting.clone(); }
            }
            1 + rounds.unwrap_or(usual).trunc().clamp(0.0, most) as usize
        }
        Maker::Moveset => {
            for field in ["moves", "take", "speed"] {
                if let Some(setting) = node.fields.get(field) {
                    value[field] = setting.clone();
                }
            }
            0
        }
        Maker::Skeleton => 1,
        Maker::LocalSkeleton => 0,
        _ => 1 + 2 * rounds.map_or(usual, |rounds| rounds.trunc().clamp(1.0, most)) as usize,
    };
    let job = Job { maker, value, ports, effort: Effort::of(effort), most_chats };
    (job, StepHost { step, node, maker, model, files, plays: OnceCell::new() })
}

impl StepHost<'_> {
    /// The files on a port as `data:` URLs.
    fn inline(&self, port: &str) -> impl Iterator<Item = Result<Cow<'_, str>>> {
        let (game, is_network) = (port == "game", port == "network");
        self.files[port].iter().map(move |&file| {
            let is_page = game && file.trim_start_matches(js_space).starts_with('<');
            if is_network || is_page || has_prefix(file, "data:") { Ok(file.into()) } else { download_recording(file, game).map(Cow::from) }
        })
    }
}

impl Host for StepHost<'_> {
    fn files(&self, port: &str) -> Result<Value> {
        self.inline(port).map(|file| Ok(json!(file?))).collect()
    }

    fn pictures(&self, port: &str) -> Result<Value> {
        let what = if self.maker == Maker::Game { "game picture" } else { "reference picture" };
        self.inline(port).map(|file| {
            let file = file?;
            let picture = picture_for_model(self.step, self.node, &file, what)?;
            Ok(if file != picture {
                json!({ "file": file, "picture": picture })
            } else {
                json!(picture)
            })
        }).collect()
    }

    fn stills(&self, video: &str) -> Result<Value> {
        local_media::video_stills(video)
    }

    fn open(&self, solid: bool, size: u64) -> Result<()> {
        let plays = Plays::open(self.maker.step(), solid, size)?;
        self.plays.get_or_init(|| plays);
        Ok(())
    }

    fn play(&self, plays: &[Play], tell: Tell) -> Result<()> {
        self.plays.get().expect("nothing is played before it is open").play(plays, tell)
    }

    fn chat(&self, messages: Value, repair: bool, effort: &str, hear: Option<Hear>) -> Result<String> {
        let (model, options) = if self.maker == Maker::ArtDirector {
            (&*self.model, ChatOptions { temperature: Some(0.0), reasoning_effort: Some("low".into()), ..ChatOptions::default() })
        } else if repair {
            (REPAIR_MODEL, ChatOptions { temperature: Some(0.0), reasoning_effort: Some("none".into()), ..ChatOptions::default() })
        } else {
            (&*self.model, ChatOptions::of(self.node, Some(effort).filter(|effort| !effort.is_empty()).map(Value::from)))
        };
        ask(self.step, model, messages, &options, hear).map(|said| value_text(&said["text"]))
    }

    fn progress(&self, message: &str) {
        self.step.report(Event::NodeProgress { message: readable(message).into_owned() });
    }

    fn live(&self, live: Live) {
        self.step.report(Event::NodeLive(live));
    }
}
