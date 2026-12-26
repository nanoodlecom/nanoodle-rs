//! The outputs of a Split text step, as a program sees them.

use nanoodle::{ErrorCode, RunOptions, Workflow};
use serde_json::{json, Value};

fn workflow(nodes: Value, links: &[[&str; 4]]) -> Workflow {
    let links: Vec<_> = links.iter().map(|[node, port, to, to_port]| json!({
        "from": { "node": node, "port": port }, "to": { "node": to, "port": to_port },
    })).collect();
    Workflow::from_json(&json!({ "nodes": nodes, "links": links }).to_string()).unwrap()
}

#[test]
fn a_workflow_lists_an_output_for_each_name_and_the_values_are_in_the_result() {
    let workflow = workflow(json!([
        { "id": "t", "type": "text", "fields": { "text": r#"{"a":{"b":"x"},"__proto__":"p"}"# } },
        { "id": "s.1", "type": "split", "name": "Parts", "fields": { "names": "a.b\n__proto__\nc", "missing": "empty" } },
    ]), &[["t", "text", "s.1", "text"]]);
    let ports: Vec<_> = workflow.outputs()[0].ports.iter().map(|port| port.name.clone()).collect();
    assert_eq!(ports, ["a.b", "__proto__", "c"]);
    let result = workflow.run(RunOptions::new()).unwrap();
    assert_eq!(result.text("Parts").unwrap(), "x");
    assert_eq!(json!(*result.nodes["s.1"].out), json!({ "a.b": "x", "__proto__": "p", "c": "" }));
}

#[test]
fn dots_in_ids_and_names_do_not_mix_up_two_wires() {
    let nodes = json!([
        { "id": "t", "type": "text", "fields": { "text": r#"{"b":"1","a.b":"2"}"# } },
        { "id": "s", "type": "split", "fields": { "names": "a.b" } },
        { "id": "s.a", "type": "split", "fields": { "names": "b" } },
        { "id": "j", "type": "join", "fields": { "sep": "," } },
    ]);
    let joined = |second| {
        let links = [["t", "text", "s", "text"], ["t", "text", "s.a", "text"], ["s", "a.b", "j", "a"], ["s.a", "b", "j", second]];
        workflow(nodes.clone(), &links).run(RunOptions::new())
    };
    assert_eq!(joined("a").unwrap_err().code, Some(ErrorCode::CompetingInputWires));
    assert_eq!(joined("b").unwrap().text("Join").unwrap(), "2,1");
}
