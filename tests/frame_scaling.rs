//! Taking many pictures out of a clip must not decode it once per picture.
//! On its own, because it measures the CPU time of all child processes.
#![cfg(target_os = "linux")]

mod common;

use common::{graph, node};
use nanoodle::{media_from_file, Ctx, RunOptions, Workflow};
use serde_json::{json, Value};
use std::process::Command;

/// CPU ticks of the children that have ended.
fn child_ticks() -> u64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap();
    // The name in brackets may hold spaces. Fields 16 and 17 come after it.
    let fields: Vec<_> = stat.rsplit_once(')').unwrap().1.split_whitespace().collect();
    fields[13].parse::<u64>().unwrap() + fields[14].parse::<u64>().unwrap()
}

#[test]
fn twelve_times_the_pictures_cost_far_less_than_twelve_times_the_work() {
    let works = |name| Command::new(name).arg("-version").output().is_ok_and(|output| output.status.success());
    if !works("ffmpeg") || !works("ffprobe") {
        return;
    }
    let file = std::env::temp_dir().join(format!("nanoodle-frame-scaling-{}.mp4", std::process::id()));
    let made = Command::new("ffmpeg").args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=1280x720:r=25:d=10", "-c:v", "mpeg4"]).arg(&file).status().unwrap();
    assert!(made.success());
    let video = Value::from(media_from_file(&file).unwrap());
    std::fs::remove_file(&file).unwrap();
    let cost = |frames: usize| {
        let nodes = [node("clip", "vupload", json!({ "video": video })), node("frames", "vframes", json!({ "frames": frames, "gap": 0.2, "dir": "start" }))];
        let workflow = Workflow::from_json(&graph(&nodes, &["clip.video > frames.video"]).to_string()).unwrap().with_ctx(Ctx::new("", ""));
        (0..3).map(|_| {
            let before = child_ticks();
            let result = workflow.run(RunOptions::new()).unwrap();
            assert_eq!(result.nodes["frames"].out.len(), frames);
            child_ticks() - before
        }).min().unwrap()
    };
    let (few, many) = (cost(4), cost(48));
    assert!(many <= few * 4, "4 pictures took {few} ticks, 48 took {many}");
}
