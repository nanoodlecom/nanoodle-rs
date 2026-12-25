//! Opens one of our own pages in a local headless Chromium, for the steps
//! that draw there: render3d, Lettering and Texture maker recipes. The page
//! and what it loads come from a server on this computer.

use crate::local_media::{ffmpeg::is_program, TempDir};
use crate::{stop, ErrorCode, NanoodleError, Result};
use serde_json::Value;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

mod cdp;
use cdp::Browser;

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

/// A step's work in Chromium.
pub(crate) struct Session {
    /// What messages call the step.
    step: &'static str,
    program: PathBuf,
    deadline: Instant,
}

/// A page that is open until it is dropped.
pub(crate) struct Page {
    browser: Browser,
    _server: Server,
}

/// Do a step's work in Chromium within two minutes, everything it reads
/// first included.
pub(crate) fn with_chromium<T>(step: &'static str, work: impl FnOnce(&Session) -> Result<T>) -> Result<T> {
    let program = find_chromium().ok_or_else(no_chromium_error)?;
    Session { step, program, deadline: Instant::now() + TIME_LIMIT }.run(work)
}

impl Session {
    fn run<T>(&self, work: impl FnOnce(&Session) -> Result<T>) -> Result<T> {
        // Being stopped looks like a dozen failures further down. Say it once.
        work(self).map_err(|error| match stop::current().check() {
            Err(stopped) => stopped,
            Ok(()) if self.time_left().is_zero() => out_of_time(self.step),
            Ok(()) => error,
        })
    }

    pub fn time_left(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    /// Open the page of `site`. Chromium keeps its own files in `folder`.
    pub fn open(&self, folder: &TempDir, site: &'static Site, files: Vec<File>) -> Result<Page> {
        let server = Server::start(site, files).map_err(|e| failed(self.step, format!("could not serve the page: {e}")))?;
        let url = format!("http://127.0.0.1:{}{}", server.port, site.page);
        let browser = Browser::open(self.step, &self.program, &folder.path("chrome-profile"), site, &url, self.deadline)?;
        Ok(Page { browser, _server: server })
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

fn out_of_time(step: &str) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::Timeout, format!("{step} exceeded the two-minute limit"))
}

// ---------------------------------------------------------------- the program

/// The error a step that draws there would end in, if there is none.
pub(crate) fn missing() -> Option<NanoodleError> {
    find_chromium().is_none().then(no_chromium_error)
}

fn find_chromium() -> Option<PathBuf> {
    find_chromium_with(&|name| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from))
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

fn find_chromium_with(var: &dyn Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    if let Some(named) = ["NANOODLE_CHROME", "CHROME_PATH"].into_iter().filter_map(var).find(|path| is_program(path)) {
        return Some(named);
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

impl Server {
    fn start(site: &'static Site, files: Vec<File>) -> io::Result<Server> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let done = Arc::new(AtomicBool::new(false));
        let stop = done.clone();
        let worker = std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = answer(stream, site, &files);
                    }
                    Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(10)),
                    Err(_) => break,
                }
            }
        });
        Ok(Server { port, done, worker: Some(worker) })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Relaxed);
        let _ = self.worker.take().map(JoinHandle::join);
    }
}

fn answer(mut stream: TcpStream, site: &Site, files: &[File]) -> io::Result<()> {
    // macOS and Windows hand on that the listener does not wait.
    stream.set_nonblocking(false)?;
    let timeout = Some(Duration::from_secs(2));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    let mut request = [0; 4096];
    let length = stream.read(&mut request)?;
    let request = String::from_utf8_lossy(&request[..length]);
    let mut words = request.split_whitespace();
    let path = words.next().filter(|method| *method == "GET").and(words.next());
    let file = path.and_then(|path| {
        let given = files.iter().find(|(name, ..)| name == path).map(|(_, mime, bytes)| (*mime, bytes.as_slice()));
        given.or_else(|| site.assets.iter().find(|(name, _)| *name == path).map(|(name, bytes)| (asset_type(name), *bytes)))
    });
    let (status, (mime, body)) = file.map_or(("404 Not Found", ("text/plain", &b""[..])), |file| ("200 OK", file));
    let length = body.len();
    write!(stream, "HTTP/1.1 {status}\r\ncontent-type: {mime}\r\ncontent-length: {length}\r\nx-content-type-options: nosniff\r\ncache-control: no-store\r\nconnection: close\r\n\r\n")?;
    stream.write_all(body)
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

    #[test]
    fn a_stop_and_the_time_limit_are_why_a_step_ends() {
        let broken = |time_left| {
            let session = Session { step: "lettering", program: PathBuf::new(), deadline: Instant::now() + time_left };
            let error = session.run(|_| Err::<(), _>(failed("lettering", "Chromium connection failed"))).unwrap_err();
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
            assert_eq!(find_chromium_with(&|name| (name == variable).then(|| root.clone())), Some(expected));
        }
    }
}
