//! Links to this computer or its own network. NanoGPT cannot open them, so a
//! paid step gets the file instead, and another custom endpoint does too.
//!
//! Whoever wrote such a link chooses what is read on that network. So one is
//! only opened when a custom endpoint returned it that is there itself, or
//! when the user put it into an input step. Any other stops a paid step
//! before it is paid for, and one that an endpoint elsewhere may have written
//! stops a local step too.

use crate::inputs::Ports;
use crate::media::{bytes_to_data_url, download, is_generic, is_no_file, sniff_mime};
use crate::once::Once;
use crate::spec::{node_spec, port_number, Runs};
use crate::step::Step;
use crate::unset::js_trim;
use crate::values::has_prefix;
use crate::{client::redacted, stop, ErrorCode, NanoodleError, Node, Result};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::HashSet;
use std::net::Ipv4Addr;
use url::{Host, Url};

/// Endings of names that no public address has.
const LOCAL_ENDINGS: [&str; 7] = [".localhost", ".local", ".lan", ".internal", ".home", ".corp", ".home.arpa"];

fn is_local_ipv4(ip: Ipv4Addr) -> bool {
    matches!(ip.octets(), [0 | 10 | 127, ..] | [100, 64..=127, ..] | [169, 254, ..] | [172, 16..=31, ..] | [192, 168, ..])
}

/// Does the link lead to this computer or its own network? Nobody outside can
/// open it. Only the address is read: a public name that points there looks
/// like any other.
pub(crate) fn is_local_link(link: &str) -> bool {
    let Some(url) = Url::parse(js_trim(link)).ok().filter(|url| matches!(url.scheme(), "http" | "https")) else { return false };
    // Dots at the end do not count, and without them "0x7f.1.." is a number
    // that has to be read again.
    let host = url.host_str().unwrap_or_default().trim_end_matches('.');
    match Url::parse(&format!("http://{host}")).as_ref().ok().and_then(Url::host) {
        Some(Host::Ipv4(ip)) => is_local_ipv4(ip),
        Some(Host::Ipv6(ip)) => ip.to_ipv4_mapped().map_or_else(
            || host.starts_with("[::") || matches!(ip.segments()[0], 0xfc00..=0xfdff | 0xfe80..=0xfeff), is_local_ipv4,
        ),
        Some(Host::Domain(name)) => !name.contains('.') || LOCAL_ENDINGS.iter().any(|end| name.ends_with(end)),
        None => false,
    }
}

/// The links that a run may open, and the files behind them, each read once
/// for all steps.
#[derive(Default)]
pub(crate) struct LocalFiles {
    users: HashSet<String>,
    files: Once<Option<String>>,
}

/// The steps that take the link to a sound as a setting too, and the links
/// that they take.
const LINKED_SOUND_STEPS: [(&str, &[&str]); 2] = [("transcribe", &["https:"]), ("cleanvoice", &["https:", "http:"])];

pub(crate) fn takes_sound_link(ty: &str, link: &str) -> bool {
    LINKED_SOUND_STEPS.iter().any(|(step, schemes)| ty == *step && schemes.iter().any(|scheme| has_prefix(link, scheme)))
}

/// The link in such a step's `url`.
pub(crate) fn linked_sound(node: &Node) -> Option<String> {
    let link = js_trim(&node.field_str("url")?).to_owned();
    takes_sound_link(&node.ty, &link).then_some(link)
}

/// The fields in which a user gives a step a link.
fn link_fields(node: &Node) -> impl Iterator<Item = &str> {
    let takes_sound = LINKED_SOUND_STEPS.iter().any(|(ty, _)| node.ty == *ty);
    node.fields.iter().filter(move |(field, _)| node.ty.ends_with("upload") || takes_sound && *field == "url").filter_map(|(_, value)| value.as_str())
}

/// The custom endpoints that had a part in what a step puts out.
#[derive(Clone, Debug, Default)]
pub(crate) struct Writers {
    /// What each of them on this computer or its network returned.
    pub at_home: Vec<Ports>,
    /// There is another one.
    pub strangers: bool,
}

/// Whose rule a link to this computer or its network follows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Origin {
    /// An endpoint that is there itself returned exactly this link as a file.
    Home,
    /// An endpoint elsewhere may have written it.
    Stranger,
    /// Another step. What an endpoint at home says in words counts as that
    /// too, for a chat repeats what it is told.
    Step,
}

impl Writers {
    pub fn origin(&self, link: &str) -> Origin {
        let holds = |value: &Value| value.as_array().map_or(std::slice::from_ref(value), Vec::as_slice).iter().any(|item| item == link);
        let returned = self.at_home.iter().flat_map(|out| out.iter()).any(|(port, value)| port != "text" && holds(value));
        if returned { Origin::Home } else if self.strangers { Origin::Stranger } else { Origin::Step }
    }
}

fn refused(message: String, link: &str) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::Download, message).with_url(link)
}

/// The error for a link that NanoGPT cannot open and nobody opens for it.
fn closed_link(link: &str, why: &str, instead: &str) -> NanoodleError {
    refused(format!(
        "NanoGPT can't open {}, which is on your own computer or network, and {why}. {instead}, or use a public link", redacted(link)
    ), link)
}

fn written_link(link: &str) -> NanoodleError {
    closed_link(link, "only an input step or a custom endpoint may bring such a link", "Put the file into an input step")
}

/// The error for a link that a custom endpoint out on the internet returned.
pub(crate) fn strangers_link(link: &str) -> NanoodleError {
    refused(format!(
        "{} is on your own computer or network, but the custom endpoint that returned it is not, so it was not opened. \
         Have the endpoint return the file itself, or a public link", redacted(link)
    ), link)
}

impl LocalFiles {
    /// For a run of these steps, with the fields they run with.
    pub fn new<'n>(nodes: impl Iterator<Item = &'n Node>) -> Self {
        let users = nodes.flat_map(link_fields).filter(|link| is_local_link(link)).map(|link| js_trim(link).to_owned()).collect();
        LocalFiles { users, files: Once::default() }
    }

    /// Fails for a link that a text is sure to bring to a step at the
    /// provider. The step would stop, after others were paid for.
    pub fn check_written(&self, link: &str) -> Result<()> {
        if is_local_link(link) && !self.users.contains(js_trim(link)) { Err(written_link(link)) } else { Ok(()) }
    }

    /// What this port of a step of type `ty` gets for a link that a wire
    /// brings: the link, or the file behind it.
    pub fn open<'l>(&self, step: &Step, ty: &str, port: &str, link: Cow<'l, str>, origin: Origin) -> Result<Cow<'l, str>> {
        if !is_local_link(&link) {
            return Ok(link);
        }
        let paid = node_spec(ty).is_some_and(|spec| spec.runs == Runs::Network);
        let is_wanted = match origin {
            Origin::Home => paid || ty == "endpoint",
            Origin::Stranger if ty != "endpoint" => return Err(strangers_link(&link)),
            Origin::Stranger => false, // it gets the link as text
            Origin::Step => paid && !is_local_link(step.model_address(step.id)),
        };
        if !is_wanted {
            return Ok(link);
        }
        let from_home = origin == Origin::Home;
        if !from_home {
            self.check_written(&link)?;
        }
        let kind = kind_of(port);
        let mut file = self.files.get(format!("{kind} {link}"), || read_file_of_kind(&link, kind))?;
        if file.is_none() && paid && from_home {
            // The server may still have been writing it, and without it the
            // step cannot be paid for.
            file = read_file_of_kind(&link, kind);
        }
        stop::current().check()?;
        match file {
            Some(file) => Ok(file.into()),
            None if !paid => Ok(link),
            None => Err(closed_link(
                &link, &format!("the {kind} could not be read there"),
                if from_home { "Have your server return the file itself" } else { "Put the file itself into the input step" },
            )),
        }
    }
}

/// The kind of file that a media port takes.
fn kind_of(port: &str) -> &'static str {
    match port {
        "model" => "model",
        "game" => "text",
        _ if port_number(port, "mesh").is_some() => "model",
        _ if port.contains("audio") => "audio",
        _ if port.contains("vid") => "video",
        _ => "image",
    }
}

/// The file behind a link as a `data:` URL of that kind, `text` for a page.
/// None when it cannot be read or is something else.
fn read_file_of_kind(link: &str, kind: &str) -> Option<String> {
    let (bytes, stated) = download(link).ok().filter(|(bytes, stated)| !is_no_file(bytes, stated, false, kind == "text"))?;
    // A recording may be stated as video.
    let fits = |mime: &&str| mime.split_once('/').is_some_and(|(family, _)| family == kind || kind == "audio" && family == "video");
    let usual = match kind {
        "video" => "video/mp4",
        "audio" => "audio/mpeg",
        "model" => "model/gltf-binary",
        "text" => "text/html",
        _ => "image/png",
    };
    let mime = [stated.as_str(), sniff_mime(&bytes)].into_iter().find(fits).or(is_generic(&stated).then_some(usual))?;
    Some(bytes_to_data_url(&bytes, Some(mime)))
}

#[cfg(test)]
pub(crate) mod tests;
