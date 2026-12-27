//! MP4 reader and writer: matching clips are joined by copying compressed
//! samples, `trim_video` takes sound over the same way, and the sprite
//! encoder writes its video with the same boxes.
//!
//! The edit list says where a track starts: a picture track with B-frames
//! and an AAC track both begin a little late.

use super::picture::js_round;

/// Why a file cannot be copied. ffmpeg takes it from there, so nobody but a
/// test reads the text.
type Parsed<T> = std::result::Result<T, String>;

/// Tables larger than this do not come from a clip.
const MAX_SAMPLES: usize = 1_000_000;
/// A display matrix that leaves the picture alone.
const IDENTITY: [u32; 9] = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000];
/// "No rotation or speed": 1.0 in the edit list's fixed point.
const NORMAL_RATE: u32 = 0x10000;

// ---------------------------------------------------------------- reading

fn bytes<const N: usize>(b: &[u8], at: usize) -> Parsed<[u8; N]> {
    b.get(at..).and_then(|rest| rest.first_chunk()).copied().ok_or_else(|| "mp4 parse out of bounds".into())
}

fn be_u16(b: &[u8], at: usize) -> Parsed<u16> {
    bytes(b, at).map(u16::from_be_bytes)
}

pub(super) fn be_u32(b: &[u8], at: usize) -> Parsed<u32> {
    bytes(b, at).map(u32::from_be_bytes)
}

fn be_u64(b: &[u8], at: usize) -> Parsed<u64> {
    bytes(b, at).map(u64::from_be_bytes)
}

#[derive(Clone, Copy)]
pub(super) struct Found {
    pub(super) ty: [u8; 4],
    start: usize,
    pub(super) body: usize,
    pub(super) end: usize,
}

/// The boxes between two places, up to the first one that makes no sense.
pub(super) fn boxes(b: &[u8], mut at: usize, end: usize) -> impl Iterator<Item = Found> + '_ {
    std::iter::from_fn(move || {
        let (size, ty) = (be_u32(b, at).ok()?, bytes(b, at + 4).ok()?);
        let room = end.checked_sub(at)?;
        let (size, header) = match size {
            0 => (room, 8),
            1 => (usize::try_from(be_u64(b, at + 8).ok()?).ok()?, 16),
            size => (size as usize, 8),
        };
        let found = (size >= header && size <= room).then_some(Found { ty, start: at, body: at + header, end: at + size })?;
        at = found.end;
        Some(found)
    })
}

fn walk(b: &[u8], start: usize, end: usize) -> Vec<Found> {
    boxes(b, start, end).collect()
}

fn find<'a>(boxes: &'a [Found], ty: &[u8; 4]) -> Parsed<&'a Found> {
    boxes.iter().find(|found| &found.ty == ty).ok_or_else(|| format!("no {}", String::from_utf8_lossy(ty)))
}

/// A box somewhere inside a sample entry, whose own layout differs by codec.
fn scan(b: &[u8], ty: &[u8; 4]) -> Option<Vec<u8>> {
    b.windows(4).enumerate().skip(4).filter(|(_, name)| name == ty).find_map(|(at, _)| {
        let size = be_u32(b, at - 4).ok()? as usize;
        b.get(at - 4..at - 4 + size).filter(|_| size >= 8).map(<[u8]>::to_vec)
    })
}

/// Rows of a table with `N` numbers each, after a count.
fn rows<const N: usize>(b: &[u8], table: &Found) -> Parsed<Vec<[u32; N]>> {
    let count = be_u32(b, table.body + 4)? as usize;
    if count > MAX_SAMPLES || table.body + 8 + count * N * 4 > table.end {
        return Err("a table is cut off".into());
    }
    (0..count).map(|row| {
        let mut values = [0; N];
        for (column, value) in values.iter_mut().enumerate() {
            *value = be_u32(b, table.body + 8 + (row * N + column) * 4)?;
        }
        Ok(values)
    }).collect()
}

/// Rows of (count, value) as one value per sample. The last value goes on
/// when the rows end early.
fn per_sample(rows: &[[u32; 2]], samples: usize) -> Vec<u32> {
    let mut values = Vec::with_capacity(samples);
    for [count, value] in rows {
        values.resize(samples.min(values.len() + *count as usize), *value);
    }
    values.resize(samples, values.last().copied().unwrap_or(0));
    values
}

pub(super) struct Sample {
    pub(super) offset: usize,
    pub(super) size: usize,
    pub(super) dur: u32,
    pub(super) cts: i32,
    pub(super) sync: bool,
}

/// The part of a track that plays, in its own ticks.
pub(super) struct Edit {
    pub(super) start: f64,
    pub(super) end: f64,
}

pub(super) struct Track {
    /// "video", "audio" or "other".
    pub(super) kind: &'static str,
    pub(super) timescale: u32,
    pub(super) stsd_raw: Vec<u8>,
    /// The decoder's settings, without what differs from clip to clip.
    pub(super) codec_cfg: Option<Vec<u8>>,
    pub(super) samples: Vec<Sample>,
    pub(super) width: u32,
    pub(super) height: u32,
    /// The writer emits an identity display matrix. Let ffmpeg turn phone
    /// videos upright before they are joined.
    transformed: bool,
    channels: u16,
    pub(super) sample_rate: u16,
    /// An error for edits that this writer does not carry over (a pause
    /// before the track, cuts, another speed).
    pub(super) edit: Parsed<Option<Edit>>,
}

impl Track {
    /// Where the track starts playing, for a join that keeps every frame.
    fn start(&self) -> Parsed<f64> {
        let Some(edit) = self.edit.as_ref().map_err(Clone::clone)? else { return Ok(0.0) };
        if self.kind == "video" {
            let mut at = 0.0;
            for sample in &self.samples {
                let shown = at + f64::from(sample.cts);
                if shown < edit.start || shown >= edit.end {
                    return Err("the MP4 hides some of its frames".into());
                }
                at += f64::from(sample.dur);
            }
        }
        Ok(edit.start)
    }
}

/// What an edit list says. `clock` is the header of the movie.
pub(super) fn read_edit(b: &[u8], list: Option<&Found>, clock: Option<&Found>, timescale: u32) -> Parsed<Option<Edit>> {
    let Some(list) = list else { return Ok(None) };
    let mvhd = clock.ok_or("no mvhd")?;
    let movie_scale = be_u32(b, mvhd.body + if b.get(mvhd.body) == Some(&1) { 20 } else { 12 })?;
    let (duration, start, rate) = match b.get(list.body) {
        Some(0) => (be_u32(b, list.body + 8)?.into(), i64::from(be_u32(b, list.body + 12)? as i32), be_u32(b, list.body + 16)?),
        Some(1) => (be_u64(b, list.body + 8)?, be_u64(b, list.body + 16)? as i64, be_u32(b, list.body + 24)?),
        _ => return Err("an unknown MP4 edit list".into()),
    };
    if be_u32(b, list.body + 4)? != 1 || movie_scale == 0 || start < 0 || rate != NORMAL_RATE {
        return Err("complex MP4 edits are not supported".into());
    }
    let start = start as f64;
    // Zero is how a file written in one go says "to the end".
    let end = if duration == 0 { f64::INFINITY } else { start + duration as f64 * f64::from(timescale) / f64::from(movie_scale) };
    Ok(Some(Edit { start, end }))
}

pub(super) fn parse_mp4(b: &[u8]) -> Parsed<Vec<Track>> {
    let top = walk(b, 0, b.len());
    if find(&top, b"moof").is_ok() {
        return Err("fragmented MP4 is not supported".into());
    }
    let moov = find(&top, b"moov")?;
    let moov = walk(b, moov.body, moov.end);
    moov.iter().filter(|found| &found.ty == b"trak").map(|trak| walk(b, trak.body, trak.end))
        .filter(|trak| find(trak, b"mdia").is_ok()).map(|trak| parse_track(b, &trak, &moov)).collect()
}

fn parse_track(b: &[u8], trak: &[Found], moov: &[Found]) -> Parsed<Track> {
    let inside = |found: &Found| walk(b, found.body, found.end);
    let mdia = inside(find(trak, b"mdia")?);
    let mdhd = find(&mdia, b"mdhd")?;
    let timescale = be_u32(b, mdhd.body + if b.get(mdhd.body) == Some(&1) { 20 } else { 12 })?;
    if timescale == 0 {
        return Err("a track without a clock".into());
    }
    let kind = match &bytes::<4>(b, find(&mdia, b"hdlr")?.body + 8)? {
        b"vide" => "video",
        b"soun" => "audio",
        _ => "other",
    };
    let stbl = inside(find(&inside(find(&mdia, b"minf")?), b"stbl")?);
    let stsd = find(&stbl, b"stsd")?;
    let stsd_raw = b[stsd.start..stsd.end].to_vec();
    let codec_cfg = [if kind == "video" { b"avcC" } else { b"esds" }, b"hvcC", b"vpcC", b"av1C"].into_iter().find_map(|ty| scan(&stsd_raw, ty));

    let (mut width, mut height, mut transformed) = (0, 0, false);
    if kind == "video" {
        let tkhd = find(trak, b"tkhd")?;
        transformed = tkhd.end - tkhd.body < 44 || (0..9).any(|i| be_u32(b, tkhd.end - 44 + i * 4) != Ok(IDENTITY[i]));
        width = be_u16(b, tkhd.end - 8)?.into();
        height = be_u16(b, tkhd.end - 4)?.into();
    }
    // The esds box carries a clip's own bit rate, so rate and channels
    // decide whether sound can be joined.
    let (channels, sample_rate) = match scan(&stsd_raw, b"mp4a").filter(|_| kind == "audio") {
        Some(entry) => (be_u16(&entry, 24)?, be_u16(&entry, 32)?),
        None => (0, 0),
    };

    let stsz = find(&stbl, b"stsz")?;
    let (size, count) = (be_u32(b, stsz.body + 4)?, be_u32(b, stsz.body + 8)? as usize);
    if count == 0 || count > MAX_SAMPLES.min(b.len()) || (size == 0 && stsz.body + 12 + count * 4 > stsz.end) {
        return Err("unsupported MP4 sample table".into());
    }
    let size_of = |index: usize| if size == 0 { be_u32(b, stsz.body + 12 + index * 4) } else { Ok(size) };
    let durs = per_sample(&rows(b, find(&stbl, b"stts")?)?, count);
    let cts = match find(&stbl, b"ctts") {
        Ok(table) => {
            let mut rows = rows(b, table)?;
            rows.push([u32::MAX, 0]); // samples it does not list have none
            per_sample(&rows, count)
        }
        Err(_) => vec![0; count],
    };
    let mut sync = vec![find(&stbl, b"stss").is_err(); count];
    if let Ok(table) = find(&stbl, b"stss") {
        for [number] in rows(b, table)? {
            if let Some(flag) = (number as usize).checked_sub(1).and_then(|index| sync.get_mut(index)) {
                *flag = true;
            }
        }
    }
    let chunks: Vec<u64> = match find(&stbl, b"stco") {
        Ok(table) => rows(b, table)?.into_iter().map(|[at]| at.into()).collect(),
        Err(_) => rows(b, find(&stbl, b"co64")?)?.into_iter().map(|[high, low]| u64::from(high) << 32 | u64::from(low)).collect(),
    };
    let runs: Vec<[u32; 3]> = rows(b, find(&stbl, b"stsc")?)?;
    let mut run = runs.first().ok_or("invalid MP4 sample mapping")?;
    let mut later = runs[1..].iter().peekable();
    let mut samples: Vec<Sample> = Vec::with_capacity(count);
    for (chunk, offset) in chunks.into_iter().enumerate() {
        while let Some(next) = later.next_if(|next| next[0] as usize <= chunk + 1) {
            run = next;
        }
        let mut offset = usize::try_from(offset).map_err(|_| "incomplete MP4 footage")?;
        for _ in 0..(run[1] as usize).min(count - samples.len()) {
            let index = samples.len();
            let size = size_of(index)? as usize;
            if offset.checked_add(size).is_none_or(|end| end > b.len()) {
                return Err("incomplete MP4 footage".into());
            }
            samples.push(Sample { offset, size, dur: durs[index], cts: cts[index] as i32, sync: sync[index] });
            offset += size;
        }
    }
    if samples.len() != count {
        return Err(format!("sample count mismatch {}/{count}", samples.len()));
    }
    let edits = find(trak, b"edts").map(inside).unwrap_or_default();
    let edit = read_edit(b, find(&edits, b"elst").ok(), find(moov, b"mvhd").ok(), timescale);
    Ok(Track { kind, timescale, stsd_raw, codec_cfg, samples, width, height, transformed, channels, sample_rate, edit })
}

/// The first sound of an MP4 that this reader knows.
pub(super) fn sound_track(b: &[u8]) -> Option<Track> {
    parse_mp4(b).ok().filter(|_| is_mp4(b))?.into_iter().find(|track| track.kind == "audio")
}

pub(super) fn is_mp4(b: &[u8]) -> bool {
    b.len() >= 12 && &b[4..8] == b"ftyp"
}

// ---------------------------------------------------------------- joining

/// The one picture track and the sound track, if any, of a clip that can be
/// copied.
fn joinable(tracks: &[Track]) -> Option<(&Track, Option<&Track>)> {
    let of = |kind: &'static str| tracks.iter().filter(move |track| track.kind == kind);
    if of("video").count() != 1 || of("audio").count() > 1 {
        return None;
    }
    Some((of("video").next().filter(|video| !video.transformed)?, of("audio").next()))
}

/// Every clip must have the same tracks and decoder settings. A wrong yes
/// spoils the output without a word, so any doubt is a no.
fn same_shape(clips: &[Vec<Track>]) -> bool {
    let Some(clips) = clips.iter().map(|tracks| joinable(tracks)).collect::<Option<Vec<_>>>() else { return false };
    let Some(((video, audio), later)) = clips.split_first() else { return false };
    !later.is_empty() && video.codec_cfg.is_some() && later.iter().all(|(v, a)| {
        (v.width, v.height, &v.codec_cfg) == (video.width, video.height, &video.codec_cfg)
            && a.map(|a| (a.sample_rate, a.channels)) == audio.map(|a| (a.sample_rate, a.channels))
    })
}

/// A sample in a file being written.
#[derive(Clone)]
pub(super) struct OutSample {
    pub(super) offset: usize,
    pub(super) size: usize,
    pub(super) dur: i64,
    pub(super) cts: i64,
    pub(super) sync: bool,
}

#[derive(Clone)]
pub(super) struct OutTrack {
    pub(super) is_video: bool,
    pub(super) timescale: u32,
    pub(super) stsd_raw: Vec<u8>,
    pub(super) width: u32,
    pub(super) height: u32,
    /// Where playing starts, in ticks.
    pub(super) start: i64,
    pub(super) samples: Vec<OutSample>,
}

/// One clip's part of a joined track.
struct Part {
    start: i64,
    samples: Vec<OutSample>,
}

fn ticks(samples: &[OutSample]) -> i64 {
    samples.iter().map(|sample| sample.dur).sum()
}

/// Every clip's samples in the clock of the first one's track.
fn parts<'a>(tracks: impl Iterator<Item = &'a Track>, first: &Track) -> Parsed<Vec<Part>> {
    let mut parts: Vec<Part> = Vec::new();
    for track in tracks {
        let scale = f64::from(first.timescale) / f64::from(track.timescale);
        let scaled = |ticks: f64| js_round(ticks * scale) as i64;
        let start = scaled(track.start()?);
        // Pictures of every clip are shown as late after decoding as those
        // of the first.
        let shift = if track.kind == "video" { parts.first().map_or(start, |part| part.start) - start } else { 0 };
        let samples = track.samples.iter().map(|sample| OutSample {
            offset: sample.offset, size: sample.size, dur: scaled(sample.dur.into()), cts: scaled(sample.cts.into()) + shift, sync: sample.sync,
        }).collect();
        parts.push(Part { start, samples });
    }
    Ok(parts)
}

/// Start each clip's sound with its picture. Sound comes in packets that
/// never end exactly where the picture does, and each AAC clip begins with a
/// silent one, so without this the delay grows with every clip. Packets past
/// the end of a picture go; a sound that ends early leaves a pause.
fn follow_picture(sound: &mut [Part], sound_scale: u32, video: &[Part], video_scale: u32) {
    let (mut shown, mut at) = (0, 0);
    let first = sound[0].start;
    for index in 0..sound.len() {
        let (done, rest) = sound.split_at_mut(index);
        if let Some(before) = done.last_mut().map(|part| &mut part.samples) {
            let wanted = js_round(shown as f64 * f64::from(sound_scale) / f64::from(video_scale)) as i64 + first - rest[0].start;
            while before.len() > 1 && (at - wanted) * 2 > before[before.len() - 1].dur {
                at -= before.pop().expect("more than one").dur;
            }
            let last = before.last_mut().expect("a track has samples");
            if (wanted - at) * 2 > last.dur {
                last.dur += wanted - at;
                at = wanted;
            }
        }
        at += ticks(&rest[0].samples);
        shown += ticks(&video[index].samples);
    }
}

/// Join clips without encoding, or None when they need ffmpeg.
pub(super) fn join_mp4(clips: &[Vec<u8>]) -> Option<Vec<u8>> {
    let parsed = clips.iter().map(|clip| if is_mp4(clip) { parse_mp4(clip) } else { Err("not an MP4".into()) })
        .collect::<Parsed<Vec<_>>>().ok().filter(|parsed| same_shape(parsed))?;
    let tracks: Vec<_> = parsed.iter().filter_map(|tracks| joinable(tracks)).collect();
    let (video, audio) = tracks[0];
    let pictures = parts(tracks.iter().map(|(video, _)| *video), video).ok()?;
    let sound = match audio {
        Some(audio) => {
            let mut sound = parts(tracks.iter().filter_map(|(_, audio)| *audio), audio).ok()?;
            follow_picture(&mut sound, audio.timescale, &pictures, video.timescale);
            Some((audio, sound))
        }
        None => None,
    };

    let ftyp = file_type();
    let mut media = Vec::with_capacity(clips.iter().map(Vec::len).sum());
    let start = ftyp.len() + 8;
    let written = std::iter::once((video, pictures)).chain(sound).map(|(track, parts)| {
        let mut samples = Vec::new();
        let first = parts[0].start;
        for (clip, part) in clips.iter().zip(parts) {
            for mut sample in part.samples {
                let data = &clip[sample.offset..sample.offset + sample.size];
                sample.offset = start + media.len();
                media.extend_from_slice(data);
                samples.push(sample);
            }
        }
        OutTrack {
            is_video: track.kind == "video", timescale: track.timescale, stsd_raw: track.stsd_raw.clone(),
            width: track.width, height: track.height, start: first, samples,
        }
    }).collect::<Vec<_>>();
    let moov = movie_box(&written);
    let size = start + media.len() + moov.len();
    u32::try_from(size).ok()?; // offsets here have 32 bits
    let mut out = Vec::with_capacity(size);
    out.extend(ftyp);
    out.extend(((media.len() + 8) as u32).to_be_bytes());
    out.extend(b"mdat");
    out.append(&mut media);
    out.extend(moov);
    Some(out)
}

// ---------------------------------------------------------------- writing

/// A file that begins with its index, from tracks whose samples lie in files
/// of their own.
pub(super) fn write_mp4(tracks: Vec<(OutTrack, &[u8])>) -> Parsed<Vec<u8>> {
    let (mut tracks, files): (Vec<_>, Vec<_>) = tracks.into_iter().unzip();
    let ftyp = file_type();
    // The offsets are fixed-width, so the index is as long with the right ones.
    let start = ftyp.len() + movie_box(&tracks).len() + 8;
    let mut media = Vec::new();
    for (track, file) in tracks.iter_mut().zip(files) {
        for sample in &mut track.samples {
            let data = &file[sample.offset..sample.offset + sample.size];
            sample.offset = start + media.len();
            media.extend_from_slice(data);
        }
    }
    u32::try_from(start + media.len()).map_err(|_| "offsets here have 32 bits")?;
    Ok([ftyp, movie_box(&tracks), words([media.len() as u32 + 8]), b"mdat".to_vec(), media].concat())
}

pub(super) fn bx_box(ty: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let size = 8 + parts.iter().map(|part| part.len()).sum::<usize>();
    let mut out = Vec::with_capacity(size);
    out.extend((size as u32).to_be_bytes());
    out.extend(ty);
    for part in parts {
        out.extend_from_slice(part);
    }
    out
}

pub(super) fn bx_fullbox(ty: &[u8; 4], version: u8, flags: u32, parts: &[&[u8]]) -> Vec<u8> {
    let head = (u32::from(version) << 24 | flags).to_be_bytes();
    bx_box(ty, &[&[&head[..]], parts].concat())
}

/// Numbers one after another, 32 bits each.
pub(super) fn words(values: impl IntoIterator<Item = u32>) -> Vec<u8> {
    values.into_iter().flat_map(u32::to_be_bytes).collect()
}

/// A table: how many rows, then the rows.
fn table(ty: &[u8; 4], version: u8, columns: usize, values: Vec<u32>) -> Vec<u8> {
    let count = (values.len() / columns) as u32;
    bx_fullbox(ty, version, 0, &[&words([count]), &words(values)])
}

/// Equal neighbours as (count, value). Negative values keep their bits.
fn runs(values: impl Iterator<Item = i64>) -> Vec<u32> {
    let mut runs: Vec<[u32; 2]> = Vec::new();
    for value in values.map(|value| value as u32) {
        match runs.last_mut() {
            Some(run) if run[1] == value => run[0] += 1,
            _ => runs.push([1, value]),
        }
    }
    runs.concat()
}

pub(super) fn file_type() -> Vec<u8> {
    bx_box(b"ftyp", &[b"isom", &words([0x200]), b"isomiso2avc1mp41"])
}

/// When the last picture ends. With B-frames that is later than the sum of
/// the lengths.
fn shown_until(samples: &[OutSample]) -> i64 {
    let mut at = 0;
    samples.iter().map(|sample| {
        let end = at + sample.cts + sample.dur;
        at += sample.dur;
        end
    }).max().unwrap_or(0)
}

/// The sample tables and headers of a file.
pub(super) fn movie_box(tracks: &[OutTrack]) -> Vec<u8> {
    const MOVIE_SCALE: u32 = 1000;
    let millis = |track: &OutTrack| {
        let length = if track.start > 0 { shown_until(&track.samples) - track.start } else { ticks(&track.samples) };
        js_round(length as f64 / f64::from(track.timescale) * f64::from(MOVIE_SCALE)) as u32
    };
    let longest = tracks.iter().map(millis).max().unwrap_or(0);
    let mut moov = vec![bx_fullbox(b"mvhd", 0, 0, &[
        &words([0, 0, MOVIE_SCALE, longest, NORMAL_RATE, 0x0100_0000, 0, 0]), &words(IDENTITY), &[0; 24], &words([tracks.len() as u32 + 1]),
    ])];
    for (index, track) in tracks.iter().enumerate() {
        moov.push(track_box(track, index as u32 + 1, millis(track)));
    }
    bx_box(b"moov", &moov.iter().map(Vec::as_slice).collect::<Vec<_>>())
}

fn track_box(track: &OutTrack, id: u32, millis: u32) -> Vec<u8> {
    let samples = &track.samples;
    let mut tables = vec![track.stsd_raw.clone(), table(b"stts", 0, 2, runs(samples.iter().map(|sample| sample.dur)))];
    if track.is_video {
        if samples.iter().any(|sample| sample.cts != 0) {
            let signed = samples.iter().any(|sample| sample.cts < 0);
            tables.push(table(b"ctts", signed.into(), 2, runs(samples.iter().map(|sample| sample.cts))));
        }
        let keys: Vec<u32> = (1..).zip(samples).filter(|(_, sample)| sample.sync).map(|(number, _)| number).collect();
        if !keys.is_empty() && keys.len() != samples.len() {
            tables.push(table(b"stss", 0, 1, keys));
        }
    }
    tables.push(table(b"stsc", 0, 3, vec![1, 1, 1]));
    let sizes = words(samples.iter().map(|sample| sample.size as u32));
    tables.push(bx_fullbox(b"stsz", 0, 0, &[&words([0, samples.len() as u32]), &sizes]));
    tables.push(table(b"stco", 0, 1, samples.iter().map(|sample| sample.offset as u32).collect()));
    let stbl = bx_box(b"stbl", &tables.iter().map(Vec::as_slice).collect::<Vec<_>>());

    let (header, handler, name, volume): (_, &[u8], &[u8], _) = if track.is_video {
        (bx_box(b"vmhd", &[&words([1, 0, 0])]), b"vide", b"VideoHandler\0", 0)
    } else {
        (bx_box(b"smhd", &[&[0; 8]]), b"soun", b"SoundHandler\0", 0x0100_0000)
    };
    let dref = bx_fullbox(b"dref", 0, 0, &[&words([1]), &bx_fullbox(b"url ", 0, 1, &[])]);
    let minf = bx_box(b"minf", &[&header, &bx_box(b"dinf", &[&dref]), &stbl]);
    let hdlr = bx_fullbox(b"hdlr", 0, 0, &[&words([0]), handler, &[0; 12], name]);
    // 0x55c4 is "undetermined" as a packed language code.
    let mdhd = bx_fullbox(b"mdhd", 0, 0, &[&words([0, 0, track.timescale, ticks(samples) as u32, 0x55c4_0000])]);
    let mdia = bx_box(b"mdia", &[&mdhd, &hdlr, &minf]);
    // The flags say: enabled, in the movie, in the preview.
    let tkhd = bx_fullbox(b"tkhd", 0, 7, &[
        &words([0, 0, id, 0, millis, 0, 0, 0, volume]), &words(IDENTITY), &words([track.width << 16, track.height << 16]),
    ]);
    let edts = if track.start > 0 {
        bx_box(b"edts", &[&table(b"elst", 0, 3, vec![millis, track.start as u32, NORMAL_RATE])[..]])
    } else {
        Vec::new()
    };
    bx_box(b"trak", &[&tkhd, &edts, &mdia])
}
