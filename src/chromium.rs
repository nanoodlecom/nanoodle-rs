//! Opens one of our own pages in a local headless Chromium, for the steps
//! that draw there, including Animate 2D, Particle backdrop and Video
//! lettering. The page and its files come from a server on this computer.
//! Pages that a model wrote are in `closed`.

use crate::local_media::{ffmpeg::is_program, TempDir};
use crate::stop::{self, Patience};
use crate::{ErrorCode, NanoodleError, Result};
use serde_json::Value;
use std::io::{self, BufRead, BufReader, Read, Take, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::ChildStdout;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

mod cdp;
mod closed;
use cdp::Browser;
pub(crate) use closed::{missing_sandbox, ClosedBrowser, ClosedPage, Given, PageFault};

const TIME_LIMIT: Duration = Duration::from_secs(120);

/// The files of a folder in `src/`, by the path they are asked for.
macro_rules! assets {
    ($folder:literal: $($file:literal),* $(,)?) => {
        &[$((concat!("/", $file), include_bytes!(concat!($folder, "/", $file)).as_slice())),*]
    };
}
pub(crate) use assets;

/// A page that comes with this crate.
pub(crate) struct Site {
    pub assets: &'static [(&'static str, &'static [u8])],
    /// The path of the page among them.
    pub page: &'static str,
    /// Its object on `window`, which says when it is `ready` or has an `error`.
    pub api: &'static str,
    /// What to say when its script fails.
    pub failure: &'static str,
}

/// A file of one step that the page can load: its path, type and bytes.
pub(crate) type File = (String, &'static str, Vec<u8>);

/// Something the page sends with a POST.
pub(crate) struct Sent {
    pub path: String,
    query: String,
    pub body: Take<BufReader<TcpStream>>,
}

/// Does what the page asks with it. None answers with 204, and what a program
/// prints with 200, until it ends or the page has enough. A failure is 404.
/// Every page has a thread for each request.
pub(crate) type Answer = Box<dyn Fn(&mut Sent) -> io::Result<Option<ChildStdout>> + Send + Sync>;

impl Sent {
    pub fn number(&self, name: &str) -> Option<u32> {
        self.query.split('&').find_map(|pair| pair.strip_prefix(name)?.strip_prefix('=')?.parse().ok())
    }
}

/// A step's work in Chromium.
pub(crate) struct Session {
    /// What messages call the step.
    step: &'static str,
    program: PathBuf,
    limit: Duration,
    patience: Patience,
}

/// A page that is open until it is dropped.
pub(crate) struct Page {
    browser: Browser,
    _server: Server,
}

/// Do a step's work in Chromium within two minutes, everything it reads
/// first included. Each request that the page sends gives it two more.
pub(crate) fn with_chromium<T>(step: &'static str, work: impl FnOnce(&Session) -> Result<T>) -> Result<T> {
    with_chromium_within(TIME_LIMIT, step, work)
}

pub(crate) fn with_chromium_within<T>(limit: Duration, step: &'static str, work: impl FnOnce(&Session) -> Result<T>) -> Result<T> {
    let program = find_chromium().ok_or_else(no_chromium_error)?;
    let patience = Patience::new(limit, timed_out(format!("{step} exceeded the two-minute limit")));
    let _current = stop::enter(stop::current().with_patience(patience.clone()));
    // Being stopped looks like a dozen failures further down. Say it once.
    work(&Session { step, program, limit, patience }).map_err(|error| stop::current().check().err().unwrap_or(error))
}

impl Session {
    pub fn time_left(&self) -> Duration {
        self.patience.time_left()
    }

    /// Stop everything that this session waits for, because of this error.
    pub fn end(&self, error: NanoodleError) {
        self.patience.restart(Duration::ZERO, error);
    }

    /// Open the page of `site`. Chromium keeps its own files in `folder`.
    pub fn open(&self, folder: &TempDir, site: &'static Site, files: Vec<File>, answer: Option<Answer>) -> Result<Page> {
        let server = Server::start(site, files, answer.map(|answer| self.patient(answer))).map_err(|e| failed(self.step, format!("could not serve the page: {e}")))?;
        let url = format!("http://127.0.0.1:{}{}", server.port, site.page);
        let browser = Browser::open(self.step, &self.program, &folder.path("chrome-profile"), site, &url)?;
        Ok(Page { browser, _server: server })
    }

    /// The same, but each time the clock starts again.
    fn patient(&self, answer: Answer) -> Answer {
        let (patience, limit, silent) = (self.patience.clone(), self.limit, format!("{}: no new picture for two minutes", self.step));
        Box::new(move |sent| {
            patience.restart(limit, timed_out(&*silent));
            answer(sent)
        })
    }
}

impl Page {
    /// The value of a JavaScript expression.
    pub fn evaluate(&mut self, expression: &str) -> Result<Value> {
        self.browser.evaluate(expression, false)
    }

    /// The value that its promise brings.
    pub fn evaluate_promise(&mut self, expression: &str) -> Result<Value> {
        self.browser.evaluate(expression, true)
    }
}

fn failed(step: &str, message: impl std::fmt::Display) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::MediaFailed, format!("{step}: {message}"))
}

fn timed_out(message: impl Into<String>) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::Timeout, message)
}

// ---------------------------------------------------------------- the program

/// The error a step that draws there would end in, if there is none.
pub(crate) fn missing() -> Option<NanoodleError> {
    find_chromium().is_none().then(no_chromium_error)
}

fn find_chromium() -> Option<PathBuf> {
    // Linux can allow the installed Chrome's sandbox while refusing a Playwright download.
    let installed: &[&str] = if cfg!(target_os = "linux") {
        &["/opt/google/chrome/chrome", "/usr/bin/google-chrome", "/usr/bin/google-chrome-stable"]
    } else { &[] };
    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    find_chromium_with(&var, installed)
}

/// Where Playwright's builds, old and new, keep the program.
const PLAYWRIGHT_PROGRAMS: [&str; 15] = [
    "chrome-headless-shell-linux64/chrome-headless-shell",
    "chrome-linux64/chrome",
    "chrome-linux/headless_shell",
    "chrome-linux/chrome",
    "chrome-headless-shell-mac-arm64/chrome-headless-shell",
    "chrome-headless-shell-mac-x64/chrome-headless-shell",
    "chrome-mac/headless_shell",
    "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
    "chrome-mac-x64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
    "chrome-mac/Chromium.app/Contents/MacOS/Chromium",
    "chrome-headless-shell-win64/chrome-headless-shell.exe",
    "chrome-win64/chrome.exe",
    "chrome-win/headless_shell.exe",
    "chrome-win/chrome.exe",
    "chrome-win32/chrome.exe",
];

fn find_chromium_with(var: &dyn Fn(&str) -> Option<PathBuf>, installed: &[&str]) -> Option<PathBuf> {
    if let Some(named) = var("NANOODLE_CHROME") {
        return is_program(&named).then_some(named);
    }
    if let Some(first) = var("CHROME_PATH").into_iter().chain(installed.iter().map(PathBuf::from)).find(|path| is_program(path)) {
        return Some(first);
    }
    let caches = [
        var("PLAYWRIGHT_BROWSERS_PATH"),
        var("HOME").map(|home| home.join(".cache/ms-playwright")),
        var("HOME").map(|home| home.join("Library/Caches/ms-playwright")),
        var("LOCALAPPDATA").map(|data| data.join("ms-playwright")),
    ];
    for cache in caches.into_iter().flatten() {
        let mut builds: Vec<PathBuf> = std::fs::read_dir(cache).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
        builds.sort();
        let found = builds.iter().rev().flat_map(|build| PLAYWRIGHT_PROGRAMS.map(|program| build.join(program))).find(|path| is_program(path));
        if found.is_some() {
            return found;
        }
    }
    let on_path = var("PATH").into_iter().flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .flat_map(|folder| ["chromium", "chromium-browser", "google-chrome", "google-chrome-stable", "chrome.exe"].map(|name| folder.join(name)));
    // Installers for Windows and macOS put nothing on PATH.
    let windows = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"].into_iter().filter_map(var)
        .flat_map(|root| ["Google/Chrome/Application/chrome.exe", "Chromium/Application/chrome.exe"].map(|program| root.join(program)));
    let mac = ["Google Chrome.app/Contents/MacOS/Google Chrome", "Chromium.app/Contents/MacOS/Chromium"].into_iter()
        .filter(|_| cfg!(target_os = "macos")).map(|program| PathBuf::from("/Applications").join(program));
    on_path.chain(windows).chain(mac).find(|path| is_program(path))
}

/// The check before a run asks once for all steps, so this names none.
fn no_chromium_error() -> NanoodleError {
    NanoodleError::with_code(ErrorCode::MissingTool, "this step needs a Chromium binary (not found). Set NANOODLE_CHROME to one, \
         install Playwright's Chromium (npx playwright install chromium), or run this graph in the nanoodle browser app.")
}

// ---------------------------------------------------------------- the server

/// Serves a page and what it loads on 127.0.0.1 until it is dropped.
struct Server {
    port: u16,
    done: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

/// What it has to serve.
struct Served {
    origin: String,
    site: &'static Site,
    files: Vec<File>,
    answer: Option<Answer>,
}

impl Server {
    fn start(site: &'static Site, files: Vec<File>, answer: Option<Answer>) -> io::Result<Server> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        let served = Arc::new(Served { origin: format!("http://127.0.0.1:{port}"), site, files, answer });
        let done = Arc::new(AtomicBool::new(false));
        let stop = done.clone();
        let worker = std::thread::spawn(move || {
            // Requests overlap, so each has a thread.
            let mut open: Vec<(JoinHandle<()>, TcpStream)> = Vec::new();
            for stream in listener.incoming() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                open.retain(|(thread, _)| !thread.is_finished());
                let Ok((stream, copy)) = stream.and_then(|stream| Ok((stream.try_clone()?, stream))) else { continue };
                let served = served.clone();
                let answering = std::thread::spawn(move || {
                    let _ = serve(&served, &stream);
                    // That ends it for the page, although there is a copy.
                    let _ = stream.shutdown(Shutdown::Both);
                });
                open.push((answering, copy));
            }
            for (thread, stream) in open {
                let _ = stream.shutdown(Shutdown::Both);
                let _ = thread.join();
            }
        });
        Ok(Server { port, done, worker: Some(worker) })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        // It is waiting for somebody to connect.
        if TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).is_ok() {
            let _ = self.worker.take().map(JoinHandle::join);
        }
    }
}

/// Answer the one request of a connection.
fn serve(served: &Served, mut stream: &TcpStream) -> io::Result<()> {
    const MAX_HEAD: u64 = 1 << 16;
    let mut from = BufReader::with_capacity(1 << 16, stream.try_clone()?);
    let mut head = from.by_ref().take(MAX_HEAD).lines();
    let request = head.next().unwrap_or(Err(io::ErrorKind::UnexpectedEof.into()))?;
    let mut words = request.split(' ');
    let (method, address) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
    let (path, query) = address.split_once('?').unwrap_or((address, ""));
    let (mut origin, mut length) = (String::new(), 0);
    for line in head {
        let line = line?;
        let Some((name, value)) = line.split_once(':') else { break };
        match name.to_ascii_lowercase().as_str() {
            "origin" => origin = value.trim().into(),
            "content-length" => length = value.trim().parse().unwrap_or_default(),
            _ => {}
        }
    }
    let mut sent = Sent { path: path.into(), query: query.into(), body: from.take(length) };
    // Any website on this computer can send something here. A browser names
    // the sender, so only our page is answered.
    let answer = served.answer.as_ref().filter(|_| method == "POST" && origin == served.origin);
    match answer.map(|answer| answer(&mut sent)) {
        Some(Ok(Some(mut output))) => {
            stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: application/octet-stream\r\nconnection: close\r\n\r\n")?;
            return io::copy(&mut output, &mut stream).map(drop);
        }
        Some(Ok(None)) => return stream.write_all(b"HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n"),
        _ => {}
    }
    let file = if method == "GET" { served.file(path) } else { None };
    let (status, (mime, body)) = file.map_or(("404 Not Found", ("text/plain", &b""[..])), |file| ("200 OK", file));
    let length = body.len();
    stream.write_all(format!("HTTP/1.1 {status}\r\ncontent-type: {mime}\r\ncontent-length: {length}\r\nx-content-type-options: nosniff\r\ncache-control: no-store\r\nconnection: close\r\n\r\n").as_bytes())?;
    stream.write_all(body)?;
    // The answer can get lost when the rest of a request is not read.
    stream.shutdown(Shutdown::Write)?;
    io::copy(&mut sent.body, &mut io::sink()).map(drop)
}

impl Served {
    /// The type and bytes of a file.
    fn file(&self, path: &str) -> Option<(&str, &[u8])> {
        let given = self.files.iter().find(|(name, ..)| name == path).map(|(_, mime, bytes)| (*mime, bytes.as_slice()));
        given.or_else(|| self.site.assets.iter().find(|(name, _)| *name == path).map(|(name, bytes)| (asset_type(name), *bytes)))
    }
}

fn asset_type(path: &str) -> &'static str {
    match path.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript",
        Some("json") => "application/json",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stop::{CancelToken, Stop};
    use std::sync::mpsc::channel;
    use std::sync::Mutex;
    use std::time::Instant;

    static SITE: Site = Site { assets: &[("/page.html", b"page")], page: "/page.html", api: "", failure: "" };

    fn send(server: &Server, request: &str) -> TcpStream {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, server.port)).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        stream
    }

    /// The status and the body that this request gets.
    fn ask(server: &Server, request: &str, headers: &str, body: &str) -> (String, String) {
        let mut text = String::new();
        send(server, &format!("{request} HTTP/1.1\r\n{headers}Content-Length: {}\r\n\r\n{body}", body.len())).read_to_string(&mut text).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        (head.split(' ').nth(1).unwrap().into(), body.into())
    }

    #[test]
    fn only_the_page_itself_is_answered_when_it_sends_something() {
        let got = Arc::new(Mutex::new(Vec::new()));
        let kept = got.clone();
        let server = Server::start(&SITE, Vec::new(), Some(Box::new(move |sent| {
            let mut body = String::new();
            sent.body.read_to_string(&mut body)?;
            kept.lock().unwrap().push((sent.path.clone(), sent.number("width"), body));
            if sent.path == "/film" { Ok(None) } else { Err(io::ErrorKind::NotFound.into()) }
        }))).unwrap();
        let (none, missing) = (("204".to_owned(), String::new()), "404");
        let (port, own) = (server.port, format!("Origin: http://127.0.0.1:{}\r\n", server.port));
        for origin in [
            String::new(), "Origin: null\r\n".into(), "Origin: https://example.com\r\n".into(), "Origin: http://127.0.0.1\r\n".into(),
            format!("Origin: http://localhost:{port}\r\n"), format!("Origin: https://127.0.0.1:{port}\r\n"),
            format!("Origin: http://127.0.0.1:{port}.example.com\r\n"), format!("Referer: http://127.0.0.1:{port}/page.html\r\n"),
        ] {
            assert_eq!(ask(&server, "POST /film?width=1", &origin, "stranger").0, missing, "{origin}");
        }
        assert_eq!(ask(&server, "GET /film?width=1", &own, "").0, missing);
        assert_eq!(ask(&server, "POST /page.html", "", "").0, missing);
        assert_eq!(ask(&server, "GET /page.html?a", "", ""), ("200".into(), "page".into()));
        assert_eq!(got.lock().unwrap().len(), 0, "nobody else is heard");

        assert_eq!(ask(&server, "POST /film?fps=30&width=2", &own, "page"), none);
        assert_eq!(ask(&server, "POST /other?width=-1", &own.to_lowercase(), "").0, missing);
        assert_eq!(*got.lock().unwrap(), [("/film".into(), Some(2), "page".into()), ("/other".into(), None, String::new())]);
    }

    #[test]
    fn requests_are_answered_while_others_wait_and_none_outlives_the_server() {
        let ((go, wait), (tell, told)) = (channel(), channel());
        let (wait, done) = (Mutex::new(wait), Arc::new(()));
        let held = done.clone();
        let server = Server::start(&SITE, Vec::new(), Some(Box::new(move |sent| {
            let _held = &held;
            let _ = tell.send(sent.path.clone());
            match sent.path.as_str() {
                "/slow" => wait.lock().unwrap().recv().map_err(io::Error::other)?,
                "/go" => go.send(()).map_err(io::Error::other)?,
                _ => drop(io::copy(&mut sent.body, &mut io::sink())?),
            }
            Ok(None)
        }))).unwrap();
        let own = format!("Origin: http://127.0.0.1:{}\r\n", server.port);
        std::thread::scope(|scope| {
            let slow = scope.spawn(|| ask(&server, "POST /slow", &own, "").0);
            assert_eq!(told.recv().unwrap(), "/slow");
            assert_eq!(ask(&server, "POST /go", &own, "").0, "204");
            assert_eq!(slow.join().unwrap(), "204");
        });
        // One is in the middle of its picture, one has not said what it wants.
        let _half = send(&server, &format!("POST /film HTTP/1.1\r\n{own}Content-Length: 9000\r\n\r\nhalf"));
        let _silent = send(&server, "POST /fi");
        assert_eq!((told.recv().unwrap(), told.recv().unwrap()), ("/go".into(), "/film".into()));
        drop(server);
        assert_eq!(Arc::strong_count(&done), 1, "a thread is still at work");
    }

    #[test]
    fn each_request_of_the_page_starts_the_clock_again() {
        let limit = Duration::from_secs(1);
        let session = Session {
            step: "vlettering", program: PathBuf::new(), limit, patience: Patience::new(limit, timed_out("vlettering exceeded the two-minute limit")),
        };
        let _current = stop::enter(stop::current().with_patience(session.patience.clone()));
        let server = Server::start(&SITE, Vec::new(), Some(session.patient(Box::new(|_| Err(io::ErrorKind::NotFound.into()))))).unwrap();
        let own = format!("Origin: http://127.0.0.1:{}\r\n", server.port);
        let ended = || stop::current().sleep(limit / 5).err();
        let start = Instant::now();
        while start.elapsed() < 2 * limit {
            assert_eq!(ended().map(|error| error.message), None);
            // Whatever it wants, and whatever it gets.
            ask(&server, "POST /any", &own, "");
        }
        let last = Instant::now();
        let error = loop {
            if let Some(error) = ended() { break error }
            // These are no signs of life.
            ask(&server, "POST /any", "", "");
            ask(&server, "GET /page.html", &own, "");
        };
        assert!(last.elapsed() < 2 * limit);
        assert_eq!((error.code, error.message.as_str()), (Some(ErrorCode::Timeout), "vlettering: no new picture for two minutes"));
        ask(&server, "POST /any", &own, "");
        assert!(ended().is_some(), "too late");
    }

    #[test]
    fn a_stop_and_the_time_limit_are_why_a_step_ends() {
        if missing().is_some() { return; }
        let broken = |limit| {
            let error = with_chromium_within(limit, "lettering", |_| Err::<(), _>(failed("lettering", "Chromium connection failed"))).unwrap_err();
            (error.code.unwrap(), error.message)
        };
        assert_eq!(broken(TIME_LIMIT), (ErrorCode::MediaFailed, "lettering: Chromium connection failed".into()));
        assert_eq!(broken(Duration::ZERO), (ErrorCode::Timeout, "lettering exceeded the two-minute limit".into()));
        let cancel = CancelToken::new();
        cancel.cancel();
        let _current = stop::enter(Stop::new(cancel, None));
        assert_eq!(broken(Duration::ZERO), (ErrorCode::Cancelled, "run cancelled".into()));
    }

    #[test]
    fn a_browser_is_found_where_playwright_and_installers_put_it() {
        let dir = TempDir::new().unwrap();
        for (variable, folder, program) in [
            ("HOME", "home", ".cache/ms-playwright/chromium-1100/chrome-linux/chrome"),
            ("HOME", "mac", "Library/Caches/ms-playwright/chromium-1300/chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing"),
            ("LOCALAPPDATA", "local", "ms-playwright/chromium-1200/chrome-win/chrome.exe"),
            ("ProgramFiles", "programs", "Google/Chrome/Application/chrome.exe"),
            ("PLAYWRIGHT_BROWSERS_PATH", "browsers", "chromium_headless_shell-1300/chrome-headless-shell-linux64/chrome-headless-shell"),
        ] {
            let root = dir.path(folder);
            let expected = root.join(program);
            std::fs::create_dir_all(expected.parent().unwrap()).unwrap();
            std::fs::write(&expected, "").unwrap();
            #[cfg(unix)]
            std::fs::set_permissions(&expected, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            let env = |name: &str| (name == variable).then(|| root.clone());
            assert_eq!(find_chromium_with(&env, &[]), Some(expected.clone()));
            let installed = std::env::current_exe().unwrap();
            let paths = [installed.to_str().unwrap()];
            assert_eq!(find_chromium_with(&env, &paths), Some(installed.clone()));
            assert_eq!(find_chromium_with(&|name| (name == "NANOODLE_CHROME").then(|| expected.clone()), &paths), Some(expected));
            assert_eq!(find_chromium_with(&|name| (name == "NANOODLE_CHROME").then(|| root.clone()), &paths), None);
        }
    }
}
