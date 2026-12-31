//! Local steps from end to end, on clips made on the spot.

use super::*;
use crate::media::{bytes_to_data_url, data_url_bytes};
use crate::{materialize, run as run_graph, Ctx};
use serde_json::json;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub(super) fn has_ffmpeg() -> bool {
    ["ffmpeg", "ffprobe"].iter().all(|name| ffmpeg::missing(name).is_none())
}

fn data_url_from_file(path: &Path, mime: Option<&str>) -> Result<String> {
    ffmpeg::read_output(path).map(|bytes| bytes_to_data_url(&bytes, mime))
}

#[test]
fn a_yes_in_a_list_is_read_as_javascript_writes_the_list() {
    for (saved, on) in [(json!("true"), true), (json!([true]), true), (json!(["true"]), true), (json!([]), false), (json!(["a"]), false)] {
        assert_eq!(is_on(Some(&saved)), on, "{saved}");
    }
    let drops = |dedup: Value| drops_seams(&Node { id: "c".into(), ty: "combine".into(), name: None, fields: object("dedup", dedup), unknown: false });
    assert_eq!([json!(null), json!([]), json!([null]), json!([true]), json!(["a"])].map(drops), [true, true, true, true, false]);
}

/// What is not fit fills the size.
#[test]
fn an_empty_list_is_no_way_to_resize() {
    let dot = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
    for (mode, size) in [(json!("fit"), [1, 1]), (json!(null), [1, 1]), (json!("fill"), [8, 4]), (json!([]), [8, 4])] {
        let graph = json!({
            "nodes": [
                {"id": "dot", "type": "upload", "fields": {"image": dot}},
                {"id": "sized", "type": "resize", "fields": {"width": 8, "height": 4, "mode": mode}},
            ],
            "links": [{"from": {"node": "dot", "port": "image"}, "to": {"node": "sized", "port": "image"}}],
        });
        let result = run_graph(&materialize(&graph).unwrap(), &Ctx::new("", "")).unwrap();
        let (picture, _) = data_url_bytes(result.nodes["sized"].out["image"].as_str().unwrap()).unwrap();
        assert_eq!([picture[19], picture[23]], size, "{mode}");
    }
}

/// The samples of a WAV.
fn mono(bytes: &[u8]) -> Vec<f32> {
    let wav = sound_length::parse_wav(bytes).unwrap();
    (0..wav.len()).map(|index| wav.sample(index) as f32).collect()
}

fn probe_duration(path: &Path) -> Option<f64> {
    ffmpeg::positive(&ffmpeg::ffprobe("-show_entries format=duration", path).unwrap()["format"]["duration"])
}

#[test]
fn video_frames_supply_high_numbered_saved_wires() {
    if !has_ffmpeg() {
        return;
    }

    let dir = TempDir::new().unwrap();
    let clip = dir.path("frames.mp4");
    let encoded = Command::new("ffmpeg")
        .args([
            "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=32x32:rate=25",
            "-t", "2", "-c:v", "mpeg4", "-threads", "1",
        ])
        .arg(&clip)
        .output()
        .unwrap();
    assert!(encoded.status.success(), "{}", String::from_utf8_lossy(&encoded.stderr));
    let video = data_url_from_file(&clip, Some("video/mp4")).unwrap();

    for (requested, wired_count, output, expected) in [
        (13, None, 13, 13),
        (1, None, 48, 48),
        (1, Some("1"), 3, 3),
        (8, Some("2"), 3, 3),
        (1, Some("5"), 3, 5),
    ] {
        let port = format!("frame{output}");
        let mut data = json!({
            "nodes": [
                {"id": "source", "type": "vupload", "fields": {"video": video}},
                {"id": "frames", "type": "vframes",
                    "fields": {"frames": requested, "dir": "start", "gap": 0.04}},
                {"id": "sink", "type": "resize", "fields": {"width": 16, "height": 16}},
            ],
            "links": [
                {"from": {"node": "source", "port": "video"},
                    "to": {"node": "frames", "port": "video"}},
                {"from": {"node": "frames", "port": port},
                    "to": {"node": "sink", "port": "image"}},
            ],
        });
        if let Some(count) = wired_count {
            data["nodes"].as_array_mut().unwrap().push(json!({
                "id": "count", "type": "text", "fields": {"text": count},
            }));
            data["links"].as_array_mut().unwrap().push(json!({
                "from": {"node": "count", "port": "text"},
                "to": {"node": "frames", "port": "frames"},
            }));
        }
        let graph = materialize(&data).unwrap();
        let result = run_graph(&graph, &Ctx::new("", "")).unwrap_or_else(|e| panic!("{}", e.message));
        let frames = &result.nodes["frames"].out;
        assert_eq!(frames.len(), expected);
        assert!(frames[&port].as_str().unwrap().starts_with("data:image/jpeg;base64,"));
        assert!(result.outputs["sink"].as_str().unwrap().starts_with("data:image/jpeg;base64,"));
        assert_eq!(graph.nodes[1].fields["frames"], requested);
    }
}

fn indexed_video(dir: &TempDir, variable_rate: bool) -> String {
    indexed_at_rate(dir, if variable_rate { "100" } else { "24" }, variable_rate, false, false)
}

fn indexed_at_rate(dir: &TempDir, rate: &str, variable_rate: bool, long_audio: bool, mkv: bool) -> String {
    for i in 0..24 {
        let mut ppm = b"P6\n16 16\n255\n".to_vec();
        ppm.extend([i * 10, 0, 0].repeat(16 * 16));
        std::fs::write(dir.path(&format!("indexed-{i:02}.ppm")), ppm).unwrap();
    }
    let output = dir.path(&format!("indexed-{rate}.{}", if mkv { "mkv" } else { "mp4" }));
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-loglevel", "error", "-framerate", rate, "-i"])
        .arg(dir.path("indexed-%02d.ppm"));
    if long_audio {
        cmd.args(["-f", "lavfi", "-i", "sine=frequency=440:duration=2",
            "-map", "0:v", "-map", "1:a", "-c:a", "aac"]);
    }
    if variable_rate {
        cmd.args([
            "-vf", "setpts='if(lt(N,4),N*4,16+(N-4)*13)'", "-fps_mode", "vfr",
            "-output_ts_offset", "2.5",
        ]);
    }
    let encoded = cmd.args(["-c:v", "mpeg4", "-pix_fmt", "yuv420p", "-q:v", "1", "-threads", "1"])
        .arg(&output).output().unwrap();
    assert!(encoded.status.success(), "{}", String::from_utf8_lossy(&encoded.stderr));
    data_url_from_file(&output, Some(if mkv { "video/x-matroska" } else { "video/mp4" })).unwrap()
}

fn indexed_colors(video: &str, fields: Value) -> Result<Vec<u8>> {
    let node = Node {
        id: "frames".into(), ty: "vframes".into(), name: None,
        fields: fields.as_object().unwrap().clone(), unknown: false,
    };
    let inputs = std::collections::HashMap::from([("video".into(), json!(video))]).into();
    let NodeOutcome::Done(out) = run(&node, &inputs, &Step::detached(&Ctx::new("", "")))? else {
        panic!("video frames returned a gated outcome");
    };
    (1..=out.len()).map(|i| {
        let url = out[&format!("frame{i}")].as_str().unwrap();
        let (jpeg, _) = data_url_bytes(url)?;
        let image = sprite_jpeg::decode_jpeg(&jpeg, 1 << 24)?;
        Ok((image.rgba[(8 * 16 + 8) * 4] as f64 / 10.0).round() as u8)
    }).collect()
}

#[test]
fn video_frames_hero_ad_uses_the_last_picture_at_low_and_high_frame_rates() {
    if !has_ffmpeg() {
        return;
    }
    let dir = TempDir::new().unwrap();
    for fps in ["20", "24", "60", "120"] {
        let video = indexed_at_rate(&dir, fps, false, false, false);
        assert_eq!(indexed_colors(&video, json!({})).unwrap(), [23], "{fps} fps");
    }
}

#[test]
fn video_frames_count_from_the_picture_when_sound_lasts_longer() {
    if !has_ffmpeg() {
        return;
    }
    let dir = TempDir::new().unwrap();
    for mkv in [false, true] {
        let video = indexed_at_rate(&dir, "24", false, true, mkv);
        let tail = json!({"frames": 3, "gap": 0.25});
        assert_eq!(indexed_colors(&video, tail).unwrap(), [23, 17, 11]);
        let same = json!({"frames": 3, "gap": 0});
        assert_eq!(indexed_colors(&video, same).unwrap(), [23, 23, 23]);
        let head = json!({"frames": 3, "gap": 0.5, "dir": "start"});
        assert_eq!(indexed_colors(&video, head).unwrap(), [0, 12, 23]);
        let unknown = json!({"frames": 3, "gap": 0.5, "dir": [null]});
        assert_eq!(indexed_colors(&video, unknown).unwrap(), [0, 12, 23]);
    }
}

#[test]
fn video_frames_sample_presented_indices_within_inclusive_ranges() {
    if !has_ffmpeg() {
        return;
    }

    let dir = TempDir::new().unwrap();
    let cfr = indexed_video(&dir, false);
    let vfr = indexed_video(&dir, true);
    let cases = [
        (&cfr, json!({"frames": 4, "dir": "start", "stride": 3}), vec![0, 3, 6, 9]),
        (&cfr, json!({"frames": 8, "dir": "start", "stride": "2", "gap": 100,
            "startSec": "0.5", "endSec": 16.0 / 24.0}), vec![12, 14, 16]),
        (&cfr, json!({"frames": 8, "stride": 2, "startSec": 0.071, "endSec": 0.21}), vec![5, 3]),
        (&vfr, json!({"frames": 8, "dir": "start", "stride": 2, "startSec": 0.071, "endSec": 0.43}), vec![2, 4, 6]),
        (&vfr, json!({"frames": 8, "stride": 2, "startSec": 0.071, "endSec": 0.43}), vec![6, 4, 2]),
        (&vfr, json!({"frames": 8, "dir": "start", "gap": 0.1, "startSec": 0.071, "endSec": 0.43}), vec![2, 5, 6]),
        (&vfr, json!({"frames": 8, "gap": 0.1, "startSec": 0.071, "endSec": 0.43}), vec![6, 5, 4]),
    ];
    for (video, fields, expected) in cases {
        assert_eq!(indexed_colors(video, fields.clone()).unwrap(), expected, "{fields}");
    }
    assert_eq!(
        indexed_colors(&cfr, json!({"startSec": 0.02, "endSec": 0.03})).unwrap_err().message,
        "No video frames in the requested range",
    );
}

#[test]
fn video_frames_validate_range_settings_before_decoding() {
    // Invalid media isolates validation from the runtime FFmpeg dependency.
    for (fields, expected) in [
        (json!({"stride": 1.5}), "stride must be a positive integer"),
        (json!({"stride": 9007199254740992_u64}), "stride must be a positive integer"),
        (json!({"startSec": "-1"}), "startSec must be a non-negative time in seconds"),
        (json!({"endSec": "NaN"}), "endSec must be a non-negative time in seconds"),
        (json!({"startSec": 0.8, "endSec": 0.2}), "endSec must be at or after startSec"),
    ] {
        assert_eq!(indexed_colors("bad-video", fields).unwrap_err().message, expected);
    }
}

#[test]
fn soundtrack_preserves_frames_and_the_mp3_sample_clock() {
    if !has_ffmpeg() {
        return;
    }
    // lavfi: 30 purple frames, an old audio track longer than the
    // picture, and a 0.32 s 440 Hz MP3 with encoder delay.
    let clip = bytes_to_data_url(include_bytes!("../../tests/fixtures/media/picture.mp4"), Some("video/mp4"));
    let beat = bytes_to_data_url(include_bytes!("../../tests/fixtures/media/beat.mp3"), Some("audio/mpeg"));
    let dir = TempDir::new().unwrap();
    for repeat in [false, true] {
        let url = soundtrack::replace(&clip, &beat, repeat, None).unwrap();
        let output = dir.path("soundtrack.mp4");
        std::fs::write(&output, data_url_bytes(&url).unwrap().0).unwrap();
        let probe = ffmpeg::ffprobe("-show_entries stream=duration,nb_frames:packet=stream_index,duration", &output).unwrap();
        assert_eq!(probe["streams"][0]["nb_frames"], "30");
        let duration: f64 = probe["streams"][1]["duration"].as_str().unwrap().parse().unwrap();
        assert!((duration - 1.2).abs() < 0.025, "audio duration {duration}");
        let ticks: Vec<_> = probe["packets"].as_array().unwrap().iter()
            .filter(|p| p["stream_index"] == 1).map(|p| p["duration"].as_u64().unwrap()).collect();
        assert!(ticks.len() > 50);
        assert!(ticks[1..ticks.len() - 1].iter().all(|&t| t == 1024), "gap at MP3 seam");
        let pcm = Command::new("ffmpeg")
            .args(["-v", "error", "-i"]).arg(&output)
            .args(["-map", "0:a:0", "-ac", "1", "-ar", "8000", "-f", "s16le", "pipe:1"])
            .output().unwrap();
        assert!(pcm.status.success());
        let peak = |start: usize| pcm.stdout[start * 2..(start + 800) * 2].chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs()).max().unwrap();
        assert!(peak(800) > 500);
        assert!(if repeat { peak(8000) > 500 } else { peak(8000) < 5 });
    }
}

#[test]
fn looping_soundtrack_ends_with_video_that_has_no_duration_metadata() {
    if !has_ffmpeg() {
        return;
    }

    let dir = TempDir::new().unwrap();
    // Writing Matroska to a pipe leaves the duration unset in its header.
    let video = Command::new("ffmpeg")
        .args([
            "-loglevel", "error", "-f", "lavfi", "-i", "color=c=black:s=32x32:r=10:d=0.8",
            "-c:v", "mpeg4", "-threads", "1", "-f", "matroska", "pipe:1",
        ])
        .output().unwrap();
    assert!(video.status.success(), "{}", String::from_utf8_lossy(&video.stderr));
    let source = dir.path("stream.mkv");
    std::fs::write(&source, &video.stdout).unwrap();
    assert_eq!(probe_duration(&source), None);

    let sample_rate = 16_000;
    let tone: Vec<_> = (0..sample_rate / 4).map(|i| {
        (i as f32 * 330.0 * std::f32::consts::TAU / sample_rate as f32).sin() * 0.4
    }).collect();
    let audio = sound::encode_wav(tone.iter().copied(), sample_rate, 1).unwrap();
    let graph = materialize(&json!({
        "nodes": [
            {"id":"clip","type":"vupload","fields":{"video":bytes_to_data_url(&video.stdout, Some("video/x-matroska"))}},
            {"id":"tone","type":"aupload","fields":{"audio":bytes_to_data_url(&audio, Some("audio/wav"))}},
            {"id":"mux","type":"soundtrack","fields":{"loop":true}},
        ],
        "links": [
            {"from":{"node":"clip","port":"video"},"to":{"node":"mux","port":"video"}},
            {"from":{"node":"tone","port":"audio"},"to":{"node":"mux","port":"audio"}},
        ],
    })).unwrap();
    let result = run_graph(&graph, &Ctx::new("", "")).unwrap_or_else(|error| panic!("{}", error.message));
    let (bytes, _) = data_url_bytes(result.outputs["mux"].as_str().unwrap()).unwrap();
    let output = dir.path("soundtrack.mp4");
    std::fs::write(&output, bytes).unwrap();
    assert_eq!(probe_duration(&output), Some(0.8));
    let probe = ffmpeg::ffprobe("-select_streams a:0 -show_entries stream=duration", &output).unwrap();
    let audio_seconds = ffmpeg::positive(&probe["streams"][0]["duration"]).unwrap();
    assert!((0.6..=0.8).contains(&audio_seconds), "audio duration: {audio_seconds}");
}

fn aac_tone(dir: &TempDir) -> PathBuf {
    let clip = dir.path("tone.m4a");
    let encoded = Command::new("ffmpeg")
        .args(["-loglevel", "error", "-f", "lavfi", "-i", "sine=frequency=330:sample_rate=16000:duration=2", "-c:a", "aac"])
        .arg(&clip).output().unwrap();
    assert!(encoded.status.success(), "{}", String::from_utf8_lossy(&encoded.stderr));
    clip
}

#[test]
fn trims_compressed_audio_from_zero_for_negative_starts() {
    if !has_ffmpeg() {
        return;
    }

    let dir = TempDir::new().unwrap();
    let clip = aac_tone(&dir);
    let mut data = json!({
        "nodes": [
            {"id":"source","type":"aupload","fields":{"audio":data_url_from_file(&clip, Some("audio/mp4")).unwrap()}},
            {"id":"trim","type":"trim","fields":{"start":0,"length":0.25}},
        ],
        "links": [{"from":{"node":"source","port":"audio"},"to":{"node":"trim","port":"audio"}}],
    });
    let ctx = Ctx::new("", "");
    let samples = |data: &Value| {
        let graph = materialize(data).unwrap();
        let result = run_graph(&graph, &ctx).unwrap_or_else(|error| panic!("{}", error.message));
        let (bytes, _) = data_url_bytes(result.outputs["trim"].as_str().unwrap()).unwrap();
        mono(&bytes)
    };
    let expected = samples(&data);
    assert_eq!(expected.len(), 4_000);

    data["nodes"][1]["fields"]["start"] = json!(-0.25);
    let authored = samples(&data);
    assert_eq!(authored.len(), expected.len(), "authored negative start");
    assert_eq!(authored, expected);

    data["nodes"][1]["fields"]["start"] = json!(0.5);
    data["nodes"].as_array_mut().unwrap().push(json!({
        "id":"offset","type":"text","fields":{"text":"-0.25"},
    }));
    data["links"].as_array_mut().unwrap().push(json!({
        "from":{"node":"offset","port":"text"},"to":{"node":"trim","port":"start"},
    }));
    let wired = samples(&data);
    assert_eq!(wired.len(), expected.len(), "wired negative start");
    assert_eq!(wired, expected);
}

#[test]
fn trims_compressed_audio_from_a_one_use_url() {
    if !has_ffmpeg() {
        return;
    }

    let dir = TempDir::new().unwrap();
    let bytes = std::fs::read(aac_tone(&dir)).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/tone.m4a", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        drop(listener);
        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut reader = BufReader::new(&mut stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert!(line.starts_with("GET /tone.m4a "), "{line}");
        loop {
            line.clear();
            if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                break;
            }
        }
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: audio/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len()).unwrap();
        stream.write_all(&bytes).unwrap();
    });

    let data = json!({
        "nodes": [
            {"id":"source","type":"aupload","fields":{"audio":url}},
            {"id":"trim","type":"trim","fields":{"length":0.25}},
        ],
        "links": [{"from":{"node":"source","port":"audio"},"to":{"node":"trim","port":"audio"}}],
    });
    let graph = materialize(&data).unwrap();
    let result = run_graph(&graph, &Ctx::new("", "")).unwrap_or_else(|error| panic!("{}", error.message));
    server.join().unwrap();
    let (bytes, _) = data_url_bytes(result.outputs["trim"].as_str().unwrap()).unwrap();
    assert_eq!(mono(&bytes).len(), 4_000);
}

#[test]
fn trims_a_hosted_recording_larger_than_ten_megabytes() {
    // A six-minute 16 kHz recording is about 11.5 MB. The download
    // used to stop at ureq's 10 MB default.
    let wav = sound::encode_wav(vec![0.25; 16_000 * 360].into_iter(), 16_000, 1).unwrap();
    assert!(wav.len() > 10 * 1024 * 1024);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/long.wav", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        drop(listener);
        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut reader = BufReader::new(&mut stream);
        let mut line = String::new();
        loop {
            line.clear();
            if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                break;
            }
        }
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", wav.len()).unwrap();
        stream.write_all(&wav).unwrap();
    });

    let graph = materialize(&json!({
        "nodes": [
            {"id":"source","type":"aupload","fields":{"audio":url}},
            {"id":"trim","type":"trim","fields":{"start":300,"length":0.25}},
        ],
        "links": [{"from":{"node":"source","port":"audio"},"to":{"node":"trim","port":"audio"}}],
    })).unwrap();
    let result = run_graph(&graph, &Ctx::new("", "")).unwrap_or_else(|error| panic!("{}", error.message));
    server.join().unwrap();
    let (bytes, _) = data_url_bytes(result.outputs["trim"].as_str().unwrap()).unwrap();
    assert_eq!(mono(&bytes).len(), 4_000);
}

#[test]
fn extracts_audio_from_the_authored_or_wired_start() {
    if !has_ffmpeg() {
        return;
    }

    let dir = TempDir::new().unwrap();
    let wav = dir.path("tones.wav");
    let video = dir.path("tones.mp4");
    let sample_rate = 16_000;
    let samples: Vec<_> = (0..sample_rate * 2).map(|i| {
        let frequency = if i < sample_rate { 300.0 } else { 900.0 };
        (i as f32 / sample_rate as f32 * frequency * std::f32::consts::TAU).sin() * 0.4
    }).collect();
    std::fs::write(&wav, sound::encode_wav(samples.into_iter(), sample_rate, 1).unwrap()).unwrap();
    let encoded = Command::new("ffmpeg")
        .args(["-loglevel", "error", "-f", "lavfi", "-i", "color=c=black:s=16x16:r=10:d=2", "-i"])
        .arg(&wav)
        .args(["-c:v", "mpeg4", "-c:a", "aac", "-threads", "1"])
        .arg(&video).output().unwrap();
    assert!(encoded.status.success(), "{}", String::from_utf8_lossy(&encoded.stderr));

    let mut data = json!({
        "nodes": [
            {"id":"source","type":"vupload","fields":{"video":data_url_from_file(&video, Some("video/mp4")).unwrap()}},
            {"id":"audio","type":"extractaudio","fields":{"length":0.25}},
        ],
        "links": [{"from":{"node":"source","port":"video"},"to":{"node":"audio","port":"video"}}],
    });
    let ctx = Ctx::new("", "");
    for (start, wired, high_tone) in [(-0.25, false, false), (1.25, false, true), (0.0, true, true)] {
        let mut input = data.clone();
        input["nodes"][1]["fields"]["start"] = json!(start);
        if wired {
            input["nodes"].as_array_mut().unwrap().push(json!({
                "id":"offset","type":"text","fields":{"text":"1.25"},
            }));
            input["links"].as_array_mut().unwrap().push(json!({
                "from":{"node":"offset","port":"text"},"to":{"node":"audio","port":"start"},
            }));
        }
        let graph = materialize(&input).unwrap();
        let result = run_graph(&graph, &ctx).unwrap_or_else(|error| panic!("{}", error.message));
        let (bytes, _) = data_url_bytes(result.outputs["audio"].as_str().unwrap()).unwrap();
        assert_eq!(sound_length::parse_wav(&bytes).unwrap().sample_rate, sample_rate);
        let audio = mono(&bytes);
        assert_eq!(audio.len(), sample_rate as usize / 4);
        let rises = audio.windows(2).filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0).count();
        let expected = if high_tone { 200..245 } else { 60..90 };
        assert!(expected.contains(&rises), "start={start}, wired={wired}: {rises} upcrossings");
    }

    data["nodes"][1]["fields"]["start"] = json!(3);
    let failure = run_graph(&materialize(&data).unwrap(), &ctx).unwrap_err();
    assert!(failure.message.contains("past the end"), "{}", failure.message);
}

/// Make a file with the ffmpeg on PATH.
fn make(dir: &TempDir, name: &str, options: &str) -> PathBuf {
    let file = dir.path(name);
    let made = Command::new("ffmpeg").args(["-v", "error", "-y"]).args(options.split_whitespace()).arg(&file).output().unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    file
}

fn step(ty: &str, fields: Value, inputs: &[(&str, &str)]) -> Result<String> {
    let node = Node { id: "s".into(), ty: ty.into(), name: None, fields: fields.as_object().unwrap().clone(), unknown: false };
    let inputs: std::collections::HashMap<String, Value> = inputs.iter().map(|(port, url)| (port.to_string(), json!(url))).collect();
    let NodeOutcome::Done(out) = run(&node, &inputs.into(), &Step::detached(&Ctx::new("", "")))? else { panic!("a local step has no gate") };
    Ok(out.values().next().unwrap().as_str().unwrap().to_owned())
}

fn pixel(image: &PngImage, x: u32, y: u32) -> [u8; 4] {
    image.rgba[((y * image.width + x) * 4) as usize..][..4].try_into().unwrap()
}

/// A picture with a different colour in each half.
fn halves(width: u32, height: u32, left: [u8; 4], right: [u8; 4]) -> String {
    let rgba = (0..width * height).flat_map(|at| if at % width < width / 2 { left } else { right }).collect();
    bytes_to_data_url(&png::encode_png_rgba(&PngImage { width, height, rgba }), Some("image/png"))
}

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

#[test]
fn overlay_positions_and_stack_order_follow_the_original_picture_port() {
    let green = [0, 255, 0, 255];
    let (base, back, front) = (halves(8, 8, RED, RED), halves(8, 8, green, green), halves(8, 8, BLUE, BLUE));
    let fields = json!({"layout":"layer", "x":0, "y":0, "scale2":25, "z7":1, "z2":2});
    let url = step("composite", fields, &[("image", &base), ("image7", &back), ("image2", &front)]).unwrap();
    let image = decode_png(&data_url_bytes(&url).unwrap().0).unwrap();
    assert_eq!([1, 2, 4].map(|i| pixel(&image, i, i)), [BLUE, green, RED]);
}

#[test]
fn pictures_are_stacked_on_one_sheet() {
    let (first, second) = (halves(8, 4, RED, BLUE), halves(4, 4, BLUE, RED));
    let sheet = |fields| {
        let url = step("composite", fields, &[("image", first.as_str()), ("image2", second.as_str())])?;
        decode_png(&data_url_bytes(&url)?.0)
    };
    let stack = sheet(json!({"gap": "2", "background": "#102030"})).unwrap();
    assert_eq!((stack.width, stack.height), (8, 14));
    assert_eq!([(0, 0), (7, 3), (3, 4), (0, 13), (7, 13)].map(|(x, y)| pixel(&stack, x, y)), [RED, BLUE, [16, 32, 48, 255], BLUE, RED]);
    let row = sheet(json!({"layout": "row", "gap": 1})).unwrap();
    assert_eq!((row.width, row.height, pixel(&row, 8, 0)), (13, 4, [0; 4]));
    let error = sheet(json!({"gap": 9000})).err().unwrap();
    assert_eq!((error.code, error.message.as_str()), (Some(ErrorCode::MediaFailed), "composite: result would exceed the max image dimension"));
}

#[test]
fn a_depth_map_turns_a_picture_into_a_loop() {
    if !has_ffmpeg() {
        return;
    }
    // The near half on the left moves with the camera.
    let picture = halves(32, 15, [250, 250, 250, 255], [0, 0, 0, 255]);
    let depth = halves(4, 4, [255; 4], [255; 4]);
    let url = step("depthshift", json!({"frames": 2, "fps": 5, "shiftX": 8}), &[("image", &picture), ("depth", &depth)]).unwrap();
    let dir = TempDir::new().unwrap();
    let video = dir.write("loop", &data_url_bytes(&url).unwrap().0, "").unwrap();
    let found = ffmpeg::ffprobe("-count_frames -show_entries stream=width,height,nb_read_frames,duration,pix_fmt", &video).unwrap();
    assert_eq!(found["streams"][0], json!({"width": 32, "height": 16, "pix_fmt": "yuv420p", "duration": "0.400000", "nb_read_frames": "2"}));
    for (time, edge) in [("0", 24), ("0.2", 8)] {
        let frame = make(&dir, "frame.png", &format!("-ss {time} -i {} -frames:v 1", video.display()));
        let frame = decode_png(&std::fs::read(frame).unwrap()).unwrap();
        assert!(pixel(&frame, edge - 3, 7)[0] > 200 && pixel(&frame, edge + 3, 7)[0] < 50, "at {time}");
    }
}

#[test]
fn stills_show_a_clip_from_start_to_end() {
    if !has_ffmpeg() {
        return;
    }
    let dir = TempDir::new().unwrap();
    // A step brighter every quarter of a second, with a sound that is longer.
    let clip = make(&dir, "clip.mp4", "-f lavfi -i color=c=black:s=960x480:r=8:d=4,geq=lum='16+N*6':cb=128:cr=128 -f lavfi -i sine=d=5 -c:v mpeg4 -q:v 2 -c:a aac");
    let found = video_stills(&data_url_from_file(&clip, Some("video/mp4")).unwrap()).unwrap();
    assert_eq!([&found["width"], &found["height"], &found["seconds"], &found["sound"]], [&json!(960), &json!(480), &json!(4), &json!(true)]);
    let lights: Vec<_> = found["stills"].as_array().unwrap().iter().map(|still| {
        let (size, pixels) = picture::open_picture(still.as_str().unwrap()).unwrap();
        assert_eq!(size, (480, 240));
        pixel(&pixels, 240, 120)[0]
    }).collect();
    assert_eq!(lights.len(), 16);
    assert!(lights.is_sorted_by(|a, b| a < b) && lights[0] < 20 && lights[15] > 170, "{lights:?}");

    let sound = make(&dir, "sound.wav", "-f lavfi -i sine=d=1");
    let error = video_stills(&data_url_from_file(&sound, Some("video/mp4")).unwrap()).unwrap_err();
    assert_eq!((error.code, error.message.as_str()), (Some(ErrorCode::MediaFailed), "the file has no picture track"));
}

#[test]
fn a_hosted_photo_is_fetched_once_and_turned_upright() {
    if !has_ffmpeg() {
        return;
    }
    let dir = TempDir::new().unwrap();
    let mut photo = std::fs::read(make(&dir, "photo.jpg", "-f lavfi -i color=c=red:s=64x32,drawbox=w=32:h=32:c=blue:t=fill -frames:v 1 -q:v 1")).unwrap();
    // Orientation 6: the camera was held upright, so left becomes top.
    let exif = [&b"\xff\xe1\x00\x22Exif\0\0MM\x00\x2a\x00\x00\x00\x08\x00\x01\x01\x12\x00\x03\x00\x00\x00\x01"[..], &[0, 6, 0, 0, 0, 0, 0, 0]].concat();
    photo.splice(2..2, exif);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/photo.png", listener.local_addr().unwrap()); // the name lies about the type
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        drop(listener);
        let mut request = BufReader::new(stream.try_clone().unwrap()).lines();
        while request.next().unwrap().unwrap() != "" {}
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", photo.len()).unwrap();
        stream.write_all(&photo).unwrap();
    });
    let url = step("resize", json!({"width": 16}), &[("image", &url)]).unwrap();
    server.join().unwrap();
    assert!(url.starts_with("data:image/jpeg;"));
    let image = sprite_codecs::decode_image(&data_url_bytes(&url).unwrap().0).unwrap();
    assert_eq!((image.width, image.height), (16, 32));
    assert!(pixel(&image, 8, 4)[2] > 200 && pixel(&image, 8, 28)[0] > 200, "blue above red");
}

#[test]
fn an_odd_sized_picture_that_mp4_cannot_hold_gets_a_soundtrack() {
    if !has_ffmpeg() {
        return;
    }
    let dir = TempDir::new().unwrap();
    // MP4 cannot hold this codec, so the picture has to be encoded.
    let clip = data_url_from_file(&make(&dir, "odd.avi", "-f lavfi -i color=c=red:s=64x32:r=10:d=0.5 -vf scale=33:17 -c:v huffyuv -pix_fmt rgb24"), Some("video/x-msvideo")).unwrap();
    let tone = data_url_from_file(&make(&dir, "tone.wav", "-f lavfi -i sine=d=0.3"), Some("audio/wav")).unwrap();
    let url = step("soundtrack", json!({}), &[("video", &clip), ("audio", &tone)]).unwrap();
    let video = dir.write("out", &data_url_bytes(&url).unwrap().0, "").unwrap();
    let found = ffmpeg::ffprobe("-select_streams v -count_frames -show_entries stream=codec_name,width,height,pix_fmt,nb_read_frames", &video).unwrap();
    assert_eq!(found["streams"][0], json!({"codec_name": "h264", "width": 34, "height": 18, "pix_fmt": "yuv420p", "nb_read_frames": "5"}));

    let error = step("soundtrack", json!({}), &[("video", &clip), ("audio", &clip)]).unwrap_err();
    assert_eq!((error.code, error.message.as_str()), (Some(ErrorCode::MediaFailed), "the audio input has no sound in it"));
    let error = step("extractaudio", json!({}), &[("video", &clip)]).unwrap_err();
    assert_eq!(error.message, "this clip has no sound in it — pick one that has, or turn on audio in the step that makes the video");
}

#[test]
fn wav_formats_give_the_same_sound() {
    if !has_ffmpeg() {
        return;
    }
    let dir = TempDir::new().unwrap();
    let tone = |codec: &str| std::fs::read(make(&dir, "tone.wav", &format!("-f lavfi -i sine=frequency=100:sample_rate=16000:duration=0.2 -c:a {codec}"))).unwrap();
    let cut = |bytes: &[u8]| {
        let url = step("trim", json!({"length": "0.1", "start": " 0.05 "}), &[("audio", &bytes_to_data_url(bytes, Some("audio/wav")))]).unwrap();
        mono(&data_url_bytes(&url).unwrap().0)
    };
    let want = cut(&tone("pcm_s16le"));
    assert_eq!(want.len(), 1600);
    assert!(want.iter().any(|sample| *sample > 0.1));
    // ffmpeg writes 32-bit whole numbers in the extensible layout, which goes
    // back to it.
    for (codec, native) in [
        ("pcm_u8", true), ("pcm_s32le", false), ("pcm_f32le", true), ("pcm_f64le", true), ("pcm_s24le", false), ("pcm_alaw", false), ("adpcm_ms", false),
    ] {
        let bytes = tone(codec);
        assert_eq!(sound_length::parse_wav(&bytes).is_some(), native, "{codec}");
        let got = cut(&bytes);
        assert_eq!(got.len(), want.len(), "{codec}");
        let worst = got.iter().zip(&want).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(worst < 0.02, "{codec} is off by {worst}");
    }
}

#[test]
fn a_mixed_sound_that_spans_several_blocks_has_no_seam() {
    if !has_ffmpeg() {
        return;
    }
    // 65,536 samples are added at a time. The second sound starts one sample
    // before the end of a block.
    let steady = |level: i16, seconds: usize| {
        let mut wav = sound::wav_head(seconds * 44100, 1, 44100);
        wav.extend(level.to_le_bytes().repeat(seconds * 44100));
        bytes_to_data_url(&wav, Some(sound::WAV))
    };
    let fields = json!({ "volume2": 50, "start2": 65535.0 / 44100.0 });
    let mixed = step("mixaudio", fields, &[("audio", &steady(100, 3)), ("audio2", &steady(1000, 2))]).unwrap();
    let mixed: Vec<_> = data_url_bytes(&mixed).unwrap().0[44..].chunks_exact(2).map(|sample| i16::from_le_bytes([sample[0], sample[1]])).collect();
    assert_eq!(mixed.len(), 65535 + 2 * 44100);
    assert_eq!([65534, 65535, 65536, 131071, 131072].map(|at| mixed[at]), [100, 600, 600, 600, 600]);
    assert_eq!([3 * 44100 - 1, 3 * 44100, mixed.len() - 1].map(|at| mixed[at]), [600, 500, 500]);
}

#[test]
fn a_part_that_cannot_be_cut_says_why() {
    if !has_ffmpeg() || ffmpeg::missing_encoder().unwrap().is_some() {
        return;
    }
    let dir = TempDir::new().unwrap();
    let why = |clip: &[u8], fields: Value| {
        let error = step("trimvideo", fields, &[("video", &bytes_to_data_url(clip, Some("video/mp4")))]).unwrap_err();
        assert_eq!(error.code, Some(ErrorCode::MediaFailed));
        error.message
    };
    // Sound of a kind that nobody knows.
    let clip = make(&dir, "alac.mp4", "-f lavfi -i color=red:s=32x32:r=5:d=1 -f lavfi -i sine=440:d=1 -c:v mpeg4 -c:a alac");
    let mut clip = ffmpeg::read_output(&clip).unwrap();
    for at in 0..clip.len() - 4 {
        if &clip[at..at + 4] == b"alac" {
            clip[at..at + 4].copy_from_slice(b"zzzz");
        }
    }
    assert_eq!(why(&clip, json!({ "start": 0.4 })), "Couldn’t read this video’s sound. Save it as an MP4 file and try again.");
    let late = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("conformance/cases/media/fixtures/pictures-late.mp4")).unwrap();
    for part in [json!({ "length": 0.3 }), json!({ "start": 1, "length": 0.0005 })] {
        assert_eq!(why(&late, part), "There is no picture in this part of the video. Choose another start or a longer part.");
    }
}
