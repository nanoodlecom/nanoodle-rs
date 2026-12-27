//! The Decide step: one typed question to a decision model.

use crate::branches::answers_yes_no;
use crate::inputs::Inputs;
use crate::nodes::{model_of, trimmed, NodeOutcome};
use crate::step::{empty_result, Expect, Step};
use crate::values::{is_blank, is_true, json_number, lines, number, number_text, value_text};
use crate::{cat_item, local_media, ErrorCode, NanoodleError, Node, Result};
use serde_json::{json, Map, Value};

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Mode {
    Pick,
    Choose,
    Score,
    YesNo,
}

impl Mode {
    pub fn of(node: &Node) -> Self {
        if answers_yes_no(node) {
            return Mode::YesNo;
        }
        match node.field_str("mode").as_deref() {
            Some("choose") => Mode::Choose,
            Some("score") => Mode::Score,
            Some("yesno") => Mode::YesNo,
            _ => Mode::Pick,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Mode::Pick => "pick",
            Mode::Choose => "choose",
            Mode::Score => "score",
            Mode::YesNo => "yesno",
        }
    }

    fn default_question(self) -> &'static str {
        match self {
            Mode::Pick => "Which image best matches the brief?",
            Mode::Choose => "Which label fits best?",
            Mode::Score => "How good is it?",
            Mode::YesNo => "Is it good enough to use?",
        }
    }
}

/// How many pictures a decision model takes, and how large.
pub(crate) struct ImageLimits {
    pub max_images: usize,
    max_dimension: i64,
    max_bytes: f64,
}

/// None when the catalog says that the model cannot see. The limits all
/// models had at launch apply when the catalog says nothing. Decision models
/// have a list of their own; older saved catalogs have them among the chat
/// models.
pub(crate) fn image_limits(catalog: Option<&Value>, model: &str) -> Option<ImageLimits> {
    let row = |list| cat_item(catalog?, list, model)?.get("decision_input").filter(|input| !input.is_null());
    let input = ["decision", "chat"].into_iter().find_map(row);
    if input.is_some_and(|input| matches!(input.get("image_input"), None | Some(Value::Null | Value::Bool(false)))) {
        return None;
    }
    let limit = |key: &str, fallback: f64| {
        input.and_then(|input| input.get("image_limits")?.get(key)?.as_f64()).filter(|limit| *limit > 0.0).unwrap_or(fallback)
    };
    Some(ImageLimits {
        max_images: limit("maxImages", 4.0) as usize,
        max_dimension: limit("maxDimension", 512.0) as i64,
        max_bytes: limit("maxEncodedBytes", 240_000.0),
    })
}

/// The field with the list that the question reads.
pub(crate) fn list_of(node: &Node) -> Option<&'static str> {
    match Mode::of(node) {
        Mode::Choose => Some("options"),
        Mode::Score => Some("levels"),
        Mode::Pick | Mode::YesNo => None,
    }
}

/// The question this node asks, or why it cannot be asked.
pub(crate) fn question_for(node: &Node, images: usize) -> Result<Value> {
    let mode = Mode::of(node);
    let missing = |message: &str| Err(NanoodleError::with_code(ErrorCode::MissingInput, message));
    let invalid = |message: &str| Err(NanoodleError::with_code(ErrorCode::InvalidSetting, message));
    let (kind, criteria) = match mode {
        Mode::Pick => {
            if images < 2 {
                return missing("pick needs at least two images — wire 2 or more into the image ports");
            }
            let criteria: Map<String, Value> = (1..=images).map(|i| (format!("image_{i}"), json!(format!("image {i}")))).collect();
            ("choice", json!(criteria))
        }
        Mode::Choose => {
            let labels = lines(&node.field_str("options").unwrap_or_default());
            let criteria: Map<String, Value> = labels.into_iter().map(|label| (label, Value::Null)).collect();
            match criteria.len() {
                0 | 1 => return missing("add at least two labels to choose from (one per line)"),
                2..=255 => ("choice", json!(criteria)),
                _ => return invalid("too many labels — 255 at most"),
            }
        }
        Mode::Score => {
            const SCALE: &str = "the scale needs 2 to 10 levels, worst first (one per line)";
            let levels = if is_blank(node.fields.get("levels")) {
                lines("poor\nokay\ngood\ngreat")
            } else {
                lines(&node.field_str("levels").unwrap_or_default())
            };
            match levels.len() {
                0 | 1 => return missing(SCALE),
                2..=10 => ("score", json!(levels)),
                _ => return invalid(SCALE),
            }
        }
        Mode::YesNo => ("noul", Value::Null),
    };
    let asked = trimmed(node, "question");
    let mut question = json!({ "type": kind, "instructions": if asked.is_empty() { mode.default_question() } else { &asked } });
    if !criteria.is_null() {
        question["criteria"] = criteria;
    }
    Ok(question)
}

/// What the model judges: plain text, or text and labelled pictures.
fn state<'a>(text: &str, images: impl ExactSizeIterator<Item = &'a String>) -> Value {
    let count = images.len();
    if count == 0 {
        return json!(text);
    }
    let mut parts = Vec::new();
    if !text.is_empty() {
        parts.push(json!(text));
    }
    for (i, url) in images.enumerate() {
        if count > 1 {
            parts.push(json!(format!("image_{}:", i + 1)));
        }
        parts.push(json!({ "type": "image_url", "image_url": { "url": url } }));
    }
    Value::Array(parts)
}

fn no_answer() -> NanoodleError {
    empty_result("the decision model returned no answer")
}

/// A probability or score in an answer; zero when it is not a number.
fn figure(value: Option<&Value>) -> f64 {
    value.and_then(number).unwrap_or(0.0)
}

/// Does the answer hold what its mode reads? Without it a made-up verdict
/// would go to the next step.
fn is_usable(mode: Mode, answer: &Value) -> bool {
    !is_blank(answer.get("type")) && match mode {
        Mode::Pick | Mode::Choose => answer.get("choice").is_some_and(|choice| choice.is_number() || choice.is_string() && *choice != ""),
        Mode::Score => answer.get("score").and_then(number).is_some(),
        Mode::YesNo => answer.get("noul").and_then(number).is_some(),
    }
}

pub(crate) fn run_decide(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let mode = Mode::of(node);
    let text = inputs.text("text").map(crate::unset::js_trim).unwrap_or_default();
    let images = inputs.numbered("img");
    let model = model_of(node);
    let question = question_for(node, images.len())?;
    let mut sent = Vec::with_capacity(images.len());
    if let Some(limits) = image_limits(step.catalog.as_ref(), &model).filter(|_| !images.is_empty()) {
        let budget = (limits.max_bytes * 0.95 / images.len() as f64) as usize;
        for url in &images {
            sent.push(local_media::fit_image_jpeg(url, limits.max_dimension, budget)?);
        }
    }
    let ask = |step: &Step, state: Value| {
        let body = json!({ "model": model, "state": state, "questions": { "answer": question } });
        step.post("/api/v1/decisions", &body, Expect::Decision)?.json()
    };
    let (answer, cost) = if mode == Mode::Pick {
        // Decision models lean toward the first picture they see. Ask in
        // order and reversed, and average.
        let (forward, reversed) = step.both(
            |step| ask(step, state(text, sent.iter())),
            |step| ask(step, state(text, sent.iter().rev())),
        )?;
        merge_orders(&forward, &reversed, sent.len())?
    } else {
        let answer = ask(step, state(text, sent.iter()))?;
        let cost = answer.pointer("/usage/cost").filter(|cost| cost.is_number()).cloned();
        (answer.pointer("/answers/answer").cloned().unwrap_or_default(), cost)
    };

    let branching = answers_yes_no(node);
    let is_probability = |value: &Value| value.as_f64().is_some_and(|p| (0.0..=1.0).contains(&p));
    if branching && !(answer["type"] == "noul" && is_probability(&answer["noul"])) {
        return Err(NanoodleError::with_code(ErrorCode::DecideBranch, "Decide needs a valid yes/no answer to select a branch"));
    }
    if !is_usable(mode, &answer) {
        return Err(no_answer());
    }
    let (chosen, image, detail) = read_answer(mode, &answer, &question);
    let mut decision = Map::from_iter([
        ("mode".to_owned(), json!(mode.name())),
        ("model".to_owned(), json!(model)),
        ("cost".to_owned(), cost.unwrap_or_default()),
    ]);
    decision.extend(detail);
    if branching {
        decision.insert("branch".into(), json!(chosen));
        if text.is_empty() {
            // Its yes or no port has only the answer to pass on.
            decision.insert("bare".into(), json!(true));
        }
    }
    let closed = mode == Mode::YesNo && !branching && is_true(node.fields.get("gate")) && chosen == "no";
    let mut out = Map::from_iter([
        ("text".to_owned(), json!(chosen)),
        ("image".to_owned(), json!(images.get(image).copied().unwrap_or_default())),
        ("decision".to_owned(), Value::Object(decision)),
    ]);
    if branching {
        let passed = if text.is_empty() { chosen.clone() } else { text.to_owned() };
        out.insert(chosen, json!(passed));
    }
    Ok(if closed { NodeOutcome::Gated(out) } else { NodeOutcome::Done(out) })
}

/// Average the pick probabilities of two runs that saw the pictures in
/// opposite orders. The cost is null unless both runs stated one.
fn merge_orders(forward: &Value, reversed: &Value, count: usize) -> Result<(Value, Option<Value>)> {
    let probabilities = |answer: &'_ Value| {
        let given = answer.pointer("/answers/answer/probabilities").and_then(Value::as_object);
        given.filter(|given| given.values().any(|p| number(p).is_some())).cloned().ok_or_else(no_answer)
    };
    let (first, second) = (probabilities(forward)?, probabilities(reversed)?);
    let averages: Vec<f64> = (0..count).map(|i| {
        figure(first.get(&format!("image_{}", i + 1))) / 2.0 + figure(second.get(&format!("image_{}", count - i))) / 2.0
    }).collect();
    let best = (0..count).fold(0, |best, i| if averages[i] > averages[best] { i } else { best });
    let table: Map<String, Value> = averages.iter().enumerate().map(|(i, p)| (format!("image_{}", i + 1), json_number(*p))).collect();
    let costs = [forward, reversed].map(|answer| answer.pointer("/usage/cost").and_then(Value::as_f64));
    let cost = match costs {
        [Some(a), Some(b)] => Some(json_number(a + b)),
        _ => None,
    };
    let answer = json!({
        "type": "choice", "choice": format!("image_{}", best + 1), "confidence": json_number(averages[best]), "probabilities": table,
    });
    Ok((answer, cost))
}

/// The text an answer comes down to, the index of the picture it is about,
/// and the details that the `decision` output lists.
fn read_answer(mode: Mode, answer: &Value, question: &Value) -> (String, usize, Vec<(String, Value)>) {
    let probability = |key: &str| figure(answer["probabilities"].get(key));
    let row = |label: String, p: f64, win: bool| json!({ "label": label, "p": json_number(p), "win": win });
    let confidence = answer.get("confidence").map(|confidence| ("confidence".to_owned(), confidence.clone()));
    let choice = value_text(&answer["choice"]);
    let criteria = &question["criteria"];
    let labels = || criteria.as_object().into_iter().flat_map(Map::keys);
    let rows = |rows: Vec<Value>| ("rows".to_owned(), Value::Array(rows));
    match mode {
        Mode::Pick => {
            let picked = choice.strip_prefix("image_").and_then(|number| number.parse().ok()).unwrap_or(1_usize).max(1);
            let table = labels().enumerate().map(|(i, key)| row(format!("image {}", i + 1), probability(key), *key == choice)).collect();
            let detail = [rows(table), ("pick".into(), json!(picked))].into_iter().chain(confidence).collect();
            (format!("image {picked}"), picked - 1, detail)
        }
        Mode::Choose => {
            let table = labels().map(|key| row(key.clone(), probability(key), *key == choice)).collect();
            (choice.clone(), 0, [rows(table)].into_iter().chain(confidence).collect())
        }
        Mode::Score => {
            // The model counts levels from zero, people from one. Halves
            // round up, as in the editor.
            let score = figure(answer.get("score")) + 1.0;
            let levels = criteria.as_array().map(Vec::as_slice).unwrap_or_default();
            // By position: a list, or an object with the keys 0, 1, 2.
            let chance = |i: usize| answer["probabilities"].as_array().map_or_else(|| probability(&i.to_string()), |list| figure(list.get(i)));
            let chances: Vec<f64> = (0..levels.len()).map(chance).collect();
            let top = (0..levels.len()).fold(0, |top, i| if chances[i] > chances[top] { i } else { top });
            let table = levels.iter().enumerate().map(|(i, level)| row(format!("{} · {}", i + 1, value_text(level)), chances[i], i == top)).collect();
            let detail = [rows(table), ("score".into(), json_number(score)), ("levels".into(), json!(levels.len()))];
            (number_text((score * 100.0 + 0.5).floor() / 100.0), 0, detail.into_iter().chain(confidence).collect())
        }
        Mode::YesNo => {
            let yes = figure(answer.get("noul")).clamp(0.0, 1.0);
            let table = vec![row("yes".into(), yes, yes >= 0.5), row("no".into(), 1.0 - yes, yes < 0.5)];
            (if yes >= 0.5 { "yes" } else { "no" }.into(), 0, vec![rows(table), ("yes".into(), json_number(yes))])
        }
    }
}
