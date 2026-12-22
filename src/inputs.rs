//! The values a step's wires delivered.

use crate::spec::port_number;
use crate::values::{has_prefix, is_hosted, value_text};
use crate::{ErrorCode, NanoodleError, Result};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// What one step made: port → value. Shared, so that a large picture is kept
/// once however many steps use it.
pub(crate) type Ports = Arc<Map<String, Value>>;

#[derive(Clone, Debug)]
enum Supplied {
    /// The value of a port of the step at the other end of the wire.
    Wire(Ports, String),
    Own(Value),
    /// Media that a custom endpoint chose. Its links are never read with the
    /// provider's key: the endpoint would choose what the key opens.
    Foreign(Ports, String),
}

/// The data inputs of a step, by port.
#[derive(Clone, Debug, Default)]
pub(crate) struct Inputs(BTreeMap<String, Supplied>);

/// Ports that carry media, whatever shape it has. All others carry text.
pub(crate) fn is_media_port(port: &str) -> bool {
    matches!(
        port,
        "video" | "audio" | "mask" | "depth" | "endframe" | "keyframe" | "background" | "model" | "sheet" | "paletteImage"
    ) || ["img", "image", "vid", "clip", "ref", "frame"].iter().any(|family| port_number(port, family).is_some())
}

impl Inputs {
    /// Take the value of `from`'s `from_port`, which must be there.
    pub fn connect(&mut self, port: &str, from: &Ports, from_port: &str) {
        let value = &from[from_port];
        // A text port carries text: an object such as a Decide's `decision`
        // arrives as compact JSON.
        let supplied = if value.is_string() || is_media_port(port) {
            Supplied::Wire(from.clone(), from_port.to_owned())
        } else {
            Supplied::Own(value_text(value).into())
        };
        self.0.insert(port.to_owned(), supplied);
    }

    /// Take a value that a custom endpoint wrote, maybe through local steps.
    pub fn connect_foreign(&mut self, port: &str, from: &Ports, from_port: &str) -> Result<()> {
        let Some(link) = from[from_port].as_str().filter(|link| is_media_port(port) && !link.is_empty()) else {
            self.connect(port, from, from_port);
            return Ok(());
        };
        if !is_hosted(link) && !has_prefix(link, "data:") {
            return Err(NanoodleError::with_code(
                ErrorCode::InvalidInput, "a custom endpoint's answer is wired in as media, but it is not a web link or a file",
            ));
        }
        self.0.insert(port.to_owned(), Supplied::Foreign(from.clone(), from_port.to_owned()));
        Ok(())
    }

    pub fn get(&self, port: &str) -> Option<&Value> {
        self.0.get(port).map(Supplied::value)
    }

    pub fn contains_key(&self, port: &str) -> bool {
        self.0.contains_key(port)
    }

    /// Port → does it carry something usable?
    pub fn ports(&self) -> Vec<(&str, bool)> {
        self.0.iter().map(|(port, supplied)| (port.as_str(), !crate::values::is_blank(Some(supplied.value())))).collect()
    }

    /// The links on media ports that could lead to the provider: web links,
    /// and paths on its site.
    pub fn media_links(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().filter(|(port, _)| is_media_port(port))
            .filter(|(_, supplied)| !matches!(supplied, Supplied::Foreign(..)))
            .filter_map(|(port, supplied)| Some((port.as_str(), supplied.value().as_str()?)))
            .filter(|(_, link)| is_hosted(link) || link.starts_with('/') && !link.starts_with("//"))
    }

    pub fn set(&mut self, port: String, value: impl Into<Value>) {
        self.0.insert(port, Supplied::Own(value.into()));
    }

    /// The port's text or media URL, unless it is empty.
    pub fn text(&self, port: &str) -> Option<&str> {
        self.get(port)?.as_str().filter(|text| !text.is_empty())
    }

    /// The media on the ports `prefix`, `prefix2`, `prefix3`, … by number.
    /// Empty ones are left out.
    pub fn numbered(&self, prefix: &str) -> Vec<&str> {
        let mut found: Vec<_> = self.0.iter()
            .filter_map(|(port, supplied)| Some((port_number(port, prefix)?, supplied.value().as_str()?)))
            .filter(|(_, value)| !value.is_empty()).collect();
        found.sort_by_key(|(number, _)| *number);
        found.into_iter().map(|(_, value)| value).collect()
    }
}

impl Supplied {
    fn value(&self) -> &Value {
        match self {
            Supplied::Wire(ports, port) | Supplied::Foreign(ports, port) => &ports[port.as_str()],
            Supplied::Own(value) => value,
        }
    }
}

impl From<HashMap<String, Value>> for Inputs {
    fn from(values: HashMap<String, Value>) -> Self {
        Inputs(values.into_iter().map(|(port, value)| (port, Supplied::Own(value))).collect())
    }
}
