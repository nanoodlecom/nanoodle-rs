//! Steps that only pass on or join stored values.

use crate::{value_text, NanoodleError, Node};
use serde_json::{json, Map, Value};
use std::collections::HashMap;

pub(crate) fn run_local_node(
    node: &Node,
    inputs: &HashMap<String, Value>,
) -> std::result::Result<Map<String, Value>, NanoodleError> {
    let mut out = Map::new();
    match node.ty.as_str() {
        "text" => {
            out.insert("text".into(), json!(node.field_str("text").unwrap_or_default()));
        }
        "upload" | "aupload" | "vupload" | "mupload" => {
            let (key, label) = match node.ty.as_str() {
                "upload" => ("image", "no image — this Image input has no image"),
                "aupload" => ("audio", "no audio — this Audio input has no clip"),
                "vupload" => ("video", "no video — this Video input has no clip"),
                _ => ("model", "no 3D file — drop a .glb first"),
            };
            let v = node.field_str(key).unwrap_or_default();
            if v.is_empty() {
                if node.optional() {
                    out.insert(key.into(), json!(""));
                } else {
                    return Err(NanoodleError(label.into()));
                }
            } else {
                out.insert(key.into(), json!(v));
            }
        }
        "choice" => {
            let opts: Vec<String> = node
                .field_str("options")
                .unwrap_or_default()
                .split('\n')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            let sel = node.field_str("selected");
            let val = match &sel {
                Some(s) if opts.iter().any(|o| o == s) => s.clone(),
                _ => opts.first().cloned().unwrap_or_default(),
            };
            if val.is_empty() {
                return Err(NanoodleError("no options — this Choice has no options to pick from".into()));
            }
            out.insert("text".into(), json!(val));
        }
        "join" => {
            let sep_raw = node.field_str("sep").unwrap_or_else(|| " ".to_string());
            let sep = sep_raw.replace("\\n", "\n");
            let parts: Vec<String> = ["a", "b"]
                .iter()
                .filter_map(|p| inputs.get(*p))
                .map(value_text)
                .filter(|s| !s.is_empty())
                .collect();
            out.insert("text".into(), json!(parts.join(&sep)));
        }
        other => {
            return Err(NanoodleError(format!(
                "node type '{}' is not implemented in nanoodle-rs slice 1",
                other
            )));
        }
    }
    Ok(out)
}
