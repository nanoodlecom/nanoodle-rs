//! "Run only if" and Compare: what the shared cases (run/run-only-if,
//! run/compare, run/switch-wires) cannot show.

mod common;

use common::{chat, graph, node, Provider, Request};
use nanoodle::RunOptions;
use serde_json::json;
use std::sync::Mutex;

fn prompt(request: &Request) -> String {
    let messages = request.body["messages"].as_array().unwrap();
    messages.last().unwrap()["content"].as_str().unwrap().to_owned()
}

#[test]
fn each_run_asks_again_which_step_runs() {
    let scores = Mutex::new(vec!["Score: 3", "8"]);
    let provider = Provider::start(move |request| match prompt(request).as_str() {
        "rate" => chat(scores.lock().unwrap().pop().unwrap(), 0.01),
        prompt => chat(&prompt.to_uppercase(), 0.01),
    });
    let asks = |id: &str, prompt: &str| node(id, "llm", json!({ "model": "m", "prompt": prompt }));
    let workflow = provider.workflow(graph(
        &[asks("l", "rate"), node("c", "compare", json!({ "op": "at least", "value": "7" })), asks("a", "good"), asks("b", "bad"),
            node("n", "llm", json!({ "model": "m" })), node("s", "join", json!({}))],
        &["l.text > c.text", "c.yes > a.runIf", "c.no > b.runIf", "a.text > n.prompt", "c.yes > s.a"],
    ));
    let run = || {
        let mut said = Vec::new();
        let result = workflow.run(RunOptions::new().on_progress(|progress| {
            let event = progress.to_json();
            if event["type"] == "node-skipped" {
                said.push(format!("{} {} {}", event["nodeId"], event["reason"], event["byRunIf"]).replace('"', ""));
            }
        })).unwrap();
        (result, said)
    };

    let (good, said) = run();
    assert_eq!((good.text("n").unwrap(), good.text("s").unwrap()), ("GOOD", "8"));
    assert_eq!(good.nodes["c"].out["decision"], json!({ "branch": "yes", "bare": false, "saw": "8" }));
    assert_eq!(said, ["b branch true"]);
    let (bad, mut said) = run();
    assert_eq!(bad.text("b").unwrap(), "BAD");
    // The step whose own port was closed says so. The ones after it, and
    // those on a route, were not chosen.
    said.sort();
    assert_eq!(said, ["a branch true", "n branch null", "s branch null"]);
    assert_eq!(provider.requests().iter().map(prompt).collect::<Vec<_>>(), ["rate", "good", "GOOD", "rate", "bad"]);
    assert!((good.cost_usd - 0.03).abs() < 1e-9 && (bad.cost_usd - 0.02).abs() < 1e-9);
}
