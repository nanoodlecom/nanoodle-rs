//! The finished files of one step. Each is fetched once, and opened here only
//! where its link does not tell what is behind it: the provider's own links
//! have no ending, and a reply may name no type.

use crate::local_links::is_local_link;
use crate::job_status::asset_kind;
use crate::media::{data_url_bytes, download, download_start, is_no_file, sniff_mime};
use crate::mesh_file::mesh_format;
use crate::provider_media::{absolute, download_recording, file_id, refused, require_inline, resolve_file};
use crate::spec::Runs;
use crate::step::Step;
use crate::unset::{js_space, js_trim};
use crate::values::has_prefix;
use crate::{stop, NanoodleError, Node, Result};
use std::cell::RefCell;

/// As many bytes of a file as its kind needs.
const START_BYTES: usize = 1024;

const NO_FILE: &str = "the host answered with a page or nothing instead of a file";

/// What a link led to: an address that anybody can open, the file itself, or
/// nothing.
pub(crate) type Found = std::result::Result<String, NanoodleError>;

/// In every method the outer error is that the step has to stop, including
/// an endpoint returning a link that the executor must never open.
pub(crate) struct ResultFiles<'s> {
    pub step: &'s Step<'s>,
    pub inline_only: bool,
    /// In the order in which they were asked for.
    found: RefCell<Vec<(String, Found)>>,
}

impl<'s> ResultFiles<'s> {
    pub fn new(step: &'s Step<'s>) -> Self {
        ResultFiles { step, inline_only: false, found: RefCell::default() }
    }

    /// Only routed model outputs require inline media. An input step can
    /// still carry a provider link even if its id has an endpoint configured.
    pub fn for_node(step: &'s Step<'s>, node: &Node) -> Self {
        let inline_only = step.endpoints.contains_key(step.id) && node.spec().is_some_and(|spec| spec.runs == Runs::Network);
        Self { inline_only, ..Self::new(step) }
    }

    /// With `json` the file may be a report in JSON, which is otherwise what a
    /// server says when it has no file.
    pub fn collect(&self, given: &str, json: bool) -> Result<Found> {
        let link = js_trim(given);
        if self.inline_only {
            require_inline(link)?;
        }
        if link.is_empty() || has_prefix(link, "data:") {
            return Ok(Ok(link.to_owned()));
        }
        if let Some((_, found)) = self.found.borrow().iter().find(|(known, _)| known == link) {
            return Ok(found.clone());
        }
        let found = match resolve_file(self.step, link, json) {
            Ok(file) => Ok(file),
            Err(error) => self.lost(given, error)?,
        };
        self.found.borrow_mut().push((link.to_owned(), found.clone()));
        Ok(found)
    }

    /// The error for a file that was paid for. It names the job or the file,
    /// and has the link, which the step's record keeps too.
    fn lost(&self, link: &str, mut error: NanoodleError) -> Result<Found> {
        stop::current().check()?;
        let whole = absolute(self.step, js_trim(link));
        if let Some(job) = self.step.ledger().run_id {
            error.message = format!("{} — the finished result is NanoGPT job {job}", error.message);
        } else if let Some(file) = whole.as_deref().and_then(file_id) {
            error.message = format!("{} — NanoGPT file id {file}", error.message);
        }
        if let Some(whole) = &whole {
            self.step.note_unfetched(whole.clone());
        }
        // What is no link at all is named as it came.
        Ok(Err(error.with_url(whole.unwrap_or_else(|| link.to_owned()))))
    }

    /// A link to the user's own network that a provider elsewhere returned: it
    /// must not choose what is read there.
    fn stays_closed(&self, link: &str) -> bool {
        is_local_link(link) && !is_local_link(&self.step.base_url)
    }

    /// The words in a file with a report.
    pub fn read(&self, link: &str) -> Result<Found> {
        let file = match self.collect(link, true)? {
            Ok(file) => file,
            lost => return Ok(lost),
        };
        let words = if has_prefix(&file, "data:") {
            data_url_bytes(&file)
        } else if self.stays_closed(&file) {
            Err(refused("the report is behind a link to your own computer or network, which is not opened"))
        } else {
            download(&file).and_then(|(bytes, mime)| if is_no_file(&bytes, &mime, true, false) { Err(refused(NO_FILE)) } else { Ok((bytes, mime)) })
        }.and_then(|(bytes, _)| if bytes.contains(&0) { Err(refused("the report is not text")) } else { Ok(bytes) });
        match words {
            Ok(bytes) => Ok(Ok(String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).into_owned())),
            Err(error) => self.lost(link, error),
        }
    }

    /// The kind of a file whose link does not tell it, "" when the file cannot
    /// be read.
    pub fn kind_of(&self, link: &str, json: bool) -> Result<&'static str> {
        let Ok(file) = self.collect(link, json)? else { return Ok("") };
        if has_prefix(&file, "data:") {
            return kind_of_enclosed(&file);
        }
        let named = asset_kind("", &file);
        if named != "file" || self.stays_closed(&file) {
            return Ok(named);
        }
        let start = download_start(&file, START_BYTES).and_then(|(bytes, mime)| {
            if is_no_file(&bytes, &mime, json, false) { Err(refused(NO_FILE)) } else { Ok(file_kind(&bytes, &mime)) }
        });
        match start {
            Ok(kind) => Ok(kind),
            Err(error) => {
                let lost = self.lost(link, error)?;
                self.found.borrow_mut().iter_mut().filter(|(known, _)| known == js_trim(link)).for_each(|(_, found)| *found = lost.clone());
                Ok("")
            }
        }
    }

    /// The same, but a link that anybody can open stays closed: only its
    /// ending counts.
    pub fn kind_unopened(&self, link: &str) -> Result<&'static str> {
        match self.collect(link, false)? {
            Ok(file) if has_prefix(&file, "data:") => kind_of_enclosed(&file),
            Ok(file) => Ok(asset_kind("", &file)),
            Err(_) => Ok(""),
        }
    }

    /// The file behind a link as a data: URL, or None when it cannot be read
    /// here.
    pub fn open(&self, link: &str) -> Result<Option<String>> {
        let Ok(file) = self.collect(link, false)? else { return Ok(None) };
        if has_prefix(&file, "data:") {
            return Ok(Some(file));
        }
        if self.stays_closed(&file) {
            return Ok(None);
        }
        let read = download_recording(&file, false);
        stop::current().check()?;
        Ok(read.ok())
    }

    /// What could not be collected.
    pub fn errors(&self) -> Vec<NanoodleError> {
        self.found.borrow().iter().filter_map(|(_, found)| found.clone().err()).collect()
    }
}

fn kind_of_enclosed(file: &str) -> Result<&'static str> {
    data_url_bytes(file).map(|(bytes, mime)| file_kind(&bytes, &mime))
}

/// What kind of file this is, by its type, else by its first bytes. "file"
/// when neither tells.
fn file_kind(bytes: &[u8], mime: &str) -> &'static str {
    let declared = asset_kind(mime, "");
    // Hosts call an OBJ file text too.
    if !matches!(declared, "file" | "text") {
        return declared;
    }
    let sniffed = asset_kind(sniff_mime(bytes), "");
    if sniffed != "file" {
        return sniffed;
    }
    match mesh_format(bytes) {
        "gltf" if !is_gltf(bytes) => {}
        "" => {}
        _ => return "model3d",
    }
    if declared == "text" || !bytes.contains(&0) { "text" } else { "file" }
}

/// Does this JSON have one of the parts of a glTF file?
fn is_gltf(bytes: &[u8]) -> bool {
    let start = String::from_utf8_lossy(&bytes[..bytes.len().min(START_BYTES)]);
    ["asset", "accessors", "buffers", "bufferViews", "meshes", "nodes", "scene", "scenes", "extensionsUsed"].iter().any(|part| {
        start.split(&format!("\"{part}\"")).skip(1).any(|rest| rest.trim_start_matches(js_space).starts_with(':'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_links::tests::Net;
    use crate::mock::Reply;
    use crate::Ctx;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[test]
    fn a_file_tells_its_kind_by_its_type_else_by_its_first_bytes() {
        for (bytes, mime, kind) in [
            (&b"\0\0\0\x1cftypavif"[..], "image/avif", "image"), (b"\0\0\0\x1cftypisom", "", "video"), (b"RIFF\0\0\0\0WAVE", "", "audio"),
            (b"glTF\x02\0\0\0", "application/octet-stream", "model3d"), (b"glTF\x02\0\0\0", "text/plain", "model3d"),
            (b"{\"asset\" : {\"version\":\"2.0\"}}", "application/json", "model3d"), (b"v 0 0 0\nv 1 0 0\n", "text/plain", "model3d"),
            (b"{\"printable\":true}", "application/json", "text"), (b"{\"note\":\"asset\"}", "", "text"),
            (b"PK\x03\x04\0\0model.obj", "application/zip", "model3d"), (b"solid cube\nfacet normal 0 0 1", "", "model3d"),
            (b"No problems found.", "", "text"), (b"\0\x01", "text/plain", "text"), (b"\x01\x02\0\x03", "", "file"),
        ] {
            assert_eq!(file_kind(bytes, mime), kind, "{mime} {:?}", String::from_utf8_lossy(bytes));
        }
    }

    const LINK: &str = "https://files.example/1";

    fn with_files(answer: impl Fn() -> Reply + Send + Sync + 'static, check: impl FnOnce(&ResultFiles)) {
        let _net = Net::new(move |_| answer());
        let ctx = Ctx::new("https://nano-gpt.com", "test-key");
        let step = Step::detached(&ctx);
        check(&ResultFiles::new(&step));
    }

    #[test]
    fn a_routed_step_cannot_open_an_old_speech_link_or_a_report() {
        let net = Net::new(|_| Reply::file("audio/mpeg", b"ID3"));
        let mut ctx = net.mock.ctx();
        ctx.set_model_endpoint("s", crate::ModelEndpoint::new(&format!("{}/speak", net.mock.url)).unwrap());
        let graph = crate::materialize(&serde_json::json!({ "nodes": [{ "id": "s", "type": "tts" }] })).unwrap();
        let step = Step::new(&ctx, "s", "Speech", &|_| {});
        let files = ResultFiles::for_node(&step, &graph.nodes[0]);
        let refused = Some(crate::ErrorCode::EmptyResult);
        assert_eq!(files.open("/v1/audio/content?id=part").unwrap_err().code, refused);
        assert_eq!(files.read(LINK).unwrap_err().code, refused);
        assert_eq!(files.kind_of(LINK, false).unwrap_err().code, refused);
        assert_eq!(files.read("data:text/plain,hello").unwrap().unwrap(), "hello");
        assert!(net.mock.routes().is_empty());
    }

    #[test]
    fn of_a_public_file_only_the_start_is_read() {
        let read = Arc::<AtomicUsize>::default();
        let count = read.clone();
        with_files(move || Reply { endless: Some(count.clone()), ..Reply::file("", b"\x89PNG\r\n\x1a\n") }, |files| {
            assert_eq!(files.kind_of(LINK, false).unwrap(), "image");
        });
        assert!(read.load(Ordering::Relaxed) < 30 << 20, "{read:?} bytes were sent");
    }

    #[test]
    fn a_report_may_be_json_but_no_web_page() {
        for (mime, words) in [("application/json", Some("{}")), ("text/plain", Some("{}")), ("text/html", None)] {
            with_files(move || Reply::file(mime, "{}"), |files| assert_eq!(files.read(LINK).unwrap().ok().as_deref(), words, "{mime}"));
        }
        with_files(|| Reply::file("text/plain", ""), |files| assert!(files.read(LINK).unwrap().is_err()));
    }

    #[test]
    fn a_web_page_is_no_file_and_it_is_lost() {
        with_files(|| Reply::file("text/html", "<html>"), |files| {
            assert_eq!(files.kind_of(LINK, true).unwrap(), "");
            let errors = files.errors();
            assert_eq!((errors.len(), errors[0].url.as_deref()), (1, Some(LINK)));
            assert!(errors[0].message.contains("instead of a file"), "{}", errors[0]);
            assert_eq!(files.step.take_unfetched().links, [LINK]);
        });
    }
}
