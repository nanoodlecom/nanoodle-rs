//! The public link that an Image, Audio or Video input can hold beside its
//! file, and which hosts are not public.

use crate::graph::Node;
use crate::requirements::held_media;
use crate::unset::js_trim;
use crate::values::{is_blank, value_text};
use crate::{ErrorCode, NanoodleError, Result};
use serde_json::Value;
use url::{Host, Url};

/// Does an IPv4 address that starts with these numbers belong to the reader's
/// own computer or network?
fn is_own_ipv4(numbers: &[u8]) -> bool {
    matches!(numbers, [0 | 10 | 127, ..] | [100, 64..=127, ..] | [169, 254, ..] | [172, 16..=31, ..] | [192, 168, ..])
}

/// Does only the reader's own computer or network know this host? The URL
/// has it as a browser spells it, so 0x7f.1 is 127.0.0.1.
pub(crate) fn is_own_host(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => is_own_ipv4(&ip.octets()),
        Some(Host::Ipv6(ip)) => ["::", "fc", "fd", "fe8", "fe9", "fea", "feb"].iter().any(|start| ip.to_string().starts_with(start)),
        Some(Host::Domain(name)) => {
            let name = name.strip_suffix('.').unwrap_or(name);
            let own = [".localhost", ".local", ".internal", ".lan", ".home", ".corp", ".home.arpa"];
            // With more than one dot at the end, a browser takes numbers for a name.
            let is_number = name.bytes().all(|byte| byte == b'.' || byte.is_ascii_digit());
            let numbers: Vec<u8> = name.split('.').map_while(|part| part.parse().ok()).collect();
            !name.contains('.') || own.iter().any(|end| name.ends_with(end)) || is_number && is_own_ipv4(&numbers)
        }
        None => true,
    }
}

/// The link as a browser spells it. Refuses one that others could not open:
/// it goes into requests as it is.
fn checked(link: &str) -> Result<String> {
    let refused = |why: &str| NanoodleError::with_code(ErrorCode::InvalidInput, why);
    let url = Url::parse(link).ok().filter(|url| url.scheme() == "https")
        .ok_or_else(|| refused("Use a full link that starts with https://."))?;
    if is_own_host(&url) {
        return Err(refused("Only your own computer or network can open this link. Use a public one."));
    }
    Ok(url.into())
}

fn link_of(node: &Node) -> Option<String> {
    let link = node.fields.get("url").map(value_text)?;
    Some(js_trim(&link).to_owned()).filter(|link| !link.is_empty())
}

/// The field for the file of an input step that holds a link and no file, and
/// the link.
pub(crate) fn saved_link(node: &Node) -> Option<(&'static str, Value)> {
    let (field, _) = held_media(&node.ty).filter(|(field, _)| *field != "model" && is_blank(node.fields.get(*field)))?;
    Some((field, link_of(node)?.into()))
}

/// What an input step hands on: its file, or its link once that has been
/// checked.
pub(crate) fn input_media(node: &Node, field: &str) -> Result<String> {
    let media = node.field_str(field).unwrap_or_default();
    match link_of(node).filter(|link| js_trim(&media) == link) {
        Some(link) => checked(&link),
        None => Ok(media),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_public_link_is_spelled_as_a_browser_does() {
        for (link, sent) in [
            ("https://files.example/a.mp4?sig=a%2Fb&exp=1", ""), ("https://93.184.216.34/a.mp4", ""), ("https://172.32.0.1/a.mp4", ""),
            ("https://100.128.0.1/a.mp4", ""), ("https://[2606:4700::1111]/a.mp4", ""), ("https://localhost.example/a.mp4", ""),
            ("https://fc.example/a.mp4", ""), ("https://127.example/a.mp4", ""),
            ("https://127.0.0.1.example/a.mp4", ""), ("https://93.184.216.34../a.mp4", ""),
            ("HTTPS://Files.Example:443/a b.mp4", "https://files.example/a%20b.mp4"),
        ] {
            assert_eq!(checked(link).unwrap(), if sent.is_empty() { link } else { sent });
        }
    }

    #[test]
    fn other_links_are_refused_in_any_spelling() {
        let refusal = |link: &str| checked(link).map_err(|e| (e.code, e.message)).unwrap_err();
        for link in ["", "a.mp4", "files.example/a.mp4", "http://files.example/a.mp4", "ftp://files.example/a.mp4", "javascript:alert(1)",
            "data:audio/wav;base64,AAAA", "file:///etc/passwd", "https://", "https://1.2.3.256/a.mp4"] {
            assert_eq!(refusal(link), (Some(ErrorCode::InvalidInput), "Use a full link that starts with https://.".into()), "{link}");
        }
        for host in ["localhost", "localhost:8787", "localhost.", "app.localhost", "127.0.0.1", "127.9.9.9", "2130706433", "0x7f.1", "0177.0.0.1",
            "0.0.0.0", "10.1.2.3", "10.1.2.3.", "10.1.2.3..", "127.1...", "172.16.0.1%2e.", "172.16.0.1",
            "172.31.255.1", "192.168.1.20:9000", "169.254.169.254", "100.64.0.1", "100.127.0.1",
            "[::1]", "[::]", "[::ffff:192.168.1.1]", "[0:0:0:0:0:ffff:7f00:1]", "[fc00::1]", "[fd00::1]", "[fe80::1]", "[febf::1]", "nas", "NAS.local",
            "nas.local.", "printer.lan", "db.internal", "pc.home", "box.corp", "router.home.arpa", "１２７.0.0.1", "127。0。0。1"] {
            let message = "Only your own computer or network can open this link. Use a public one.";
            assert_eq!(refusal(&format!("https://{host}/a.mp4")), (Some(ErrorCode::InvalidInput), message.into()), "{host}");
        }
    }
}
