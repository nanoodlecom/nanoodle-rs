//! Video lettering. The website's own modules draw the pictures in Chromium
//! (`page-assets/vlettering.mjs`), and ffmpeg reads the clip behind the words
//! and writes the film. Pictures only pass through, one at a time.
//! `page-assets/README.md` describes what the page sends.

use super::combine::{Part, AAC, MP4};
use super::ffmpeg::{ffmpeg, ffprobe, h264_args, is_final, read_output, Args, Bits, Encode, TempDir, Work};
use super::media_failed;
use super::soundtrack::picture_seconds;
use crate::chromium::{with_chromium, Answer, Sent, Session};
use crate::inputs::Inputs;
use crate::media::{bytes_to_data_url, media_bytes};
use crate::nodes::NodeOutcome;
use crate::page_drawing::{pictures_for, Drawer};
use crate::step::Step;
use crate::values::{number, number_text, object};
use crate::{stop, ErrorCode, Event, NanoodleError, Node, Result};
use serde_json::{json, Map, Value};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, ChildStdout, Stdio};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

const LONGEST_SECONDS: u32 = 180;
/// How far apart the sound and the picture of a clip may begin and still
/// count as together: about two pieces of AAC.
const TOGETHER_SECONDS: f64 = 0.05;
/// How soon the end of the drawing, or of ffmpeg, is noticed.
const TICK: Duration = Duration::from_millis(10);

pub(crate) fn run(node: &Node, inputs: &Inputs, step: &Step) -> Result<NodeOutcome> {
    let film = with_chromium("vlettering", |session| draw(session, &node.fields, inputs, step))?;
    Ok(NodeOutcome::Done(object("video", film)))
}

/// Ask the website's modules before the run whether a film can be made, as
/// the editor does. `fields` are the settings that are known by now, and
/// `wired` the ports that a wire fills later.
pub(crate) fn check(fields: Map<String, Value>, wired: Vec<String>) -> Result<()> {
    let checked = with_chromium("vlettering", |session| {
        Drawer::open(session, Vec::new(), None)?.run("vletteringCheck", json!({ "fields": fields, "wired": wired }))
    });
    match checked {
        Err(e) if matches!(e.code, Some(ErrorCode::MissingInput | ErrorCode::InvalidSetting | ErrorCode::InvalidInput)) => Err(e),
        // What Chromium itself fails at is left to the step, and a run that is
        // stopped meanwhile to the engine.
        _ => Ok(()),
    }
}

// ---------------------------------------------------------------- the clip and the song

fn unreadable(what: &str, error: NanoodleError) -> NanoodleError {
    if is_final(&error) { error } else { media_failed(format!("Couldn’t read the connected {what}. Try another one.")) }
}

/// The clip behind the words.
struct Clip {
    file: PathBuf,
    /// As shown.
    size: (u32, u32),
    /// Is it stored as RGB?
    rgb: bool,
    /// Seconds from the start of the file to its first picture.
    begins: f64,
    sound: bool,
    /// Can its sound go into the film as it is?
    copy_sound: bool,
    /// What the page must know about it.
    facts: Value,
}

impl Clip {
    fn open(dir: &TempDir, url: &str) -> Result<Clip> {
        let file = dir.write("clip", &media_bytes(url)?, url)?;
        Clip::read(file).map_err(|e| unreadable("video", e))
    }

    fn read(file: PathBuf) -> Result<Clip> {
        let Part { clip, fps, .. } = Part::measure(&file)?;
        let found = ffprobe(concat!(
            "-show_entries stream=codec_type,codec_name,pix_fmt,start_time,color_space,color_primaries,color_transfer:",
            "stream_disposition=attached_pic:format=start_time"
        ), &file)?;
        let streams = found["streams"].as_array().map_or(&[][..], Vec::as_slice);
        let picture = streams.iter().find(|stream| stream["codec_type"] == "video" && stream["disposition"]["attached_pic"] != 1)
            .ok_or_else(|| media_failed("clip has no video track"))?;
        let sound = streams.iter().find(|stream| stream["codec_type"] == "audio");
        let time = |value: &Value| number(value).unwrap_or(0.0);
        let begins = |stream: &Value| time(&stream["start_time"]) - time(&found["format"]["start_time"]);
        let format = picture["pix_fmt"].as_str().unwrap_or_default();
        let seconds = match clip.duration {
            Some(seconds) => seconds,
            None => picture_seconds(&file, false)?,
        };
        Ok(Clip {
            size: clip.size,
            rgb: ["rgb", "bgr", "gbr", "pal"].iter().any(|kind| format.contains(kind)),
            begins: begins(picture),
            sound: sound.is_some(),
            copy_sound: sound.is_some_and(|sound| {
                matches!(sound["codec_name"].as_str(), Some("aac" | "mp3" | "opus")) && (begins(sound) - begins(picture)).abs() <= TOGETHER_SECONDS
            }),
            facts: json!({
                "width": clip.size.0, "height": clip.size.1, "fps": fps, "sound": sound.is_some(), "seconds": seconds,
                "colors": { "matrix": picture["color_space"], "primaries": picture["color_primaries"], "transfer": picture["color_transfer"] },
            }),
            file,
        })
    }

    /// Write it as raw pictures at an even rate: each time the one on screen,
    /// with half a millisecond of slack.
    fn as_pictures(&self, fps: u32) -> Args {
        let (width, height) = self.size;
        let matrix = if self.rgb { ":out_color_matrix=bt709" } else { "" };
        Args::new("-i").arg(&self.file).opts("-map 0:V:0 -vf").arg(format!(
            "scale={width}:{height}:out_range=tv{matrix},format=yuv420p,setpts=PTS-STARTPTS,settb=1/1000000,setpts=PTS-500,fps={fps}:round=up"
        )).opts("-f rawvideo pipe:1")
    }
}

/// A wired song as the page can read it: WAV, and only a little more than the
/// longest film needs.
fn open_song(dir: &TempDir, url: &str) -> Result<Vec<u8>> {
    let file = dir.write("song", &media_bytes(url)?, url)?;
    let out = dir.path("song-out.wav");
    let args = Args::new("-i").arg(file).opts("-map 0:a:0 -t").arg((LONGEST_SECONDS + 1).to_string())
        .opts("-af aformat=channel_layouts=mono|stereo -ar 48000 -c:a pcm_f32le -f wav").arg(&out);
    ffmpeg(args).map_err(|e| unreadable("sound", e))?;
    read_output(&out)
}

// ---------------------------------------------------------------- the film

/// What the threads that answer the page need from the thread of the step. It
/// starts all programs, because one ends with the thread that started it.
enum Wish {
    /// ffmpeg, to write pictures of this size and rate.
    Encoder { size: (u32, u32), fps: u32, give: SyncSender<ChildStdin> },
    /// The pictures of the clip at this rate.
    Clip { fps: u32, give: SyncSender<ChildStdout> },
    /// A picture was not taken. The page is not told before the encoder's own
    /// words have come: then nothing is given.
    Why(SyncSender<()>),
    Tell(String),
}

/// The film on its way to ffmpeg.
#[derive(Default)]
struct Reel {
    encoder: Option<ChildStdin>,
    pictures: u32,
}

/// Answers the page. `song` is where a wired song goes that the page has cut
/// and faded: raw samples.
fn answers(wishes: Sender<Wish>, reel: Arc<Mutex<Reel>>, song: PathBuf) -> Answer {
    fn wait<T>(wishes: &Sender<Wish>, wish: impl FnOnce(SyncSender<T>) -> Wish) -> io::Result<T> {
        let (give, given) = sync_channel(1);
        let over = || io::Error::other("the step is over");
        wishes.send(wish(give)).map_err(|_| over())?;
        given.recv().map_err(|_| over())
    }
    Box::new(move |sent: &mut Sent| {
        let asked = |name: &str| sent.number(name).ok_or(io::ErrorKind::InvalidInput);
        match sent.path.as_str() {
            "/alive" => {
                if let Some(percent) = sent.number("percent") {
                    let _ = wishes.send(Wish::Tell(format!("drawing… {percent}%")));
                }
            }
            "/clip" => {
                let fps = asked("fps")?;
                return wait(&wishes, |give| Wish::Clip { fps, give }).map(Some);
            }
            "/sound" => {
                io::copy(&mut sent.body, &mut File::create(&song)?)?;
            }
            "/film" => {
                let (size, fps) = ((asked("width")?, asked("height")?), asked("fps")?);
                let mut reel = reel.lock().unwrap_or_else(PoisonError::into_inner);
                let encoder = match &mut reel.encoder {
                    Some(encoder) => encoder,
                    none => none.insert(wait(&wishes, |give| Wish::Encoder { size, fps, give })?),
                };
                let whole = sent.body.limit();
                if !io::copy(&mut sent.body, encoder).is_ok_and(|taken| taken == whole) {
                    wait(&wishes, Wish::Why)?;
                }
                reel.pictures += 1;
            }
            _ => return Err(io::ErrorKind::NotFound.into()),
        }
        Ok(None)
    })
}

/// The programs of a film at work, and what the page still wishes. When this is
/// dropped, no thread that answers the page waits for any of it.
struct Programs<'a> {
    wished: Receiver<Wish>,
    clip: Option<&'a Clip>,
    out: &'a Path,
    step: &'a Step<'a>,
    /// With the rate of the film.
    encoder: Option<(Work, u32)>,
    why: Option<SyncSender<()>>,
    readers: Vec<Work>,
}

impl Programs<'_> {
    /// Do what the page wishes next. Fails as soon as the encoder has.
    fn go_on(&mut self) -> Result<()> {
        let Ok(wish) = self.wished.recv_timeout(TICK) else { return self.watch() };
        // Nobody may be waiting any more for what is given.
        match wish {
            Wish::Tell(message) => self.step.report(Event::NodeProgress { message }),
            Wish::Clip { fps, give } => {
                let clip = self.clip.ok_or_else(|| media_failed("no clip is wired"))?;
                let mut reader = Work::ffmpeg(clip.as_pictures(fps), Stdio::null(), Stdio::piped())?;
                let _ = give.send(reader.program.child.stdout.take().expect("piped"));
                self.readers.push(reader);
            }
            Wish::Encoder { size, fps, give } => {
                let args = Args::new("-f rawvideo -pix_fmt rgba -video_size").arg(format!("{}x{}", size.0, size.1))
                    .opts("-framerate").arg(fps.to_string()).opts("-i pipe:0 -vf scale=out_color_matrix=bt709:out_range=tv,format=yuv420p")
                    .args(h264_args(&Encode { crf: 18, preset: None, size, fps: fps.into(), bits: Bits::Free })?)
                    .opts("-colorspace bt709 -color_primaries bt709 -color_trc bt709 -movflags +faststart").arg(self.out);
                let mut encoder = Work::ffmpeg(args, Stdio::piped(), Stdio::null())?;
                let _ = give.send(encoder.program.child.stdin.take().expect("piped"));
                self.encoder = Some((encoder, fps));
            }
            Wish::Why(give) => self.why = Some(give),
        }
        self.watch()
    }

    fn watch(&mut self) -> Result<()> {
        if let Some((encoder, _)) = &mut self.encoder {
            if encoder.is_done()? {
                self.why = None;
            }
        }
        Ok(())
    }
}

/// The film with its sound in it: a new file, or the silent one when the
/// clip's own sound cannot be read.
fn with_sound(dir: &TempDir, silent: PathBuf, seconds: f64, clip: Option<&Clip>, song: Option<&Path>, step: &Step) -> Result<PathBuf> {
    let out = dir.path("out.mp4");
    let add = |sound: Args, codec: Args| {
        ffmpeg(Args::new("-i").arg(&silent).args(sound).opts("-map 0:v:0 -map 1:a:0 -c:v copy").args(codec)
            .opts("-t").arg(number_text(seconds)).opts("-movflags +faststart").arg(&out))
    };
    if let Some(song) = song {
        add(Args::new("-f f32le -ar 48000 -ac 2 -i").arg(song), Args::new(AAC))?;
        return Ok(out);
    }
    let Some(clip) = clip.filter(|clip| clip.sound) else { return Ok(silent) };
    let again = Args::new("-af").arg(format!("asetpts=PTS-{}/TB,aresample=async=1:first_pts=0", number_text(clip.begins))).opts(AAC);
    for codec in clip.copy_sound.then(|| Args::new("-c:a copy")).into_iter().chain([again]) {
        match add(Args::new("-i").arg(&clip.file), codec) {
            Ok(_) => return Ok(out),
            Err(e) if is_final(&e) => return Err(e),
            Err(_) => {}
        }
    }
    step.report(Event::NodeProgress { message: "the sound of this clip can't be read, so the film has none".into() });
    Ok(silent)
}

/// The film of a step, as the `data:` URL of an MP4.
fn draw(session: &Session, fields: &Map<String, Value>, inputs: &Inputs, step: &Step) -> Result<String> {
    let dir = TempDir::new()?;
    // Said before anything is drawn.
    h264_args(&Encode { crf: 18, preset: None, size: (1280, 720), fps: 30.0, bits: Bits::Free })?;
    let clip = inputs.text("video").map(|url| Clip::open(&dir, url)).transpose()?;
    let mut input = object("fields", fields.clone());
    let mut files = Vec::new();
    if let Some(clip) = &clip {
        input.insert("clip".into(), clip.facts.clone());
    }
    let song = match inputs.text("audio") {
        Some(url) => {
            files.push(("/audio".into(), "audio/wav", open_song(&dir, url)?));
            input.insert("audio".into(), "/audio".into());
            Some(dir.path("song.f32"))
        }
        None => None,
    };
    let background = inputs.text("background").filter(|_| clip.is_none());
    pictures_for(session, [("background", background), ("material", inputs.text("material"))], &mut files, &mut input)?;

    let reel = Arc::new(Mutex::new(Reel::default()));
    let (wishes, wished) = channel();
    let mut drawer = Drawer::open(session, files, Some(answers(wishes, reel.clone(), dir.path("song.f32"))))?;
    let silent = dir.path("silent.mp4");
    // Dropped before the page, which waits for its threads.
    let mut programs = Programs { wished, clip: clip.as_ref(), out: &silent, step, encoder: None, why: None, readers: Vec::new() };
    let stop = stop::current();
    std::thread::scope(|scope| {
        let drawing = scope.spawn(|| {
            let _current = stop::enter(stop);
            drawer.run("vlettering", input)
        });
        while !drawing.is_finished() {
            if let Err(e) = programs.go_on() {
                session.end(e);
            }
        }
        drawing.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })?;
    let encoder = programs.encoder.take();
    drop(programs);
    drop(drawer);

    let (mut encoder, fps) = encoder.ok_or_else(|| media_failed("the page made no picture"))?;
    let Reel { encoder: input, pictures } = std::mem::take(&mut *reel.lock().unwrap_or_else(PoisonError::into_inner));
    drop(input); // the end of the film
    encoder.wait()?;
    let film = with_sound(&dir, silent, f64::from(pictures) / f64::from(fps), clip.as_ref(), song.as_deref(), step)?;
    Ok(bytes_to_data_url(&read_output(&film)?, Some(MP4)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chromium::{missing, with_chromium_within};
    use std::time::Instant;

    /// The page keeps saying that it goes on, but not while it waits.
    #[test]
    fn a_film_that_is_stuck_ends_with_the_two_minute_clock() {
        if missing().is_some() { return; }
        let limit = Duration::from_secs(4);
        for (stuck, clip) in [("/film", Value::Null), ("/clip", json!({ "width": 64, "height": 64, "seconds": 1, "fps": 10, "sound": false }))] {
            let (asked, first) = channel();
            let error = with_chromium_within(limit, "vlettering", |session| {
                let (hold, held) = channel::<()>();
                let held = Mutex::new(held);
                let mut drawer = Drawer::open(session, Vec::new(), Some(Box::new(move |sent| {
                    if sent.path == stuck {
                        let _ = asked.send(Instant::now());
                        let _ = held.lock().unwrap().recv();
                    }
                    Ok(None)
                })))?;
                let _hold = hold; // Dropped before the page.
                let fields = json!({ "text": "I", "duration": "2", "aspect": "1:1" });
                drawer.run("vlettering", if clip.is_null() { json!({ "fields": fields }) } else { json!({ "fields": fields, "clip": clip }) })
            }).unwrap_err();
            assert_eq!((error.code, error.message.as_str()), (Some(ErrorCode::Timeout), "vlettering: no new picture for two minutes"), "{stuck}");
            let waited = first.recv().unwrap().elapsed();
            assert!(waited >= limit && waited < 3 * limit, "{stuck}: {waited:?}");
        }
    }
}
