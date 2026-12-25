//! Media values: `data:` URLs, hosted files, and what kind of file they hold.

use crate::client::{fetch_file, media_agents, read_error, Request, Response};
use crate::values::{has_prefix, is_hosted};
use crate::stop::{self, CancelToken, Deadline, Stop};
use crate::{ErrorCode, NanoodleError, Result};
use base64::alphabet;
use base64::engine::{general_purpose::GeneralPurposeConfig, DecodePaddingMode, GeneralPurpose};
use base64::Engine as _;
use serde_json::Value;
use std::borrow::Cow;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The longest `data:` URL a request to NanoGPT can carry. The JavaScript
/// executor uses the same number: 4.4 × 1024 × 1024 characters.
pub(crate) const MEDIA_INLINE_MAX: usize = 4_610_334;

/// Writes padding, and reads text with or without it.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent).with_decode_allow_trailing_bits(true),
);

pub(crate) fn b64_encode(bytes: &[u8]) -> String {
    BASE64.encode(bytes)
}

pub(crate) fn b64_decode(text: &str) -> Result<Vec<u8>> {
    let compact: Cow<[u8]> = if text.bytes().any(|b| b.is_ascii_whitespace()) {
        text.bytes().filter(|b| !b.is_ascii_whitespace()).collect()
    } else {
        text.as_bytes().into()
    };
    BASE64.decode(&compact).map_err(|_| NanoodleError::new("invalid base64 in data: URL"))
}

/// Bytes as a `data:` URL. Without a type, their first bytes tell it.
pub(crate) fn bytes_to_data_url(bytes: &[u8], mime: Option<&str>) -> String {
    let mut url = format!("data:{};base64,", mime.unwrap_or_else(|| sniff_mime(bytes)));
    BASE64.encode_string(bytes, &mut url);
    url
}

/// The bytes and type of a `data:` URL.
pub(crate) fn data_url_bytes(url: &str) -> Result<(Vec<u8>, String)> {
    let (head, body) = url.split_once(',').filter(|(head, _)| has_prefix(head, "data:"))
        .ok_or_else(|| NanoodleError::new("not a data: URL"))?;
    let mut parts = head[5..].split(';');
    let mime = parts.next().filter(|mime| !mime.is_empty()).unwrap_or("application/octet-stream");
    let bytes = if parts.any(|part| part.eq_ignore_ascii_case("base64")) { b64_decode(body)? } else { percent_decode(body) };
    Ok((bytes, mime.to_owned()))
}

fn percent_decode(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let hex = |at: usize| (*bytes.get(at)? as char).to_digit(16);
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match (bytes[at], hex(at + 1), hex(at + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                at += 3;
            }
            (byte, ..) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    out
}

/// SVG is text. A mention of "<svg" inside a comment or a longer tag name is
/// not sufficient. Never parse external declarations.
fn is_svg_prefix(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut s = bytes.trim_ascii_start();
    if s.starts_with(b"<?xml") {
        let Some(end) = s.windows(2).position(|w| w == b"?>") else { return false };
        s = s[end + 2..].trim_ascii_start();
    }
    while s.starts_with(b"<!--") {
        let Some(end) = s.windows(3).position(|w| w == b"-->") else { return false };
        s = s[end + 3..].trim_ascii_start();
    }
    s.len() >= 5 && s[..4].eq_ignore_ascii_case(b"<svg")
        && (s[4].is_ascii_whitespace() || s[4] == b'>' || s[4..].starts_with(b"/>"))
}

/// The type a file's first bytes give away.
pub(crate) fn sniff_mime(b: &[u8]) -> &'static str {
    let at = |offset: usize, text: &[u8]| b.get(offset..).is_some_and(|rest| rest.starts_with(text));
    if at(0, b"\x89PNG") && b.len() >= 8 {
        "image/png"
    } else if at(0, b"\xff\xd8") && b.len() >= 3 {
        "image/jpeg"
    } else if at(0, b"GIF8") {
        "image/gif"
    } else if at(0, b"RIFF") && at(8, b"WEBP") {
        "image/webp"
    } else if at(0, b"RIFF") && at(8, b"WAVE") {
        "audio/wav"
    } else if at(0, b"ID3") || (b.len() >= 2 && b[0] == 0xff && b[1] & 0xe0 == 0xe0) {
        "audio/mpeg"
    } else if at(0, b"OggS") {
        "audio/ogg"
    } else if at(0, b"fLaC") {
        "audio/flac"
    } else if at(4, b"ftyp") && b.len() >= 12 {
        "video/mp4"
    } else if at(0, b"\x1a\x45\xdf\xa3") {
        "video/webm"
    } else if at(0, b"glTF") {
        "model/gltf-binary"
    } else if is_svg_prefix(&b[..b.len().min(3072)]) {
        "image/svg+xml"
    } else {
        "application/octet-stream"
    }
}

/// The type of a base64 picture from an API answer. PNG when unclear.
pub(crate) fn b64_image_mime(b64: &str) -> &'static str {
    // A prefix is enough, even for an SVG with an XML declaration.
    let head: String = b64.chars().take(4096).collect();
    let bytes = b64_decode(&head).unwrap_or_default();
    let mime = sniff_mime(&bytes);
    if mime.starts_with("image/") { mime } else { "image/png" }
}

/// File endings and their types. For a type, the first ending is the one
/// written.
const EXTENSIONS: [(&str, &str); 25] = [
    ("png", "image/png"), ("jpg", "image/jpeg"), ("jpeg", "image/jpeg"), ("gif", "image/gif"), ("webp", "image/webp"),
    ("bmp", "image/bmp"), ("svg", "image/svg+xml"), ("avif", "image/avif"),
    ("mp3", "audio/mpeg"), ("wav", "audio/wav"), ("ogg", "audio/ogg"), ("opus", "audio/ogg"), ("aac", "audio/aac"),
    ("flac", "audio/flac"), ("m4a", "audio/mp4"),
    ("mp4", "video/mp4"), ("webm", "video/webm"), ("mov", "video/quicktime"), ("mkv", "video/x-matroska"),
    ("glb", "model/gltf-binary"), ("gltf", "model/gltf+json"), ("ply", "model/ply"),
    ("txt", "text/plain"), ("json", "application/json"), ("ply", "application/ply"),
];

fn extension_for(mime: &str) -> &'static str {
    EXTENSIONS.iter().find(|(_, listed)| listed.eq_ignore_ascii_case(mime)).map_or("bin", |(extension, _)| extension)
}

pub(crate) fn is_generic(mime: &str) -> bool {
    mime.is_empty() || mime.eq_ignore_ascii_case("application/octet-stream") || mime.eq_ignore_ascii_case("binary/octet-stream")
}

/// A type that says the server sent a page or a message, not a file.
pub(crate) fn is_page(mime: &str) -> bool {
    matches!(mime, "text/html" | "application/xhtml+xml" | "application/json" | "application/problem+json")
}

/// The bytes behind a media URL and the type its host states. Hosts get no
/// credentials.
pub(crate) fn download(url: &str) -> Result<(Vec<u8>, String)> {
    let response = fetch(Request::get(url))?;
    let mime = response.mime();
    let bytes = response.body.map_err(|error| not_fetched(url, read_error(&error).message))?;
    Ok((bytes, mime))
}

/// A good answer. Its body may be larger than the request allows.
fn fetch(request: Request) -> Result<Response> {
    let response = fetch_file(&request, media_agents()).map_err(|error| match error.code {
        Some(ErrorCode::Network | ErrorCode::Timeout | ErrorCode::Download) => not_fetched(&request.url, error.message),
        _ => error,
    })?;
    if !response.ok() {
        return Err(not_fetched(&request.url, format!("http status: {}", response.status)));
    }
    Ok(response)
}

fn not_fetched(url: &str, why: String) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::Download, format!("can't download media: {why}")).with_url(url)
}

/// The bytes of a `data:` or hosted media value.
pub(crate) fn url_bytes(url: &str) -> Result<Vec<u8>> {
    if url.is_empty() {
        Err(NanoodleError::with_code(ErrorCode::MissingInput, "no media input"))
    } else if has_prefix(url, "data:") {
        Ok(data_url_bytes(url)?.0)
    } else if is_hosted(url) {
        Ok(download(url)?.0)
    } else {
        Err(NanoodleError::with_code(ErrorCode::InvalidInput, "media must be a data: or http(s) URL"))
    }
}

/// [`url_bytes`] of a file for Chromium: at most 64 MiB, and here in `time`.
pub(crate) fn url_bytes_within(url: &str, what: &str, time: Duration) -> Result<Vec<u8>> {
    const LIMIT: usize = 64 << 20;
    let too_large = || NanoodleError::with_code(ErrorCode::MediaFailed, format!("{what} exceeds 64 MiB"));
    if is_hosted(url) {
        let request = Request { timeout: Some(time), max_bytes: LIMIT as u64, ..Request::get(url) };
        return fetch(request)?.body.map_err(|_| too_large());
    }
    // Text in a data: URL takes up to three characters for a byte.
    if url.len() > LIMIT * 3 + 256 {
        return Err(too_large());
    }
    url_bytes(url).and_then(|bytes| if bytes.len() > LIMIT { Err(too_large()) } else { Ok(bytes) })
}

/// What a media value holds.
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub struct MediaFile {
    /// The whole file.
    pub bytes: Vec<u8>,
    /// Its type, such as `image/png`. The first bytes tell it when the host
    /// did not.
    pub mime: String,
}

impl MediaFile {
    /// The file ending for its type, without a dot. `bin` when unknown.
    pub fn extension(&self) -> &'static str {
        extension_for(&self.mime)
    }
}

/// Shows the type and size, not the whole file.
impl fmt::Debug for MediaFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MediaFile({}, {} bytes)", self.mime, self.bytes.len())
    }
}

/// A picture, sound, video or 3D file that a workflow takes or made: a
/// `data:` URL that holds the file, or the address of a hosted one.
#[derive(Clone, PartialEq)]
pub struct MediaRef<'a> {
    url: Cow<'a, str>,
}

impl<'a> MediaRef<'a> {
    /// Text that is not a `data:` or http(s) URL is not media.
    pub fn new(url: impl Into<Cow<'a, str>>) -> Option<Self> {
        let url = url.into();
        (has_prefix(&url, "data:") || is_hosted(&url)).then_some(MediaRef { url })
    }

    /// The `data:` URL or address itself.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The type a `data:` URL states. None for a hosted file.
    pub fn mime(&self) -> Option<&str> {
        let head = self.url.split_once(',')?.0;
        has_prefix(head, "data:").then(|| head[5..].split(';').next().unwrap_or_default()).filter(|mime| !mime.is_empty())
    }

    /// The file. A hosted one is downloaded, without any credentials.
    pub fn bytes(&self) -> Result<Vec<u8>> {
        Ok(self.read()?.bytes)
    }

    /// Is the file on another computer, so that reading it takes a download?
    pub fn is_hosted(&self) -> bool {
        is_hosted(&self.url)
    }

    /// The file and its type. A hosted one is downloaded, without any
    /// credentials. A download may take as long as it needs, but a host that
    /// sends nothing for five minutes is given up on, after three tries.
    /// [`MediaRef::read_until`] can stop sooner.
    pub fn read(&self) -> Result<MediaFile> {
        let (bytes, stated) = if is_hosted(&self.url) { download(&self.url)? } else { data_url_bytes(&self.url)? };
        // File hosts often serve models and clips as plain binary.
        let mime = if is_generic(&stated) { sniff_mime(&bytes).to_owned() } else { stated };
        Ok(MediaFile { bytes, mime })
    }

    /// [`MediaRef::read`], but give up on a download that takes longer.
    pub fn read_within(&self, limit: Duration) -> Result<MediaFile> {
        self.read_until(&CancelToken::new(), Some(limit))
    }

    /// [`MediaRef::read`], but give up on a download when the token is
    /// cancelled or, with a limit, when it takes longer than that. A file
    /// that is here already is always returned.
    pub fn read_until(&self, cancel: &CancelToken, limit: Option<Duration>) -> Result<MediaFile> {
        let deadline = limit.and_then(|limit| Deadline::after(limit, "download"));
        let _current = stop::enter(Stop::new(cancel.clone(), deadline));
        self.read()
    }

    /// Write the file and return its path. A path without an extension gets
    /// the one that fits the file. Downloads as [`MediaRef::read`] does.
    pub fn save(&self, path: impl AsRef<Path>) -> Result<PathBuf> {
        let mut path = path.as_ref().to_owned();
        let file = self.read()?;
        if path.extension().is_none() {
            path.set_extension(file.extension());
        }
        std::fs::write(&path, file.bytes).map_err(|e| {
            NanoodleError::with_code(ErrorCode::OutputSaveFailed, format!("couldn't write {}: {e}", path.display()))
        })?;
        Ok(path)
    }
}

/// Shows the type and size, not the whole file.
impl fmt::Debug for MediaRef<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.mime() {
            Some(mime) => write!(f, "MediaRef({mime}, {} characters)", self.url.len()),
            None => write!(f, "MediaRef({})", self.url.split(['?', '#']).next().unwrap_or_default()),
        }
    }
}

impl From<MediaRef<'_>> for Value {
    fn from(media: MediaRef) -> Value {
        Value::String(media.url.into_owned())
    }
}

/// Read a local file as a media input. Its extension tells the type, or
/// else its first bytes.
///
/// ```
/// use nanoodle::{media_from_file, RunOptions, Workflow};
///
/// let workflow = Workflow::from_json(r#"{"nodes":[{"id":"photo","type":"upload"}]}"#)?;
/// let photo = media_from_file("tests/fixtures/media/pixel.png")?;
/// let result = workflow.run(RunOptions::new().input("Image", photo))?;
/// assert_eq!(result.media("photo")?.mime(), Some("image/png"));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn media_from_file(path: impl AsRef<Path>) -> Result<MediaRef<'static>> {
    let path = path.as_ref();
    let bytes = std::fs::read(path)
        .map_err(|e| NanoodleError::unreadable(format_args!("cannot read {}", path.display()), &e))?;
    let extension = path.extension().and_then(|extension| extension.to_str()).unwrap_or_default();
    // Text and JSON are no media, whatever they are called.
    let mime = EXTENSIONS.iter().find(|(listed, _)| listed.eq_ignore_ascii_case(extension)).map(|(_, mime)| *mime)
        .filter(|mime| !matches!(*mime, "text/plain" | "application/json"));
    Ok(MediaRef { url: bytes_to_data_url(&bytes, mime).into() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vector_outputs_retain_their_mime_without_matching_arbitrary_text() {
        for text in [
            "<svg/>", "<svg viewBox='0 0 10 10'>", "\u{feff}  <?xml version='1.0'?>\n<!-- drawing -->\n<svg>",
        ] {
            assert_eq!(b64_image_mime(&b64_encode(text.as_bytes())), "image/svg+xml");
        }
        for text in [
            "", "<svg", "<svg-other>", "<!-- <svg/> -->", "<html><svg>", "<?xml <svg/>", "<!-- <svg/>",
        ] {
            assert_eq!(b64_image_mime(&b64_encode(text.as_bytes())), "image/png");
        }
        assert_eq!(b64_image_mime("R0lGODlh"), "image/gif");
        assert_eq!(b64_image_mime("/9j/4A=="), "image/jpeg");
        assert_eq!(b64_image_mime("UklGRgAAAABXRUJQ"), "image/webp");
    }

    #[test]
    fn data_urls_are_read_with_or_without_base64() {
        for (url, bytes, mime) in [
            ("data:text/plain;base64,Zm8=", &b"fo"[..], "text/plain"),
            ("DATA:audio/wav;rate=8000;BASE64,Zm9v YmFy\n", b"foobar", "audio/wav"),
            ("data:;base64,Zg", b"f", "application/octet-stream"),
            ("data:image/svg+xml,%3Csvg/%3e%", b"<svg/>%", "image/svg+xml"),
        ] {
            assert_eq!(data_url_bytes(url).unwrap(), (bytes.to_vec(), mime.to_owned()), "{url}");
        }
        for url in ["data:image/png;base64,!?", "data:image/png;base64,A", "data:nothing", "https://x.test/a,b"] {
            assert!(data_url_bytes(url).is_err(), "{url}");
        }
        assert_eq!(b64_encode(b"foo"), "Zm9v");
    }
}
