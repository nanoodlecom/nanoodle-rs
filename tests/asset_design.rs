//! A local asset may also take a plan edited by one paid Art Director call.
//! Only the loopback provider sees a request, including the failure cases.
mod common;

use common::{chat, chromium, graph, node, Provider};
use nanoodle::{ErrorCode, RunOptions, Workflow};
use serde_json::{json, Value};

const HELIUM: &str = "google/gemini-4-helium";
const EDIT: &str = "--- a/design.json\n+++ b/design.json\n@@ -2 +2 @@\n-  \"spell\": \"portal\",\n+  \"spell\": \"nova\",";

fn director(id: &str) -> Value {
    node(id, "artdirector", json!({
        "model": HELIUM, "prompt":"A nova, please.", "target":"spellforge",
        "temperature":1, "maxTokens":8, "reasoningEffort":"high", "rounds":4,
    }))
}

fn parent() -> Value {
    json!({
        "kind":"creature", "v":1, "family":"grove", "ears":"reef", "crown":"ember", "tail":"storm",
        "traits":vec![50; 24], "color":"#0FA85A",
    })
}

#[test]
fn the_examples_offer_local_controls_or_three_named_briefs() {
    let local = Workflow::from_json(include_str!("../examples/lagoon.json")).unwrap();
    assert!(local.inputs().is_empty());
    assert!(local.find_setting("n1.seed").is_ok());
    for id in ["n2", "n3"] {
        assert!(local.find_setting(&format!("{id}.seed")).is_ok());
        assert!(local.find_setting(&format!("{id}.color")).is_err());
    }

    let directed = Workflow::from_json(include_str!("../examples/directed-trio.json")).unwrap();
    let briefs = directed.inputs();
    let assets = directed.outputs();
    assert_eq!(briefs.iter().map(|input| input.key.as_str()).collect::<Vec<_>>(), ["Creature brief", "Spell brief", "Island brief"]);
    assert_eq!(briefs.len(), assets.len());
    for (input, asset) in briefs.iter().zip(assets) {
        let setting = |field| directed.find_setting(&format!("{}.{field}", input.node_id)).unwrap().default;
        assert_eq!(input.field, "prompt");
        assert_eq!(setting("model"), Some(json!(HELIUM)));
        assert_eq!(setting("target"), Some(json!(asset.node_type)));
        assert!(directed.find_setting(&format!("{}.seed", asset.node_id)).is_err());
    }
}

#[test]
fn a_bad_design_stops_the_run_before_any_charge() {
    let provider = Provider::echo();
    let duplicate = parent().to_string().replacen('{', r#"{"\u0076":1,"#, 1);
    let mut wrong_length = parent();
    wrong_length["traits"] = json!(vec![0; 23]);
    let mut out_of_bounds = parent();
    out_of_bounds["traits"][23] = json!(10001);
    for (ty, fields, why) in [
        ("creaturebreeder", json!({"seed": "one"}), "node a: Creature Breeder needs a number for seed."),
        ("creaturebreeder", json!({"mutation": 3.5}), "Set mutation to a whole number from 0 to 100."),
        ("creaturebreeder", json!({"family":"void"}), "Choose family from grove, reef"),
        ("creaturebreeder", json!({"family":[]}), "Choose family from grove, reef"),
        ("creaturebreeder", json!({"parentA": duplicate}), "Connect the DNA output"),
        ("creaturebreeder", json!({"parentA": wrong_length.to_string()}), "Connect the DNA output"),
        ("creaturebreeder", json!({"parentB": out_of_bounds.to_string()}), "Connect the DNA output"),
        ("creaturebreeder", json!({"parentA":parent().to_string(), "plan":{"parentA":""}}), "Use a JSON design plan"),
        ("spellforge", json!({"duration": 0.45}), "Set duration to a number from 0.5 to 8."),
        ("spellforge", json!({"plan":{"frames":"8"}}), "Set frames to a whole number from 4 to 32."),
        ("spellforge", json!({"plan":{"spell":"NOVA"}}), "Choose spell from portal"),
        ("spellforge", json!({"plan":r#"{"seed": 1,"s\u0065ed": 2}"#}), "Use a JSON design plan"),
        ("spellforge", json!({"plan":" ".repeat(16385)}), "Use a JSON design plan"),
        ("livingworlds", json!({"plan":"[]"}), "Use a JSON design plan"),
        ("livingworlds", json!({"color":"#ffff"}), "Use an accent color"),
        ("livingworlds", json!({"plan":{"village":101}}), "Set village to a whole number"),
        ("livingworlds", json!({"plan":{"seed":1}, "forest":-1}), "Set forest to a whole number"),
    ] {
        let workflow = provider.workflow(graph(&[director("paid"), node("a", ty, fields)], &[]));
        let failure = workflow.run(RunOptions::new()).unwrap_err();
        assert_eq!(failure.code, Some(ErrorCode::InvalidSetting), "{why}: {failure}");
        assert_eq!(failure.node_id.as_deref(), Some("a"));
        assert!(failure.message.contains(why), "{why}: {failure}");
        assert!(failure.result.is_none());
    }
    assert!(provider.requests().is_empty());
}

#[test]
fn check_known_wire_values_and_keep_media_out_of_the_edit() {
    let provider = Provider::echo();
    for (port, value, code) in [
        ("d.prompt", format!("Mix in {}", parent()), ErrorCode::InvalidInput),
        ("d.prompt", "Look at DATA:image/png;base64,gg==".into(), ErrorCode::InvalidInput),
        ("d.model", "Blob:file".into(), ErrorCode::InvalidInput),
        ("d.plan", r#"{"biome":"alpine"}"#.into(), ErrorCode::InvalidSetting),
        ("d.plan", r#"{"seed":null}"#.into(), ErrorCode::InvalidSetting),
        ("a.seed", "10000".into(), ErrorCode::InvalidSetting),
        ("a.plan", r#"{"forest":true}"#.into(), ErrorCode::InvalidSetting),
    ] {
        let workflow = provider.workflow(graph(&[
            director("first"), director("d"), node("a","livingworlds",json!({})), node("t","text",json!({"text":value})),
        ], &[&format!("t.text > {port}")]));
        let failure = workflow.run(RunOptions::new()).unwrap_err();
        assert_eq!(failure.code, Some(code), "{port}: {failure}");
        assert!(failure.result.is_none(), "{port}: {failure}");
    }
    assert!(provider.requests().is_empty());
}

#[test]
fn wires_must_match_after_target_overrides() {
    let provider = Provider::echo();
    let pair = provider.workflow(graph(&[director("d"), director("next")], &["d.plan > next.plan"]));
    for key in ["d.target", "next.target"] {
        let failure = pair.run(RunOptions::new().setting(key, "livingworlds")).unwrap_err();
        assert_eq!(failure.code, Some(ErrorCode::InvalidSetting));
        assert_eq!(failure.node_id.as_deref(), Some("next"));
        assert!(failure.message.contains("matching asset"));
        assert!(failure.result.is_none());
    }
    // The target mismatch takes priority over the bad brief in either link order.
    let two_errors = provider.workflow(graph(&[node("c", "creaturebreeder", json!({})), director("d")],
        &["c.dna > d.prompt", "c.plan > d.plan"]));
    assert_eq!(two_errors.run(RunOptions::new()).unwrap_err().code, Some(ErrorCode::InvalidSetting));
    for (wire, code, why) in [
        ("d.plan > c.plan", ErrorCode::InvalidSetting, "matching asset"),
        ("w.plan > d.plan", ErrorCode::InvalidSetting, "matching asset"),
        ("c.plan > w.plan", ErrorCode::InvalidSetting, "matching asset"),
        ("m.text > d.plan", ErrorCode::InvalidSetting, "matching asset"),
        ("m.text > s.plan", ErrorCode::InvalidSetting, "matching asset"),
        ("c.plan > m.plan", ErrorCode::InvalidSetting, "matching asset"),
        ("d.plan > film.plan", ErrorCode::InvalidSetting, "matching asset"),
        ("c.dna > d.prompt", ErrorCode::InvalidInput, "DNA output"),
        ("c.report > c2.parentA", ErrorCode::InvalidInput, "DNA output"),
        ("w.map > d.plan", ErrorCode::InvalidInput, "Connect a design plan"),
        ("d.plan > c.parentB", ErrorCode::InvalidInput, "to the plan input"),
        ("d.plan > s.spell", ErrorCode::InvalidInput, "to the plan input"),
        ("w.map > d.target", ErrorCode::UnsupportedTargetPort, "unsupported target port"),
        ("w.image > d.prompt", ErrorCode::InvalidTargetPort, "Connect text"),
        ("c.model > s.image", ErrorCode::InvalidTargetPort, "Connect a picture"),
        ("w.image > s.color", ErrorCode::InvalidTargetPort, "Connect text"),
    ] {
        let workflow = provider.workflow(graph(&[
            director("d"), node("s","spellforge",json!({})), node("w","livingworlds",json!({})),
            node("c","creaturebreeder",json!({})), node("c2","creaturebreeder",json!({})),
            node("m","motiondirector",json!({"model":HELIUM, "prompt":"Drift"})), node("film","animate2d",json!({})),
        ], &[wire]));
        let failure = workflow.run(RunOptions::new()).unwrap_err();
        assert_eq!(failure.code, Some(code), "{wire}: {failure}");
        assert!(failure.message.contains(why), "{wire}: {failure}");
        assert!(failure.result.is_none());
    }
    assert!(provider.requests().is_empty());
}

#[test]
fn animate_2d_needs_both_spell_outputs() {
    let provider = Provider::echo();
    for (wires, why) in [
        (vec!["s.image > film.image", "s.layout > film.layout"], "sprite sheet output of Spell Forge"),
        (vec!["s.sheet > film.image"], "layout output from Spell Forge"),
    ] {
        let workflow = provider.workflow(graph(&[
            director("d"), node("s", "spellforge", json!({})), node("film", "animate2d", json!({})),
        ], &wires));
        let failure = workflow.run(RunOptions::new()).unwrap_err();
        assert_eq!(failure.code, Some(ErrorCode::MissingInput), "{wires:?}: {failure}");
        assert!(failure.message.contains(why), "{wires:?}: {failure}");
        assert!(failure.result.is_none());
    }
    assert!(provider.requests().is_empty());
}

#[test]
fn only_complete_writers_and_required_palettes_hide_controls() {
    let provider = Provider::echo();
    let local = node("c", "creaturebreeder", json!({"plan":{"seed":5}}));
    let saved = provider.workflow(graph(std::slice::from_ref(&local), &[]));
    assert_eq!(saved.find_setting("c.plan").unwrap().default, Some(json!(r#"{"seed":5}"#)));
    assert_eq!(saved.find_setting("c.seed").unwrap().max, Some(9999.0));
    for (source, port, family, color) in [
        (node("s","text",json!({"text":"{}"})), "text > c.plan", true, true),
        (node("s","upload",json!({"optional":true})), "image > c.image", true, true),
        (node("s","upload",json!({})), "image > c.image", true, false),
        (node("s","creaturebreeder",json!({})), "plan > c.plan", false, false),
        (node("s","artdirector",json!({})), "plan > c.plan", false, false),
    ] {
        let workflow = provider.workflow(graph(&[source, local.clone()], &[&format!("s.{port}")]));
        assert_eq!(workflow.find_setting("c.family").is_ok(), family);
        assert_eq!(workflow.find_setting("c.color").is_ok(), color);
        assert!(workflow.find_setting("c.parentA").is_ok());
        assert!(workflow.find_setting("c.parentB").is_ok());
    }
    assert!(provider.requests().is_empty());
}

#[test]
fn one_helium_edit_is_applied_in_memory_for_each_design() {
    if chromium().is_none() { return; }
    for (target, title, key, old, new, expected) in [
        ("creaturebreeder", "Creature Breeder", "family", "grove", "reef",
            json!({"family":"reef", "seed":12, "blend":50, "mutation":20, "ears":50, "color":""})),
        ("spellforge", "Spell Forge", "spell", "portal", "nova",
            json!({"spell":"nova", "blendWith":"void", "blend":0, "intensity":65, "seed":12, "duration":1.75, "frames":16, "color":""})),
        ("livingworlds", "Living Worlds", "biome", "meadow", "lagoon",
            json!({"biome":"lagoon", "seed":12, "relief":55, "forest":55, "village":55, "river":55, "color":""})),
    ] {
        let edit = EDIT.replace("spell", key).replace("portal", old).replace("nova", new);
        let provider = Provider::start(move |_| chat(&edit, 0.03));
        let mut d = director("d");
        d["fields"]["prompt"] = json!(format!("Choose {new}."));
        d["fields"]["plan"] = json!({"seed":12});
        d["fields"].as_object_mut().unwrap().remove("target");
        let mut options = RunOptions::new();
        if target == "spellforge" {
            d["fields"]["plan"]["duration"] = json!(1.75);
            options = options.setting("d.target", " SPELLFORGE ");
        } else if target == "livingworlds" {
            d["fields"]["target"] = json!(target);
        }
        let result = provider.workflow(graph(&[d], &[])).run(options).unwrap();
        let requests = provider.requests();
        assert_eq!(requests.len(), 1);
        let body = &requests[0].body;
        assert_eq!(body["model"], HELIUM);
        assert_eq!(body["temperature"], 0);
        assert_eq!(body["reasoning_effort"], "low");
        assert_eq!(body.as_object().unwrap().len(), 4);
        let after = result.nodes["d"].out["plan"].as_str().unwrap();
        let before = after.replace(new, old);
        assert_eq!(serde_json::from_str::<Value>(after).unwrap(), expected);
        assert!(body["messages"][0]["content"].as_str().unwrap().contains(title));
        assert!(body["messages"][1]["content"].as_str().unwrap().ends_with(&format!("Choose {new}.\nFile: design.json\nContent:\n{before}")));
        assert_eq!((result.cost_usd, result.cost_exact), (0.03, true));
    }
}

#[test]
fn a_failed_patch_or_conditional_mismatch_only_costs_one_call() {
    if chromium().is_none() { return; }
    for (answer, code) in [
        (EDIT.replace("nova", "unknown"), ErrorCode::EmptyResult),
        (EDIT.to_owned(), ErrorCode::InvalidSetting),
    ] {
        let provider = Provider::start(move |_| chat(&answer, 0.09));
        let mut d = director("d");
        let workflow = if code == ErrorCode::InvalidSetting {
            d["fields"]["onError"] = json!("skip");
            provider.workflow(graph(&[d, director("next")], &["d.plan > next.plan"]))
        } else {
            provider.workflow(graph(&[d], &[]))
        };
        let mut options = RunOptions::new();
        if code == ErrorCode::InvalidSetting { options = options.setting("next.target", "livingworlds"); }
        let failure = workflow.run(options).unwrap_err();
        assert_eq!(failure.code, Some(code), "{failure}");
        assert_eq!(provider.requests().len(), 1);
        let result = failure.result.unwrap();
        assert_eq!((result.cost_usd, result.cost_exact), (0.09, true));
    }
}

#[test]
fn the_target_defaults_only_when_omitted_and_the_director_needs_a_model() {
    let provider = Provider::echo();
    for value in [json!(""), Value::Null, json!("game"), json!(1)] {
        let mut d = director("d");
        d["fields"]["target"] = value.clone();
        let workflow = provider.workflow(graph(&[d], &[]));
        let saved = workflow.run(RunOptions::new()).unwrap_err();
        assert_eq!(saved.node_id.as_deref(), Some("d"));
        assert!(saved.message.ends_with("(node d)"));
        let supplied = workflow.run(RunOptions::new().setting("d.target", value)).unwrap_err();
        for failure in [saved, supplied] {
            assert_eq!(failure.code, Some(ErrorCode::InvalidSetting), "{failure}");
            assert!(failure.message.contains("Choose Creature Breeder, Spell Forge or Living Worlds."));
            assert!(failure.result.is_none());
        }
    }
    let workflow = provider.workflow(graph(&[node("d", "artdirector", json!({"prompt":"Short ears"}))], &[]));
    let failure = workflow.run(RunOptions::new()).unwrap_err();
    assert_eq!(failure.code, Some(ErrorCode::NoModel));
    assert!(failure.message.contains("Choose a chat model for Art Director."));
    assert!(provider.requests().is_empty());
}

#[test]
fn an_island_supplies_the_palette_and_the_next_generation_inherits_dna() {
    if chromium().is_none() { return; }
    let provider = Provider::echo();
    let workflow = provider.workflow(graph(&[
        node("isle", "livingworlds", json!({"biome":"Lagoon", "seed":"37", "forest":-2, "plan":{"forest":64}})),
        node("reef", "creaturebreeder", json!({"family":"reef", "seed":48, "color":"#010101"})),
        node("copy", "creaturebreeder", json!({"mutation":0, "ears":50})),
    ], &["isle.image > reef.image", "reef.dna > copy.parentB"]));
    let run = workflow.run(RunOptions::new()).unwrap_or_else(|failure| panic!("{failure}"));
    assert_eq!((run.cost_usd, run.cost_exact), (0.0, true));
    assert!(provider.requests().is_empty());
    for id in ["isle", "reef", "copy"] {
        let out = &run.nodes[id].out;
        assert!(out["model"].as_str().unwrap().starts_with("data:model/gltf-binary;base64,Z2xURg"));
        for port in ["image", "sheet"] {
            assert!(out[port].as_str().unwrap().starts_with("data:image/png;base64,iVBOR"));
        }
        assert!(!out["report"].as_str().unwrap().is_empty());
    }
    let data = |id: &str, port: &str| serde_json::from_str::<Value>(run.nodes[id].out[port].as_str().unwrap()).unwrap();
    assert_eq!(data("isle", "plan")["forest"], 64);
    assert!(!data("isle", "map")["tiles"].as_array().unwrap().is_empty());
    let dna = data("reef", "dna");
    assert_eq!(dna["family"], "reef");
    assert_eq!(dna["traits"].as_array().unwrap().len(), 24);
    assert_ne!(dna["color"], "#010101");
    assert_eq!(data("reef", "plan")["color"], dna["color"]);
    assert_eq!(data("copy", "dna"), dna);
}
