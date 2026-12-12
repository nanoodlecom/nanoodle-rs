//! Join videos using the first shot's display size. A stream-copy concat can
//! produce a playable picture and broken audio when sample rates differ.
use super::{
    bytes_to_data_url, concat_mp4, data_url_from_file, err, is_mp4, js_parse_float, mp4_params_match, run_proc,
    url_bytes, write_input_bytes, Result, TempDir,
};
use serde_json::Value;
use std::path::Path;

struct Clip {
    width: u32,
    height: u32,
    duration: Option<f64>,
    frame: f64,
    audio: bool,
}

fn probe(path: &Path) -> Result<Clip> {
    let text = run_proc(
        "ffprobe",
        &[
            "-v".into(),
            "error".into(),
            "-show_entries".into(),
            concat!(
                "stream=codec_type,width,height,duration,avg_frame_rate:",
                "stream_disposition=attached_pic:stream_side_data=rotation:format=duration"
            )
            .into(),
            "-of".into(),
            "json".into(),
            path.to_string_lossy().into_owned(),
        ],
    )?;
    let probe: Value = serde_json::from_str(&text).map_err(|_| err("couldn't read clip metadata"))?;
    let streams = probe["streams"].as_array().ok_or_else(|| err("clip has no tracks"))?;
    let v = streams
        .iter()
        .find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1)
        .ok_or_else(|| err("clip has no video track"))?;
    let dimension = |key: &str| {
        v[key]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0 && *n < u32::MAX)
            .ok_or_else(|| err("clip has no readable video size"))
    };
    let (mut width, mut height) = (dimension("width")?, dimension("height")?);
    if v["side_data_list"].as_array().is_some_and(|items| {
        items
            .iter()
            .any(|s| s["rotation"].as_i64().is_some_and(|r| r.rem_euclid(180) == 90))
    }) {
        std::mem::swap(&mut width, &mut height);
    }
    let duration = [v, &probe["format"]]
        .iter()
        .find_map(|o| js_parse_float(o.get("duration")).filter(|n| n.is_finite() && *n > 0.0));
    let frame = v["avg_frame_rate"]
        .as_str()
        .and_then(|s| s.split_once('/'))
        .and_then(|(n, d)| Some(d.parse::<f64>().ok()? / n.parse::<f64>().ok()?))
        .filter(|t| t.is_finite() && *t > 0.0)
        .unwrap_or(1.0 / 30.0);
    Ok(Clip {
        width,
        height,
        duration,
        frame,
        audio: streams.iter().any(|s| s["codec_type"] == "audio"),
    })
}

pub(super) fn concat_videos(urls: &[String], dedup: bool) -> Result<String> {
    if urls.len() < 2 {
        return Err(err("wire at least two clips to combine"));
    }
    let buffers = urls.iter().map(|url| url_bytes(url)).collect::<Result<Vec<_>>>()?;
    // The remuxer cannot change a clip's display matrix or trim its first
    // keyframe. Only copy matching MP4 tracks when keeping every frame.
    if !dedup && buffers.iter().all(|b| is_mp4(b)) && mp4_params_match(&buffers) {
        if let Ok(bytes) = concat_mp4(&buffers) {
            return Ok(bytes_to_data_url(&bytes, Some("video/mp4")));
        }
    }

    let dir = TempDir::new()?;
    let mut args = vec!["-y".into(), "-filter_complex_threads".into(), "1".into()];
    let mut clips = Vec::new();
    for (i, bytes) in buffers.into_iter().enumerate() {
        let path = write_input_bytes(&dir, &format!("c{i}"), &urls[i], &bytes)?;
        clips.push(probe(&path)?);
        args.extend([
            "-threads".into(),
            "2".into(),
            "-i".into(),
            path.to_string_lossy().into_owned(),
        ]);
    }

    let first = &clips[0];
    let (w, h) = (first.width.next_multiple_of(2), first.height.next_multiple_of(2));
    let audio = clips.iter().any(|c| c.audio);
    let mut filters = Vec::new();
    let mut parts = String::new();
    for (i, clip) in clips.iter().enumerate() {
        let skip = dedup && i > 0 && clip.duration.is_some_and(|d| d > clip.frame);
        let trim = if skip { "trim=start_frame=1," } else { "" };
        filters.push(format!(
            "[{i}:V:0]{trim}setpts=PTS-STARTPTS,scale={w}:{h}:force_original_aspect_ratio=decrease:\
             force_divisible_by=2,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,format=yuv420p[v{i}]"
        ));
        parts.push_str(&format!("[v{i}]"));
        if audio {
            // A silent shot still occupies its full place on the timeline.
            let duration = clip.duration.ok_or_else(|| err("clip has no readable duration"))?;
            let length = duration - if skip { clip.frame } else { 0.0 };
            let source = if clip.audio {
                let trim = if skip {
                    format!("atrim=start={:.6},", clip.frame)
                } else {
                    String::new()
                };
                format!("[{i}:a:0]{trim}asetpts=PTS-STARTPTS,aresample=48000,aformat=channel_layouts=stereo,apad")
            } else {
                "anullsrc=r=48000:cl=stereo".into()
            };
            filters.push(format!("{source},atrim=duration={length:.6}[a{i}]"));
            parts.push_str(&format!("[a{i}]"));
        }
    }
    let outputs = if audio { "1[v][a]" } else { "0[v]" };
    filters.push(format!("{parts}concat=n={}:v=1:a={outputs}", clips.len()));
    args.extend(["-filter_complex".into(), filters.join(";"), "-map".into(), "[v]".into()]);
    // A constant frame rate preserves the final frame's duration. Leave
    // mixed sources on their original timestamps.
    if (1.0 / 240.0..=1.0).contains(&first.frame) && clips.iter().all(|c| c.frame == first.frame) {
        args.extend(["-r".into(), first.frame.recip().to_string()]);
    } else {
        args.extend(["-fps_mode".into(), "vfr".into()]);
    }
    args.extend(["-c:v", "libx264", "-threads", "4", "-preset", "ultrafast", "-crf", "18"].map(String::from));
    if audio {
        args.extend(["-map", "[a]", "-c:a", "aac", "-b:a", "128k"].map(String::from));
    }
    let output = dir.path("out.mp4");
    args.extend([
        "-movflags".into(),
        "+faststart".into(),
        output.to_string_lossy().into_owned(),
    ]);
    run_proc("ffmpeg", &args)?;
    data_url_from_file(&output, Some("video/mp4"))
}
