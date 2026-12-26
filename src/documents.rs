//! Documents: a PDF, which goes to the model as a file, or a text file, whose
//! words go into the prompt. A graph keeps one as a `data:` URL with its file
//! name: `data:text/plain;name=notes.txt;base64,…` The rules are in SPEC-engine.

use crate::media::{b64_decode, b64_encode, percent_decode, MEDIA_INLINE_MAX};
use crate::unset::js_trim;
use crate::values::{has_prefix, json_bytes};
use crate::{ErrorCode, NanoodleError, Result};
use serde_json::{json, Value};

/// The ending of the file name and the media type.
const TYPES: [(&str, &str); 4] = [("pdf", "application/pdf"), ("txt", "text/plain"), ("md", "text/markdown"), ("csv", "text/csv")];
/// The most characters that a stored document may have. The rest of a request
/// is for the prompt.
const DOCUMENT_ROOM: usize = MEDIA_INLINE_MAX - 128 * 1024;

fn invalid(message: &str) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::InvalidInput, message)
}

fn too_large(bytes: f64) -> NanoodleError {
    let megabytes = (bytes / 1_048_576.0 * 10.0 + 0.5).floor() / 10.0;
    NanoodleError::with_code(ErrorCode::BodyTooLarge, format!(
        "This document is too large to send: {megabytes:.1} MB, and the limit is about 3 MB. Use a smaller file."
    ))
}

fn unreadable() -> NanoodleError {
    invalid("Couldn’t read this document. Choose the file again.")
}

pub(crate) fn wrong_kind() -> NanoodleError {
    invalid("Choose a PDF, .txt, .md or .csv file.")
}

/// Is it a control or format character, one for private use or one that
/// Unicode does not know (its category C)? Rust shows letters and signs as
/// they are and escapes the rest. Of that rest, a mark that belongs to a
/// letter, such as an accent, may stand in the name of a host. The few marks
/// that may not are listed.
fn is_control(c: char) -> bool {
    let is_shown = || c.escape_debug().eq([c]);
    let is_mark = || {
        matches!(c, '\u{34f}' | '\u{17b4}'..='\u{17b5}' | '\u{180b}'..='\u{180d}' | '\u{180f}' | '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}')
            || url::Host::parse(&format!("a{c}")).is_ok_and(|host| host.to_string() != "a")
    };
    c.is_control() || !c.is_ascii() && !c.is_whitespace() && !is_shown() && !is_mark()
}

/// The name of a document as others may see it: without the folders that it
/// was in.
fn file_name(name: &str) -> String {
    let name: String = name.rsplit(['/', '\\']).next().unwrap_or_default().chars().filter(|&c| !is_control(c)).collect();
    let name: Vec<char> = js_trim(&name).chars().collect();
    name[name.len().saturating_sub(100)..].iter().collect()
}

fn kind_of(name: &str, mime: &str) -> Option<&'static str> {
    let name = name.to_lowercase();
    let ending = name.rsplit('.').next().unwrap_or_default();
    TYPES.iter().find(|(kind, _)| *kind == ending).or_else(|| TYPES.iter().find(|(_, known)| *known == mime)).map(|(kind, _)| *kind)
}

fn mime_of(kind: &str) -> &'static str {
    TYPES.iter().find(|(known, _)| *known == kind).map_or("", |(_, mime)| mime)
}

/// The text of a file, whatever program wrote it.
fn decode_text(bytes: &[u8]) -> String {
    let wide = |bytes: &[u8], read: fn([u8; 2]) -> u16| {
        let units = bytes.chunks_exact(2);
        let whole = units.remainder().is_empty();
        char::decode_utf16(units.map(|pair| read([pair[0], pair[1]]))).collect::<std::result::Result<String, _>>().ok().filter(|_| whole)
    };
    let text = match bytes {
        [0xff, 0xfe, rest @ ..] => wide(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => wide(rest, u16::from_be_bytes),
        [0xef, 0xbb, 0xbf, rest @ ..] => std::str::from_utf8(rest).ok().map(str::to_owned),
        _ => std::str::from_utf8(bytes).ok().map(str::to_owned),
    };
    text.unwrap_or_else(|| bytes.iter().map(|&byte| windows_1252(byte)).collect())
}

/// Windows-1252 as browsers read it. It has a character for every byte.
fn windows_1252(byte: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
        '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '\u{2dc}', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    if (0x80..0xa0).contains(&byte) { HIGH[usize::from(byte - 0x80)] } else { char::from(byte) }
}

/// The name as encodeURIComponent() writes it.
fn encoded(name: &str) -> String {
    name.bytes().map(|byte| match byte {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')' => char::from(byte).to_string(),
        _ => format!("%{byte:02X}"),
    }).collect()
}

/// The text of decodeURIComponent(), or nothing where that fails.
fn decoded(name: &str) -> Option<String> {
    let after = |part: &str| part.len() >= 2 && part.bytes().take(2).all(|b| b.is_ascii_hexdigit());
    name.split('%').skip(1).all(after).then(|| String::from_utf8(percent_decode(name)).ok()).flatten()
}

/// A file as a graph keeps it. A text file is kept as UTF-8.
pub(crate) fn store_document(bytes: &[u8], name: &str, mime: &str) -> Result<String> {
    let kind = kind_of(name, mime).ok_or_else(wrong_kind)?;
    if bytes.len() * 4 > DOCUMENT_ROOM * 3 {
        return Err(too_large(bytes.len() as f64));
    }
    let text;
    let bytes = if kind == "pdf" {
        if !bytes[..bytes.len().min(1024)].windows(5).any(|mark| mark == b"%PDF-") {
            return Err(wrong_kind());
        }
        bytes
    } else {
        text = decode_text(bytes);
        if text.contains('\0') {
            return Err(wrong_kind());
        }
        if js_trim(&text).is_empty() {
            return Err(invalid("This file is empty."));
        }
        text.as_bytes()
    };
    let url = format!("data:{};name={};base64,{}", mime_of(kind), encoded(&file_name(name)), b64_encode(bytes));
    if url.len() > DOCUMENT_ROOM { Err(too_large(bytes.len() as f64)) } else { Ok(url) }
}

struct Document<'u> {
    kind: &'static str,
    name: String,
    /// Its bytes as base64.
    data: &'u str,
}

/// What a stored document holds. None when it cannot be read.
fn read_document(url: &str) -> Option<Document<'_>> {
    let (head, data) = url.split_once(',').filter(|(head, _)| has_prefix(head, "data:"))?;
    let mut parts = head[5..].split(';');
    let kind = kind_of("", &parts.next()?.to_lowercase())?;
    if !parts.next_back()?.eq_ignore_ascii_case("base64") || !is_base64(data) {
        return None;
    }
    let name = parts.find(|part| has_prefix(part, "name=")).and_then(|part| decoded(&part[5..])).unwrap_or_default();
    let name = Some(file_name(&name)).filter(|name| !name.is_empty()).unwrap_or_else(|| format!("document.{kind}"));
    Some(Document { kind, name, data })
}

/// Does atob() read something from it? Other decoders skip what is no base64,
/// and a damaged file would be paid for.
fn is_base64(data: &str) -> bool {
    let written = data.bytes().filter(|b| !b.is_ascii_whitespace());
    let all = written.clone().count();
    let padding = if all % 4 == 0 { written.clone().rev().take(2).take_while(|&b| b == b'=').count() } else { 0 };
    let digits = all - padding;
    digits > 0 && digits % 4 != 1 && written.take(digits).all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
}

impl Document<'_> {
    /// Its words. None for a PDF, which has none here.
    fn text(&self) -> Option<String> {
        let bytes = Some(self.data).filter(|_| self.kind != "pdf").and_then(|data| b64_decode(data).ok())?;
        let text = String::from_utf8_lossy(&bytes);
        Some(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
    }
}

/// The length as JavaScript counts it.
fn is_too_long(url: &str) -> bool {
    url.len() > DOCUMENT_ROOM && url.encode_utf16().count() > DOCUMENT_ROOM
}

/// Refuse a stored document that no step can use. `text_wired`: something is
/// wired to its text.
pub(crate) fn check_document(url: &str, text_wired: bool) -> Result<()> {
    let document = read_document(url).ok_or_else(unreadable)?;
    if is_too_long(url) {
        return Err(too_large(document.data.len() as f64 * 0.75));
    }
    if text_wired && document.kind == "pdf" {
        return Err(invalid("A PDF has no text output. Wire “document” to an LLM step, or use a .txt, .md or .csv file."));
    }
    Ok(())
}

/// The text of a stored document: empty without a document, None when it has
/// none.
pub(crate) fn document_text(url: &str) -> Option<String> {
    if url.is_empty() { Some(String::new()) } else { read_document(url)?.text() }
}

/// The prompt with the words of a text file after it, or the part of the
/// message that carries a PDF.
pub(crate) fn with_document(prompt: &str, url: &str) -> Result<(String, Option<Value>)> {
    let document = read_document(url).ok_or_else(unreadable)?;
    Ok(match document.text() {
        Some(text) => (format!("{prompt}\n\n{}:\n{text}", document.name), None),
        None => {
            let data = format!("data:application/pdf;base64,{}", document.data);
            (prompt.to_owned(), Some(json!({ "type": "file", "file": { "filename": document.name, "file_data": data } })))
        }
    })
}

pub(crate) fn document_too_much() -> NanoodleError {
    NanoodleError::with_code(ErrorCode::BodyTooLarge, "This step would send more than about 4 MB. Use a smaller document, or fewer files next to it.")
}

/// Refuse messages with a document in them that no request can carry.
pub(crate) fn check_document_fits(messages: &Value) -> Result<()> {
    if json_bytes(messages).len() > MEDIA_INLINE_MAX { Err(document_too_much()) } else { Ok(()) }
}

/// The same before the run, by the least that the request will hold. What is
/// wrong with the document itself, its own step says.
pub(crate) fn check_known_request(url: &str, prompt: &str, others: &[&str]) -> Result<()> {
    if is_too_long(url) {
        return Ok(());
    }
    let Ok((text, file)) = with_document(prompt, url) else { return Ok(()) };
    let known = [json!(text), json!(file)].into_iter().chain(others.iter().map(|&other| other.into())).collect();
    check_document_fits(&known)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cpu_time;

    fn stored(text: &[u8], name: &str) -> String {
        store_document(text, name, "").unwrap()
    }

    #[test]
    fn a_text_file_is_read_whatever_program_wrote_it() {
        let words = "Grüße €5 🍜";
        let wide = |write: fn(u16) -> [u8; 2]| words.encode_utf16().flat_map(write).collect::<Vec<u8>>();
        let files = [
            words.as_bytes().to_vec(), [b"\xef\xbb\xbf", words.as_bytes()].concat(),
            [b"\xff\xfe".to_vec(), wide(u16::to_le_bytes)].concat(), [b"\xfe\xff".to_vec(), wide(u16::to_be_bytes)].concat(),
        ];
        for file in files {
            let url = stored(&file, "a.txt");
            assert_eq!(document_text(&url).as_deref(), Some(words));
            assert_eq!(url, stored(words.as_bytes(), "a.txt"));
        }
        assert_eq!(document_text(&stored(b"Gr\xfc\xdfe \x805", "a.txt")).as_deref(), Some("Grüße €5"));
        assert_eq!(document_text(&stored(b"\x81\x8d\x80", "a.txt")).as_deref(), Some("\u{81}\u{8d}€"), "bytes that Windows-1252 leaves open");
    }

    #[test]
    fn what_is_no_document_is_refused() {
        let late = [&[b' '; 1024][..], b"%PDF-"].concat();
        let odd: &[(&[u8], &str, &str)] = &[
            (b"a", "a.docx", ""), (b"a", "", ""), (b"a", "txt.", "image/png"), (b"a\0", "a.txt", ""), (b"no pdf", "a.pdf", ""), (&late, "a.pdf", ""),
            (b" \n\t", "a.md", ""), (b"\xef\xbb\xbf", "a.csv", ""), (b"\xff\xfea\x00b", "a.txt", ""), // the last is UTF-16 that ends in half a character
        ];
        for (bytes, name, mime) in odd {
            assert_eq!(store_document(bytes, name, mime).unwrap_err().code, Some(ErrorCode::InvalidInput), "{name}");
        }
        assert!(stored(&[&[b' '; 1019][..], b"%PDF-1.7"].concat(), "a.pdf").starts_with("data:application/pdf;name=a.pdf;"));
    }

    /// A Mac hands out "é" as a letter and an accent.
    #[test]
    fn a_name_keeps_its_accents_and_vowel_signs() {
        for name in ["Re\u{301}sume\u{301}.txt", "\u{939}\u{93f}\u{928}\u{94d}\u{926}\u{940}.txt", "\u{e17}\u{e35}\u{e48}.txt", "\u{5e9}\u{5c1}.txt",
            "\u{645}\u{64f}.txt", "\u{1b13}\u{1b44}.txt", "\u{a98f}\u{a9c0}.txt", "❤\u{fe0f}.txt", "a\u{2028}\u{3000}b.txt"] {
            assert_eq!(read_document(&stored(b"x", name)).unwrap().name, name);
        }
    }

    #[test]
    fn a_name_keeps_no_folder_no_control_character_and_100_characters() {
        let name_of = |name: &str| store_document(b"x", name, "text/plain").unwrap().split(';').nth(1).unwrap().to_owned();
        assert_eq!(name_of("/home/me\\a b.txt"), "name=a%20b.txt");
        assert_eq!(name_of("a\r\n\u{202e}\u{e000}.txt"), "name=a.txt");
        assert_eq!(name_of("a\u{ad}\u{200b}\u{200d}\u{2066}\u{feff}\u{378}\u{10ffff}\u{e0041}.txt"), "name=a.txt");
        assert_eq!(name_of(&"😀".repeat(200)), format!("name={}", "%F0%9F%98%80".repeat(100)));
        assert_eq!(name_of("!~*'();,#.txt"), "name=!~*'()%3B%2C%23.txt");
        assert_eq!(name_of("folder/"), "name=");
    }

    #[test]
    fn a_damaged_document_is_never_paid_for() {
        for url in [
            "", "https://files.example/a.txt", "data:text/plain", "data:text/plain,hi", "data:text/plain;base64,", "data:text/plain;base64,a",
            "data:text/plain;base64,aGk*", "data:text/plain;base64,aG=k", "data:text/plain;base64,aGk==", "data:image/png;base64,aGk=",
            "data:;base64,aGk=", "data:text/plain;base64;x,aGk=",
        ] {
            assert_eq!(check_document(url, false).unwrap_err().code, Some(ErrorCode::InvalidInput), "{url}");
        }
        for url in ["data:text/plain;base64,aGk", "DATA:TEXT/PLAIN;NAME=%ff;BASE64, aG k=\n"] {
            check_document(url, true).unwrap();
            assert_eq!(document_text(url).as_deref(), Some("hi"));
        }
    }

    #[test]
    fn long_and_odd_saved_documents_hold_nothing_up() {
        const LONG: usize = 1_000_000;
        let since = cpu_time::seconds();
        for url in [
            format!("data:{}", " ".repeat(LONG)), format!("data:{},x", ";name=".repeat(LONG / 6)),
            format!("data:text/plain;name={};base64,aGk=", "%20".repeat(LONG / 3)), format!("data:text/plain;name={};base64,aGk=", "%".repeat(LONG)),
            format!("data:text/plain;base64,{}", "=".repeat(LONG)), format!("data:text/plain;base64,{}", " ".repeat(LONG)),
        ] {
            let _ = (check_document(&url, true), document_text(&url), check_known_request(&url, "p", &[]));
        }
        assert!(cpu_time::seconds() - since < 20.0);
    }
}
