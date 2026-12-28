//! Video lettering and the four local motion steps. The website's own
//! modules draw in Chromium. ffmpeg writes the film, and for Video lettering
//! also reads the clip behind the words. Pictures pass through one at a time.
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
use std::io::{self, Read, Write};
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
    let name = match node.ty.as_str() {
        "particles" => "particles",
        "animate2d" => "animate2d",
        "particlemorph" => "particlemorph",
        "inktransition" => "inktransition",
        "vlettering" => "vlettering",
        _ => unreachable!("not a film step"),
    };
    let film = with_chromium(name, |session| draw(session, node, inputs, step))?;
    Ok(NodeOutcome::Done(object("video", film)))
}

/// Ask before a run whether a Video lettering film can be made, as
/// the editor does. `fields` are the settings that are known by now, and
/// `wired` the ports that a wire fills later.
pub(crate) fn check_lettering(fields: Map<String, Value>, wired: Vec<String>) -> Result<()> {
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
    encoder: Option<Box<dyn Write + Send>>,
    /// The pictures that ffmpeg has, and the bytes of the next one.
    pictures: u32,
    taken: u64,
    /// Requests that brought a picture. Only the last one counts.
    requests: u32,
}

/// Take one picture of this many bytes. When its request breaks off, it comes
/// again in another one, and goes on after the bytes that ffmpeg has. False
/// when ffmpeg takes no more.
fn add(reel: &Mutex<Reel>, picture: u32, bytes: u64, body: &mut impl Read) -> io::Result<bool> {
    let lock = || reel.lock().unwrap_or_else(PoisonError::into_inner);
    let (request, mut skip) = {
        let mut reel = lock();
        reel.requests += 1;
        (reel.requests, if picture < reel.pictures { bytes } else { reel.taken })
    };
    let mut piece = vec![0; 1 << 16];
    loop {
        let read = body.read(&mut piece)?;
        let mut reel = lock();
        if request != reel.requests {
            return Ok(true); // nobody waits for this answer
        }
        if read == 0 {
            break;
        }
        let known = skip.min(read as u64);
        skip -= known;
        let fresh = &piece[known as usize..read];
        reel.taken += fresh.len() as u64;
        // One piece after the other: the page draws no faster than ffmpeg writes.
        if reel.encoder.as_mut().is_none_or(|encoder| encoder.write_all(fresh).is_err()) {
            return Ok(false);
        }
    }
    let mut reel = lock();
    if picture == reel.pictures {
        if reel.taken < bytes {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        reel.pictures += 1;
        reel.taken = 0;
    }
    Ok(true)
}

/// Answers the page. `song` is where a wired song goes that the page has cut
/// and faded: raw samples.
fn answers(wishes: Sender<Wish>, reel: Arc<Mutex<Reel>>, clip: bool, song: Option<PathBuf>) -> Answer {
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
            "/clip" if clip => {
                let fps = asked("fps")?;
                return wait(&wishes, |give| Wish::Clip { fps, give }).map(Some);
            }
            "/sound" => {
                let path = song.as_ref().ok_or(io::ErrorKind::NotFound)?;
                io::copy(&mut sent.body, &mut File::create(path)?)?;
            }
            "/film" => {
                let (size, fps, picture) = ((asked("width")?, asked("height")?), asked("fps")?, asked("picture")?);
                if let encoder @ None = &mut reel.lock().unwrap_or_else(PoisonError::into_inner).encoder {
                    *encoder = Some(Box::new(wait(&wishes, |give| Wish::Encoder { size, fps, give })?));
                }
                if !add(&reel, picture, 4 * u64::from(size.0) * u64::from(size.1), &mut sent.body)? {
                    wait(&wishes, Wish::Why)?;
                }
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
fn draw(session: &Session, node: &Node, inputs: &Inputs, step: &Step) -> Result<String> {
    let dir = TempDir::new()?;
    // Said before anything is drawn.
    h264_args(&Encode { crf: 18, preset: None, size: (1280, 720), fps: 30.0, bits: Bits::Free })?;
    let mut input = object("fields", node.fields.clone());
    let mut files = Vec::new();
    let (job, clip, song) = if node.ty == "vlettering" {
        let clip = inputs.text("video").map(|url| Clip::open(&dir, url)).transpose()?;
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
        ("vlettering", clip, song)
    } else {
        input.insert("type".into(), node.ty.clone().into());
        let pictures = ["image", "image2", "background"].map(|port| (port, inputs.text(port)));
        pictures_for(session, pictures, &mut files, &mut input)?;
        ("motion", None, None)
    };

    let reel = Arc::new(Mutex::new(Reel::default()));
    let (wishes, wished) = channel();
    let mut drawer = Drawer::open(session, files, Some(answers(wishes, reel.clone(), clip.is_some(), song.clone())))?;
    let silent = dir.path("silent.mp4");
    // Dropped before the page, which waits for its threads.
    let mut programs = Programs { wished, clip: clip.as_ref(), out: &silent, step, encoder: None, why: None, readers: Vec::new() };
    let stop = stop::current();
    std::thread::scope(|scope| {
        let drawing = scope.spawn(|| {
            let _current = stop::enter(stop);
            drawer.run(job, input)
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
    let Reel { encoder: input, pictures, .. } = std::mem::take(&mut *reel.lock().unwrap_or_else(PoisonError::into_inner));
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

    /// Keeps what the film gets.
    struct Film(Arc<Mutex<Vec<u8>>>);

    impl Write for Film {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_picture_whose_request_breaks_off_is_sent_again_and_the_film_is_the_same() {
        const BYTES: usize = 200_000;
        let film = Arc::new(Mutex::new(Vec::new()));
        let reel = Mutex::new(Reel { encoder: Some(Box::new(Film(film.clone()))), ..Reel::default() });
        let picture = |number: u32| (0..BYTES).map(|at| (at as u32 * 7 + number * 31) as u8).collect::<Vec<_>>();
        let send = |number: u32, bytes: usize| add(&reel, number, BYTES as u64, &mut &picture(number)[..bytes]).ok();
        for number in 0..5 {
            // Before the first byte, in the middle twice, and when all of it is there.
            for cut in [&[0][..], &[BYTES], &[70_000, 150_000], &[150_000, 70_000], &[]][number as usize] {
                assert_eq!(send(number, *cut), (*cut == BYTES).then_some(true));
            }
            assert_eq!(send(number, BYTES), Some(true));
        }
        assert!(*film.lock().unwrap() == (0..5).flat_map(picture).collect::<Vec<_>>());
        assert_eq!(reel.lock().unwrap().pictures, 5);

        // The first request is still there when the picture comes again.
        struct Slow<'a>(&'a dyn Fn(), &'a [u8]);
        impl Read for Slow<'_> {
            fn read(&mut self, piece: &mut [u8]) -> io::Result<usize> {
                let read = self.1.read(piece)?;
                if self.1.len() < BYTES / 2 { self.0() }
                Ok(read)
            }
        }
        let again = || { send(5, BYTES); };
        assert!(add(&reel, 5, BYTES as u64, &mut Slow(&again, &picture(5))).unwrap());
        assert!(*film.lock().unwrap() == (0..6).flat_map(picture).collect::<Vec<_>>());
    }

    /// The page keeps saying that it goes on, but not while it waits.
    #[test]
    fn a_film_that_is_stuck_ends_with_the_two_minute_clock() {
        if missing().is_some() { return; }
        let limit = Duration::from_secs(8);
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
