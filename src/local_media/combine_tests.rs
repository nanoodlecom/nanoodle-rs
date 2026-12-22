use super::*;

// Vary frame shape, audio clock and presence of a soundtrack independently.
// No network or sample download is needed.
fn clip(source: &str, rate: Option<u32>) -> Vec<u8> {
    let dir = TempDir::new().unwrap();
    let file = dir.path("input.mp4");
    let mut command = Command::new("ffmpeg");
    command.args(["-v", "error", "-f", "lavfi", "-i"]).arg(source);
    if let Some(rate) = rate {
        command
            .args(["-f", "lavfi", "-i"])
            .arg(format!("sine=duration=1:sample_rate={rate}"));
        command.args(["-c:a", "aac"]);
    }
    let result = command
        .args(["-c:v", "libx264", "-threads", "1", "-preset", "ultrafast"])
        .arg(&file)
        .output()
        .unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    std::fs::read(file).unwrap()
}

fn join(clips: &[&[u8]], dedup: bool, width: u32, height: u32, count: usize) -> Vec<u8> {
    let urls: Vec<_> = clips.iter().map(|b| bytes_to_data_url(b, Some("video/mp4"))).collect();
    let url = concat_videos(&urls, dedup).unwrap();
    let bytes = data_url_bytes(&url).unwrap().0;
    let tracks = parse_mp4(&bytes).unwrap();
    let v = tracks.iter().find(|t| t.kind == "video").unwrap();
    assert_eq!((v.width, v.height, v.samples.len()), (width, height, count));
    bytes
}

#[test]
fn audio_survives_mixed_sizes_sample_rates_and_a_silent_middle_shot() {
    if !has_ffmpeg() {
        return;
    }
    let a = clip("color=c=red:s=160x120:r=25:d=1", Some(48000));
    let b = clip("color=c=green:s=128x96:r=25:d=1", None);
    let c = clip("color=c=blue:s=192x96:r=25:d=1", Some(32000));
    let dir = TempDir::new().unwrap();
    let file = dir.path("combined.mp4");
    for (dedup, count) in [(false, 75), (true, 73)] {
        let joined = join(&[&a, &b, &c], dedup, 160, 120, count);
        std::fs::write(&file, joined).unwrap();
        // The broken concat demuxer can return success and still produce
        // invalid audio. Check decoded samples inside each shot.
        let pcm = Command::new("ffmpeg")
            .args(["-v", "error", "-xerror", "-i"])
            .arg(&file)
            .args(["-map", "0:a:0", "-ac", "1", "-ar", "8000", "-f", "s16le", "pipe:1"])
            .output()
            .unwrap();
        assert!(pcm.status.success(), "{}", String::from_utf8_lossy(&pcm.stderr));
        assert!((pcm.stdout.len() as f64 / 16000.0 - count as f64 / 25.0).abs() < 0.04);
        for i in 0..3 {
            let start = 16000 * i + 6400;
            let peak = pcm.stdout[start..start + 6400]
                .chunks_exact(2)
                .map(|p| i16::from_le_bytes([p[0], p[1]]).unsigned_abs())
                .max()
                .unwrap();
            assert!(if i == 1 { peak < 10 } else { peak > 500 }, "clip {i}, peak {peak}");
        }
    }
}

#[test]
fn matching_clips_respect_seam_trimming_and_phone_rotation() {
    if !has_ffmpeg() {
        return;
    }
    let mut a = clip("color=c=red:s=160x120:r=25:d=1", None);
    assert!(mp4_params_match(&[a.clone(), a.clone()]));
    join(&[&a, &a], false, 160, 120, 50);
    join(&[&a, &a], true, 160, 120, 49);

    let start = a.windows(4).position(|b| b == b"tkhd").unwrap() - 4;
    let matrix = start + be_u32(&a, start).unwrap() as usize - 44;
    let turn: [i32; 9] = [0, -65536, 0, 65536, 0, 0, 0, 0, 1073741824];
    for (i, value) in turn.into_iter().enumerate() {
        a[matrix + 4 * i..matrix + 4 * i + 4].copy_from_slice(&value.to_be_bytes());
    }
    assert!(!mp4_params_match(&[a.clone(), a.clone()]));
    join(&[&a, &a], false, 120, 160, 50);
}

fn exercise(file: &str, videos: &[(&str, &str, &[u8])]) -> crate::RunResult {
    let mut graph = crate::materialize(&serde_json::from_str(file).unwrap()).unwrap();
    assert!(graph.warnings.is_empty());
    assert!(graph
        .nodes
        .iter()
        .all(|n| matches!(n.ty.as_str(), "comment" | "vupload" | "combine" | "vframes")));
    assert_eq!(graph.nodes.iter().filter(|n| n.ty == "vupload").count(), videos.len());
    for &(id, sample, data) in videos {
        let node = graph
            .nodes
            .iter_mut()
            .find(|n| n.id == id && n.ty == "vupload")
            .unwrap();
        assert_eq!(
            node.fields["video"],
            format!("https://nanoodle.com/examples/practice/{sample}")
        );
        node.fields
            .insert("video".into(), json!(bytes_to_data_url(data, Some("video/mp4"))));
    }
    let result = crate::run(&graph, &crate::Ctx::new("", "")).unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(result.cost_usd, 0.0);
    assert!(result.errors.is_empty());
    result
}

#[test]
fn join_two_shots_keeps_repeated_takes_on_separate_ports() {
    if !has_ffmpeg() {
        return;
    }
    let saved = include_str!("../../examples/join-two-shots.json");
    let take = clip("testsrc2=s=160x120:r=25:d=1", None);
    for (trim, count) in [(json!(false), 50), (json!("0"), 50), (json!(true), 49)] {
        let mut graph: Value = serde_json::from_str(saved).unwrap();
        let combine = graph["nodes"].as_array_mut().unwrap().iter_mut()
            .find(|n| n["id"] == "combine").unwrap();
        combine["fields"]["dedup"] = trim;
        let shots = exercise(
            &graph.to_string(),
            &[("take", "cam-a-take-grok.mp4", &take), ("cam-c", "cam-c-h3lite.mp4", &take)],
        );
        let (video, _) = data_url_bytes(shots.outputs["combine"].as_str().unwrap()).unwrap();
        let tracks = parse_mp4(&video).unwrap();
        let v = tracks.iter().find(|t| t.kind == "video").unwrap();
        assert_eq!(v.samples.len(), count);
    }
}

#[test]
fn readme_edits_keep_both_shots_and_all_four_stills() {
    if !has_ffmpeg() {
        return;
    }
    let shots = exercise(
        include_str!("../../examples/join-two-shots.json"),
        &[
            (
                "take",
                "cam-a-take-grok.mp4",
                &clip("color=c=red:s=160x120:r=25:d=1", Some(48000)),
            ),
            (
                "cam-c",
                "cam-c-h3lite.mp4",
                &clip("color=c=blue:s=192x96:r=25:d=1", Some(32000)),
            ),
        ],
    );
    let (video, _) = data_url_bytes(shots.outputs["combine"].as_str().unwrap()).unwrap();
    let tracks = parse_mp4(&video).unwrap();
    let v = tracks.iter().find(|t| t.kind == "video").unwrap();
    assert_eq!((v.width, v.height, v.samples.len()), (160, 120, 50));
    assert!(tracks.iter().any(|t| t.kind == "audio"));

    let stills = exercise(
        include_str!("../../examples/inspect-four-frames.json"),
        &[(
            "take",
            "1-pixverse-multi-clip.mp4",
            &clip("testsrc2=s=128x96:r=4:d=8", None),
        )],
    );
    let frames = &stills.nodes["frames"].out;
    assert_eq!(frames.len(), 4);
    assert_eq!(frames["frame1"], stills.outputs["Four stills"]);
    let mut seen = std::collections::HashSet::new();
    for i in 1..=4 {
        let jpeg = frames[&format!("frame{i}")].as_str().unwrap();
        assert!(jpeg.starts_with("data:image/jpeg;base64,"));
        assert!(seen.insert(jpeg));
    }
}
