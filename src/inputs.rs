//! The values a step's wires delivered.

use crate::local_links::Writers;
use crate::spec::port_number;
use crate::unset::js_trim;
use crate::values::{has_prefix, is_blank, is_link, value_text};
use crate::{ErrorCode, NanoodleError, Result};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// What one step made: port → value. Shared, so that a large picture is kept
/// once however many steps use it.
pub(crate) type Ports = Arc<Map<String, Value>>;

#[derive(Clone, Debug)]
enum Supplied {
    /// The value of a port of the step at the other end of the wire, or one
    /// of a list there.
    Wire(Ports, String, Option<usize>),
    Own(Value),
}

/// The data inputs of a step, by port.
#[derive(Clone, Debug, Default)]
pub(crate) struct Inputs {
    ports: BTreeMap<String, Supplied>,
    /// The ports in the order of their wires. It decides between `image` and
    /// `image1`, which have the same number.
    order: Vec<String>,
}

/// Ports that carry media, whatever shape it has. All others carry text.
pub(crate) fn is_media_port(port: &str) -> bool {
    matches!(
        port,
        "video" | "mask" | "depth" | "endframe" | "keyframe" | "background" | "material" | "model" | "sheet" | "paletteImage"
            | "reference" | "game" | "drawing" | "presenter_image" | "presenter_audio" | "guest_image" | "guest_audio"
    ) || ["img", "image", "audio", "vid", "clip", "ref", "refvideo", "refaudio", "frame", "mesh"].iter().any(|family| port_number(port, family).is_some())
}

/// Do these ports of a step take a list of pictures on one wire? The others
/// use its first.
fn takes_list(ty: &str, port: &str) -> bool {
    match ty {
        "endpoint" => true,
        "edit" => port_number(port, "image").is_some(),
        "llm" | "decide" => port_number(port, "img").is_some(),
        _ => false,
    }
}

/// A path on the provider's own site.
pub(crate) fn is_provider_path(link: &str) -> bool {
    link.starts_with('/') && !link.starts_with("//")
}

/// One end of a wire: a port of the step called `name`.
pub(crate) struct Supplier<'a> {
    pub ports: &'a Ports,
    pub port: &'a str,
    /// One item of the list on that port.
    pub place: Option<usize>,
    pub name: &'a dyn Fn() -> String,
    /// The custom endpoints that had a part in it.
    pub writers: Option<&'a Writers>,
}

impl Inputs {
    /// Take a value for this port of a step of type `ty`. It must be there.
    pub fn connect(&mut self, ty: &str, port: &str, from: &Supplier) -> Result<()> {
        let value = value_at(from.ports, from.port, from.place);
        let whole = || Supplied::Wire(from.ports.clone(), from.port.to_owned(), from.place);
        self.order.push(port.to_owned());
        if !is_media_port(port) {
            // A text port carries text: an object such as a Decide's
            // `decision` arrives as compact JSON.
            let supplied = if value.is_string() { whole() } else { Supplied::Own(value_text(value).into()) };
            self.ports.insert(port.to_owned(), supplied);
            return Ok(());
        }
        let is_media = |value: &Value| value.as_str().is_some_and(|link| {
            is_link(link) || ["data:", "blob:"].iter().any(|scheme| has_prefix(link, scheme)) || from.writers.is_none() && is_provider_path(link)
        });
        let supplied = match value {
            Value::Array(items) => {
                let filled: Vec<usize> = (0..items.len()).filter(|&index| !is_blank(Some(&items[index]))).collect();
                match filled[..] {
                    [] => Supplied::Own("".into()),
                    [first, ..] if filled.len() == 1 || !takes_list(ty, port) => {
                        Supplied::Wire(from.ports.clone(), from.port.to_owned(), Some(first))
                    }
                    _ if filled.len() == items.len() => whole(),
                    _ => Supplied::Own(filled.into_iter().map(|index| items[index].clone()).collect()),
                }
            }
            _ if is_blank(Some(value)) => Supplied::Own("".into()),
            // A text can have spaces around the link, and one to a 3D file is
            // always read from a text.
            Value::String(link) if (from.writers.is_none() || ty == "model3d" && port == "model") && js_trim(link).len() < link.len() => {
                Supplied::Own(js_trim(link).into())
            }
            _ => whole(),
        };
        let usable = match supplied.value() {
            Value::Array(items) => items.iter().all(is_media),
            value => *value == "" || is_media(value),
        };
        if !usable {
            return Err(NanoodleError::with_code(ErrorCode::InvalidInput, if from.writers.is_some() {
                "a custom endpoint's answer is wired in as media, but it is not a web link or a file".into()
            } else {
                format!("the {port} port needs a link to a file or the file itself, but {} gave something else", (from.name)())
            }));
        }
        self.ports.insert(port.to_owned(), supplied);
        Ok(())
    }

    pub fn get(&self, port: &str) -> Option<&Value> {
        self.ports.get(port).map(Supplied::value)
    }

    pub fn contains_key(&self, port: &str) -> bool {
        self.ports.contains_key(port)
    }

    /// Port → does it carry something usable? In the order of the wires.
    pub fn ports(&self) -> Vec<(&str, bool)> {
        let mut ports: Vec<_> = self.ports.iter().map(|(port, supplied)| (port.as_str(), !is_blank(Some(supplied.value())))).collect();
        ports.sort_by_key(|(port, _)| self.place(port));
        ports
    }

    fn place(&self, port: &str) -> Option<usize> {
        self.order.iter().position(|wired| wired == port)
    }

    /// The ports that got several pictures, and how many.
    pub fn lists(&self) -> Vec<(&str, usize)> {
        let count = |supplied: &Supplied| supplied.value().as_array().map(Vec::len).filter(|count| *count > 1);
        self.ports.iter().filter_map(|(port, supplied)| Some((port.as_str(), count(supplied)?))).collect()
    }

    /// The files and links on a media port, each with its place in a list.
    pub fn media(&self, port: &str) -> impl Iterator<Item = (usize, &str)> {
        self.get(port).filter(|_| is_media_port(port)).into_iter().flat_map(texts)
    }

    /// Put another link in the place of one that [`Inputs::media`] gave.
    pub fn replace(&mut self, port: &str, place: usize, link: String) {
        let Some(supplied) = self.ports.get_mut(port) else { return };
        if supplied.value().is_array() {
            let mut list = supplied.value().clone();
            list[place] = link.into();
            *supplied = Supplied::Own(list);
        } else {
            *supplied = Supplied::Own(link.into());
        }
    }

    /// Give the ports other names.
    pub fn rename(&mut self, name: impl Fn(&str) -> Result<String>) -> Result<()> {
        self.ports = std::mem::take(&mut self.ports).into_iter().map(|(port, value)| Ok((name(&port)?, value))).collect::<Result<_>>()?;
        self.order = self.order.iter().map(|port| name(port)).collect::<Result<_>>()?;
        Ok(())
    }

    /// The port's text or media URL, unless it is empty.
    pub fn text(&self, port: &str) -> Option<&str> {
        self.get(port)?.as_str().filter(|text| !text.is_empty())
    }

    /// The ports with text or a media URL that is not empty, in the order of
    /// their wires.
    pub fn filled(&self) -> Vec<(&str, &str)> {
        let mut filled: Vec<_> = self.ports.keys().filter_map(|port| Some((port.as_str(), self.text(port)?))).collect();
        filled.sort_by_key(|(port, _)| self.place(port));
        filled
    }

    /// The media on the ports `prefix`, `prefix2`, `prefix3`, … by number, then by wire,
    /// with every item of a list. Empty ones are left out.
    pub fn numbered(&self, prefix: &str) -> Vec<&str> {
        let mut found: Vec<_> = self.ports.iter()
            .filter_map(|(port, supplied)| Some(((port_number(port, prefix)?, self.place(port)), supplied.value())))
            .collect();
        found.sort_by_key(|(place, _)| *place);
        found.into_iter().flat_map(|(_, value)| texts(value)).map(|(_, text)| text).filter(|text| !text.is_empty()).collect()
    }
}

/// The text of a value, or each text in a list, with its place.
fn texts(value: &Value) -> impl Iterator<Item = (usize, &str)> {
    value.as_array().map_or(std::slice::from_ref(value), Vec::as_slice).iter().enumerate()
        .filter_map(|(place, item)| Some((place, item.as_str()?)))
}

/// What a port holds, or one item of the list there.
fn value_at<'p>(ports: &'p Ports, port: &str, place: Option<usize>) -> &'p Value {
    place.map_or(&ports[port], |place| &ports[port][place])
}

impl Supplied {
    fn value(&self) -> &Value {
        match self {
            Supplied::Wire(ports, port, place) => value_at(ports, port, *place),
            Supplied::Own(value) => value,
        }
    }
}

impl From<HashMap<String, Value>> for Inputs {
    fn from(values: HashMap<String, Value>) -> Self {
        let ports = values.into_iter().map(|(port, value)| (port, Supplied::Own(value))).collect();
        Inputs { ports, order: Vec::new() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PIC: &str = "https://files.example.test/a.png";

    fn wired(ty: &str, port: &str, value: Value, foreign: bool) -> Result<Inputs> {
        let mut inputs = Inputs::default();
        let ports = Arc::new(Map::from_iter([("images".to_owned(), value)]));
        inputs.connect(ty, port, &Supplier { ports: &ports, port: "images", place: None, name: &|| "Pics".into(), writers: foreign.then_some(&Writers::default()) })?;
        Ok(inputs)
    }

    #[test]
    fn a_list_of_pictures_goes_whole_to_the_steps_that_take_one() {
        let list = json!(["", PIC, null, "/v1/media/content?id=1", "  "]);
        let whole = json!([PIC, "/v1/media/content?id=1"]);
        for (ty, port, expected) in [
            ("edit", "image2", &whole), ("endpoint", "image", &whole), ("llm", "img", &whole), ("decide", "img3", &whole),
            ("vision", "image", &json!(PIC)), ("resize", "image", &json!(PIC)),
        ] {
            assert_eq!(wired(ty, port, list.clone(), false).unwrap().get(port), Some(expected), "{ty}");
        }
        assert_eq!(wired("edit", "image", json!([null, PIC]), false).unwrap().get("image"), Some(&json!(PIC)));
        for empty in [json!([]), json!([""]), json!(" "), json!(null)] {
            assert_eq!(wired("edit", "image", empty, false).unwrap().ports(), [("image", false)]);
        }
        let mut inputs = wired("edit", "image", list, false).unwrap();
        assert_eq!(inputs.numbered("image").len(), 2);
        assert_eq!(inputs.media("image").map(|(place, _)| place).collect::<Vec<_>>(), [0, 1]);
        inputs.replace("image", 1, "data:,x".into());
        assert_eq!(inputs.numbered("image"), [PIC, "data:,x"]);
    }

    #[test]
    fn only_a_link_or_a_file_is_media() {
        for value in [json!("a red fox"), json!("//host/x.png"), json!(7), json!({ "url": PIC }), json!([PIC, "a red fox"])] {
            let error = wired("edit", "image", value, false).unwrap_err();
            assert_eq!(error.code, Some(ErrorCode::InvalidInput));
            assert_eq!(error.message, "the image port needs a link to a file or the file itself, but Pics gave something else");
        }
        assert_eq!(wired("edit", "image", json!(format!(" {PIC}\n")), false).unwrap().get("image"), Some(&json!(PIC)));
        assert!(wired("edit", "image", json!(format!(" {PIC}")), true).is_err());
        // The endpoint would choose what the key opens.
        assert!(wired("edit", "image", json!([PIC, "/v1/media/content?id=1"]), true).is_err());
        assert!(wired("edit", "image", json!([PIC, PIC]), true).is_ok());
    }
}
