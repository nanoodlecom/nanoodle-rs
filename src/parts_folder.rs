//! Paid parts (`paid_parts.rs`) in a folder, so that they outlive the process:
//! a folder for each take, with a JSON file for each part. The files are
//! readable for the user alone and hold no key.

use crate::paid_parts::{mark, Part, MOST_PARTS};
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{LazyLock, Mutex, OnceLock, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const LOCK: &str = "running";
/// A take whose process gave no sign for this long is free.
const SILENT: Duration = Duration::from_secs(30);
const PAUSE: Duration = Duration::from_millis(50);

pub(crate) struct PartsFolder {
    dir: PathBuf,
    /// The first of the folders that were made for it.
    made: OnceLock<PathBuf>,
    has_failed: OnceLock<()>,
    on_failure: Box<dyn Fn(&io::Error) + Send + Sync>,
    /// Held while a take gets or loses its folder.
    busy: Mutex<()>,
}

/// The folder of a take that this process uses.
pub(crate) struct TakeFolder {
    dir: PathBuf,
    /// Gives a sign of life until it is dropped.
    _alive: Sender<()>,
}

/// The folders that this process uses.
static HELD: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Mutex::default);

/// Change the set of those folders.
fn held<T>(change: impl FnOnce(&mut HashSet<PathBuf>) -> T) -> T {
    change(&mut HELD.lock().unwrap_or_else(PoisonError::into_inner))
}

fn private(options: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
    options
}

fn make_folder(dir: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(dir)
}

fn host() -> String {
    #[cfg(unix)]
    {
        let mut name = [0u8; 256];
        // SAFETY: writes at most the given number of bytes, all of them ours.
        if unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len()) } == 0 {
            return String::from_utf8_lossy(name.split(|byte| *byte == 0).next().unwrap_or_default()).into_owned();
        }
    }
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

/// Is there no process with this number on this computer?
fn is_dead(pid: u64) -> bool {
    #[cfg(unix)]
    {
        let Ok(pid) = libc::pid_t::try_from(pid) else { return true };
        // SAFETY: signal 0 reaches nobody. It only asks whether one could.
        unsafe { libc::kill(pid, 0) != 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false // its sign of life tells
    }
}

/// Does a process still use the take with this lock?
fn is_running(lock: &Path) -> bool {
    let read = || Some((fs::metadata(lock).ok()?.modified().ok()?, fs::read(lock).ok()?));
    let Some((touched, content)) = read() else { return false };
    let Ok(owner) = serde_json::from_slice::<Value>(&content) else { return true }; // just begun
    if SystemTime::now().duration_since(touched).is_ok_and(|silent| silent > SILENT) {
        return false;
    }
    if owner["host"] != host() {
        return true;
    }
    // An earlier process can have had the same number, as in a container.
    owner["pid"].as_u64().is_none_or(|pid| pid != u64::from(std::process::id()) && !is_dead(pid))
}

/// Mark a take as used by this process. False when somebody uses it.
fn lock_take(lock: &Path) -> io::Result<bool> {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_nanos());
    let content = json!({ "pid": std::process::id(), "host": host(), "id": format!("{nanos:x}") }).to_string();
    let take = || match private(OpenOptions::new().write(true).create_new(true)).open(lock) {
        Ok(mut file) => file.write_all(content.as_bytes()).map(|()| true),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    };
    if take()? {
        return Ok(true);
    }
    if is_running(lock) {
        return Ok(false);
    }
    unless_gone(fs::remove_file(lock))?;
    if !take()? {
        return Ok(false);
    }
    // Another process can have found the same dead lock, and removed this one
    // instead.
    std::thread::sleep(PAUSE);
    Ok(fs::read(lock)? == content.as_bytes())
}

fn unless_gone(done: io::Result<()>) -> io::Result<()> {
    done.or_else(|e| if e.kind() == ErrorKind::NotFound { Ok(()) } else { Err(e) })
}

/// Touch the lock again and again until the take is let go.
fn stay_alive(lock: PathBuf) -> io::Result<Sender<()>> {
    let (alive, ended) = channel();
    std::thread::Builder::new().name("nanoodle-parts".into()).spawn(move || {
        while ended.recv_timeout(SILENT / 6) == Err(RecvTimeoutError::Timeout) {
            let _ = File::options().write(true).open(&lock).and_then(|file| file.set_modified(SystemTime::now()));
        }
    })?;
    Ok(alive)
}

fn part_file(index: usize) -> String {
    format!("part-{}.json", index + 1)
}

/// What is in the folder of a take. A file that is cut off counts as a part
/// that is missing.
fn read_parts(dir: &Path) -> Vec<Part> {
    let mut parts: Vec<Part> = (0..MOST_PARTS).map(|index| {
        let read = fs::read(dir.join(part_file(index))).ok().and_then(|bytes| serde_json::from_slice::<Map<String, Value>>(&bytes).ok());
        let mut read = read.unwrap_or_default();
        let mut take = |key: &str| read.remove(key).filter(|value| !value.is_null());
        Part::new(take("job"), take("answer"))
    }).collect();
    parts.truncate(parts.iter().rposition(Part::is_paid).map_or(0, |last| last + 1));
    parts
}

impl PartsFolder {
    pub fn new(dir: PathBuf, on_failure: impl Fn(&io::Error) + Send + Sync + 'static) -> Self {
        let dir = std::path::absolute(&dir).unwrap_or(dir);
        PartsFolder { dir, made: OnceLock::new(), has_failed: OnceLock::new(), on_failure: Box::new(on_failure), busy: Mutex::default() }
    }

    pub fn has_failed(&self) -> bool {
        self.has_failed.get().is_some()
    }

    /// Nobody else in this process gets or loses a folder meanwhile.
    pub fn quietly(&self, work: impl FnOnce()) {
        let _busy = self.busy.lock().unwrap_or_else(PoisonError::into_inner);
        work();
    }

    /// The value, or None and a word to the host, the first time.
    fn told<T>(&self, done: io::Result<T>) -> Option<T> {
        done.map_err(|e| if self.has_failed.set(()).is_ok() { (self.on_failure)(&e) }).ok()
    }

    /// A folder for a take, and the parts in it: one that an earlier run left,
    /// else a new one.
    pub fn find(&self, name: &str) -> Option<(TakeFolder, Vec<Part>)> {
        self.told(self.try_find(&mark(name.as_bytes())))
    }

    fn try_find(&self, name: &str) -> io::Result<(TakeFolder, Vec<Part>)> {
        if self.made.get().is_none() {
            let _ = self.made.set(self.dir.ancestors().take_while(|dir| !dir.exists()).last().unwrap_or(&self.dir).to_owned());
        }
        make_folder(&self.dir)?;
        let mut old: Vec<String> = fs::read_dir(&self.dir)?.filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|one| one.split('-').next() == Some(name)).collect();
        old.sort();
        let new = (1..).map(|count| if count == 1 { name.to_owned() } else { format!("{name}-{count}") }).filter(|one| !old.contains(one));
        for one in old.iter().cloned().chain(new) {
            let dir = self.dir.join(one);
            if let Some(own) = self.claim(&dir)? {
                return Ok((own, read_parts(&dir)));
            }
        }
        unreachable!("there is always another name")
    }

    /// None when somebody uses this take.
    fn claim(&self, dir: &Path) -> io::Result<Option<TakeFolder>> {
        if !held(|held| held.insert(dir.to_owned())) {
            return Ok(None);
        }
        let lock = dir.join(LOCK);
        let claimed = make_folder(dir).and_then(|()| lock_take(&lock)).and_then(|is_mine| if is_mine { stay_alive(lock).map(Some) } else { Ok(None) });
        if !matches!(claimed, Ok(Some(_))) {
            held(|held| held.remove(dir));
        }
        Ok(claimed?.map(|alive| TakeFolder { dir: dir.to_owned(), _alive: alive }))
    }

    /// Write down what is known about a part.
    pub fn keep(&self, own: &TakeFolder, index: usize, part: &Part) {
        let file = own.dir.join(part_file(index));
        if !part.is_paid() {
            self.told(unless_gone(fs::remove_file(file)));
            return;
        }
        let known = [("job", &part.job), ("answer", &part.answer)].into_iter().filter_map(|(key, value)| Some((key.to_owned(), value.clone()?)));
        let content = Value::from(known.collect::<Map<_, _>>()).to_string();
        let new = file.with_extension("json.new");
        let written = private(OpenOptions::new().write(true).create(true).truncate(true)).open(&new).and_then(|mut out| out.write_all(content.as_bytes()));
        self.told(written.and_then(|()| fs::rename(new, file)));
    }

    /// Let a take go: `is_done` when nothing in it is of use any more. After a
    /// finished step the folders that were made for it go too. After a stop
    /// somebody may be saving there.
    pub fn clear(&self, own: TakeFolder, is_done: bool, is_finished: bool) {
        let TakeFolder { dir, _alive } = own;
        drop(_alive);
        self.told(unless_gone(if is_done { fs::remove_dir_all(&dir) } else { fs::remove_file(dir.join(LOCK)) }));
        held(|held| held.remove(&dir));
        let top = self.made.get().filter(|_| is_finished).unwrap_or(&self.dir);
        for dir in self.dir.ancestors().take_while(|dir| dir.starts_with(top)) {
            if fs::remove_dir(dir).is_err() {
                return; // there is something else in it
            }
        }
    }
}
