//! Links to this computer or its own network. NanoGPT cannot open them, so a
//! paid step gets the file instead, and another custom endpoint does too.
//!
//! Whoever wrote such a link chooses what is read on that network. So one is
//! only opened when a custom endpoint returned it that is there itself, or
//! when the user put it into an input step. Any other stops a paid step
//! before it is paid for.

use crate::media::{bytes_to_data_url, download, is_generic, is_no_file, sniff_mime};
use crate::once::Once;
use crate::spec::{node_spec, Runs};
use crate::unset::js_trim;
use crate::{client::redacted, stop, Ctx, ErrorCode, NanoodleError, Node, Result};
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

/// The fields in which a user gives a step a link.
fn link_fields(node: &Node) -> impl Iterator<Item = &str> {
    let takes = |field: &str| node.ty.ends_with("upload") || matches!(node.ty.as_str(), "transcribe" | "cleanvoice") && field == "url";
    node.fields.iter().filter(move |(field, _)| takes(field)).filter_map(|(_, value)| value.as_str())
}

fn refused(message: String, link: &str) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::Download, message).with_url(link)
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

    /// What this port of a step of type `ty` gets for a link that a wire
    /// brings: the link, or the file behind it. `foreign` says that a custom
    /// endpoint on this computer or its network returned it.
    pub fn open<'l>(&self, ctx: &Ctx, ty: &str, port: &str, link: Cow<'l, str>, foreign: bool) -> Result<Cow<'l, str>> {
        let paid = node_spec(ty).is_some_and(|spec| spec.runs == Runs::Network);
        let is_wanted = if foreign { paid || ty == "endpoint" } else { paid && !is_local_link(&ctx.base_url) };
        if !is_wanted || !is_local_link(&link) {
            return Ok(link);
        }
        let refuse = |why: &str, instead: &str| Err(refused(format!(
            "NanoGPT can't open {}, which is on your own computer or network, and {why}. {instead}, or use a public link", redacted(&link)
        ), &link));
        if !foreign && !self.users.contains(js_trim(&link)) {
            return refuse("only an input step or a custom endpoint may bring such a link", "Put the file into an input step");
        }
        let kind = kind_of(port);
        let mut file = self.files.get(format!("{kind} {link}"), || read_file_of_kind(&link, kind))?;
        if file.is_none() && paid && foreign {
            // The server may still have been writing it, and without it the
            // step cannot be paid for.
            file = read_file_of_kind(&link, kind);
        }
        stop::current().check()?;
        match file {
            Some(file) => Ok(file.into()),
            None if !paid => Ok(link),
            None => refuse(
                &format!("the {kind} could not be read there"),
                if foreign { "Have your server return the file itself" } else { "Put the file itself into the input step" },
            ),
        }
    }
}

/// The kind of file that a media port takes.
fn kind_of(port: &str) -> &'static str {
    match port {
        "model" => "model",
        _ if port.contains("audio") => "audio",
        _ if port.contains("video") => "video",
        _ => "image",
    }
}

/// The file behind a link as a `data:` URL of that kind. None when it cannot
/// be read or is something else.
fn read_file_of_kind(link: &str, kind: &str) -> Option<String> {
    let (bytes, stated) = download(link).ok().filter(|(bytes, stated)| !is_no_file(bytes, stated, false))?;
    // A recording may be stated as video.
    let fits = |mime: &&str| mime.split_once('/').is_some_and(|(family, _)| family == kind || kind == "audio" && family == "video");
    let usual = match kind {
        "video" => "video/mp4",
        "audio" => "audio/mpeg",
        "model" => "model/gltf-binary",
        _ => "image/png",
    };
    let mime = [stated.as_str(), sniff_mime(&bytes)].into_iter().find(fits).or(is_generic(&stated).then_some(usual))?;
    Some(bytes_to_data_url(&bytes, Some(mime)))
}

/// Is this exact link in one of these values, or in a list there?
pub(crate) fn holds<'v>(values: impl IntoIterator<Item = &'v Value>, link: &str) -> bool {
    values.into_iter().any(|value| match value {
        Value::Array(items) => items.iter().any(|item| item == link),
        value => value == link,
    })
}

#[cfg(test)]
pub(crate) mod tests;
