//! Media values: `data:` URLs, hosted files, and what kind of file they hold.

use crate::client::{fetch_file, media_agents, read_error, redacted, Request, Response};
use crate::local_media::is_avif;
use crate::values::{has_prefix, is_hosted};
use crate::stop::{self, CancelToken, Deadline, Stop};
use crate::unset::js_space;
use crate::{ErrorCode, Kind, NanoodleError, Result};
use base64::alphabet;
use base64::engine::{general_purpose::GeneralPurposeConfig, DecodePaddingMode, GeneralPurpose};
use base64::Engine as _;
use serde_json::{json, Value};
use std::borrow::Cow;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use url::Url;

/// The longest `data:` URL a request to NanoGPT can carry. The JavaScript
/// executor uses the same number: 4.4 × 1024 × 1024 characters.
pub(crate) const MEDIA_INLINE_MAX: usize = 4_613_734;

/// What fills a request, in characters.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Sizes {
    pub model: usize,
    pub video: usize,
    pub audio: usize,
    pub image: usize,
    pub file: usize,
    pub text: usize,
}

impl Sizes {
    pub fn total(&self) -> usize {
        self.model + self.video + self.audio + self.image + self.file + self.text
    }

    /// Count what a port of this kind brings. A link takes next to nothing.
    pub fn add_as(&mut self, kind: Kind, url: &str) {
        let length = if has_prefix(url, "data:") { url.len() } else { 0 };
        *match kind {
            Kind::Video => &mut self.video,
            Kind::Audio => &mut self.audio,
            _ => &mut self.text,
        } += length;
    }

    /// Count a file by its own type.
    pub fn add(&mut self, url: &str) {
        let kind = url.get(5..).filter(|_| has_prefix(url, "data:")).map(|rest| rest.split('/').next().unwrap_or_default().to_ascii_lowercase());
        let Some(kind) = kind else { return };
        *match kind.as_str() {
            "model" => &mut self.model,
            "video" => &mut self.video,
            "audio" => &mut self.audio,
            "image" => &mut self.image,
            _ => &mut self.file,
        } += url.len();
    }

    /// The files and the text in a JSON body of this length.
    pub fn of_request(body: &Value, length: usize) -> Self {
        let mut sizes = Sizes::default();
        sizes.add_files(body);
        sizes.text = length.saturating_sub(sizes.total());
        sizes
    }

    pub fn add_files(&mut self, body: &Value) {
        match body {
            Value::String(text) => self.add(text),
            Value::Array(items) => items.iter().for_each(|item| self.add_files(item)),
            Value::Object(entries) => for (key, value) in entries {
                match (key.as_str(), value) {
                    ("model_url", Value::String(mesh)) if has_prefix(mesh, "data:") => self.model += mesh.len(),
                    ("input_audio", sound) => self.audio += sound["data"].as_str().map_or(0, str::len),
                    _ => self.add_files(value),
                }
            },
            _ => {}
        }
    }

    /// The error for a request over the limit, named after what fills most of
    /// it. A 3D file always gives the name, because the pictures beside it are
    /// made to fit.
    pub fn too_large(&self) -> NanoodleError {
        let kinds = [
            (self.text, "request body is too large (~4 MB max) — shorten the text"),
            (self.video, "this video is too large to send (~4 MB limit of one request) — make it smaller with a Trim video step, or use a public link to it"),
            (self.audio, "this audio is too large to send (~4 MB limit of one request) — cut it with a Trim audio step, or use a public link to it"),
            (self.image, "these pictures are too large to send (~4 MB limit of one request) — use fewer or smaller pictures"),
            (self.file, "this file is too large to send (~4 MB limit of one request) — use a smaller one"),
        ];
        NanoodleError::with_code(ErrorCode::BodyTooLarge, if self.model > 0 {
            format!(
                "This 3D file is too large to send: {:.1} MB, and the limit is about 3 MB. Use a smaller file, or give the 3D input a public link to it.",
                self.model as f64 * 0.75 / 1_048_576.0
            )
        } else {
            kinds.into_iter().reduce(|most, kind| if kind.0 > most.0 { kind } else { most }).map_or("", |(_, message)| message).to_owned()
        })
    }
}

/// Writes padding, and reads text with or without it.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent).with_decode_allow_trailing_bits(true),
);

pub(crate) fn b64_encode(bytes: &[u8]) -> String {
    BASE64.encode(bytes)
}

fn compact_base64(text: &str) -> Cow<'_, [u8]> {
    if text.bytes().any(|b| b.is_ascii_whitespace()) {
        text.bytes().filter(|b| !b.is_ascii_whitespace()).collect()
    } else {
        text.as_bytes().into()
    }
}

pub(crate) fn b64_decode(text: &str) -> Result<Vec<u8>> {
    BASE64.decode(compact_base64(text)).map_err(|_| NanoodleError::with_code(ErrorCode::InvalidInput, "this file is damaged: its base64 text cannot be read"))
}

/// Bytes as a `data:` URL. Without a type, their first bytes tell it.
pub(crate) fn bytes_to_data_url(bytes: &[u8], mime: Option<&str>) -> String {
    let mut url = format!("data:{};base64,", mime.unwrap_or_else(|| sniff_mime(bytes)));
    BASE64.encode_string(bytes, &mut url);
    url
}

/// Is this text a file in an address, and not words such as "Data: 7,
/// roughly"?
pub(crate) fn holds_file(text: &str) -> bool {
    let head = text.get(5..).filter(|_| has_prefix(text, "data:")).and_then(|rest| rest.split_once(',')).map(|(head, _)| head);
    head.is_some_and(|head| !head.split(';').next().unwrap_or_default().contains(js_space))
}

/// Can we read any bytes from this inline reply? Check the full encoding
/// without keeping a second copy of a large picture or recording.
pub(crate) fn has_inline_bytes(text: &str) -> bool {
    let Some((head, body)) = text.split_once(',').filter(|_| holds_file(text)) else { return false };
    if !head.split(';').skip(1).any(|part| part.eq_ignore_ascii_case("base64")) {
        return !body.is_empty();
    }
    let compact = compact_base64(body);
    let mut reader = base64::read::DecoderReader::new(compact.as_ref(), &BASE64);
    std::io::copy(&mut reader, &mut std::io::sink()).is_ok_and(|count| count > 0)
}

/// The bytes and type of a `data:` URL.
pub(crate) fn data_url_bytes(url: &str) -> Result<(Vec<u8>, String)> {
    let (head, body) = url.split_once(',').filter(|(head, _)| has_prefix(head, "data:"))
        .ok_or_else(|| NanoodleError::with_code(ErrorCode::InvalidInput, "not a data: URL"))?;
    let mut parts = head[5..].split(';');
    let mime = parts.next().filter(|mime| !mime.is_empty()).unwrap_or("application/octet-stream");
    let bytes = if parts.any(|part| part.eq_ignore_ascii_case("base64")) { b64_decode(body)? } else { percent_decode(body) };
    Ok((bytes, mime.to_owned()))
}

pub(crate) fn percent_decode(text: &str) -> Vec<u8> {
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

/// How much of the start of a file is looked at to tell an SVG.
const SVG_HEAD: usize = 6144;

/// SVG is text. Its first tag may stand after a declaration, comments and a
/// document type. A mention of "<svg" inside one of them or a longer tag name
/// is not sufficient. Never parse external declarations.
fn is_svg_prefix(bytes: &[u8]) -> bool {
    let starts = |s: &[u8], word: &[u8]| s.get(..word.len()).is_some_and(|start| start.eq_ignore_ascii_case(word));
    let mut s = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes).trim_ascii_start();
    let mut first = true;
    loop {
        let close: &[u8] = if first && starts(s, b"<?xml") {
            b">"
        } else if s.starts_with(b"<!--") {
            b"-->"
        } else if starts(s, b"<!doctype") {
            // A [ opens declarations of its own.
            if s.iter().find(|c| matches!(c, b'[' | b'>')) == Some(&b'[') { b"]>" } else { b">" }
        } else {
            break;
        };
        let Some(end) = s[4..].windows(close.len()).position(|w| w == close) else { return false };
        s = s[4 + end + close.len()..].trim_ascii_start();
        first = false;
    }
    starts(s, b"<svg") && s.get(4).is_some_and(|c| c.is_ascii_whitespace() || *c == b'>' || s[4..].starts_with(b"/>"))
}

/// Does this `data:` URL hold an SVG? A link says no: nobody knows yet what
/// it leads to.
pub(crate) fn is_svg_url(url: &str) -> bool {
    // Its start will do. Text takes up to three characters for a byte. As
    // base64 that is more than enough, and still whole groups of four, unless
    // it is broken into lines.
    let start = url.find(',').and_then(|comma| url.get(..comma + 1 + 3 * SVG_HEAD)).unwrap_or(url);
    data_url_bytes(start).or_else(|_| data_url_bytes(url)).is_ok_and(|(bytes, _)| sniff_mime(&bytes) == "image/svg+xml")
}

fn is_ply(bytes: &[u8]) -> bool {
    let mut lines = bytes[..bytes.len().min(64)].split_inclusive(|b| *b == b'\n')
        .map(|line| line.strip_suffix(b"\r\n").or(line.strip_suffix(b"\n")).unwrap_or_default());
    lines.next() == Some(b"ply") && lines.next().is_some_and(|format| {
        [&b"format ascii 1.0"[..], b"format binary_little_endian 1.0", b"format binary_big_endian 1.0"].contains(&format)
    })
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
        match &b[8..12] {
            _ if is_avif(b) => "image/avif",
            b"M4A " => "audio/mp4",
            b"qt  " => "video/quicktime",
            _ => "video/mp4",
        }
    } else if at(0, b"\x1a\x45\xdf\xa3") {
        "video/webm"
    } else if at(0, b"BM") && at(6, &[0; 4]) {
        // Two of its fields are reserved and always zero.
        "image/bmp"
    } else if at(0, b"FORM") && (at(8, b"AIFF") || at(8, b"AIFC")) {
        "audio/aiff"
    } else if at(0, b"glTF") {
        "model/gltf-binary"
    } else if at(0, b"Kaydara FBX Binary") {
        "model/fbx"
    } else if is_ply(b) {
        "model/ply"
    } else if is_svg_prefix(&b[..b.len().min(SVG_HEAD)]) {
        "image/svg+xml"
    } else {
        "application/octet-stream"
    }
}

/// The type of a base64 picture from an API answer. PNG when unclear.
pub(crate) fn b64_image_mime(b64: &str) -> &'static str {
    // A prefix is enough, even for an SVG with an XML declaration.
    let head: String = b64.chars().take(SVG_HEAD / 3 * 4).collect();
    let bytes = b64_decode(&head).unwrap_or_default();
    let mime = sniff_mime(&bytes);
    if mime.starts_with("image/") { mime } else { "image/png" }
}

/// File endings and their types. For a type, the first ending is the one
/// written. For an ending, the first type is the one it is read as; the
/// others are more names that hosts and browsers have for it.
const EXTENSIONS: &[(&str, &str)] = &[
    ("png", "image/png"), ("jpg", "image/jpeg"), ("jpeg", "image/jpeg"), ("jpg", "image/jpg"), ("gif", "image/gif"), ("webp", "image/webp"),
    ("bmp", "image/bmp"), ("svg", "image/svg+xml"), ("avif", "image/avif"), ("apng", "image/apng"),
    ("ico", "image/vnd.microsoft.icon"), ("ico", "image/x-icon"), ("cur", "image/x-win-bitmap"),
    ("mp3", "audio/mpeg"), ("mp3", "audio/mp3"),
    ("wav", "audio/wav"), ("wav", "audio/x-wav"), ("wav", "audio/wave"), ("wav", "audio/vnd.wave"),
    ("ogg", "audio/ogg"), ("opus", "audio/ogg"), ("ogg", "audio/opus"), ("aac", "audio/aac"),
    ("flac", "audio/flac"), ("flac", "audio/x-flac"), ("m4a", "audio/mp4"), ("m4a", "audio/m4a"), ("m4a", "audio/x-m4a"),
    ("aiff", "audio/aiff"), ("aif", "audio/aiff"), ("aiff", "audio/x-aiff"),
    ("mp4", "video/mp4"), ("webm", "video/webm"), ("webm", "audio/webm"), ("mov", "video/quicktime"), ("mkv", "video/x-matroska"),
    ("glb", "model/gltf-binary"), ("gltf", "model/gltf+json"),
    ("ply", "model/ply"), ("ply", "application/ply"), ("ply", "application/x-ply"),
    ("fbx", "model/fbx"), ("obj", "model/obj"), ("stl", "model/stl"), ("usdz", "model/vnd.usdz+zip"), ("3mf", "model/3mf"),
    ("pdf", "application/pdf"), ("txt", "text/plain"), ("md", "text/markdown"), ("csv", "text/csv"), ("json", "application/json"), ("html", "text/html"),
];

/// The ending for a type, without a dot. `bin` when unknown.
pub(crate) fn extension_for(mime: &str) -> &'static str {
    EXTENSIONS.iter().find(|(_, listed)| listed.eq_ignore_ascii_case(mime)).map_or("bin", |(extension, _)| extension)
}

/// The type a file's ending stands for. Documents, JSON and pages are no
/// media, whatever they are called.
fn media_type_for(extension: &str) -> Option<&'static str> {
    EXTENSIONS.iter().find(|(listed, _)| listed.eq_ignore_ascii_case(extension)).map(|(_, mime)| *mime)
        .filter(|mime| ["image/", "audio/", "video/", "model/"].iter().any(|family| mime.starts_with(family)))
}

pub(crate) fn is_generic(mime: &str) -> bool {
    mime.is_empty() || mime.eq_ignore_ascii_case("application/octet-stream") || mime.eq_ignore_ascii_case("binary/octet-stream")
}

/// A type that says the server sent a page or a message, not a file.
pub(crate) fn is_page(mime: &str) -> bool {
    // Of the JSON types, model/gltf+json is a file.
    let is_json = |kind: &str| kind == "json" || kind.ends_with("+json");
    matches!(mime, "text/html" | "application/xhtml+xml")
        || ["application/", "text/"].iter().any(|family| mime.strip_prefix(family).is_some_and(is_json))
}

/// Did a server answer with no file: with nothing, or with a page? With
/// `json` the file may be JSON, and with `page` it is a page.
pub(crate) fn is_no_file(bytes: &[u8], mime: &str, json: bool, page: bool) -> bool {
    bytes.is_empty() || is_page(mime) && !(if mime.ends_with("json") { json } else { page })
}

/// The type a file is named after. Hosts commonly call a 3D file binary, text
/// or something of their own. Then its first bytes tell what it is, and after
/// them the ending of its link.
fn file_type(stated: String, bytes: &[u8], url: &str) -> String {
    let head = url.split_once(',').map_or("", |(head, _)| head);
    if stated.eq_ignore_ascii_case("text/plain") && has_prefix(head, "data:") && head.split(';').skip(1).any(|part| has_prefix(part, "name=")) {
        return stated; // the text file of a Document input
    }
    if is_generic(&stated) || stated.eq_ignore_ascii_case("text/plain") {
        let seen = sniff_mime(bytes);
        if !is_generic(seen) {
            return seen.to_owned();
        }
    } else if extension_for(&stated) != "bin" || is_page(&stated.to_ascii_lowercase()) {
        return stated;
    }
    let link = Url::parse(url).ok().filter(|_| is_hosted(url));
    link.and_then(|link| media_type_for(link.path().rsplit_once('.')?.1)).map_or(stated, str::to_owned)
}

// ------------------------------------------------------- clips in a chat

/// The type of a `data:` URL that holds sound or a clip. A stated type that
/// says neither gives way to what the first bytes are. None when those are
/// unknown too.
pub(crate) fn clip_type(url: &str) -> Option<String> {
    let is_clip = |mime: &str| ["audio/", "video/"].iter().any(|family| mime.strip_prefix(family).is_some_and(|kind| !kind.is_empty()));
    let stated = url.get(5..).unwrap_or_default().split([';', ',']).next()?.trim().to_ascii_lowercase();
    if is_clip(&stated) {
        return Some(stated);
    }
    // A custom endpoint can get base64 alone.
    let body = url.split_once(',').map_or(url, |(_, body)| body);
    let start: String = body.chars().filter(|c| !c.is_ascii_whitespace()).take(88).collect();
    Some(sniff_mime(&b64_decode(&start).ok()?)).filter(|mime| is_clip(mime)).map(str::to_owned)
}

/// The word a chat request has for a sound's format. Empty when nobody knows.
pub(crate) fn sound_format(url: &str) -> String {
    let mime = clip_type(url).unwrap_or_default();
    let format = mime.split('/').nth(1).unwrap_or_default();
    match format.strip_prefix("x-").unwrap_or(format) {
        "mpeg" => "mp3",
        "wave" | "vnd.wave" => "wav",
        format => format,
    }.to_owned()
}

/// What to do about a clip, `audio` or `video`, that no request can carry.
pub(crate) fn make_smaller(what: &str) -> &'static str {
    if what == "audio" { "cut it with a Trim audio step" } else { "make it smaller with a Trim video step" }
}

/// Refuse a clip, `audio` or `video`, that no chat request can carry.
pub(crate) fn check_inline_clip(url: &str, what: &str) -> Result<()> {
    if !has_prefix(url, "data:") || !url.contains(',') {
        return Err(NanoodleError::with_code(ErrorCode::InvalidInput, format!("{what} input must be a data: URL or a link to a clip")));
    }
    if url.len() > MEDIA_INLINE_MAX {
        return Err(NanoodleError::with_code(
            ErrorCode::BodyTooLarge, format!("{what} clip is too large to inline (~4 MB send limit) — {}", make_smaller(what)),
        ));
    }
    if clip_type(url).is_none() {
        let known = if what == "audio" { "MP3 or WAV" } else { "MP4 or WebM" };
        return Err(NanoodleError::with_code(
            ErrorCode::InvalidInput, format!("cannot tell what kind of {what} clip this is — use a file with a known type, such as {known}"),
        ));
    }
    Ok(())
}

/// The bytes behind a media URL and the type its host states. Hosts get no
/// credentials.
pub(crate) fn download(url: &str) -> Result<(Vec<u8>, String)> {
    let response = fetch(Request::get(url))?;
    let mime = response.mime();
    let bytes = response.body.map_err(|error| not_fetched(url, read_error(&error).message))?;
    Ok((bytes, mime))
}

/// The same, or None when the file is clearly larger. It is not read to its
/// end then.
pub(crate) fn download_within(url: &str, most: usize) -> Result<Option<(Vec<u8>, String)>> {
    let response = fetch(Request { max_bytes: most as u64 + 1, ..Request::get(url) })?;
    let mime = response.mime();
    match response.body {
        Err(ureq::Error::BodyExceedsLimit(_)) => Ok(None),
        body => body.map(|bytes| Some((bytes, mime))).map_err(|error| not_fetched(url, read_error(&error).message)),
    }
}

/// The start of the file, at least `enough` bytes unless it is shorter.
pub(crate) fn download_start(url: &str, enough: usize) -> Result<(Vec<u8>, String)> {
    let response = fetch(Request { enough: Some(enough), ..Request::get(url) })?;
    let mime = response.mime();
    Ok((response.body.map_err(|error| not_fetched(url, read_error(&error).message))?, mime))
}

/// A good answer. Its body may be larger than the request allows.
fn fetch(request: Request) -> Result<Response> {
    let response = fetch_file(&request, media_agents()).map_err(|error| match error.code {
        Some(ErrorCode::Network | ErrorCode::Timeout | ErrorCode::Download) => not_fetched(&request.url, error.message),
        _ => error,
    })?;
    if !response.ok() {
        return Err(not_fetched(&request.url, format!("http status: {}{}", response.status, if_expired(response.status))));
    }
    Ok(response)
}

/// To put after the status of a refused download.
pub(crate) fn if_expired(status: u16) -> &'static str {
    if matches!(status, 401 | 403 | 404 | 410) { " — its link may have expired" } else { "" }
}

fn not_fetched(url: &str, why: String) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::Download, format!("can't download media from {}: {why}", redacted(url))).with_url(url)
}

/// A public link to a file: `https`, without a space in it.
pub(crate) fn is_https(link: &str) -> bool {
    has_prefix(link, "https://") && link.len() > 8 && !link.contains(char::is_whitespace)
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

/// [`url_bytes`] of a picture, sound or video.
pub(crate) fn media_bytes(url: &str) -> Result<Vec<u8>> {
    if is_hosted(url) { a_file(url, download(url)?) } else { url_bytes(url) }
}

/// A link to a file that brings a page or nothing is a failed download. Some
/// servers give every file one type, so the first bytes of a file count too.
fn a_file(url: &str, (bytes, mime): (Vec<u8>, String)) -> Result<Vec<u8>> {
    if !bytes.is_empty() && !(is_page(&mime) && is_generic(sniff_mime(&bytes))) {
        return Ok(bytes);
    }
    let what = if bytes.is_empty() { "nothing" } else { "a page or message" };
    Err(not_fetched(url, format!("the link answered with {what} instead of a file")))
}

/// [`url_bytes`] of a 3D file for Chromium: at most 64 MiB, and here in
/// `time`.
pub(crate) fn url_bytes_within(url: &str, what: &str, time: Duration) -> Result<Vec<u8>> {
    small_file(url, what, time, |(bytes, _)| Ok(bytes))
}

/// The same of a picture.
pub(crate) fn media_bytes_within(url: &str, what: &str, time: Duration) -> Result<Vec<u8>> {
    small_file(url, what, time, |answer| a_file(url, answer))
}

fn small_file(url: &str, what: &str, time: Duration, read: impl FnOnce((Vec<u8>, String)) -> Result<Vec<u8>>) -> Result<Vec<u8>> {
    const LIMIT: usize = 64 << 20;
    let too_large = || NanoodleError::with_code(ErrorCode::MediaFailed, format!("{what} exceeds 64 MiB"));
    if is_hosted(url) {
        let response = fetch(Request { timeout: Some(time), max_bytes: LIMIT as u64, ..Request::get(url) })?;
        let mime = response.mime();
        return read((response.body.map_err(|_| too_large())?, mime));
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
    /// Its type, such as `image/png`. When the host stated none that is known,
    /// the first bytes or the ending of the link tell it.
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
    /// Of a local file whose ending says nothing about media. Only documents
    /// use it.
    name: Option<String>,
}

impl<'a> MediaRef<'a> {
    /// Text that is not a `data:` or http(s) URL is not media.
    pub fn new(url: impl Into<Cow<'a, str>>) -> Option<Self> {
        let url = url.into();
        (has_prefix(&url, "data:") || is_hosted(&url)).then_some(MediaRef { url, name: None })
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
        let mime = file_type(stated, &bytes, &self.url);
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
        match (&media.name, media.url.split_once(',')) {
            (Some(name), Some((_, data))) => json!({ "data": data, "mime": media.mime(), "name": name }),
            _ => Value::String(media.url.into_owned()),
        }
    }
}

/// Read a local file as a media input. Its extension tells the type, or
/// else its first bytes. A document, which is a PDF or a `.txt`, `.md` or
/// `.csv` file, keeps its name. For one that is no file yet, pass
/// `json!({ "data": BASE64, "name": "report.txt" })`.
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
    let mime = media_type_for(extension);
    let name = path.file_name().filter(|_| mime.is_none()).map(|name| name.to_string_lossy().into_owned());
    Ok(MediaRef { url: bytes_to_data_url(&bytes, mime).into(), name })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn vector_outputs_retain_their_mime_without_matching_arbitrary_text() {
        for text in [
            "<svg/>", "<svg viewBox='0 0 10 10'>", "\u{feff}  <?xml version='1.0'?>\n<!-- drawing -->\n<svg>",
            "<!DOCTYPE svg PUBLIC 'a' 'b'><svg>", "<!-- a --><!doctype svg [ <!ENTITY a '<b>'> ]>\n<!-- b --><SVG\t",
        ] {
            assert_eq!(b64_image_mime(&b64_encode(text.as_bytes())), "image/svg+xml", "{text}");
        }
        for text in [
            "", "<svg", "<svg-other>", "<!-- <svg/> -->", "<html><svg>", "<?xml <svg/>", "<!-- <svg/>", "<!--><svg>",
            "<!doctype html><html><svg>", "<!doctype svg [ <!ENTITY a '<svg>'>",
        ] {
            assert_eq!(b64_image_mime(&b64_encode(text.as_bytes())), "image/png", "{text}");
        }
        assert_eq!(b64_image_mime("R0lGODlh"), "image/gif");
        assert_eq!(b64_image_mime("/9j/4A=="), "image/jpeg");
        assert_eq!(b64_image_mime("UklGRgAAAABXRUJQ"), "image/webp");
    }

    #[test]
    fn the_start_of_a_data_url_tells_that_it_holds_an_svg() {
        let url = bytes_to_data_url(format!("<svg>{}", "é".repeat(20_000)).as_bytes(), Some("text/plain"));
        assert!(is_svg_url(&url));
        assert!(is_svg_url(&url.replace('w', "w\n")), "base64 in lines");
        // Wherever the start ends, also inside a character.
        for (before, letter) in ["", " ", "  "].into_iter().flat_map(|before| [(before, "é"), (before, "%C3%A9")]) {
            assert!(is_svg_url(&format!("DATA:image/svg+xml,{before}%3Csvg%3E{}", letter.repeat(20_000))));
        }
        for url in ["https://a.test/x.svg", "data:image/svg+xml;base64,!", "data:image/svg+xml,%3Chtml%3E", ""] {
            assert!(!is_svg_url(url), "{url}");
        }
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
        use ErrorCode::InvalidInput;
        for (url, code) in [
            ("data:image/png;base64,!?", InvalidInput), ("data:image/png;base64,A", InvalidInput), ("data:nothing", InvalidInput), ("https://x.test/a,b", InvalidInput),
        ] {
            assert_eq!(data_url_bytes(url).unwrap_err().code, Some(code), "{url}");
        }
        assert_eq!(b64_encode(b"foo"), "Zm9v");
    }

    #[test]
    fn inline_replies_must_decode_through_the_last_byte() {
        for text in ["data:,a", "data:text/plain,%20", "data:;base64,YQ", "DATA:image/png;BASE64,Y\nQ=="] {
            assert!(has_inline_bytes(text), "{text}");
        }
        for text in ["data:,", "data:;base64,", "data:;base64,A", "data:;base64,  ", "data:;base64,YQ==!"] {
            assert!(!has_inline_bytes(text), "{text}");
        }
        let large = format!("data:image/png;base64,{}", "YWFh".repeat(20_000));
        assert!(has_inline_bytes(&large));
        assert!(!has_inline_bytes(&(large + "!")));
    }

    #[test]
    fn a_request_over_the_limit_is_named_after_what_fills_it() {
        let file = |kind: &str, length| format!("data:{kind}/x;base64,{}", "A".repeat(length));
        let blames = |body: Value| Sizes::of_request(&body, body.to_string().len()).too_large().message.split(" too large").next().unwrap().to_owned();
        for (body, what) in [
            (json!({ "prompt": "x".repeat(50) }), "request body is"),
            (json!({ "prompt": "x".repeat(99), "imageDataUrl": file("image", 40) }), "request body is"),
            (json!({ "videoDataUrl": file("video", 90), "images": [file("image", 40), file("image", 40)] }), "these pictures are"),
            (json!({ "videoDataUrl": file("video", 200), "images": [file("image", 40)] }), "this video is"),
            (json!({ "messages": [{ "content": [{ "input_audio": { "data": "A".repeat(90) } }, { "url": file("image", 40) }] }] }), "this audio is"),
            (json!({ "file": file("application", 90) }), "this file is"),
            // The pictures beside a 3D file are made to fit.
            (json!({ "model_url": file("application", 9), "imageDataUrl": file("image", 90) }), "This 3D file is"),
        ] {
            assert_eq!(blames(body), what);
        }
        let three_d = Sizes { model: 4 << 20, ..Sizes::default() }.too_large();
        assert_eq!(three_d.code, Some(ErrorCode::BodyTooLarge));
        assert!(three_d.message.contains("3.0 MB, and the limit is about 3 MB"), "{three_d}");
    }
}
