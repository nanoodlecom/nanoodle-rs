//! Steps that need ffmpeg, run by the CLI with stand-in programs on PATH.
#![cfg(unix)]

mod common;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use common::{chat, chromium, graph, node, noise, on_path, Provider, Reply};
use serde_json::{json, Value};
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
#[cfg(target_os = "linux")]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// A folder with programs, a graph and room for temporary files.
struct Bench(PathBuf);

impl Bench {
    fn new(name: &str) -> Bench {
        let folder = std::env::temp_dir().join(format!("nanoodle-bench-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        for part in ["bin", "tmp"] {
            std::fs::create_dir_all(folder.join(part)).unwrap();
        }
        Bench(folder)
    }

    fn program(&self, name: &str, script: &str) -> &Self {
        let file = self.0.join("bin").join(name);
        std::fs::write(&file, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        self
    }

    fn command(&self, provider: &Provider, graph: &Value, path: OsString) -> Command {
        let file = self.0.join("graph.json");
        std::fs::write(&file, graph.to_string()).unwrap();
        let mut command = common::cli();
        command.arg("run").arg(file).args(["--api-key", "test-key", "--base-url", &provider.url])
            .env("PATH", path).env("TMPDIR", self.0.join("tmp")).stdout(Stdio::piped()).stderr(Stdio::piped());
        command
    }

    /// Only the programs of this bench.
    fn only(&self) -> OsString {
        self.0.join("bin").into()
    }

    fn left_behind(&self) -> usize {
        std::fs::read_dir(self.0.join("tmp")).unwrap().count()
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn report(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("no report: {}", String::from_utf8_lossy(&output.stderr)))
}

/// A paid step, then a local one that a video reaches.
fn paid_then(step: Value) -> Value {
    let id = step["id"].as_str().unwrap().to_owned();
    let nodes = [
        node("paid", "llm", json!({ "model": "m", "prompt": "p" })),
        node("a", "vupload", json!({ "video": "data:video/mp4;base64,AAAA" })),
        node("b", "vupload", json!({ "video": "data:video/mp4;base64,AAAA" })),
        step,
    ];
    let wires: &[&str] = match nodes[3]["type"].as_str().unwrap() {
        "combine" => &["a.video > ID.clip1", "b.video > ID.clip2"],
        _ => &["a.video > ID.video"],
    };
    let wires: Vec<_> = wires.iter().map(|wire| wire.replace("ID", &id)).collect();
    graph(&nodes, &wires.iter().map(String::as_str).collect::<Vec<_>>())
}

#[test]
fn a_missing_program_or_encoder_stops_the_run_before_it_bills() {
    let provider = Provider::echo();
    let bench = Bench::new("missing");
    let run = |step: Value| {
        let output = bench.command(&provider, &paid_then(step), bench.only()).output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        report(&output)["runError"].as_str().unwrap().to_owned()
    };
    let frames = || node("frames", "vframes", json!({}));
    let join = || node("join", "combine", json!({}));
    assert!(run(frames()).contains("not found: ffmpeg"));
    // A file that cannot be run is not a program.
    bench.program("ffmpeg", "exit 1");
    std::fs::write(bench.0.join("bin/ffprobe"), "").unwrap();
    assert!(run(frames()).contains("not found: ffprobe"));

    // Every encoder is tried once, for all the steps that need one.
    let log = bench.0.join("log");
    bench.program("ffprobe", "exit 1").program("ffmpeg", &format!("echo \"$*\" >> '{}'; exit 1", log.display()));
    let message = run(join());
    assert_eq!(message, "this ffmpeg has no working H.264 encoder (tried libx264, libopenh264, h264_videotoolbox, h264_mf, \
        h264_nvenc, h264_qsv, h264_amf). Install an ffmpeg build with libx264. (node join)");
    assert_eq!(std::fs::read_to_string(log).unwrap().lines().count(), 8);
    assert_eq!(provider.routes(), [""; 0], "nothing was sent");
    assert_eq!(bench.left_behind(), 0);
}

#[test]
fn clips_are_joined_by_an_ffmpeg_without_libx264() {
    let (Some(ffmpeg), Some(_)) = (on_path("ffmpeg"), on_path("ffprobe")) else { return };
    let bench = Bench::new("encoder");
    let clip = |name: &str, size: &str| {
        let file = bench.0.join(name);
        let made = Command::new(&ffmpeg).args(["-v", "error", "-f", "lavfi", "-i", &format!("color=c=red:s={size}:r=10:d=1"), "-c:v", "mpeg4"])
            .arg(&file).status().unwrap();
        assert!(made.success());
        Value::from(nanoodle::media_from_file(&file).unwrap())
    };
    let nodes = [
        node("a", "vupload", json!({ "video": clip("a.mp4", "64x48") })), node("b", "vupload", json!({ "video": clip("b.mp4", "32x48") })),
        node("join", "combine", json!({})),
    ];
    // mpeg4 stands in for the encoder a computer has instead.
    let log = bench.0.join("log");
    bench.program("ffmpeg", &format!(
        "echo \"$*\" >> '{}'\ncase \"$*\" in *libx264*|*openh264*) echo 'Unknown encoder' >&2; exit 8;; esac\n\
         for arg; do shift; [ \"$arg\" = h264_videotoolbox ] && arg=mpeg4; set -- \"$@\" \"$arg\"; done\nexec '{}' \"$@\"",
        log.display(), ffmpeg.display()
    ));
    let path = std::env::join_paths([bench.0.join("bin")].into_iter().chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))).unwrap();
    let output = bench.command(&Provider::echo(), &graph(&nodes, &["a.video > join.clip1", "b.video > join.clip2"]), path).output().unwrap();
    let report = report(&output);
    assert_eq!(output.status.code(), Some(0), "{report}");
    assert!(report["outputs"]["join"].as_str().unwrap().starts_with("data:video/mp4;base64,"));
    let runs = std::fs::read_to_string(log).unwrap();
    assert_eq!(runs.lines().count(), 5, "four tries and the join:\n{runs}");
    // 64 × 48 × 10 × 0.5 bits is far below the least that still looks good.
    assert!(runs.lines().last().unwrap().contains("-c:v h264_videotoolbox -b:v 1000000 -threads 4"), "{runs}");
}

/// The kinds of file in the pictures of a clip with see-through parts, or why
/// there are none. `kinds`: what ffmpeg makes of a picture, by the ending that
/// is asked for.
fn clear_stills(kinds: &[(&str, &str)], count: usize) -> Result<Vec<String>, String> {
    let bench = Bench::new(&format!("clear-{}-{count}", kinds.len()));
    for (kind, url) in kinds {
        std::fs::write(bench.0.join(kind), STANDARD.decode(url.split_once(',').unwrap().1).unwrap()).unwrap();
    }
    let stamps: Vec<_> = (0..count).map(|n| json!({ "best_effort_timestamp": n })).collect();
    let kept = bench.0.display();
    bench.program("ffprobe", &format!(
        r#"case "$*" in
*packet=*) echo '{{"packets":[{{"pts_time":"0"}},{{"pts_time":"{count}"}}]}}';;
*show_frames*) echo '{}';;
*) echo '{{"streams":[{{"codec_type":"video","codec_name":"vp9","pix_fmt":"yuv420p","width":2,"height":2,"tags":{{"ALPHA_MODE":"1"}}}}]}}';;
esac"#, json!({ "streams": [{ "time_base": "1/1" }], "frames": stamps })
    )).program("ffmpeg", &format!(
        r#"case "$*" in *"-c:v libvpx-vp9 -i"*|*libwebp*) ;; *) echo "read without the see-through parts" >&2; exit 1;; esac
for last; do :; done; kind="{kept}/${{last##*.}}"
[ -e "$kind" ] || {{ echo "Unknown ${{last##*.}}" >&2; exit 1; }}
i=0; case "$last" in *%d*) while [ $i -lt {count} ]; do /bin/cp "$kind" "${{last%%%d*}}$i.png"; i=$((i+1)); done;; *) /bin/cp "$kind" "$last";; esac"#
    ));
    let nodes = [node("a", "vupload", json!({ "video": "data:video/webm;base64,AAAA" })), node("f", "vframes", json!({ "frames": count, "gap": 1, "dir": "start" }))];
    let mut command = bench.command(&Provider::echo(), &graph(&nodes, &["a.video > f.video"]), bench.only());
    let report = report(&command.arg("--json").arg("--out").arg(bench.0.join("out")).output().unwrap());
    if let Some(message) = report["errors"][0]["message"].as_str() {
        return Err(message.to_owned());
    }
    let files = report["frameFiles"]["Video → frames"].as_array().unwrap_or_else(|| panic!("{report}"));
    assert_eq!(files.len(), count, "{report}");
    let mut endings: Vec<_> = files.iter().map(|file| file.as_str().unwrap().rsplit_once('.').unwrap().1.to_owned()).collect();
    endings.dedup();
    Ok(endings)
}

#[test]
fn a_see_through_picture_that_takes_more_than_its_share_of_the_room_becomes_a_webp_and_never_a_jpeg() {
    let noise = noise(700, 700, 254);
    assert!(noise.len() > (64 << 20) / 40);
    let webp = ("webp", "data:,eA==");
    assert_eq!(clear_stills(&[("png", &noise), webp], 2), Ok(vec!["png".into()]), "few pictures have room");
    assert_eq!(clear_stills(&[("png", &noise), webp], 40), Ok(vec!["webp".into()]));
    // An ffmpeg that writes no WebP keeps the PNG, up to 64 MB in all.
    assert_eq!(clear_stills(&[("png", &noise)], 40), Err("These frames are larger than 64 MB together. Take fewer frames or use a smaller video.".into()));
}

#[test]
fn an_ffmpeg_that_cannot_read_the_see_through_parts_says_so() {
    let bench = Bench::new("no-decoder");
    bench.program("ffprobe", r#"case "$*" in
*packet=*) echo '{"packets":[{"pts_time":"0"}]}';;
*) echo '{"streams":[{"codec_type":"video","codec_name":"vp8","width":2,"height":2,"tags":{"alpha_mode":"1"},"time_base":"1/1"}],"frames":[{"best_effort_timestamp":0}]}';;
esac"#).program("ffmpeg", r#"case "$*" in *"-c:v libvpx -i"*) echo "Unknown decoder 'libvpx'" >&2; exit 1;; esac"#);
    let nodes = [node("a", "vupload", json!({ "video": "data:video/webm;base64,AAAA" })), node("f", "vframes", json!({}))];
    let output = bench.command(&Provider::echo(), &graph(&nodes, &["a.video > f.video"]), bench.only()).arg("--json").output().unwrap();
    let error = &report(&output)["errors"][0];
    assert_eq!(error["code"], "missing-tool");
    let message = error["message"].as_str().unwrap();
    assert!(message.contains("see-through parts of the clip") && message.contains("libvpx"), "{message}");
}

fn hanging_step(bench: &Bench, fields: Value) -> Value {
    // It also leaves a child behind that holds its pipes open.
    bench.program("ffprobe", "exit 1")
        .program("ffmpeg", &format!("echo $$ > '{}'; sleep 30 & sleep 30", bench.0.join("pid").display()));
    paid_then(node("sound", "extractaudio", fields))
}

fn is_running(pid: &str) -> bool {
    // A process that has ended but was not collected yet has no command line.
    std::fs::read(Path::new("/proc").join(pid).join("cmdline")).is_ok_and(|line| !line.is_empty())
}

#[test]
fn a_step_limit_ends_the_program_and_removes_its_files() {
    let bench = Bench::new("limit");
    let graph = hanging_step(&bench, json!({ "timeoutMs": 400 }));
    let start = Instant::now();
    let path = std::env::join_paths([bench.0.join("bin"), "/bin".into(), "/usr/bin".into()]).unwrap();
    let output = bench.command(&Provider::echo(), &graph, path).output().unwrap();
    assert!(start.elapsed() < Duration::from_secs(15));
    assert_eq!(report(&output)["nodes"]["sound"]["error"], "node timed out after 400ms");
    assert!(!is_running(std::fs::read_to_string(bench.0.join("pid")).unwrap().trim()));
    assert_eq!(bench.left_behind(), 0);
}

#[test]
fn signals_stop_the_program_and_still_print_the_report() {
    for signal in ["INT", "TERM", "HUP", "QUIT"] {
        let provider = Provider::start(|_| Reply::from(chat("paid for", 0.25)));
        let bench = Bench::new(signal);
        let path = std::env::join_paths([bench.0.join("bin"), "/bin".into(), "/usr/bin".into()]).unwrap();
        let child = bench.command(&provider, &hanging_step(&bench, json!({})), path).spawn().unwrap();
        let start = Instant::now();
        let pid = loop {
            assert!(start.elapsed() < Duration::from_secs(20), "ffmpeg did not start");
            let pid = std::fs::read_to_string(bench.0.join("pid")).unwrap_or_default();
            if pid.ends_with('\n') && !provider.requests().is_empty() {
                break pid;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        std::thread::sleep(Duration::from_millis(200));
        assert!(Command::new("kill").args([&format!("-{signal}"), &child.id().to_string()]).status().unwrap().success());
        let output = child.wait_with_output().unwrap();
        assert!(start.elapsed() < Duration::from_secs(25));
        assert_eq!(output.status.code(), Some(130));
        let report = report(&output);
        assert_eq!(report["runError"], format!("run cancelled (SIG{signal})"));
        assert_eq!((&report["outputs"]["paid"], &report["cost"]), (&json!("paid for"), &json!(0.25)));
        assert!(!is_running(pid.trim()));
        assert_eq!(bench.left_behind(), 0);
    }
}

#[test]
#[cfg(target_os = "linux")]
fn a_browser_leaves_no_helper_and_no_folder_behind() {
    let model = json!({ "asset": { "version": "2.0" } }).to_string();
    let source = node("m", "mupload", json!({ "model": format!("data:model/gltf+json,{model}") }));
    let render = graph(&[source, node("n", "render3d", json!({ "timeoutMs": 700 }))], &["m.model > n.model"]);
    let letters = graph(&[node("n", "lettering", json!({ "text": "Hi", "timeoutMs": 700 }))], &[]);
    let recipe = json!({ "v": 1, "a": 50, "b": -1, "mix": 0, "seed": 1, "size": 256 });
    let texture = graph(&[node("n", "upload", json!({ "texture": recipe, "timeoutMs": 700 }))], &[]);
    // One browser never answers. The other ends at once and leaves a helper.
    let (hang, exit) = ("sleep 30", "exit 1");
    for (name, graph, end) in [
        ("hang", &render, hang), ("exit", &render, exit), ("hang-letters", &letters, hang), ("exit-letters", &letters, exit),
        ("hang-texture", &texture, hang), ("exit-texture", &texture, exit),
    ] {
        let bench = Bench::new(name);
        let pid = bench.0.join("pid");
        bench.program("chrome", &format!("mktemp -d\nsleep 30 &\necho $! > '{}'\n{end}", pid.display()));
        let provider = Provider::echo();
        let mut command = bench.command(&provider, graph, "/bin:/usr/bin".into());
        // Chromium's folder only moves to a short path.
        let temp = PathBuf::from(format!("/tmp/nb{}", std::process::id()));
        std::fs::create_dir(&temp).unwrap();
        let output = command.env("NANOODLE_CHROME", bench.0.join("bin/chrome")).env("TMPDIR", &temp).output().unwrap();
        let left_behind = std::fs::read_dir(&temp).unwrap().count();
        std::fs::remove_dir_all(&temp).unwrap();
        assert_eq!(output.status.code(), Some(1), "{}", report(&output));
        let helper = std::fs::read_to_string(&pid).unwrap_or_else(|_| panic!("the browser did not start: {}", report(&output)));
        let start = Instant::now();
        while is_running(helper.trim()) {
            assert!(start.elapsed() < Duration::from_secs(5), "{name}: the helper is still running");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(left_behind, 0, "{name}");
    }
}

/// The system ends Chromium itself with a command that is killed, and not what
/// a program around it has started. That goes with the pipes.
#[test]
#[cfg(target_os = "linux")]
fn chromium_ends_by_itself_when_the_command_is_killed() {
    let bench = Bench::new("killed");
    let pid = bench.0.join("pid");
    let read = format!("cat <&3 >/dev/null &\necho $! > '{}'\nwait", pid.display());
    bench.program("chrome", &format!("case \"$*\" in *--remote-debugging-pipe*) {read};; esac"));
    let letters = graph(&[node("n", "lettering", json!({ "text": "Hi" }))], &[]);
    let provider = Provider::echo();
    let mut command = bench.command(&provider, &letters, "/bin:/usr/bin".into());
    let mut command = command.env("NANOODLE_CHROME", bench.0.join("bin/chrome")).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let limit = Instant::now() + Duration::from_secs(60);
    let chromium = loop {
        match std::fs::read_to_string(&pid) {
            Ok(pid) if pid.ends_with('\n') => break pid,
            _ => assert!(Instant::now() < limit, "the browser did not start"),
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    command.kill().unwrap();
    command.wait().unwrap();
    while is_running(chromium.trim()) {
        assert!(Instant::now() < limit, "the browser is still running");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The number of the group of each process, and its command line.
#[cfg(target_os = "linux")]
fn processes() -> impl Iterator<Item = (PathBuf, String, String)> {
    std::fs::read_dir("/proc").unwrap().filter_map(|entry| {
        let folder = entry.ok()?.path();
        let line = String::from_utf8_lossy(&std::fs::read(folder.join("cmdline")).ok()?).replace('\0', " ");
        let stat = std::fs::read_to_string(folder.join("stat")).ok()?;
        let group = stat.rsplit_once(')')?.1.split(' ').nth(3)?.to_owned();
        (!line.is_empty()).then_some((folder, group, line))
    })
}

/// The programs that were started with something in this folder. Each has a
/// group, also for what it starts itself.
#[cfg(target_os = "linux")]
fn groups_with(temp: &Path) -> Vec<String> {
    let ours = |folder: &Path, line: &str| {
        let all = std::fs::read(folder.join("environ")).unwrap_or_default();
        format!("{line} {}", String::from_utf8_lossy(&all)).contains(temp.to_str().unwrap())
    };
    processes().filter(|(folder, _, line)| ours(folder, line)).map(|(_, group, _)| group).collect()
}

#[cfg(target_os = "linux")]
fn at_work(groups: &[String]) -> Vec<String> {
    processes().filter(|(_, group, _)| groups.contains(group)).map(|(.., line)| line).collect()
}

/// A Video lettering step with a song and a clip, which decides the length,
/// and an ffmpeg that does `script` when `moment` is part of its arguments.
#[cfg(target_os = "linux")]
fn film(bench: &Bench, seconds: &str, limit: Value, moment: &str, script: &str) -> Option<(Value, OsString)> {
    let (ffmpeg, _) = (on_path("ffmpeg")?, on_path("ffprobe")?);
    chromium()?;
    let made = |name: &str, args: &str| {
        let file = bench.0.join(name);
        assert!(Command::new(&ffmpeg).args(["-v", "error", "-f", "lavfi", "-i"]).args(args.split(' ')).arg(&file).status().unwrap().success());
        Value::from(nanoodle::media_from_file(&file).unwrap())
    };
    let clip = node("clip", "vupload", json!({ "video": made("clip.mp4", &format!("testsrc2=s=64x64:r=10:d={seconds} -c:v mpeg4")) }));
    let song = node("song", "aupload", json!({ "audio": made("song.wav", "sine=440:d=1") }));
    let film = node("film", "vlettering", json!({ "text": "I", "finish": "neon", "aspect": "1:1", "timeoutMs": limit }));
    bench.program("ffmpeg", &format!("case \"$*\" in *'{moment}'*) {script};; esac\nexec '{}' \"$@\"", ffmpeg.display()));
    let path = std::env::join_paths([bench.0.join("bin")].into_iter().chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))).unwrap();
    Some((graph(&[clip, song, film], &["clip.video > film.video", "song.audio > film.audio"]), path))
}

/// The files of Chromium stay in a folder with a short path only.
#[cfg(target_os = "linux")]
fn short_temp(name: &str) -> PathBuf {
    let temp = PathBuf::from(format!("/tmp/nf{}{name}", std::process::id()));
    std::fs::create_dir(&temp).unwrap();
    temp
}

/// Run a film whose ffmpeg gets stuck at `moment`, and `end` it there.
#[cfg(target_os = "linux")]
fn stop_a_film(moment: &str, first: &str, end: &str) {
    let bench = Bench::new(&format!("film-{end}"));
    let hit = bench.0.join("hit");
    // All but the song wait for a browser, and the last two for its pictures. That takes time on few cores without a graphics chip.
    let limit = match moment { "song-out.wav" => 8_000, "rawvideo pipe:1" => 25_000, _ => 40_000 };
    let Some((graph, path)) = film(&bench, "0.2", if end == "step" { json!(limit) } else { Value::Null }, moment, &format!("{first} touch '{}'; sleep 60; exit", hit.display())) else { return };
    let temp = short_temp(end);
    let mut command = bench.command(&Provider::echo(), &graph, path);
    if end == "run" {
        command.args(["--timeout-ms", &limit.to_string()]);
    }
    let mut child = command.env("TMPDIR", &temp).process_group(0).spawn().unwrap();
    while !hit.exists() && child.try_wait().unwrap().is_none() {
        std::thread::sleep(Duration::from_millis(10));
    }
    let groups = groups_with(&temp);
    let (start, mut patience) = (Instant::now(), limit / 1000 + 4);
    if ["INT", "TERM"].contains(&end) {
        let working = at_work(&groups);
        // The song is read before the page is opened.
        for part in [moment, if moment == "rgba" { "--type=renderer" } else { "" }] {
            assert!(working.iter().any(|line| line.contains(part)), "{part}: {working:?}");
        }
        assert!(Command::new("kill").args([&format!("-{end}"), &child.id().to_string()]).status().unwrap().success());
        patience = 5;
    }
    let output = child.wait_with_output().unwrap();
    let (ended, files) = (Instant::now(), std::fs::read_dir(&temp).unwrap().count());
    std::fs::remove_dir_all(&temp).unwrap();
    let report = report(&output);
    assert!(hit.exists(), "{moment} did not come: {report}");
    assert!(start.elapsed() < Duration::from_secs(patience), "{moment}, {end}");
    assert_eq!(files, 0, "{moment}, {end}");
    // The helpers of Chrome end by themselves, a moment after it.
    while !at_work(&groups).is_empty() {
        assert!(ended.elapsed() < Duration::from_secs(5), "{moment}, {end}: {:?}", at_work(&groups));
        std::thread::sleep(Duration::from_millis(10));
    }
    match end {
        "step" => assert_eq!(report["nodes"]["film"]["error"], format!("node timed out after {limit}ms")),
        "run" => assert_eq!(report["runError"], format!("run timed out after {limit}ms")),
        _ => assert_eq!(report["runError"], format!("run cancelled (SIG{end})")),
    }
}

#[test]
#[cfg(target_os = "linux")]
fn a_film_that_is_stopped_leaves_no_program_and_no_file() {
    // While the song is read, the clip comes, pictures go out, and the song is put in.
    for (moment, first, signal, limit) in [
        ("song-out.wav", "", "INT", "step"), ("rawvideo pipe:1", "head -c 20000 /dev/zero;", "TERM", "run"),
        ("rgba", "head -c 5000000 > /dev/null;", "INT", "run"), ("song.f32", "", "TERM", "step"),
    ] {
        std::thread::scope(|scope| {
            scope.spawn(|| stop_a_film(moment, first, signal));
            stop_a_film(moment, first, limit);
        });
    }
}

#[test]
#[cfg(target_os = "linux")]
fn when_the_encoder_ends_in_the_middle_of_a_film_its_words_are_the_error() {
    for (last, error) in [
        ("echo 'No space left on device' >&2; exit 28", "ffmpeg failed (exit 28): No space left on device"),
        ("kill -9 $$", "ffmpeg failed (exit by a signal): no message"),
    ] {
        let bench = Bench::new("dies");
        let dead = bench.0.join("dead");
        let script = format!("head -c 9000000 > /dev/null; touch '{}'; {last}", dead.display());
        let Some((graph, path)) = film(&bench, "60", Value::Null, "rgba", &script) else { return };
        let temp = short_temp("dies");
        let output = bench.command(&Provider::echo(), &graph, path).env("TMPDIR", &temp).output().unwrap();
        let (ended, files) = (Instant::now(), std::fs::read_dir(&temp).unwrap().count());
        std::fs::remove_dir_all(&temp).unwrap();
        let after = dead.metadata().unwrap().modified().unwrap().elapsed().unwrap();
        assert!(after < Duration::from_secs(20), "it does not draw the rest: {after:?}");
        assert_eq!(report(&output)["nodes"]["film"]["error"], error);
        assert_eq!(files, 0);
        // Google Chrome has two crash reporters in groups of their own. They end by themselves, a moment after it.
        while let still @ [_, ..] = groups_with(&temp).as_slice() {
            assert!(ended.elapsed() < Duration::from_secs(5), "{:?}", at_work(still));
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// One picture of this film has 2 MB, and a second of it 60.
#[test]
#[cfg(target_os = "linux")]
fn a_longer_film_takes_no_more_memory() {
    let most = |seconds: &str| {
        let bench = Bench::new("memory");
        let (graph, path) = film(&bench, seconds, Value::Null, "no moment", ":")?;
        let mut child = bench.command(&Provider::echo(), &graph, path).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let mut most = 0;
        while child.try_wait().unwrap().is_none() {
            let status = std::fs::read_to_string(format!("/proc/{}/status", child.id())).unwrap_or_default();
            let line = status.lines().find_map(|line| line.strip_prefix("VmHWM:")).unwrap_or("0 kB");
            most = most.max(line.trim().trim_end_matches(" kB").parse::<u64>().unwrap() / 1024);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(child.wait().unwrap().success() && most > 0);
        Some(most)
    };
    let (Some(short), Some(long)) = (most("0.2"), most("3")) else { return };
    assert!(long < short + 20, "{short} MB, then {long} MB");
}

#[test]
fn equal_recipes_of_a_run_are_drawn_once() {
    let Some(chromium) = chromium() else { return };
    let bench = Bench::new("once");
    let log = bench.0.join("log");
    bench.program("chrome", &format!("echo start >> '{}'\nexec '{}' \"$@\"", log.display(), chromium.display()));
    let upload = |id: &str, b: i32, seed: i32| {
        node(id, "upload", json!({ "texture": { "v": 1, "a": 50, "b": b, "mix": 0, "seed": seed, "size": 256 } }))
    };
    let provider = Provider::echo();
    // A material that is blended with itself is that material.
    let steps = graph(&[upload("a", -1, 1), upload("same", 50, 1), upload("other", -1, 2)], &[]);
    let path = "/bin:/usr/bin".into();
    let output = bench.command(&provider, &steps, path).env("NANOODLE_CHROME", bench.0.join("bin/chrome")).output().unwrap();
    let report = report(&output);
    let picture = |id: &str| report["outputs"][id].as_str().unwrap_or_else(|| panic!("no picture of {id}: {}", report["runError"]));
    assert!(picture("a").starts_with("data:image/jpeg;base64,"));
    assert!(picture("a") == picture("same") && picture("a") != picture("other"));
    assert_eq!(std::fs::read_to_string(log).unwrap().lines().count(), 2);
}

// Follow box sizes in our writer's MP4. A compressed picture can contain
// any four letters, including a box name or the string "Lavc".
fn trim_fields(mut boxes: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut fields = Vec::new();
    while !boxes.is_empty() {
        let size = u32::from_be_bytes(boxes[..4].try_into().unwrap()) as usize;
        let (name, body) = (&boxes[4..8], &boxes[8..size]);
        match name {
            b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" => fields.extend(trim_fields(body)),
            b"stsd" => fields.extend(trim_fields(&body[8..])),
            b"avc1" => fields.push((name, &body[42..74])), // compressor name
            b"mvhd" | b"tkhd" | b"mdhd" => {
                let width = match body[0] { 0 => 4, 1 => 8, _ => panic!("unexpected time field version") };
                fields.push((name, &body[4..4 + 2 * width])); // creation and modification
            }
            _ => {}
        }
        boxes = &boxes[size..];
    }
    fields
}

fn has_sei(mut packet: &[u8]) -> bool {
    while !packet.is_empty() {
        let size = u32::from_be_bytes(packet[..4].try_into().unwrap()) as usize;
        let unit = &packet[4..4 + size];
        if unit[0] & 31 == 6 { return true; }
        packet = &packet[4 + size..];
    }
    false
}

// FFmpeg can also put its name at the start of an AAC fill element.
fn aac_name(packet: &[u8]) -> bool {
    let count = (packet[0] >> 1) & 15;
    // The fill starts at bit 7. Five bytes end one bit short of a name at byte 2.
    if packet[0] >> 5 != 6 || count < 6 { return false; }
    let start = if count == 15 { 3 } else { 2 }; // an extended count takes one more byte
    packet.get(start..start + 4).is_some_and(|s| s.eq_ignore_ascii_case(b"Lavc"))
}

// Ask ffprobe for every packet, even ones outside the played interval.
// In this pair of clips the video comes first and the NAL lengths take four bytes.
fn encoder_marks(path: &Path, file: &[u8]) -> Vec<&'static str> {
    std::fs::write(path, file).unwrap();
    let output = Command::new("ffprobe").args(["-v", "error", "-ignore_editlist", "1", "-of", "json", "-show_entries",
        "stream=codec_name,nal_length_size:format_tags=encoder:stream_tags=encoder:packet=stream_index,pos,size"])
        .arg(path).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let probe: Value = serde_json::from_slice(&output.stdout).unwrap();
    let streams = probe["streams"].as_array().unwrap();
    assert_eq!(streams[0]["codec_name"], "h264");
    assert_eq!(streams[0]["nal_length_size"], "4");
    assert_eq!(streams[1]["codec_name"], "aac");
    let mut marks = Vec::new();
    if streams.iter().chain([&probe["format"]]).any(|part| !part["tags"]["encoder"].is_null()) {
        marks.push("encoder tag");
    }
    let packets = |stream: usize| probe["packets"].as_array().unwrap().iter().filter(move |p| p["stream_index"] == stream).map(|p| {
        let number = |key: &str| p[key].as_str().unwrap().parse::<usize>().unwrap();
        &file[number("pos")..][..number("size")]
    });
    assert!(packets(0).next().is_some() && packets(1).next().is_some());
    if packets(0).any(has_sei) { marks.push("H.264 SEI"); }
    if packets(1).any(aac_name) { marks.push("AAC encoder"); }
    marks
}

#[test]
fn trim_checks_tell_encoder_metadata_from_picture_bytes() {
    // The dates are 1 and 2. The second box only contains the letters "tkhd".
    let dated = b"\0\0\0\x14mvhd\0\0\0\0\0\0\0\x01\0\0\0\x02\0\0\0\x0cmdattkhd";
    assert_eq!(trim_fields(dated), [(b"mvhd".as_slice(), &[0, 0, 0, 1, 0, 0, 0, 2][..])]);
    assert!(!has_sei(b"\0\0\0\x09\x65lAVcmvhd"));
    assert!(has_sei(b"\0\0\0\x01\x09\0\0\0\x02\x06\x80"));
    assert!(!aac_name(b"\x01\0Lavc"));
    assert!(!aac_name(b"\xca\0Lavc"));
    assert!(aac_name(b"\xcc\0lAVc\0"));
    assert!(aac_name(b"\xde\0\0Lavc"));
    let file = include_bytes!("fixtures/media/picture.mp4");
    assert!(trim_fields(file).iter().any(|(name, bytes)| *name == b"avc1" && bytes[1..].starts_with(b"Lavc")));
    if on_path("ffprobe").is_some() {
        let bench = Bench::new("encoder-names");
        assert_eq!(encoder_marks(&bench.0.join("named.mp4"), file), ["encoder tag", "H.264 SEI", "AAC encoder"]);
    }
}

/// A paid step after this one finds a job it already paid for by exactly what
/// it sent.
#[test]
fn separate_runs_trim_a_video_to_the_same_file_without_a_date_or_a_program_in_it() {
    let (Some(ffmpeg), Some(_)) = (on_path("ffmpeg"), on_path("ffprobe")) else { return };
    let bench = Bench::new("same-bytes");
    // PCM sound in a MOV, so that both the pictures and the sound are encoded.
    let clip = bench.0.join("clip.mov");
    let made = Command::new(ffmpeg).args("-v error -f lavfi -i testsrc2=s=640x360:r=30:d=2,noise=alls=12:allf=t -f lavfi -i sine=440:d=2 \
        -c:v mpeg4 -q:v 4 -c:a pcm_s16le".split_whitespace()).arg(&clip).status().unwrap();
    assert!(made.success());
    let clip = Value::from(nanoodle::media_from_file(&clip).unwrap());
    for size in ["send", "320"] {
        let steps = graph(&[
            node("v", "vupload", json!({ "video": clip })), node("trim", "trimvideo", json!({ "start": 0.5, "size": size })),
        ], &["v.video > trim.video"]);
        let run = || {
            let output = bench.command(&Provider::echo(), &steps, std::env::var_os("PATH").unwrap()).output().unwrap();
            let report = report(&output);
            let url = report["outputs"]["trim"].as_str().unwrap_or_else(|| panic!("{}", report["runError"]));
            STANDARD.decode(url.strip_prefix("data:video/mp4;base64,").unwrap()).unwrap()
        };
        let file = run();
        assert!(run() == file && run() == file, "size {size}");
        let fields = trim_fields(&file);
        assert_eq!(fields.iter().map(|(name, _)| *name).collect::<Vec<_>>(), [b"mvhd", b"tkhd", b"mdhd", b"avc1", b"tkhd", b"mdhd"]);
        for (name, bytes) in fields {
            assert!(bytes.iter().all(|&b| b == 0), "nonzero {} field", String::from_utf8_lossy(name));
        }
        let marks = encoder_marks(&bench.0.join("trim.mp4"), &file);
        assert!(marks.is_empty(), "unexpected encoder metadata: {marks:?}");
    }
}
