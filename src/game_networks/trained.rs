//! The saved network format in the shared maker's trainnet/network.mjs.
//! Check the data without running the program or putting it in a prompt.

use crate::media::b64_decode;
use crate::motion_plan::longer_than;
use crate::unset::js_space;
use crate::{json_text, ErrorCode, NanoodleError, Result};
use serde_json::Value;
use std::collections::BTreeMap;

const INVALID: &str = "this is not a network from Train Network, or it was changed. Connect the network output of Train Network";
const MOST: usize = 4;

/// Game receives trained, trained2, …; Train Network can edit one saved network.
pub(crate) fn accepts(ty: &str, port: &str) -> bool {
    ty == "game" && super::is_trained(port) || ty == "trainnet" && port == "network"
}

/// A certain Train Network output takes a slot before its text exists.
/// Count distinct occupied ports, not the largest suffix or repeated wires.
pub(crate) fn check<'a>(ty: &str, inputs: impl Iterator<Item = (&'a str, Option<&'a str>)>) -> Result<()> {
    let mut ports = BTreeMap::new();
    for (port, text) in inputs {
        if !accepts(ty, port) || text == Some("") {
            continue;
        }
        ports.insert(port, text);
        if ports.len() > MOST {
            return Err(NanoodleError::with_code(ErrorCode::InvalidInput, format!("A game takes at most {MOST} trained networks.")));
        }
    }
    for text in ports.into_values().flatten() {
        if valid(text, ty == "trainnet").is_none() {
            return Err(NanoodleError::with_code(ErrorCode::InvalidInput, INVALID));
        }
    }
    Ok(())
}

fn require(condition: bool) -> Option<()> {
    condition.then_some(())
}

fn whole(value: &Value, min: usize, max: usize) -> Option<usize> {
    let n = value.as_f64()?;
    require(n.fract() == 0.0 && (min as f64..=max as f64).contains(&n))?;
    Some(n as usize)
}

fn name(value: &Value) -> Option<&str> {
    let text = value.as_str()?;
    require(text.len() <= 20 && text.as_bytes().first()?.is_ascii_lowercase()
        && text.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && !matches!(text, "seed" | "constructor" | "prototype"))?;
    Some(text)
}

fn color(value: &Value) -> bool {
    value.as_str().and_then(|s| s.strip_prefix('#')).is_some_and(|hex|
        matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Text must already be the plain, single-line form the maker would keep.
fn words(value: &Value, limit: usize) -> Option<&str> {
    let text = value.as_str()?;
    let forbidden = |c: char| c != ' ' && js_space(c) || matches!(c,
        '\0'..='\x1f' | '\x7f'..='\u{9f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '<' | '>' | '\x60');
    require(!longer_than(text, limit) && !text.starts_with(' ') && !text.ends_with(' ') && !text.contains("  ") && !text.contains(forbidden))?;
    Some(text)
}

fn bytes(value: &Value, length: usize) -> Option<Vec<u8>> {
    let text = value.as_str()?;
    require(text.len() == length.div_ceil(3) * 4 && !text.bytes().any(|b| b.is_ascii_whitespace()))?;
    b64_decode(text).ok().filter(|data| data.len() == length)
}

fn numbers(value: &Value, count: usize) -> Option<()> {
    let data = bytes(value, count * 4)?;
    require(data.as_chunks::<4>().0.iter().all(|chunk| f32::from_le_bytes(*chunk).abs() < 1e4))
}

fn table(value: &Value, rows: usize, columns: usize, bias: bool) -> Option<()> {
    bytes(&value["data"], rows * columns)?;
    numbers(&value["scale"], rows)?;
    if bias { numbers(&value["bias"], rows)?; }
    Some(())
}

fn valid(text: &str, edit: bool) -> Option<()> {
    require(!longer_than(text, 1_199_999))?;
    let n = json_text::parse(text).ok()?;
    require(n["nanoodle"] == "trained-network" && n["version"].as_f64()? == 1.0 && n["size"].as_f64()? == 32.0)?;
    let frames = whole(&n["frames"], 1, 8)?;
    require(matches!(frames, 1 | 8))?;
    let rows = whole(&n["rows"], 8, 1024)?;
    let code = whole(&n["code"], 4, 48)?;
    require((0.1..=20.0).contains(&n["seconds"].as_f64()?))?;
    let values = n["values"].as_array()?;
    require((1..=4).contains(&values.len()))?;
    for (index, value) in values.iter().enumerate() {
        name(value)?;
        require(!values[..index].contains(value))?;
    }
    let colors = n["colors"].as_array()?;
    if values[0] == "red" {
        require(colors.is_empty() && matches!(values.len(), 3 | 4)
            && values.iter().zip(["red", "green", "blue", "alpha"]).all(|(v, expected)| v == expected))?;
    } else {
        require((2..=8).contains(&colors.len()) && colors.iter().all(color))?;
    }
    let wrap = n["wrap"].as_array()?;
    require(wrap.len() == 2 && wrap.iter().all(Value::is_boolean) && n["loop"].is_boolean() && n["smooth"].is_boolean())?;
    require(!words(&n["title"], 60)?.is_empty())?;
    words(&n["summary"], 300)?;
    words(&n["use"], 900)?;
    let traits = n["traits"].as_array()?;
    require(traits.len() <= 4)?;
    for (index, item) in traits.iter().enumerate() {
        let key = name(&item["name"])?;
        require(!traits[..index].iter().any(|other| other["name"] == key))?;
        words(&item["about"], 120)?;
    }
    bytes(&n["known"], rows * traits.len())?;
    table(&n["particles"], rows, code, false)?;

    // A 32-pixel network starts at 4 × 4 and doubles three times.
    let widths = n["widths"].as_array()?;
    let layers = n["layers"].as_array()?;
    require(widths.len() == 4 && layers.len() == 5)?;
    let mut columns = code;
    for (index, width) in widths.iter().enumerate() {
        let width = whole(width, 4, 96)?;
        table(&layers[index], if index == 0 { width * 16 } else { width }, columns, true)?;
        columns = width * 9;
    }
    table(&layers[4], frames * values.len(), columns, true)?;
    if edit {
        let source = n["source"].as_str()?;
        require(!source.is_empty() && !longer_than(source, 60_000))?;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::b64_encode;
    use serde_json::json;

    fn zeros(length: usize) -> String { b64_encode(&vec![0; length]) }

    fn layer(rows: usize, columns: usize) -> Value {
        json!({"data":zeros(rows * columns), "scale":zeros(rows * 4), "bias":zeros(rows * 4)})
    }

    fn sample() -> Value {
        json!({
            "nanoodle":"trained-network", "version":1, "title":"Tide", "summary":"A tile", "use":"A path",
            "values":["height"], "colors":["#124","#ffaa33ff"], "frames":1, "seconds":1, "loop":false, "size":32,
            "wrap":[false,false], "smooth":true, "traits":[{"name":"lift","about":"Height"}],
            "widths":[4,4,4,4], "code":4, "rows":8,
            "layers":[layer(64,4), layer(4,36), layer(4,36), layer(4,36), layer(1,36)],
            "particles":{"data":zeros(32),"scale":zeros(32)}, "known":zeros(8),
        })
    }

    #[test]
    fn sparse_ports_count_once_and_source_is_only_needed_for_editing() {
        let mut n = sample();
        let text = n.to_string();
        let ports = [("trained", Some(text.as_str())), ("trained1", None), ("trained99", None), ("trained0", None),
            ("trained99", None), ("trained3", Some("")), ("voice", Some("a recipe"))];
        check("game", ports.into_iter()).unwrap();
        let fifth = check("game", ports.into_iter().chain([("trained6", Some(text.as_str()))])).unwrap_err();
        assert!(fifth.message.contains("at most 4"));
        assert!(valid(&text, true).is_none());
        n["source"] = json!("🌊".repeat(30_000));
        assert!(valid(&n.to_string(), true).is_some());
        n["source"] = json!("🌊".repeat(30_000) + "x");
        assert!(valid(&n.to_string(), true).is_none());
        assert!(valid(&n.to_string(), false).is_some());
    }

    #[test]
    fn editing_a_local_game_counts_saved_and_new_port_names_together() {
        if crate::chromium::missing().is_some() { return; }
        let trained = json!({"trained":sample(), "trained2":sample(), "trained3":sample(), "trained4":sample()});
        let header = r#"<!doctype html><meta http-equiv="Content-Security-Policy" content=""><script id="nanoodle-files">window.art={};</script>"#;
        let tag = r#"<script id="nanoodle-files-networks">window.kitNetwork=(()=>{const settings={};const trained="#;
        let page = format!("{header}{tag}{trained};throw Error('do not play');}})();</script>");
        crate::makers::check_game_networks(&page, &["trained2"]).unwrap();
        let data = format!("data:text/html;base64,{}", b64_encode(page.as_bytes()));
        let error = crate::makers::check_game_networks(&data, &["trained5"]).unwrap_err();
        assert_eq!(error.code, Some(ErrorCode::InvalidInput));
        assert!(error.message.contains("at most 4 trained networks"), "{error}");
    }

    #[test]
    fn check_shapes_plain_metadata_and_float_bounds() {
        let mut n = sample();
        for (field, value) in [
            ("/version", json!("1")), ("/title", json!("🌊".repeat(31))), ("/use", json!("a  b")),
            ("/summary", json!("<tag>")), ("/traits/0/name", json!("seed")), ("/colors/0", json!("#xx0")),
            ("/frames", json!(2)), ("/rows", json!(8.1)), ("/values", json!(["x","x"])),
            ("/widths/0", json!(5)), ("/layers/4/scale", json!(b64_encode(&f32::NAN.to_le_bytes()))),
            ("/layers/4/bias", json!(b64_encode(&(-1e4f32).to_le_bytes()))),
            ("/particles/data", json!(zeros(31))), ("/known", json!("************")),
        ] {
            let mut damaged = n.clone();
            *damaged.pointer_mut(field).unwrap() = value;
            assert!(valid(&damaged.to_string(), false).is_none(), "{field}");
        }
        n["values"] = json!(["red","green","blue","alpha"]);
        n["colors"] = json!([]);
        n["traits"] = json!([]);
        n["known"] = json!("");
        n["frames"] = json!(8);
        n["layers"][4] = layer(32, 36);
        assert!(valid(&n.to_string(), false).is_some());
        n["values"] = json!(["red","blue","green","alpha"]);
        assert!(valid(&n.to_string(), false).is_none());
    }
}
