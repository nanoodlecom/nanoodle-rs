//! Where a custom endpoint step sends its request, and what it asks for.
//! Both can come from fields or wires, and one text can hold both, because a
//! Choice step offers options such as `chat · http://127.0.0.1:8080/v1`.

use super::Mode;
use crate::inputs::Inputs;
use crate::unset::js_trim;
use crate::values::{is_blank, is_hosted, value_text};
use crate::{ErrorCode, NanoodleError, Node, Result};
use serde_json::Value;
use url::{Host, Url};

/// Used when a graph stores no address at all.
const DEFAULT_URL: &str = "http://127.0.0.1:8787/v1/chat/completions";

/// Plain http is for this computer and the local network. The parser has
/// normalised the host by now, so `127.1` or an octal number is what a
/// browser would connect to.
fn is_nearby(host: &Host<&str>) -> bool {
    match host {
        Host::Domain(name) => *name == "localhost" || name.ends_with(".local"),
        Host::Ipv4(ip) => ip.octets() == [127, 0, 0, 1] || ip.is_private() || ip.is_link_local(),
        Host::Ipv6(ip) => ip.is_loopback(),
    }
}

/// Does the link lead to this computer or its own network? Nobody outside can
/// open it.
pub(crate) fn is_local_link(link: &str) -> bool {
    let link = js_trim(link);
    is_hosted(link) && Url::parse(link).is_ok_and(|url| url.host().is_some_and(|host| is_nearby(&host)))
}

/// The address, when a request may go there.
pub(super) fn allowed(address: &str) -> Result<Url> {
    let refused = |why: &str| Err(NanoodleError::with_code(ErrorCode::InvalidSetting, why));
    if js_trim(address).is_empty() {
        return refused("URL required — set the custom endpoint URL");
    }
    let Some(url) = Url::parse(js_trim(address)).ok().filter(|url| matches!(url.scheme(), "http" | "https")) else {
        return refused("that URL isn’t allowed — use http://localhost, 127.0.0.1, a LAN host, or https");
    };
    if !url.username().is_empty() || url.password().is_some() {
        return refused("that URL isn’t allowed — don’t put credentials in the URL; use the Authorization field");
    }
    if url.scheme() == "http" && !url.host().is_some_and(|host| is_nearby(&host)) {
        return refused("that URL isn’t allowed — http is only for localhost, 127.0.0.1, or a LAN host; use https for a public host");
    }
    Ok(url)
}

/// What one text says about the target.
#[derive(Default)]
struct Route {
    mode: Option<Mode>,
    url: Option<String>,
    /// Just the path, to be joined to the stored address.
    path: Option<String>,
}

fn is_path(text: &str) -> bool {
    text.len() > 1 && text.starts_with('/') && !text.contains(|c: char| c.is_whitespace() || matches!(c, '·' | '|' | '•'))
}

/// The first web address in a text, without the punctuation after it.
fn find_url(text: &str) -> Option<&str> {
    let low = text.to_ascii_lowercase();
    let start = ["http://", "https://"].iter().filter_map(|scheme| low.find(scheme)).min()?;
    let rest = &text[start..];
    let end = rest.find(|c: char| c.is_whitespace() || c == ')').unwrap_or(rest.len());
    let url = rest[..end].trim_end_matches(['.', ',', ';']);
    (!url.ends_with("://")).then_some(url)
}

/// Without a remark in brackets at its end, such as `/v1/chat (fast)`.
fn without_remark(text: &str) -> &str {
    let text = text.trim_end();
    let Some((before, remark)) = text.strip_suffix(')').and_then(|text| text.rsplit_once('(')) else { return text };
    if remark.contains(')') || !before.ends_with(char::is_whitespace) { text } else { before.trim_end() }
}

fn parse_route(text: &str) -> Route {
    let text = js_trim(text);
    if let Some(mode) = Mode::parse(text) {
        return Route { mode: Some(mode), ..Route::default() };
    }
    let separates = |c: char| c.is_whitespace() || matches!(c, '·' | '|' | '•' | ':' | '-');
    let named = Mode::ALL.into_iter().find_map(|(name, mode)| {
        let rest = text.get(name.len()..).filter(|_| text[..name.len()].eq_ignore_ascii_case(name))?;
        rest.starts_with(separates).then(|| (mode, rest.trim_start_matches(separates)))
    });
    let (mode, rest) = named.map_or((None, text), |(mode, rest)| (Some(mode), rest));
    let rest = without_remark(rest).trim();
    let url = find_url(rest).map(str::to_owned);
    let path = Some(rest).filter(|rest| url.is_none() && is_path(rest)).map(str::to_owned);
    Route { mode, url, path }
}

/// The path as a browser's address bar would add it: anything that is not
/// the query is part of it, also a `#`.
fn join_path(base: &str, path: &str) -> Option<String> {
    let mut url = Url::parse(js_trim(base)).ok()?;
    let (path, query) = path.split_once('?').map_or((path, None), |(path, query)| (path, Some(query)));
    url.set_path(path);
    url.set_query(query);
    Some(url.into())
}

/// The address and the mode. A wire wins over a field. The default address
/// applies only when the graph stores none; an emptied one is an error later.
pub(super) fn resolve(node: &Node, inputs: &Inputs) -> (String, Mode) {
    let stored = |field: &str| node.fields.get(field).map(value_text).unwrap_or_default();
    let wired = |port: &str| inputs.get(port).filter(|value: &&Value| !is_blank(Some(value))).map(value_text);
    let stored_url = if node.fields.contains_key("url") { stored("url") } else { DEFAULT_URL.to_owned() };
    let address = wired("url").unwrap_or_else(|| stored_url.clone());
    let (mut route, by_mode) = (parse_route(&address), parse_route(&wired("mode").unwrap_or_else(|| stored("mode"))));
    if route.url.is_none() {
        if let Some(path) = route.path.as_ref().or(by_mode.path.as_ref()) {
            let base = parse_route(&stored_url).url.unwrap_or(stored_url);
            route.url = join_path(&base, path);
        }
    }
    let fallback = || Mode::parse(js_trim(&stored("mode"))).unwrap_or(Mode::Chat);
    match (route, by_mode) {
        (Route { url: Some(url), mode: Some(mode), .. }, _) | (_, Route { url: Some(url), mode: Some(mode), .. }) => (url, mode),
        (route, by_mode) => {
            let mode = by_mode.mode.or(route.mode).unwrap_or_else(fallback);
            (route.url.unwrap_or_else(|| js_trim(&address).to_owned()), mode)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn plain_http_stays_near_and_logins_stay_out() {
        for good in [
            "https://api.example.com/v1", "http://localhost:1/x", "http://127.1/x", "http://0x7f000001/x", "http://[::1]/x",
            "http://10.0.0.8/x", "http://172.31.0.1/x", "http://192.168.1.2/x", "http://169.254.1.1/x", " http://NAS.local/x ",
        ] {
            assert!(allowed(good).is_ok(), "{good}");
        }
        for bad in [
            "", "example.com/x", "ftp://127.0.0.1/x", "file:///etc/passwd", "http://example.com/x", "http://127.0.0.2/x", "http://172.32.0.1/x",
            "http://localhost.example.com/x", "http://10.0.0.1.example.com/x", "http://010.0.0.1/x", "http://example.com\\@127.0.0.1/x",
            "https://me:secret@api.example.com/x", "http://me@localhost/x",
        ] {
            let error = allowed(bad).unwrap_err();
            assert_eq!(error.code, Some(ErrorCode::InvalidSetting), "{bad}");
            assert!(!error.message.contains("secret"));
        }
    }

    #[test]
    fn a_wire_can_bring_an_address_a_path_or_a_mode() {
        let node = |fields: Value| serde_json::from_value::<Value>(fields).map(|fields| Node {
            id: "e".into(), ty: "endpoint".into(), name: None, fields: fields.as_object().unwrap().clone(), unknown: false,
        }).unwrap();
        let base = json!({ "url": "http://localhost:1/v1?old=1", "mode": "chat" });
        for (fields, wire, url, mode) in [
            (base.clone(), None, "http://localhost:1/v1?old=1", Mode::Chat),
            (base.clone(), Some(("url", "/a/../b#c?x=1")), "http://localhost:1/b%23c?x=1", Mode::Chat),
            (base.clone(), Some(("mode", "image · /v1/images (fast)")), "http://localhost:1/v1?old=1", Mode::Image),
            (base.clone(), Some(("url", "Audio | https://a.test/speech.")), "https://a.test/speech", Mode::Audio),
            (base.clone(), Some(("mode", "JSON")), "http://localhost:1/v1?old=1", Mode::Json),
            (json!({}), None, DEFAULT_URL, Mode::Chat),
            (json!({ "url": "" }), None, "", Mode::Chat),
        ] {
            let inputs = wire.map(|(port, text)| Inputs::from(std::collections::HashMap::from([(port.to_owned(), json!(text))]))).unwrap_or_default();
            assert_eq!(resolve(&node(fields), &inputs), (url.to_owned(), mode), "{wire:?}");
        }
    }
}
