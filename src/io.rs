//! The inputs a graph asks its user for, and the names of its inputs and outputs.

use crate::{Graph, Node};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// not used yet and not reserved for another owner, compared
/// case-insensitively. `reserved` holds every lowercase key set aside (for
/// outputs: the sinks' node ids, so a display name can never shadow an id
/// key) and `owned` the one among them the current entry may take (its own
/// id, unless another sink's id differs from it only in case).
/// `hints` caches, per lowercase base, the first suffix that is neither used
/// nor reserved at all: keys are only ever added to `used` and `reserved` is
/// fixed during a derivation, so every suffix below the hint stays blocked.
/// Keying it by the lowercase base matters: names that differ only in case
/// share one key sequence, and probing each from the start made thousands
/// of them quadratic. A key reserved for this entry may lie below the hint,
/// so it is checked separately.
pub(crate) fn unique_key(
    base: &str,
    used: &mut HashSet<String>,
    reserved: &HashSet<String>,
    owned: Option<&str>,
    hints: &mut HashMap<String, usize>,
) -> String {
    let lower = base.to_lowercase();
    let candidate = |suffix: usize| if suffix == 1 { base.to_string() } else { format!("{base} {suffix}") };
    let mut suffix = hints.get(&lower).copied().unwrap_or(1);
    loop {
        let key = candidate(suffix).to_lowercase();
        if !used.contains(&key) && !reserved.contains(&key) {
            break;
        }
        suffix += 1;
    }
    hints.insert(lower.clone(), suffix);
    if let Some(own) = owned.filter(|own| !used.contains(*own)) {
        let own_suffix = if own == lower {
            Some(1)
        } else {
            own.strip_prefix(lower.as_str())
                .and_then(|tail| tail.strip_prefix(' '))
                .filter(|tail| !tail.starts_with('0') && tail.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|tail| tail.parse::<usize>().ok())
                .filter(|s| *s >= 2)
        };
        if let Some(s) = own_suffix.filter(|s| *s < suffix && candidate(*s).to_lowercase() == own) {
            suffix = s;
        }
    }
    let key = candidate(suffix);
    used.insert(key.to_lowercase());
    key
}

/// One derived user input (JS io.mjs deriveInputs).
pub(crate) struct InputEntry {
    pub(crate) key: String,
    pub(crate) node_id: String,
    pub(crate) field: String,
    pub(crate) optional: bool,
    pub(crate) def: Option<Value>,
}

/// (field, label, optional, spec default) per type — JS INPUT_SPECS.
pub(crate) fn input_specs(ty: &str) -> &'static [(&'static str, &'static str, bool, Option<&'static str>)] {
    match ty {
        "text" => &[("text", "Text", false, None)],
        "upload" => &[("image", "Image", false, None)],
        "aupload" => &[("audio", "Audio", false, None)],
        "vupload" => &[("video", "Video", false, None)],
        "mupload" => &[("model", "3D file", false, None)],
        "llm" => &[
            ("prompt", "Prompt", false, None),
            ("system", "System prompt", true, Some("You are a helpful, concise assistant.")),
        ],
        "image" => &[("prompt", "Image prompt", false, None)],
        "tvideo" => &[("prompt", "Video prompt", false, None)],
        "music" => &[("prompt", "Style / prompt", false, None)],
        "remix" => &[("prompt", "Style / direction", false, None)],
        "tts" => &[("prompt", "Text to speak", false, None)],
        "model3d" => &[("prompt", "3D prompt", true, None)],
        "endpoint" => &[("prompt", "Prompt", false, None)],
        _ => &[],
    }
}

pub(crate) fn flag_is_true(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(true)) => true,
        Some(Value::String(s)) => s == "true",
        _ => false,
    }
}

/// JS io.mjs deriveInputs: INPUT_SPECS fields not fed by a wire, plus the
/// inpaint / choice special cases, each with a unique friendly key.
pub(crate) fn derive_inputs(graph: &Graph) -> Vec<InputEntry> {
    // One pass over the wires, so per-node questions do not rescan every link.
    let wired: HashSet<(&str, &str)> =
        graph.links.iter().map(|l| (l.to_node.as_str(), l.to_port.as_str())).collect();
    let fed = |id: &str, port: &str| wired.contains(&(id, port));
    struct Raw {
        node_id: String,
        field: String,
        label: String,
        optional: bool,
        def: Option<Value>,
    }
    let mut raw: Vec<Raw> = Vec::new();
    let mk = |raw: &mut Vec<Raw>, n: &Node, field: &str, label: &str, optional: bool, spec_def: Option<&str>| {
        let cur = n.fields.get(field);
        let def = match cur {
            Some(v) if !matches!(v, Value::Null) && !(matches!(v, Value::String(s) if s.is_empty())) => Some(v.clone()),
            _ => spec_def.map(|s| Value::String(s.to_string())),
        };
        raw.push(Raw {
            node_id: n.id.clone(),
            field: field.to_string(),
            label: label.to_string(),
            optional: optional || flag_is_true(n.fields.get("optional")),
            def,
        });
    };
    for n in &graph.nodes {
        if n.unknown || flag_is_true(n.fields.get("locked")) {
            continue;
        }
        if n.ty == "inpaint" {
            if !fed(&n.id, "prompt") {
                mk(&mut raw, n, "prompt", "What to paint in", false, None);
            }
            let img_fed = fed(&n.id, "image");
            let mask_fed = fed(&n.id, "mask");
            if !img_fed {
                mk(&mut raw, n, "image", if mask_fed { "Image" } else { "Image — the picture to repaint" }, false, None);
            }
            if !mask_fed {
                mk(&mut raw, n, "mask", "Mask (white = repaint)", false, None);
            }
            continue;
        }
        if n.ty == "choice" {
            let options: Vec<String> = n
                .field_str("options")
                .unwrap_or_default()
                .split('\n')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            let before = raw.len();
            mk(&mut raw, n, "selected", "Choice", false, None);
            let e = &mut raw[before];
            let def_ok = matches!(&e.def, Some(Value::String(s)) if options.contains(s));
            if !def_ok {
                e.def = options.first().map(|s| Value::String(s.clone()));
            }
            continue;
        }
        for (field, label, optional, spec_def) in input_specs(&n.ty) {
            let wired = fed(&n.id, field)
                || (n.ty == "endpoint" && *field == "prompt" && fed(&n.id, "text"));
            if !wired {
                mk(&mut raw, n, field, label, *optional, *spec_def);
            }
        }
    }
    // Friendly keys: the node's custom name labels its input when it
    // contributes exactly one required input, or exactly one input at all.
    // Aggregates are precomputed in one pass — a per-entry rescan of `raw`
    // made this O(entries^2), which dominated wide graphs.
    let mut counts: HashMap<&str, (usize, usize, Option<&str>)> = HashMap::new();
    for e in &raw {
        let c = counts.entry(e.node_id.as_str()).or_insert((0, 0, None));
        c.0 += 1;
        if !e.optional {
            c.1 += 1;
            c.2 = Some(e.field.as_str());
        }
    }
    let names: HashMap<&str, &str> = graph
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n.name.as_deref().unwrap_or("")))
        .collect();
    let mut used: HashSet<String> = HashSet::new();
    let mut key_hints: HashMap<String, usize> = HashMap::new();
    let mut entries = Vec::new();
    for e in &raw {
        let (total, req, req_field) = counts[e.node_id.as_str()];
        let names_it = (req == 1 && req_field == Some(e.field.as_str()))
            || (req == 0 && total == 1);
        let custom = names.get(e.node_id.as_str()).copied().unwrap_or("");
        let base = if !custom.trim().is_empty() && names_it { custom.trim().to_string() } else { e.label.clone() };
        let key = unique_key(&base, &mut used, &HashSet::new(), None, &mut key_hints);
        entries.push(InputEntry {
            key,
            node_id: e.node_id.clone(),
            field: e.field.clone(),
            optional: e.optional,
            def: e.def.clone(),
        });
    }
    entries
}
