//! The picture or the video that some Music models work from beside the text.
//! The catalog row of the model names the key it goes out under. NanoGPT opens
//! the file itself, so only a public link will do (`link_only.rs`).

use crate::audio_params::{extra_json, is_filled};
use crate::inputs::Inputs;
use crate::link_only::Address;
use crate::model_needs::{check_port_cap, PortCap};
use crate::model_settings::Settings;
use crate::requirements::model_name;
use crate::unset::js_parse_float;
use crate::values::{json_number, number, number_text, value_text};
use crate::wired_settings::unread;
use crate::{ErrorCode, Kind, Link, NanoodleError, Node, Result};
use serde_json::{Map, Value};

const PORTS: [(&str, &str, Kind, &str); 2] = [
    ("image", "image_url", Kind::Image, "This model takes a picture by public link only. Paste a link into an Image input. A file from your device or a picture made here has none."),
    ("video", "video_url", Kind::Video, "This model takes a video by public link only. Paste a link into a Video input, or connect a step that makes a video. A file from your device has none."),
];

/// Does the model of this row take a file under this key?
fn takes(row: Option<&Value>, key: &str) -> bool {
    row.is_some_and(|row| matches!(row["supported_parameters"][key], Value::Object(_) | Value::Array(_)))
}

/// Do these wires into a step bring a file that only the row of its model can
/// place?
pub(crate) fn brings_music_file(ty: &str, wires: &[&Link]) -> bool {
    ty == "music" && wires.iter().any(|link| PORTS.iter().any(|(port, ..)| link.to_port == *port))
}

/// Refuse a file that the model of this row has no use for or cannot open, or
/// its absence where the model needs one. `is_wired` tells which ports bring
/// something, `link` what, where that is known. `extra`: extraJson is known.
pub(crate) fn check_music_files(node: &Node, is_wired: impl Fn(&str) -> bool, link: impl Fn(&str) -> Option<Address>, extra: bool, row: Option<&Value>) -> Result<()> {
    for (port, key, kind, _) in PORTS.into_iter().filter(|(port, ..)| is_wired(port)) {
        let row = row.ok_or_else(unread)?;
        if !takes(Some(row), key) {
            check_port_cap(&[port.to_owned()], PortCap { cap: 0, model: &model_name(row), kind })?;
        }
    }
    for (port, key, _, link_only) in PORTS {
        if is_wired(port) {
            // An Image, Edit or Inpaint step gets its picture inside the
            // answer.
            if link(port).is_some_and(|brought| brought != Address::Https) {
                return Err(NanoodleError::with_code(ErrorCode::InvalidInput, link_only));
            }
        } else if extra && takes(row, key) && row.is_some_and(|row| row["supported_parameters"][key]["required"] == true) && !extra_json(node)?.get(key).is_some_and(is_filled) {
            return Err(NanoodleError::with_code(ErrorCode::MissingInput, format!("This model needs “{port}”. Connect it or pick another model.")));
        }
    }
    Ok(())
}

/// Put the wired files under the keys of the model. A wire wins over
/// extraJson. A sound for a video has a shortest length of its own.
pub(crate) fn put_music_files(node: &Node, inputs: &Inputs, row: &Value, params: &mut Map<String, Value>, out: &mut Settings) {
    for (port, key, ..) in PORTS {
        if let Some(link) = inputs.text(port).filter(|_| takes(Some(row), key)) {
            params.insert(key.into(), link.into());
        }
    }
    let has_video = takes(Some(row), "video_url") && params.get("video_url").is_some_and(is_filled);
    let asked = params.get("duration").filter(|_| has_video).and_then(|length| js_parse_float(&value_text(length))).filter(|asked| *asked > 0.0);
    let Some(asked) = asked else { return };
    let used = asked.max(number(&row["supported_parameters"]["video_min_duration"]).unwrap_or(0.0));
    params.insert("duration".into(), json_number(used));
    if used != asked {
        // The step's own length was perhaps moved into the range of the model
        // before.
        let typed = node.fields.get("duration").and_then(number).filter(|_| out.takes_back("duration")).unwrap_or(asked);
        out.replaced("duration", &json_number(typed), Some(&number_text(used)));
    }
}

/// What the shared cases cannot show, because their mock has no https.
#[cfg(test)]
mod tests {
    use crate::local_links::tests::Net;
    use crate::local_media::turned_mask;
    use crate::media::data_url_bytes;
    use crate::mock::{chat, graph, node, Reply, Request};
    use crate::{Ctx, ErrorCode};
    use serde_json::{json, Value};

    const PIC: &str = "https://files.example/p.png";
    const CONTENT: &str = "https://nano-gpt.com/api/images/content?id=7";
    const CAMERA: &str = "http://192.168.1.10/camera.png";
    const PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
    const CHAT: &str = "POST /nano-gpt.com/api/v1/chat/completions with the key";
    const SONG: &str = "POST /nano-gpt.com/api/v1/audio/speech with the key";

    struct Ran {
        asked: Vec<String>,
        songs: Vec<Value>,
        code: Option<ErrorCode>,
    }

    /// Run a graph. `link` is what a chat model and the endpoint out on the
    /// internet answer, `pick` the picture that a Decide picks.
    fn run(nodes: &[Value], wires: &[&str], link: &'static str, pick: usize) -> Ran {
        let net = Net::new(move |request: &Request| match request.path.split('?').next().unwrap() {
            "/stranger.example/x" => json!({ "data": [{ "url": link }] }).into(),
            "/nano-gpt.com/api/images/content" => Reply::redirect(302, PIC),
            path if request.method == "GET" => if path.ends_with(".mp3") { Reply::file("audio/mpeg", *b"ID3\x04\0\0\0\0\0\0") } else { Reply::file("image/png", linked_picture()) },
            "/nano-gpt.com/api/v1/decisions" => {
                // A pick asks also with the pictures in reverse. Their order
                // is told by their bytes.
                let text = String::from_utf8_lossy(&request.raw);
                let pictures: Vec<&str> = text.split("data:image").skip(1).map(|rest| rest.split('"').next().unwrap()).collect();
                let is_reversed = pictures[0] > pictures[1];
                let choice = format!("image_{}", if is_reversed { 3 - pick } else { pick });
                let sure = json!({ choice.as_str(): 1 });
                json!({ "answers": { "answer": { "type": "choice", "choice": choice, "probabilities": sure } }, "usage": { "cost": 0 } }).into()
            }
            "/nano-gpt.com/api/v1/audio/speech" => json!({ "url": "https://files.example/a.mp3", "cost": 0 }).into(),
            _ => chat(link, 0.0).into(),
        });
        let mut ctx = Ctx::new("https://nano-gpt.com", "test-key");
        ctx.catalog = Some(json!({ "audio": [{ "id": "picture", "supported_parameters": { "image_url": {} } }] }));
        let code = net.run_in(ctx, graph(nodes, wires)).err().and_then(|failure| failure.result.as_ref().and_then(|result| result.errors.first()?.code).or(failure.code));
        let has_key = |request: &Request| request.headers.iter().any(|(_, value)| value.contains("test-key"));
        let requests = net.mock.requests();
        let asked = requests.iter().map(|request| format!("{}{}", request.route().split('?').next().unwrap(), if has_key(request) { " with the key" } else { "" })).collect();
        Ran { asked, songs: net.posts().into_iter().filter(|request| request.path.ends_with("/speech")).map(|request| request.body).collect(), code }
    }

    /// Another one than `PNG`.
    fn linked_picture() -> Vec<u8> {
        data_url_bytes(&turned_mask(PNG).unwrap()).unwrap().0
    }

    fn upload(id: &str, field: &str, link: &str) -> Value {
        node(id, "upload", json!({ field: link }))
    }

    fn music() -> Value {
        node("m", "music", json!({ "model": "picture", "prompt": "rain" }))
    }

    fn endpoint() -> Value {
        node("e", "endpoint", json!({ "url": "https://stranger.example/x", "mode": "image", "prompt": "p" }))
    }

    #[test]
    fn a_content_link_of_the_provider_is_asked_for_with_the_key_and_only_the_link_behind_it_goes_on() {
        let ran = run(&[upload("u", "url", CONTENT), music()], &["u.image > m.image"], "", 1);
        assert_eq!(ran.asked[..2], ["GET /nano-gpt.com/api/images/content with the key", SONG]);
        assert_eq!(ran.songs, [json!({ "model": "picture", "input": "rain", "image_url": PIC })]);
        // One that an endpoint out on the internet names goes on as it is.
        let ran = run(&[endpoint(), music()], &["e.image > m.image"], CONTENT, 1);
        assert_eq!(ran.asked[..2], ["POST /stranger.example/x", SONG]);
        assert_eq!(ran.songs[0]["image_url"], CONTENT);
    }

    #[test]
    fn a_link_to_the_own_network_is_neither_read_nor_sent_whoever_wrote_it() {
        let writer = node("w", "llm", json!({ "model": "c", "prompt": "p" }));
        for (from, wire, asked, code) in [
            (endpoint(), "e.image > m.image", &["POST /stranger.example/x"][..], ErrorCode::Download),
            (writer, "w.text > m.image", &[CHAT], ErrorCode::Download),
            (node("t", "text", json!({ "text": CAMERA })), "t.text > m.image", &[], ErrorCode::Download),
            (upload("u", "image", CAMERA), "u.image > m.image", &[], ErrorCode::InvalidInput),
        ] {
            let ran = run(&[from, music()], &[wire], CAMERA, 1);
            assert_eq!(ran.asked, asked, "{wire}");
            assert_eq!((ran.songs.len(), ran.code), (0, Some(code)), "{wire}");
        }
    }

    #[test]
    fn a_decide_hands_on_the_link_of_the_picture_that_it_picked() {
        let nodes = [upload("f", "image", PNG), upload("u", "url", PIC), node("d", "decide", json!({ "model": "j", "mode": "pick" })), music()];
        let wires = ["f.image > d.img1", "u.image > d.img2", "d.image > m.image"];
        let mut picked = [1, 2].map(|pick| run(&nodes, &wires, "", pick));
        picked.sort_by_key(|ran| ran.songs.len());
        // The file is refused as soon as it is known.
        assert_eq!((picked[0].songs.len(), picked[0].code), (0, Some(ErrorCode::InvalidInput)));
        assert_eq!(picked[1].songs[0]["image_url"], PIC);
    }
}
