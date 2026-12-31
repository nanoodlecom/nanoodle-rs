//! Local recipes for Game. The shared maker page owns the trained networks.

use crate::spec::Kind;
use crate::unset::js_trim;
use crate::{ErrorCode, NanoodleError, Node, Result};
use serde_json::{json, Value};

/// Game input and the only step allowed to supply it.
pub(crate) const NETWORKS: [(&str, &str); 3] = [
    ("collision", "collisionnet"),
    ("effects", "effectsnet"),
    ("steering", "steeringnet"),
];

pub(crate) fn step_for(port: &str) -> Option<&'static str> {
    NETWORKS.into_iter().find(|(name, _)| *name == port).map(|(_, ty)| ty)
}

pub(crate) fn is_step(ty: &str) -> bool {
    NETWORKS.iter().any(|(_, kind)| *kind == ty)
}

/// Validate every known setting. A field still waiting for its wire is
/// checked once the step runs, even if it has a stored value.
pub(crate) fn recipe(node: &Node, pending: &[&str]) -> Result<Value> {
    let spec = node.spec().expect("registered Game network");
    let (port, _) = NETWORKS.into_iter().find(|(_, ty)| *ty == node.ty).expect("Game input");
    let mut recipe = json!({"version": 1, "kind": port});
    let invalid = |why: String| NanoodleError::with_code(ErrorCode::InvalidInput, format!("{}: {why}", spec.title));
    for field in &spec.settings {
        if pending.contains(&field.field) { continue; }
        let value = node.fields.get(field.field)
            .filter(|v| !v.is_null() && v.as_str().is_none_or(|s| !js_trim(s).is_empty()))
            .or(field.default).expect("Game network setting has a default");
        let text = value.as_str().map(js_trim);
        let result = if field.kind == Kind::Select {
            let Some(style) = text.filter(|style| field.options.contains(style)) else {
                let (last, rest) = field.options.split_last().expect("Game network styles");
                return Err(invalid(format!("choose {} or {last}", rest.join(", "))));
            };
            Value::from(style)
        } else {
            // Integer strings contain ASCII decimal digits only.
            let max = field.max.expect("Game network setting has a maximum");
            let number = match text {
                Some(s) if s.bytes().all(|c| c.is_ascii_digit()) => s.parse::<u16>().ok().map(f64::from),
                _ => value.as_f64(),
            };
            let Some(n) = number.filter(|n| (0.0..=max).contains(n) && n.fract() == 0.0) else {
                return Err(invalid(format!("{} must be a whole number from 0 to {max}", field.field)));
            };
            Value::from(n as u16)
        };
        recipe[field.field] = result;
    }
    Ok(recipe)
}
