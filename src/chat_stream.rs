//! Chat answers that arrive in pieces (server-sent events).

use crate::client::{cost_of, without_mark};
use crate::values::{start_of, value_text};
use crate::{json_text, ErrorCode, NanoodleError};
use serde_json::{json, Map, Value};

/// Hears the text and the thinking of an answer so far.
pub(crate) type Hear<'a> = &'a mut dyn FnMut(&str, &str) -> crate::Result<()>;

/// Puts the pieces together into the JSON object that the same request gives
/// without streaming.
#[derive(Default)]
pub(crate) struct ChatStream {
    /// The start of a line whose end is on its way.
    rest: Vec<u8>,
    /// Everything but the choices. The price and the usage come last.
    other: Map<String, Value>,
    pub text: String,
    pub reasoning: String,
    finish: Value,
    begun: bool,
    ended: bool,
}

impl ChatStream {
    /// Take what arrived. Did the model say more?
    pub fn push(&mut self, bytes: &[u8]) -> bool {
        let before = self.text.len() + self.reasoning.len();
        self.rest.extend_from_slice(bytes);
        if let Some(end) = self.rest.iter().rposition(|byte| *byte == b'\n') {
            let rest = self.rest.split_off(end + 1);
            let lines = std::mem::replace(&mut self.rest, rest);
            lines.split(|byte| *byte == b'\n').for_each(|line| self.line(line));
        }
        self.text.len() + self.reasoning.len() > before
    }

    fn line(&mut self, line: &[u8]) {
        let line = if std::mem::replace(&mut self.begun, true) { line } else { without_mark(line) };
        // A comment only keeps the line open.
        let Some(data) = line.strip_prefix(b"data:") else { return };
        let data = String::from_utf8_lossy(data);
        if data.trim() == "[DONE]" {
            self.ended = true;
            return;
        }
        let Ok(Value::Object(mut piece)) = json_text::parse(&data) else { return };
        let mut choice = piece.remove("choices").and_then(|mut choices| choices.get_mut(0).map(Value::take)).unwrap_or_default();
        // An empty field does not wipe out a known one.
        let is_empty = |key: &str, value: &Value| value.is_null() || key == "error" && (*value == false || *value == "" || *value == 0);
        self.other.extend(piece.into_iter().filter(|(key, value)| !is_empty(key, value)));
        let delta = &choice["delta"];
        self.text.push_str(delta["content"].as_str().unwrap_or_default());
        let thought = [&delta["reasoning"], &delta["reasoning_content"]].into_iter().find(|thought| !thought.is_null());
        self.reasoning.push_str(thought.and_then(Value::as_str).unwrap_or_default());
        if !choice["finish_reason"].is_null() {
            self.finish = choice["finish_reason"].take();
        }
    }

    /// What it says it costs, so far.
    pub fn price(&self) -> Option<f64> {
        cost_of(&self.other.clone().into(), None)
    }

    /// The answer, and what went wrong with it. The part that arrived can
    /// hold the price all the same. `broken` is why nothing more came.
    pub fn end(mut self, broken: Option<NanoodleError>) -> (Value, Option<NanoodleError>) {
        if broken.is_none() {
            let rest = std::mem::take(&mut self.rest);
            self.line(&rest);
        }
        let error = match self.other.get("error") {
            Some(refused) => {
                let said = refused.get("message").filter(|said| !said.is_null()).unwrap_or(refused);
                Some(NanoodleError::with_code(ErrorCode::Http, format!("the provider stopped the answer: {}", start_of(&value_text(said), 300))))
            }
            // An empty reason is none.
            None if broken.is_none() && !self.ended && (self.finish.is_null() || self.finish == "") => {
                Some(NanoodleError::with_code(ErrorCode::Network, "the answer broke off before its end. It may have been billed"))
            }
            None => broken,
        };
        let mut message = json!({ "content": self.text });
        if !self.reasoning.is_empty() {
            message["reasoning"] = self.reasoning.into();
        }
        self.other.insert("choices".into(), json!([{ "message": message, "finish_reason": self.finish }]));
        (self.other.into(), error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(chunks: &[&str]) -> (Value, Option<String>) {
        let mut stream = ChatStream::default();
        for chunk in chunks {
            stream.push(chunk.as_bytes());
        }
        let (answer, error) = stream.end(None);
        (answer, error.map(|error| format!("{}: {}", error.code.unwrap(), error.message)))
    }

    #[test]
    fn pieces_become_the_answer_that_comes_without_streaming() {
        let (answer, error) = read(&[
            ": wait\n\ndata: {\"id\":\"a\",\"choices\":[{\"delta\":{\"reasoning_content\":\"hm\"}}]}\r\n\r\nda", "ta:{\"choices\":[{\"delta\":{\"content\":\"\\ud83c\"}}]}\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"\\udf55!\",\"reasoning\":\"m\"},\"finish_reason\":\"stop\"}]}\n",
            "data: not json\n\ndata: {\"id\":null,\"choices\":[],\"usage\":{\"cost\":1},\"cost\":0.02}\n\ndata: [DONE]",
        ]);
        assert_eq!(error, None);
        assert_eq!((&answer["id"], &answer["cost"], &answer["usage"]), (&json!("a"), &json!(0.02), &json!({"cost": 1})));
        let choice = &answer["choices"][0];
        assert_eq!((&choice["finish_reason"], &choice["message"]["reasoning"]), (&json!("stop"), &json!("hmm")));
        // Both halves of the emoji are there, as they came.
        let sent = crate::values::compact_json(&choice["message"]["content"]);
        assert_eq!(serde_json::from_str::<Value>(&sent).unwrap(), "\u{1F355}!");
    }

    #[test]
    fn a_byte_order_mark_does_not_cost_the_first_piece() {
        let piece = "data: {\"cost\":0.01,\"choices\":[{\"delta\":{\"content\":\"Hi\"},\"finish_reason\":\"stop\"}]}";
        let mut stream = ChatStream::default();
        format!("\u{feff}{piece}\n").as_bytes().iter().for_each(|byte| { stream.push(&[*byte]); });
        assert_eq!((stream.price(), &*stream.text), (Some(0.01), "Hi"));
        // It is one at the start only.
        assert_eq!(read(&["\n\u{feff}", piece]).0["choices"][0]["message"]["content"], "");
    }

    #[test]
    fn a_stream_without_an_end_or_with_an_error_keeps_what_it_brought() {
        let piece = "data: {\"cost\":0.01,\"choices\":[{\"delta\":{\"content\":\"half\"}}]}\n";
        let (answer, error) = read(&[piece]);
        assert_eq!((answer["cost"].as_f64(), &answer["choices"][0]["message"]["content"]), (Some(0.01), &json!("half")));
        assert_eq!(error.unwrap(), "network: the answer broke off before its end. It may have been billed");
        let (_, error) = read(&[piece, "data: {\"error\":{\"message\":\"overloaded\"}}\n", "data: [DONE]\n"]);
        assert_eq!(error.unwrap(), "http: the provider stopped the answer: overloaded");
        let (_, error) = read(&[piece, "data: {\"error\":\"busy\"}\n"]);
        assert_eq!(error.unwrap(), "http: the provider stopped the answer: busy");
        let (_, error) = read(&["data: {\"choices\":[{\"finish_reason\":\"length\"}]}\n"]);
        assert_eq!(error, None, "a reason is an end too");
        let (_, error) = read(&["data: {\"choices\":[{\"delta\":{\"content\":\"half\"},\"finish_reason\":\"\"}]}\n"]);
        assert!(error.unwrap().contains("broke off"), "an empty one is none");
        let (_, error) = read(&[piece, "data: {\"error\":0}\ndata: {\"error\":\"\"}\ndata: [DONE]\n"]);
        assert_eq!(error, None, "neither is an empty error");
        let (_, error) = read(&[piece, "data: {\"error\":\"busy\"}\ndata: {\"error\":false}\ndata: [DONE]\n"]);
        assert_eq!(error.unwrap(), "http: the provider stopped the answer: busy", "a later piece does not take it back");
        let (_, error) = read(&[piece, "data: {\"error\":{\"message\":null,\"code\":429}}\n"]);
        assert_eq!(error.unwrap(), r#"http: the provider stopped the answer: {"message":null,"code":429}"#);
        let long = "\u{1F355}".repeat(200);
        let (_, error) = read(&[&format!("data: {{\"error\":\"{long}\"}}\n")]);
        assert_eq!(error.unwrap().matches('\u{1F355}').count(), 150, "JavaScript counts each as two");
    }
}
