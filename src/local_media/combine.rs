//! Joining videos at the first clip's display size.

use super::clip::{Clip, Pictures, SLACK, SQUARE};
use super::ffmpeg::{ffmpeg, ffmpeg_or_older, h264_args, read_output, Args, Bits, Encode, TempDir, PROGRAM_LIMIT};
use super::media_failed;
use super::mp4::join_mp4;
use crate::media::{bytes_to_data_url, media_bytes};
use crate::values::number_text;
use crate::Result;
use std::path::{Path, PathBuf};

pub(super) const MP4: &str = "video/mp4";
pub(super) const AAC: &str = "-c:a aac -b:a 128k";

/// A clip as a join needs it.
pub(super) struct Part {
    pub(super) clip: Clip,
    /// Pictures a second, on average.
    pub(super) fps: f64,
    /// Seconds its first picture stays, 0 when there is no other.
    first: f64,
    /// Seconds its last picture stays.
    last: f64,
}

impl Part {
    /// Only a clip that may be uneven, or does not state its length, is read
    /// for this.
    pub(super) fn measure(file: &Path) -> Result<Part> {
        let clip = Clip::probe(file)?;
        let frame = clip.frame;
        let pictures = if clip.even { None } else { Some(Pictures::read(file)?).filter(|pictures| !pictures.times.is_empty()) };
        let Some(Pictures { times, end, .. }) = pictures else {
            let first = if clip.duration.is_some_and(|duration| duration > frame) { frame } else { 0.0 };
            return Ok(Part { clip, fps: frame.recip(), first, last: frame });
        };
        let begin = times[0];
        // An uneven MP4 with B-frames can state a length that ends before its
        // last picture.
        let length = clip.duration.unwrap_or(0.0).max(end.map_or(0.0, |end| end - begin));
        let last = length - (times[times.len() - 1] - begin);
        let even = times.iter().enumerate().all(|(i, time)| (time - begin - i as f64 * frame).abs() < 3.0 * SLACK);
        Ok(Part {
            clip: Clip { duration: Some(length).filter(|length| *length > 0.0), even, ..clip },
            fps: if length > 0.0 { times.len() as f64 / length } else { frame.recip() },
            first: times.get(1).map_or(0.0, |second| second - begin),
            last: if last > 0.0 { last } else { frame },
        })
    }
}

/// Join clips in order. Matching MP4s are copied when every picture stays.
/// Leaving out a seam means decoding the next keyframe before dropping it,
/// so ffmpeg makes that edit.
pub(super) fn join(urls: &[&str], drop_seams: bool) -> Result<String> {
    let mut kept = Vec::new();
    if !drop_seams {
        for url in urls {
            kept.push(media_bytes(url)?);
        }
        if let Some(joined) = join_mp4(&kept) {
            return Ok(bytes_to_data_url(&joined, Some(MP4)));
        }
    }
    let dir = TempDir::new()?;
    let mut kept = kept.into_iter();
    // One clip in memory at a time, and each is fetched once.
    let files = urls.iter().enumerate().map(|(index, url)| {
        let bytes = kept.next().map_or_else(|| media_bytes(url), Ok)?;
        dir.write(&format!("clip{}", index + 1), &bytes, url)
    }).collect::<Result<Vec<_>>>()?;
    encode(&files, drop_seams, &dir)
}

/// The concat demuxer can succeed with cut-off sound when sample rates
/// differ. Decode each input on its own clock, then join pictures of one
/// size and plain samples.
fn encode(files: &[PathBuf], drop_seams: bool, dir: &TempDir) -> Result<String> {
    let mut input = Args::new("-filter_complex_threads 1");
    let mut parts = Vec::with_capacity(files.len());
    for file in files {
        parts.push(Part::measure(file)?);
        input = input.opts("-threads 2 -i").arg(file);
    }
    let first = &parts[0].clip;
    let even = |side: u32| side.saturating_add(side % 2);
    let size = (even(first.size.0), even(first.size.1));
    let frame = first.frame;
    let audio = parts.iter().any(|part| part.clip.audio);
    let encoder = h264_args(&Encode { crf: 18, preset: Some("ultrafast"), size, fps: frame.recip(), bits: Bits::Free })?;
    let out = dir.path("out.mp4");
    let join = |filters: String, timing: Args| {
        let args = input.clone().opts("-filter_complex").arg(filters).opts("-map [v]").args(timing).args(encoder.clone()).opts("-threads 4");
        (if audio { args.opts("-map [a]").opts(AAC) } else { args }).opts("-movflags +faststart").arg(&out)
    };
    // setpts drops the length of each picture. With one rate for all clips
    // ffmpeg can fill it in; otherwise the last picture would get none and be
    // lost, so give it its own.
    if (1.0 / 240.0..=1.0).contains(&frame) && parts.iter().all(|part| part.clip.even && part.clip.frame == frame) {
        ffmpeg(join(filters(&parts, size, drop_seams, "")?, Args::new("-r").arg(number_text(frame.recip()))))?;
    } else {
        let last = number_text(parts[parts.len() - 1].last);
        let own_length = format!("setts=duration=if(eq(NEXT_PTS\\,NOPTS)\\,{last}/TB\\,NEXT_PTS-PTS)");
        // An older setts cannot set lengths. Show the last picture twice
        // there: only the copy is lost. The copy of a picture without a
        // length comes at the same time, so move it.
        let twice = format!("tpad=stop=1:stop_mode=clone,setpts=PTS+eq(PTS\\,PREV_INPTS)*{last}/TB,");
        ffmpeg_or_older(
            join(filters(&parts, size, drop_seams, "")?, Args::new("-fps_mode vfr -bsf:v").arg(own_length)),
            join(filters(&parts, size, drop_seams, &twice)?, Args::new("-vsync vfr -enc_time_base 1/90000")), PROGRAM_LIMIT,
        )?;
    }
    Ok(bytes_to_data_url(&read_output(&out)?, Some(MP4)))
}

/// The filters that make [v], and [a] when a clip has sound. `closing` goes
/// before those of the last clip.
fn filters(parts: &[Part], (w, h): (u32, u32), drop_seams: bool, closing: &str) -> Result<String> {
    let audio = parts.iter().any(|part| part.clip.audio);
    let mut filters = Vec::new();
    let mut labels = String::new();
    for (i, Part { clip, first, .. }) in parts.iter().enumerate() {
        let skip = if drop_seams && i > 0 { *first } else { 0.0 };
        let trim = if skip > 0.0 { "trim=start_frame=1," } else { "" };
        let closing = if i == parts.len() - 1 { closing } else { "" };
        filters.push(format!(
            "[{i}:V:0]{trim}{closing}setpts=PTS-STARTPTS,{SQUARE},scale={w}:{h}:force_original_aspect_ratio=decrease:\
             force_divisible_by=2,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,format=yuv420p[v{i}]"
        ));
        labels.push_str(&format!("[v{i}]"));
        if audio {
            // A silent clip still occupies its place on the timeline.
            let length = clip.duration.ok_or_else(|| media_failed("clip has no readable duration"))? - skip;
            let source = if clip.audio {
                let trim = if skip > 0.0 { format!("atrim=start={skip:.6},") } else { String::new() };
                // ffmpeg takes 3 dB off one channel that becomes two. A browser
                // does not.
                let stereo = if clip.mono { "pan=stereo|c0=c0|c1=c0" } else { "aformat=channel_layouts=stereo" };
                format!("[{i}:a:0]{trim}asetpts=PTS-STARTPTS,aresample=48000,{stereo},apad")
            } else {
                "anullsrc=r=48000:cl=stereo".into()
            };
            filters.push(format!("{source},atrim=duration={length:.6}[a{i}]"));
            labels.push_str(&format!("[a{i}]"));
        }
    }
    let outputs = if audio { "1[v][a]" } else { "0[v]" };
    filters.push(format!("{labels}concat=n={}:v=1:a={outputs}", parts.len()));
    Ok(filters.join(";"))
}
