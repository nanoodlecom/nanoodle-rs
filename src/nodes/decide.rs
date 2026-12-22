//! The Decide step.

use crate::client::reported_usd;
use crate::errors::{NodeError, NodeResult};
use crate::*;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

/// Wired image ports (img1, img2, …) in numeric order — JS collectPorts(IMG_PORT_RE).
pub(crate) fn collect_img_ports(inputs: &HashMap<String, Value>) -> Vec<String> {
    let mut ports: Vec<(u32, &String)> = inputs
        .iter()
        .filter_map(|(k, v)| {
            let rest = k.strip_prefix("img")?;
            if rest.is_empty() || rest.bytes().all(|b| b.is_ascii_digit()) {
                if let Value::String(s) = v {
                    if !s.is_empty() {
                        return Some((rest.parse().unwrap_or(1), s));
                    }
                }
            }
            None
        })
        .collect();
    ports.sort_by_key(|(n, _)| *n);
    ports.into_iter().map(|(_, s)| s.clone()).collect()
}

pub(crate) fn decide_lines(s: &str) -> Vec<String> {
    s.split('\n').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()
}

pub(crate) fn branch_decider(node: &Node) -> bool {
    node.ty == "decide" && node.fields.get("branch").and_then(Value::as_bool) == Some(true)
}

pub(crate) fn run_decide(
    node: &Node,
    inputs: &HashMap<String, Value>,
    ctx: &Ctx,
) -> std::result::Result<NodeOutcome, NodeError> {
    let f = &node.fields;
    let mode_raw = node.field_str("mode").unwrap_or_default();
    let branching = branch_decider(node);
    let mode = if branching {
        "yesno"
    } else {
        match mode_raw.as_str() {
            "choose" | "score" | "yesno" => mode_raw.as_str(),
            _ => "pick",
        }
    };
    let text = input_text(inputs, "text").unwrap_or_default().trim().to_string();
    let imgs = collect_img_ports(inputs);
    let question = node.field_str("question").unwrap_or_default();
    let question = if question.trim().is_empty() {
        match mode {
            "pick" => "Which image best matches the brief?",
            "choose" => "Which label fits best?",
            "score" => "How good is it?",
            _ => "Is it good enough to use?",
        }
        .to_string()
    } else {
        question.trim().to_string()
    };
    // question object
    let q: Value = match mode {
        "pick" => {
            if imgs.len() < 2 {
                return Err(NodeError::from(NanoodleError(
                    "pick needs at least two images — wire 2 or more into the image ports".into(),
                )));
            }
            let mut criteria = Map::new();
            for i in 1..=imgs.len() {
                criteria.insert(format!("image_{}", i), json!(format!("image {}", i)));
            }
            json!({ "type": "choice", "instructions": question, "criteria": criteria })
        }
        "choose" => {
            let mut labels: Vec<String> = Vec::new();
            for l in decide_lines(&node.field_str("options").unwrap_or_default()) {
                if !labels.contains(&l) {
                    labels.push(l);
                }
            }
            if labels.len() < 2 {
                return Err(NodeError::from(NanoodleError(
                    "add at least two labels to choose from (one per line)".into(),
                )));
            }
            if labels.len() > 255 {
                return Err(NodeError::from(NanoodleError("too many labels — 255 at most".into())));
            }
            let mut criteria = Map::new();
            for l in &labels {
                criteria.insert(l.clone(), Value::Null);
            }
            json!({ "type": "choice", "instructions": question, "criteria": criteria })
        }
        "score" => {
            let levels_raw = node.field_str("levels").unwrap_or_default();
            let levels = if levels_raw.trim().is_empty() {
                decide_lines("poor\nokay\ngood\ngreat")
            } else {
                decide_lines(&levels_raw)
            };
            if levels.len() < 2 || levels.len() > 10 {
                return Err(NodeError::from(NanoodleError(
                    "the scale needs 2 to 10 levels, worst first (one per line)".into(),
                )));
            }
            json!({ "type": "score", "instructions": question, "criteria": levels })
        }
        _ => json!({ "type": "noul", "instructions": question }),
    };
    if text.is_empty() && imgs.is_empty() && node.field_str("question").unwrap_or_default().trim().is_empty() {
        return Err(NodeError::from(NanoodleError("nothing to judge — wire text or an image into Decide".into())));
    }
    let model = mdl(node)?;
    // Image limits + fitting (JS decideRun): no catalog row → permissive
    // launch limits; a catalog row WITH decision_input decides — no
    // image_input means the model can't see images at all.
    let sent: Vec<String> = if imgs.is_empty() {
        Vec::new()
    } else {
        let item = ctx
            .catalog
            .as_ref()
            .and_then(|c| cat_item(c, "chat", &model));
        let di = item
            .as_ref()
            .and_then(|it| it.get("decision_input"))
            .filter(|v| !v.is_null());
        let lim: Option<(usize, i64, usize)> = match di {
            None => Some((4, 512, 240000)),
            Some(di) => {
                let sees = matches!(di.get("image_input"), Some(v) if !matches!(v, Value::Bool(false)));
                if !sees {
                    None
                } else {
                    let l = di.get("image_limits");
                    let get = |k: &str, dflt: i64| -> i64 {
                        l.and_then(|l| l.get(k))
                            .and_then(|v| v.as_f64())
                            .filter(|n| *n > 0.0)
                            .map(|n| n as i64)
                            .unwrap_or(dflt)
                    };
                    Some((get("maxImages", 4) as usize, get("maxDimension", 512), get("maxEncodedBytes", 240000) as usize))
                }
            }
        };
        let (max_images, max_dim, max_bytes) = match lim {
            None => {
                return Err(NodeError::from(NanoodleError(
                    "this decision model can't see images — pick one that can (e.g. PPLX Decider or Clef)".into(),
                )))
            }
            Some(l) => l,
        };
        if imgs.len() > max_images {
            return Err(NodeError::from(NanoodleError(format!(
                "this decision model takes at most {} images — unwire the extras",
                max_images
            ))));
        }
        let budget = (max_bytes as f64 * 0.95 / imgs.len() as f64).floor() as usize;
        let mut fitted = Vec::with_capacity(imgs.len());
        for u in &imgs {
            fitted.push(local_media::fit_image_jpeg(u, max_dim, budget)?);
        }
        fitted
    };
    let state_for = |ordered: &[String]| -> Value {
        if ordered.is_empty() {
            return json!(text);
        }
        let mut parts: Vec<Value> = Vec::new();
        if !text.is_empty() {
            parts.push(json!(text));
        }
        for (i, u) in ordered.iter().enumerate() {
            if ordered.len() > 1 {
                parts.push(json!(format!("image_{}:", i + 1)));
            }
            parts.push(json!({ "type": "image_url", "image_url": { "url": u } }));
        }
        Value::Array(parts)
    };
    let send = |state: Value| -> NodeResult<(Value, Option<f64>)> {
        let body = json!({ "model": model, "state": state, "questions": { "answer": q } });
        let (j, c) = ctx.post_billed_json("/api/v1/decisions", &body)?;
        // Standard cost extraction first (same as every other family); the
        // decisions API also reports usage.cost — keep it as a fallback.
        // (Was: usage.cost only, which silently dropped top-level cost.)
        let cost = c.or_else(|| {
            j.get("usage").and_then(|u| u.get("cost")).filter(|v| v.is_number()).and_then(reported_usd)
        });
        Ok((j, cost))
    };
    let _ = f;
    let (ans, cost, out_text, out_image) = match mode {
        "pick" => {
            // ask in order and reversed, average the probabilities back (JS decideRun)
            let fwd: Vec<String> = sent.clone();
            let rev: Vec<String> = sent.iter().rev().cloned().collect();
            let (j1, c1) = send(state_for(&fwd))?;
            // A failed second send still billed the first (JS onCost per send).
            let (j2, c2) = send(state_for(&rev))
                .map_err(|mut e| {
                    if let Some(first_cost) = c1 {
                        e.cost = Some(first_cost + e.cost.unwrap_or_default());
                    }
                    e
                })?;
            let probs_of = |j: &Value| -> Map<String, Value> {
                j.pointer("/answers/answer/probabilities")
                    .and_then(|p| p.as_object())
                    .cloned()
                    .unwrap_or_default()
            };
            let p1 = probs_of(&j1);
            let p2 = probs_of(&j2);
            let n = imgs.len();
            let mut sums = vec![0.0f64; n];
            for (k, orig) in (0..n).enumerate() {
                sums[orig] += p1.get(&format!("image_{}", k + 1)).and_then(|v| v.as_f64()).unwrap_or(0.0) / 2.0;
            }
            for (k, orig) in (0..n).rev().enumerate() {
                sums[orig] += p2.get(&format!("image_{}", k + 1)).and_then(|v| v.as_f64()).unwrap_or(0.0) / 2.0;
            }
            let mut best = 0usize;
            for i in 1..n {
                if sums[i] > sums[best] {
                    best = i;
                }
            }
            let cost = match (c1, c2) {
                (Some(a), Some(b)) => Some(a + b),
                _ => None,
            };
            (
                j1,
                cost,
                format!("image {}", best + 1),
                imgs.get(best).cloned().unwrap_or_default(),
            )
        }
        _ => {
            let (j, c) = send(state_for(&sent))?;
            if branching {
                let answer = j.pointer("/answers/answer").unwrap_or(&Value::Null);
                let probability = answer.get("noul").and_then(Value::as_f64)
                    .filter(|p| (0.0..=1.0).contains(p));
                let Some(yes) = probability.filter(|_| answer.get("type").and_then(Value::as_str) == Some("noul")) else {
                    return Err(NodeError {
                        message: "Decide needs a valid yes/no answer to select a branch".into(),
                        cost: c,
                    });
                };
                let branch = if yes >= 0.5 { "yes" } else { "no" };
                let mut out = Map::new();
                out.insert("text".into(), json!(branch));
                out.insert("image".into(), json!(imgs.first().cloned().unwrap_or_default()));
                out.insert("decision".into(), json!({ "branch": branch, "mode": "yesno", "yes": yes }));
                out.insert(branch.into(), json!(if text.is_empty() { branch } else { &text }));
                return Ok(NodeOutcome::Done(out, c));
            }
            let ans = j
                .pointer("/answers/answer")
                .cloned()
                .ok_or_else(|| NodeError { message: "the decision model returned no answer".into(), cost: c })?;
            let (t, im) = match mode {
                "choose" => (
                    ans.get("choice").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    imgs.first().cloned().unwrap_or_default(),
                ),
                "score" => {
                    let sc = ans.get("score").and_then(|v| v.as_f64()).unwrap_or(0.0) + 1.0;
                    let rounded = (sc * 100.0).round() / 100.0;
                    let t = if rounded == rounded.trunc() {
                        format!("{}", rounded as i64)
                    } else {
                        format!("{}", rounded)
                    };
                    (t, imgs.first().cloned().unwrap_or_default())
                }
                _ => {
                    // yesno
                    let py = ans.get("noul").and_then(|v| v.as_f64()).unwrap_or(0.0).clamp(0.0, 1.0);
                    let t = if py >= 0.5 { "yes" } else { "no" }.to_string();
                    let mut out = Map::new();
                    out.insert("text".into(), json!(t));
                    out.insert("image".into(), json!(imgs.first().cloned().unwrap_or_default()));
                    let gate = matches!(node.fields.get("gate"), Some(Value::Bool(true)))
                        || node.field_str("gate").as_deref() == Some("true");
                    if gate && py < 0.5 {
                        return Ok(NodeOutcome::Gated(out, c));
                    }
                    return Ok(NodeOutcome::Done(out, c));
                }
            };
            (j, c, t, im)
        }
    };
    let _ = ans;
    let mut out = Map::new();
    out.insert("text".into(), json!(out_text));
    out.insert("image".into(), json!(out_image));
    Ok(NodeOutcome::Done(out, cost))
}
