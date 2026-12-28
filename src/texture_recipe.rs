//! Texture maker recipes. The editor keeps one beside the picture of an Image
//! input, and a share link carries only the recipe.

use crate::public_link::saved_link;
use crate::values::{is_blank, json_number};
use crate::Node;
use serde_json::{Map, Value};

/// A valid recipe in its plain form. The same check as in
/// `page-assets/texture/recipe.mjs`, which cannot be asked before a browser
/// runs.
pub(crate) fn texture_recipe(recipe: &Value) -> Option<Value> {
    let number = |key: &str| recipe.get(key).filter(|value| value.is_number()).and_then(Value::as_f64);
    let whole = |key: &str, max: f64| number(key).filter(|x| x.fract() == 0.0 && (0.0..=max).contains(x)).map(json_number);
    let part = |key: &str, max: f64| number(key).filter(|x| (0.0..=max).contains(x)).map(json_number);
    let version = number("v")?;
    let has_surface = match version {
        1.0 => false,
        2.0 | 3.0 => true,
        _ => return None,
    };
    let material = |key: &str| whole(key, 1023.0).or_else(|| recipe.get(key).filter(|code| has_surface && is_code(code)).cloned());
    let a = material("a")?;
    let none = Value::from(-1);
    let b = if number("b") == Some(-1.0) { none } else { material("b").map(|b| if b == a { none } else { b })? };

    let mut plain = Map::from_iter([("v".to_owned(), json_number(version)), ("a".into(), a), ("b".into(), b)]);
    let amounts: &[(&str, f64)] = if has_surface { &[("pattern", 1.0), ("surface", 1.0), ("wear", 3.0)] } else { &[("mix", 1.0)] };
    for (key, max) in amounts {
        plain.insert((*key).to_owned(), part(key, *max)?);
    }
    plain.insert("seed".into(), whole("seed", 4_294_967_295.0)?);
    plain.insert("size".into(), whole("size", 1024.0).filter(|size| [256, 512, 1024].iter().any(|known| size == known))?);
    Some(plain.into())
}

/// Can a QR code be grown out of this recipe? It needs no seed and no size,
/// which belong to a picture of the texture alone.
pub(crate) fn is_texture_mix(recipe: &Map<String, Value>) -> bool {
    let is_part = |value: Option<&Value>, max: f64| value.filter(|value| value.is_number()).and_then(Value::as_f64).is_some_and(|x| (0.0..=max).contains(&x));
    let is_material = |value: &Value| {
        value.is_number() && value.as_f64().is_some_and(|row| row.fract() == 0.0 && (0.0..1024.0).contains(&row)) || is_code(value)
    };
    let given = |key: &str| recipe.get(key).filter(|value| !value.is_null());
    let blend = |key: &str| is_part(given(key).or(recipe.get("mix")), 1.0);
    let is_second = |second: &Value| is_material(second) && blend("pattern") && blend("surface");
    recipe.get("a").is_some_and(is_material)
        && recipe.get("b").is_none_or(|second| second.as_f64() == Some(-1.0) || is_second(second))
        && given("wear").is_none_or(|wear| is_part(Some(wear), 3.0))
}

/// A material of the writer's own: 32 bytes in base64url, once or twice.
fn is_code(value: &Value) -> bool {
    let Some(text) = value.as_str() else { return false };
    let is_half = |part: &[u8]| part.len() == 43 && b"AEIMQUYcgkosw048".contains(&part[42])
        && part.iter().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(b));
    matches!(text.len(), 43 | 86) && text.as_bytes().chunks(43).all(is_half)
}

/// The field of an Image, Audio or Video input without a file, and what
/// stands for the saved one: its public link or, of a picture, its recipe.
pub(crate) fn saved_file(node: &Node) -> Option<(&'static str, Value)> {
    let is_empty = node.ty == "upload" && is_blank(node.fields.get("image"));
    let recipe = || node.fields.get("texture").filter(|_| is_empty).and_then(texture_recipe).map(|recipe| ("image", recipe));
    saved_link(node).or_else(recipe)
}
