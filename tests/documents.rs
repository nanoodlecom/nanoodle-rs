//! Documents that a program gives: what the shared cases
//! (interface/documents, provider/llm-document) cannot show.

mod common;

use common::{chat, graph, node, Provider};
use nanoodle::{media_from_file, ErrorCode, RunOptions, Workflow};
use serde_json::{json, Value};
use std::path::PathBuf;

/// A file of its own in the folder for temporary files.
struct File(PathBuf);

impl File {
    fn new(name: &str, bytes: &[u8]) -> Self {
        let folder = std::env::temp_dir().join(format!("nanoodle-documents-{}-{}", std::process::id(), bytes.len()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join(name);
        std::fs::write(&path, bytes).unwrap();
        File(path)
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
    }
}

fn reader() -> Value {
    graph(&[node("d", "dupload", json!({})), node("n", "llm", json!({ "model": "m", "prompt": "Sum up", "system": " " }))], &["d.document > n.document"])
}

/// What one run sends for this document.
fn sent(value: impl Into<Value>) -> Result<Value, (Option<ErrorCode>, String)> {
    let provider = Provider::start(|_| chat("ok", 0.01));
    let result = provider.workflow(reader()).run(RunOptions::new().input("Document", value));
    assert_eq!(provider.requests().len(), usize::from(result.is_ok()));
    result.map(|_| provider.requests()[0].body["messages"][0]["content"].clone()).map_err(|e| (e.code, e.message.clone()))
}

#[test]
fn a_program_gives_a_document_as_a_file_with_its_name() {
    let file = File::new("a b é.txt", b"hi");
    assert_eq!(sent(media_from_file(&file.0).unwrap()).unwrap(), "Sum up\n\na b é.txt:\nhi");
    let given = json!({ "data": "aGk=", "name": "C:\\me\\a b é.txt", "mime": "text/plain" });
    assert_eq!(sent(given).unwrap(), "Sum up\n\na b é.txt:\nhi");
    assert_eq!(sent(json!({ "data": "aGk=", "mime": "text/markdown" })).unwrap(), "Sum up\n\ndocument.md:\nhi");
}

/// Only Image, Audio, Video and 3D inputs can hold a link.
#[test]
fn a_link_saved_in_a_document_input_is_no_document() {
    let mut graph = reader();
    graph["nodes"][0]["fields"] = json!({ "url": "https://files.example/a.pdf" });
    let provider = Provider::echo();
    let workflow = provider.workflow(graph);
    assert_eq!(workflow.inputs()[0].default, None);
    assert_eq!(workflow.run(RunOptions::new()).unwrap_err().code, Some(ErrorCode::MissingInput));
    assert!(provider.requests().is_empty());
}

#[test]
fn a_document_without_a_name_to_tell_its_kind_is_refused_and_the_message_says_how_to_give_one() {
    for (value, words) in [
        (json!("hello"), "media_from_file"), (json!(5), "media_from_file"), (json!({}), "media_from_file"), (json!({ "url": "x" }), "media_from_file"),
        (json!({ "data": "AQ==" }), "Choose a PDF, .txt, .md or .csv file."), (json!("data:image/png;base64,AQ=="), "Choose a PDF, .txt, .md or .csv file."),
        (json!({ "data": "", "name": "a.txt" }), "This file is empty."),
        (json!({ "data": "no base64!", "name": "a.txt" }), "media_from_file"), (json!({ "data": 5, "name": "a.txt" }), "media_from_file"),
    ] {
        let (code, message) = sent(value.clone()).unwrap_err();
        assert_eq!(code, Some(ErrorCode::InvalidInput), "{value}");
        assert!(message.contains(words) && message.matches("Document").count() == 1, "{value}: {message}");
    }
}

#[test]
fn the_document_of_one_run_is_the_input_of_the_next() {
    let only = Workflow::from_json(&graph(&[node("d", "dupload", json!({}))], &[]).to_string()).unwrap();
    let given = json!({ "data": "SUQzIGlzIGEgdGFn", "name": "a.txt" });
    let result = only.run(RunOptions::new().input("Document", given)).unwrap();
    let document = result.media("Document input").unwrap();
    assert_eq!((document.bytes().unwrap().as_slice(), document.mime()), (&b"ID3 is a tag"[..], Some("text/plain")), "it keeps its type");
    assert_eq!(sent(document).unwrap(), "Sum up\n\na.txt:\nID3 is a tag");
}
