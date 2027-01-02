//! ffmpeg and ffprobe: finding them, running them on private files, and
//! choosing an H.264 encoder. What they are asked to do is in `picture`,
//! `sound`, `mix`, `clip`, `frames`, `combine`, `soundtrack`, `trim_video`,
//! `depthshift`, `vlettering` and `render3d`.

use super::media_failed;
use super::picture::js_round;
use crate::media::{extension_for, sniff_mime};
use crate::unset::js_space;
use crate::values::{is_hosted, number_text};
use crate::{stop, ErrorCode, NanoodleError, Result};
use serde_json::Value;
use std::collections::hash_map::{HashMap, RandomState};
use std::ffi::{OsStr, OsString};
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

pub(super) const PROGRAM_LIMIT: Duration = Duration::from_secs(120);
const STDOUT_MAX: u64 = 32 * 1024 * 1024;
const STDERR_TAIL: usize = 64 * 1024;
const POLL: Duration = Duration::from_millis(5);
const TEMP_PREFIX: &str = "nanoodle-media-";

// ---------------------------------------------------------------- files

/// A folder of its own, gone when dropped.
pub(crate) struct TempDir(PathBuf);

impl TempDir {
    pub(crate) fn new() -> Result<TempDir> {
        Self::new_in(&std::env::temp_dir())
    }

    pub(crate) fn new_in(parent: &Path) -> Result<TempDir> {
        let failed = |e: io::Error| media_failed(format!("couldn't create a temporary folder: {e}"));
        loop {
            // Short, because Chromium puts a socket in it, whose path has a limit.
            let number = RandomState::new().build_hasher().finish() as u32;
            let folder = parent.join(format!("{TEMP_PREFIX}{number:08x}"));
            let mut builder = std::fs::DirBuilder::new();
            // The files may be private, and the parent is open to everybody.
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            match builder.create(&folder) {
                Ok(()) => return Ok(TempDir(folder)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(failed(e)),
            }
        }
    }

    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// Write one input. The bytes decide the extension; `url` only helps
    /// with types they do not give away. ffmpeg runs an .avs file as a script.
    pub(super) fn write(&self, name: &str, bytes: &[u8], url: &str) -> Result<PathBuf> {
        if is_playlist(bytes) {
            return Err(media_failed("this is a playlist, a list of other files, and not the picture, sound or video itself"));
        }
        let known = extension_for(sniff_mime(bytes));
        let extension = url_extension(url).filter(|named| known == "bin" && named != "avs").unwrap_or_else(|| known.into());
        let file = self.path(&format!("{name}.{extension}"));
        self.save(&file, bytes)?;
        Ok(file)
    }

    /// Write a list for ffmpeg's concat demuxer that repeats a file of ours,
    /// with the seconds until it begins again.
    pub(super) fn write_list(&self, file: &Path, seconds: f64, times: usize) -> Result<PathBuf> {
        let list = self.path("list.txt");
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        self.save(&list, format!("ffconcat version 1.0\n{}", format!("file {name}\nduration {seconds:.6}\n").repeat(times)).as_bytes())?;
        Ok(list)
    }

    fn save(&self, file: &Path, bytes: &[u8]) -> Result<()> {
        std::fs::write(file, bytes).map_err(|e| media_failed(format!("couldn't write a temporary file: {e}")))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // A program that was just killed may still have a file open, or a
        // helper that writes one more.
        for _ in 0..20 {
            match std::fs::remove_dir_all(&self.0) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => std::thread::sleep(Duration::from_millis(10)),
                _ => return,
            }
        }
    }
}

/// Is this a list of other files: HLS, DASH or ffmpeg's own? ffmpeg would open
/// each one, whatever path or address it names. DASH is looked for in the
/// first megabyte, up to a zero byte.
fn is_playlist(bytes: &[u8]) -> bool {
    let start = bytes[..bytes.len().min(1 << 20)].split(|byte| *byte == 0).next().unwrap_or_default();
    let text = String::from_utf8_lossy(start).to_ascii_lowercase();
    let first = text.trim_start_matches(js_space);
    first.starts_with("#extm3u") || first.starts_with("ffconcat") || text.contains("<mpd")
}

fn url_extension(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next().filter(|_| is_hosted(url))?;
    let extension = path.rsplit_once('.')?.1;
    ((2..=5).contains(&extension.len()) && extension.bytes().all(|c| c.is_ascii_alphanumeric())).then(|| extension.to_ascii_lowercase())
}

/// Read what a program wrote.
pub(crate) fn read_output(file: &Path) -> Result<Vec<u8>> {
    std::fs::read(file).map_err(|e| media_failed(format!("couldn't read a temporary file: {e}")))
}

// ---------------------------------------------------------------- programs

/// The arguments of a command. Options are written as one string, split at
/// spaces; anything that may hold a space goes through `arg`.
#[derive(Clone, Default)]
pub(crate) struct Args(Vec<OsString>);

impl Args {
    pub(crate) fn new(options: &str) -> Self {
        Self::default().opts(options)
    }

    /// Begin to read the next file at this second. At its start there is
    /// nothing to say: a jump to 0 drops the first packet of a clip whose
    /// sound begins a little before its picture, as Opus does in a WebM.
    pub(super) fn seek(seconds: f64) -> Self {
        if seconds > 0.0 { Self::new(&format!("-ss {seconds:.6}")) } else { Self::default() }
    }

    pub(crate) fn opts(mut self, options: &str) -> Self {
        self.0.extend(options.split_whitespace().map(OsString::from));
        self
    }

    pub(crate) fn arg(mut self, value: impl AsRef<OsStr>) -> Self {
        self.0.push(value.as_ref().to_owned());
        self
    }

    pub(crate) fn args(mut self, more: Args) -> Self {
        self.0.extend(more.0);
        self
    }
}

/// Full path of a program on PATH.
fn find_program(name: &str) -> Option<PathBuf> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(&std::env::var_os("PATH")?).map(|folder| folder.join(&file)).find(|path| is_program(path))
}

pub(crate) fn is_program(path: &Path) -> bool {
    let Ok(found) = path.metadata() else { return false };
    #[cfg(unix)]
    let runs = std::os::unix::fs::PermissionsExt::mode(&found.permissions()) & 0o111 != 0;
    #[cfg(not(unix))]
    let runs = true;
    found.is_file() && runs
}

fn missing_program(name: &str) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::MissingTool, format!(
        "local media nodes need ffmpeg on PATH (not found: {name}). Install ffmpeg, or run this graph in the nanoodle browser app."
    ))
}

/// Something a local step cannot do without.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Tool {
    Ffmpeg,
    Ffprobe,
    /// An ffmpeg that can write H.264 on this computer.
    H264,
    Chromium,
    /// A Chromium that can start its sandbox on this computer.
    Sandbox,
}

/// The error a step would end in without this program, if it is missing.
pub(super) fn missing(name: &str) -> Option<NanoodleError> {
    find_program(name).is_none().then(|| missing_program(name))
}

/// Did the program end because it was told to, or because it is not there?
/// Then no other way of asking helps.
pub(super) fn is_final(error: &NanoodleError) -> bool {
    error.code != Some(ErrorCode::MediaFailed)
}

const AUDIO_MAP_ERRORS: [(&str, &str); 2] = [
    ("Stream map '0:a:0' matches no streams.", "Failed to set value '0:a:0' for option 'map': Invalid argument"),
    ("Stream map '1:a:0' matches no streams.", "Failed to set value '1:a:0' for option 'map': Invalid argument"),
];

/// A long output path can push this line out of the displayed tail. Keep
/// only the known message, never an arbitrary line or the path following it.
fn audio_map_error(stderr: &str) -> Option<&'static str> {
    fn message(mut line: &str) -> &str {
        // Some ffmpeg versions prefix a diagnostic with one or more [labels].
        while let Some(label) = line.strip_prefix('[') {
            let Some((label, rest)) = label.split_once(']') else { break };
            if label.is_empty() || label.contains('\r') {
                break;
            }
            line = rest.trim_start_matches([' ', '\t']);
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        line.strip_suffix('.').unwrap_or(line)
    }
    let mut lines = stderr.lines().map(message).peekable();
    while let Some(line) = lines.next() {
        // FFmpeg 8 may name the stream only in the accompanying map failure.
        let empty = line.eq_ignore_ascii_case("Stream map '' matches no streams");
        if empty {
            lines.next_if(|line| line.eq_ignore_ascii_case("To ignore this, add a trailing '?' to the map"));
        }
        for (direct, failure) in AUDIO_MAP_ERRORS {
            if line.eq_ignore_ascii_case(direct.trim_end_matches('.')) || empty && lines.peek().is_some_and(|next| next.eq_ignore_ascii_case(failure)) {
                return Some(direct);
            }
        }
    }
    None
}

/// Ordinary errors carry the program and exit code, even when a file name
/// happens to contain the words “matches no streams”.
pub(super) fn missing_audio(error: &NanoodleError) -> bool {
    !is_final(error) && AUDIO_MAP_ERRORS.iter().any(|(direct, _)| error.message == *direct)
}

/// A command that Ctrl-C in a terminal does not reach. It is ours to stop, so
/// that the step ends as cancelled and not with the program's own error.
pub(crate) fn command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    for name in ["NANOGPT_API_KEY", "OPENAI_API_KEY", "ANTHROPIC_API_KEY"] {
        command.env_remove(name);
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    #[cfg(target_os = "linux")]
    // SAFETY: runs in the new process before the program starts, and only
    // makes one system call. When this process is killed so that it cannot
    // clean up, the program ends too. The thread that starts a program also
    // waits for it, so the signal does not come earlier than that.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut command, || {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL as libc::c_ulong);
            Ok(())
        });
    }
    command.stdin(Stdio::null());
    command
}

/// A program made by [`command`]. It and the ones it started, which could
/// otherwise go on writing into its folder, are gone when this is dropped.
pub(crate) struct Program {
    pub child: Child,
    ended: Option<ExitStatus>,
}

impl Program {
    pub fn start(command: &mut Command) -> io::Result<Program> {
        command.spawn().map(|child| Program { child, ended: None })
    }

    /// Has it ended? It is not collected yet, so its number, which is also
    /// the number of its group, stays its own until [`Program::finish`].
    #[cfg(unix)]
    pub fn has_ended(&mut self) -> io::Result<bool> {
        if self.ended.is_some() {
            return Ok(true);
        }
        // SAFETY: a plain system call that fills in `info`, for which all
        // zeros is a valid value. A pid of zero in it means "still running".
        unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            match libc::waitid(libc::P_PID, self.child.id() as libc::id_t, &mut info, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT) {
                0 => Ok(info.si_pid() != 0),
                _ => Err(io::Error::last_os_error()),
            }
        }
    }

    #[cfg(not(unix))]
    pub fn has_ended(&mut self) -> io::Result<bool> {
        Ok(self.child.try_wait()?.is_some())
    }

    /// End what is still running of it, and say how it ended.
    pub fn finish(&mut self) -> io::Result<ExitStatus> {
        if let Some(status) = self.ended {
            return Ok(status);
        }
        #[cfg(unix)]
        // SAFETY: a plain system call. The program leads a group of its own
        // and has not been collected, so the number is still its.
        unsafe {
            libc::kill(-(self.child.id() as libc::pid_t), libc::SIGKILL);
        }
        #[cfg(not(unix))]
        let _ = self.child.kill();
        let status = self.child.wait()?;
        self.ended = Some(status);
        Ok(status)
    }
}

/// Also when the step ends by a panic.
impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

/// Read what a program says to its end, and keep the last of it.
pub(crate) fn keep_tail(mut from: impl Read + Send + 'static) -> JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut tail = Vec::new();
        let mut chunk = [0; 8192];
        loop {
            match from.read(&mut chunk) {
                Ok(0) => return tail,
                Ok(n) => tail.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return tail,
            }
            let extra = tail.len().saturating_sub(STDERR_TAIL);
            tail.drain(..extra);
        }
    })
}

/// A program at work, whose last words are kept. It ends when this is dropped.
pub(super) struct Work {
    name: &'static str,
    pub program: Program,
    said: Option<JoinHandle<Vec<u8>>>,
}

impl Work {
    fn start(name: &'static str, args: Args, input: Stdio, output: Stdio) -> Result<Work> {
        stop::current().check()?;
        let mut program = Program::start(command(name).args(args.0).stdin(input).stdout(output).stderr(Stdio::piped()))
            .map_err(|e| match e.kind() {
                io::ErrorKind::NotFound => missing_program(name),
                _ => NanoodleError::with_code(ErrorCode::MissingTool, format!("could not start {name} ({e})")),
            })?;
        let said = keep_tail(program.child.stderr.take().expect("piped"));
        Ok(Work { name, program, said: Some(said) })
    }

    /// An ffmpeg that works on a stream.
    pub fn ffmpeg(args: Args, input: Stdio, output: Stdio) -> Result<Work> {
        Work::start("ffmpeg", Args::new(QUIET).args(args), input, output)
    }

    /// Is it done? A failure comes with its own words.
    pub fn is_done(&mut self) -> Result<bool> {
        let name = self.name;
        let failed = |e: io::Error| media_failed(format!("{name} failed: {e}"));
        // A program it started may still hold the pipe.
        if self.said.as_ref().is_some_and(|said| !said.is_finished()) || !self.program.has_ended().map_err(failed)? {
            return Ok(false);
        }
        let status = self.program.finish().map_err(failed)?;
        if status.success() {
            return Ok(true);
        }
        let said = self.said.take().and_then(|said| said.join().ok()).unwrap_or_default();
        let said = String::from_utf8_lossy(&said);
        if name == "ffmpeg" {
            if let Some(message) = audio_map_error(&said) {
                return Err(media_failed(message));
            }
        }
        let said = without_temp_paths(&said);
        let said = said.trim();
        let tail = said.char_indices().rev().nth(399).map_or(said, |(at, _)| &said[at..]);
        let exit = status.code().map_or_else(|| "by a signal".into(), |code| code.to_string());
        Err(media_failed(format!("{name} failed (exit {exit}): {}", if tail.is_empty() { "no message" } else { tail })))
    }

    pub fn wait(&mut self) -> Result<()> {
        while !self.is_done()? {
            stop::current().sleep(POLL)?;
        }
        Ok(())
    }
}

/// Run a program to its end and return what it printed. It is killed when
/// the step has to stop or the time is up.
fn run_program(name: &'static str, args: Args, limit: Duration) -> Result<String> {
    let mut work = Work::start(name, args, Stdio::null(), Stdio::piped())?;
    let mut out = work.program.child.stdout.take().expect("piped");
    let out = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = out.by_ref().take(STDOUT_MAX).read_to_end(&mut text);
        // Keep reading, so that a long answer does not block the program.
        let _ = io::copy(&mut out, &mut io::sink());
        text
    });
    let start = Instant::now();
    while !(out.is_finished() && work.is_done()?) {
        if start.elapsed() >= limit {
            return Err(NanoodleError::with_code(ErrorCode::Timeout, format!("{name} timed out after {}ms", limit.as_millis())));
        }
        stop::current().sleep(POLL)?;
    }
    Ok(String::from_utf8_lossy(&out.join().unwrap_or_default()).into_owned())
}

/// Temporary folders have a new name every time and mean nothing to a
/// reader. What stays is the file name, which is the port's.
fn without_temp_paths(text: &str) -> String {
    let ends = |c: char| c.is_whitespace() || matches!(c, '\'' | '"');
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(TEMP_PREFIX) {
        let folder = &rest[at..];
        let start = rest[..at].rfind(|c| ends(c) || c == '[').map_or(0, |before| before + rest[before..].chars().next().map_or(0, char::len_utf8));
        let end = folder.find(|c| ends(c) || matches!(c, '/' | '\\')).filter(|&end| folder[end..].starts_with(['/', '\\']));
        match end {
            Some(_) => out.push_str(&rest[..start]),
            None => out.push_str(&rest[..at + TEMP_PREFIX.len()]),
        }
        rest = &folder[end.map_or(TEMP_PREFIX.len(), |end| end + 1)..];
    }
    out + rest
}

/// Only errors are printed, so the message holds the cause and not the build
/// banner.
const QUIET: &str = "-hide_banner -loglevel error -y";

pub(crate) fn ffmpeg(args: Args) -> Result<String> {
    ffmpeg_within(args, PROGRAM_LIMIT)
}

/// The same for work that may take longer, or has less time.
pub(crate) fn ffmpeg_within(args: Args, limit: Duration) -> Result<String> {
    let older = args.0.iter().map(|arg| if arg == "-fps_mode" { "-vsync".into() } else { arg.clone() }).collect();
    ffmpeg_or_older(args, Args(older), limit)
}

/// Run ffmpeg, with `older` arguments when it does not know -fps_mode. That
/// is new in 5.1, and 9 dropped its old name, -vsync.
pub(super) fn ffmpeg_or_older(args: Args, older: Args, limit: Duration) -> Result<String> {
    let run = |args| run_program("ffmpeg", Args::new(QUIET).args(args), limit);
    match run(args) {
        Err(e) if !is_final(&e) && e.message.contains("Unrecognized option 'fps_mode'") => run(older),
        done => done,
    }
}

/// Ask ffprobe about a file: its JSON answer.
pub(super) fn ffprobe(options: &str, file: &Path) -> Result<Value> {
    let text = run_program("ffprobe", Args::new("-v error").opts(options).opts("-of json").arg(file), PROGRAM_LIMIT)?;
    serde_json::from_str(&text).map_err(|_| media_failed("ffprobe gave no readable answer about this file"))
}

/// A number ffprobe wrote as text, above zero.
pub(super) fn positive(value: &Value) -> Option<f64> {
    crate::values::number(value).filter(|n| *n > 0.0)
}

/// A fraction such as "24000/1001" or "32:27" as its two numbers, both above
/// zero.
pub(super) fn fraction(value: &Value) -> Option<(f64, f64)> {
    let (n, d) = value.as_str()?.split_once(['/', ':'])?;
    Some((n.parse().ok()?, d.parse().ok()?)).filter(|(n, d): &(f64, f64)| *n > 0.0 && *d > 0.0 && n.is_finite() && d.is_finite())
}

// ---------------------------------------------------------------- H.264

/// What to encode. The quality and preset are for libx264, the size and
/// rate for encoders that need a bit rate.
pub(crate) struct Encode {
    pub crf: u32,
    pub preset: Option<&'static str>,
    pub size: (u32, u32),
    pub fps: f64,
    pub bits: Bits,
}

/// How many bits a second a result may take.
#[derive(Clone, Copy)]
pub(crate) enum Bits {
    /// As many as the quality needs.
    Free,
    /// About this many, without B-frames.
    About(f64),
    /// No more than this many in a clip of so many seconds, without B-frames.
    /// Only libx264 can: its buffer adds one second's worth.
    AtMost(f64, f64),
}

#[derive(Clone, Copy)]
enum Mode {
    Quality,
    /// Every picture keeps the quality the encoder starts with.
    Fixed,
    /// For encoders without a constant quality we can rely on.
    BitRate,
}

/// In order of preference. The encoder list of a build says nothing about
/// whether one works on this computer, so each is tried. libopenh264 by
/// itself aims at a fixed 2 Mbit/s, which ruins large pictures.
const H264_ENCODERS: [(&str, Mode); 8] = [
    ("libx264", Mode::Quality),
    ("libopenh264", Mode::Fixed),
    ("libopenh264", Mode::BitRate), // ffmpeg builds from before rc_mode
    ("h264_videotoolbox", Mode::BitRate),
    ("h264_mf", Mode::BitRate),
    ("h264_nvenc", Mode::BitRate),
    ("h264_qsv", Mode::BitRate),
    ("h264_amf", Mode::BitRate),
];
const TRY_LIMIT: Duration = Duration::from_secs(20);

fn encoder_args((name, mode): (&str, Mode), want: &Encode) -> Args {
    let args = Args::new("-c:v").arg(name);
    let rate = match want.bits {
        Bits::Free => None,
        Bits::About(rate) | Bits::AtMost(rate, _) => Some(rate),
    };
    match (mode, rate) {
        (Mode::Quality, _) => {
            let args = match want.preset {
                Some(preset) => args.opts("-preset").arg(preset),
                None => args,
            };
            let args = match want.bits {
                Bits::Free => return args.opts("-crf").arg(want.crf.to_string()),
                Bits::About(rate) => args.opts("-b:v").arg(number_text(rate)),
                Bits::AtMost(rate, seconds) => {
                    let limit = js_round(rate * seconds / (seconds + 1.0));
                    args.opts(&format!("-crf {} -maxrate {limit} -bufsize {limit}", want.crf))
                }
            };
            // A filter or an uneven clip can leave the rate of pictures out.
            args.opts(&format!("-profile:v baseline -x264-params fps={}/1000", js_round(want.fps * 1000.0)))
        }
        (Mode::Fixed, None) => args.opts("-rc_mode off"),
        (Mode::BitRate, None) => {
            let bits = f64::from(want.size.0) * f64::from(want.size.1) * want.fps * 0.5;
            args.opts("-b:v").arg(number_text(bits.max(1e6).round()))
        }
        (_, Some(rate)) => {
            let args = args.opts("-b:v").arg(number_text(rate)).opts("-bf 0");
            if let Mode::Fixed = mode { args.opts("-rc_mode bitrate") } else { args }
        }
    }
}

fn first_working_encoder() -> Result<(&'static str, Mode)> {
    let want = Encode { crf: 18, preset: Some("ultrafast"), size: (1280, 720), fps: 30.0, bits: Bits::Free };
    for encoder in H264_ENCODERS {
        let args = Args::new("-f lavfi -i color=s=256x256:d=0.1 -frames:v 1 -pix_fmt yuv420p").args(encoder_args(encoder, &want)).opts("-f null -");
        match ffmpeg_within(args, TRY_LIMIT) {
            Ok(_) => return Ok(encoder),
            Err(e) if is_final(&e) => return Err(e),
            Err(_) => {}
        }
    }
    let mut tried = H264_ENCODERS.map(|(name, _)| name).to_vec();
    tried.dedup();
    Err(NanoodleError::with_code(ErrorCode::MissingTool, format!(
        "this ffmpeg has no working H.264 encoder (tried {}). Install an ffmpeg build with libx264.", tried.join(", ")
    )))
}

/// What a search found. The lock is held while searching, so steps that need
/// an encoder at the same time share one search. A search that was stopped
/// or timed out leaves nothing, and the next step in line does its own.
type Search = Arc<Mutex<Option<Result<(&'static str, Mode)>>>>;

fn h264_encoder() -> Result<(&'static str, Mode)> {
    static SEARCHES: Mutex<Option<HashMap<(PathBuf, Option<SystemTime>), Search>>> = Mutex::new(None);
    let file = find_program("ffmpeg").ok_or_else(|| missing_program("ffmpeg"))?;
    // A replaced ffmpeg is a new one.
    let changed = file.metadata().and_then(|found| found.modified()).ok();
    let search = SEARCHES.lock().unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_default().entry((file, changed)).or_default().clone();
    let mut found = stop::current().lock(&search)?;
    if let Some(answer) = &*found {
        return answer.clone();
    }
    let answer = first_working_encoder();
    if answer.as_ref().map_or_else(|e| e.code == Some(ErrorCode::MissingTool), |_| true) {
        *found = Some(answer.clone());
    }
    answer
}

/// Arguments that encode H.264 with this computer's ffmpeg.
pub(crate) fn h264_args(want: &Encode) -> Result<Args> {
    Ok(encoder_args(h264_encoder()?, want))
}

/// The error a step that encodes would end in, if this computer cannot.
pub(super) fn missing_encoder() -> Result<Option<NanoodleError>> {
    match h264_encoder() {
        Ok(_) => Ok(None),
        Err(e) if e.code == Some(ErrorCode::MissingTool) => Ok(Some(e)),
        // No answer in time: let the step find out. Unless the run is over.
        Err(_) => stop::current().check().map(|()| None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_missing_audio_map_gets_the_short_diagnostic() {
        let said = format!("warning\n[AVFormat @ 0x1] [out#0/wav] Stream map '1:A:0' matches no streams\r\n{}", "private".repeat(100));
        assert_eq!(audio_map_error(&said), Some("Stream map '1:a:0' matches no streams."));
        for other in [
            "Error opening matches no streams.mp4", "Error opening Stream map '0:a:0' matches no streams.",
            "Stream map '0:V:0' matches no streams.", "Stream map '0:a:0' matches no streams.mp4",
        ] {
            assert_eq!(audio_map_error(other), None, "{other}");
        }
    }

    #[test]
    fn an_empty_stream_map_needs_its_own_audio_map_failure() {
        let empty = "Stream map '' matches no streams.";
        let audio = "Failed to set value '1:a:0' for option 'map': Invalid argument";
        let video = "Failed to set value '0:v:0' for option 'map': Invalid argument";
        let advice = "To ignore this, add a trailing '?' to the map.";
        let said = format!("{empty}\n{advice}\n{audio}\nError opening output file {}", "private".repeat(100));
        assert_eq!(audio_map_error(&said), Some("Stream map '1:a:0' matches no streams."));
        let said = "[out#0] Stream map '' matches no streams\r\n[AVFormat @ 0x1] Failed to set value '0:A:0' for option 'map': Invalid argument.";
        assert_eq!(audio_map_error(said), Some("Stream map '0:a:0' matches no streams."));
        for other in [
            empty.to_owned(), audio.to_owned(), format!("{audio}\n{empty}"), format!("{empty}\n{video}"),
            format!("{empty}\n{video}\n{audio}"), format!("{empty}\nother error\n{audio}"),
            format!("{empty}\n{advice}\n{advice}\n{audio}"), format!("{empty}\n{audio}.mp4"),
        ] {
            assert_eq!(audio_map_error(&other), None, "{other}");
        }
    }

    #[test]
    fn messages_name_the_file_and_not_the_temporary_folder() {
        for (said, want) in [
            ("[in#0 @ 0x1] Error opening /tmp/nanoodle-media-12-34-5/clip2.mp4: bad", "[in#0 @ 0x1] Error opening clip2.mp4: bad"),
            ("'/tmp/a/nanoodle-media-1/x.png' and \"C:\\t\\nanoodle-media-2\\y.png\"", "'x.png' and \"y.png\""),
            ("the nanoodle-media- prefix alone", "the nanoodle-media- prefix alone"),
            ("nothing here", "nothing here"),
        ] {
            assert_eq!(without_temp_paths(said), want);
        }
    }

    #[test]
    fn a_playlist_is_refused_before_a_program_can_open_it() {
        let dir = TempDir::new().unwrap();
        let dash = |gap: &str| format!("<?xml version=\"1.0\"?><!--{gap}--><mpd type=\"static\"><BaseURL>file:///a.mp4</BaseURL></mpd>");
        for list in ["#EXTM3U\n#EXTINF:2,\nhttp://a.test/a.ts", "\u{feff}\n #extm3u", "ffconcat version 1.0\nfile a.mp4", &dash(""), &dash(&" ".repeat(70_000))] {
            let error = dir.write("in", list.as_bytes(), "https://a.test/clip.mp4").unwrap_err();
            assert_eq!(error.code, Some(ErrorCode::MediaFailed));
            assert!(error.message.contains("playlist"), "{error}");
        }
        assert_eq!(std::fs::read_dir(dir.path("")).unwrap().count(), 0);
        for file in ["no #EXTM3U in front", "\0<MPD in a clip", &dash(&" ".repeat(1 << 20))] {
            dir.write("in", file.as_bytes(), "").unwrap();
        }
    }

    #[test]
    fn the_bytes_name_the_file_before_the_link_does() {
        let dir = TempDir::new().unwrap();
        for (bytes, url, want) in [
            (&b"\x89PNG\r\n\x1a\n"[..], "https://a.test/x.mp4", "in.png"),
            (b"unknown", "https://a.test/clip.MKV?sig=a.b", "in.mkv"),
            (b"unknown", "https://a.test/script.AVS?b", "in.bin"),
            (b"unknown", "https://a.test/clip", "in.bin"),
            (b"unknown", "data:video/x-matroska;base64,x.mkv", "in.bin"),
        ] {
            assert_eq!(dir.write("in", bytes, url).unwrap().file_name().unwrap(), want);
        }
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&dir.path("").metadata().unwrap().permissions()) & 0o777, 0o700);
        let folder = dir.path("");
        drop(dir);
        assert!(!folder.exists());
    }

    #[test]
    fn encoders_without_a_quality_setting_get_a_rate_that_suits_the_picture() {
        let written = |encoder, want: Encode| {
            encoder_args(encoder, &want).0.into_iter().map(|a| a.into_string().unwrap()).collect::<Vec<_>>().join(" ")
        };
        let args = |encoder, size, fps| written(encoder, Encode { crf: 20, preset: None, size, fps, bits: Bits::Free });
        assert_eq!(args(("libx264", Mode::Quality), (64, 64), 24.0), "-c:v libx264 -crf 20");
        assert_eq!(args(("libopenh264", Mode::Fixed), (64, 64), 24.0), "-c:v libopenh264 -rc_mode off");
        assert_eq!(args(("h264_mf", Mode::BitRate), (64, 64), 24.0), "-c:v h264_mf -b:v 1000000");
        assert_eq!(args(("h264_mf", Mode::BitRate), (1920, 1080), 60.0), "-c:v h264_mf -b:v 62208000");

        let args = |encoder, bits| written(encoder, Encode { crf: 18, preset: Some("medium"), size: (64, 64), fps: 29.97, bits });
        let (about, at_most) = (Bits::About(5e5), Bits::AtMost(5e5, 4.0));
        assert_eq!(args(("libx264", Mode::Quality), about),
            "-c:v libx264 -preset medium -b:v 500000 -profile:v baseline -x264-params fps=29970/1000");
        assert_eq!(args(("libx264", Mode::Quality), at_most),
            "-c:v libx264 -preset medium -crf 18 -maxrate 400000 -bufsize 400000 -profile:v baseline -x264-params fps=29970/1000");
        assert_eq!(args(("libopenh264", Mode::Fixed), at_most), "-c:v libopenh264 -b:v 500000 -bf 0 -rc_mode bitrate");
        assert_eq!(args(("h264_mf", Mode::BitRate), at_most), "-c:v h264_mf -b:v 500000 -bf 0");
    }

    #[test]
    #[cfg(unix)]
    fn a_program_is_killed_when_its_time_is_up() {
        let start = Instant::now();
        // The shell's child keeps the pipes open after the shell is gone.
        let error = run_program("sh", Args::new("-c").arg("sleep 5 & wait"), Duration::from_millis(60)).unwrap_err();
        assert_eq!((error.code, error.message.as_str()), (Some(ErrorCode::Timeout), "sh timed out after 60ms"));
        assert!(start.elapsed() < Duration::from_secs(4));
    }

    #[test]
    #[cfg(unix)]
    fn what_a_program_started_ends_with_it_also_when_the_program_ended_first() {
        let dir = TempDir::new().unwrap();
        let file = dir.path("pid");
        // The sleeper keeps the pipes open, so the step waits until its time is up.
        let script = Args::new("-c").arg("sleep 30 & echo $! > \"$0\"").arg(&file);
        assert_eq!(run_program("sh", script, Duration::from_millis(500)).unwrap_err().code, Some(ErrorCode::Timeout));
        let sleeper: libc::pid_t = std::fs::read_to_string(&file).unwrap().trim().parse().unwrap();
        let start = Instant::now();
        // SAFETY: signal 0 only asks whether the process is there.
        while unsafe { libc::kill(sleeper, 0) } == 0 {
            let state = std::fs::read_to_string(format!("/proc/{sleeper}/stat")).unwrap_or_default();
            if state.contains(") Z ") {
                break; // dead, and waiting for its new parent
            }
            assert!(start.elapsed() < Duration::from_secs(5), "process {sleeper} is still running");
            std::thread::sleep(POLL);
        }
    }
}
