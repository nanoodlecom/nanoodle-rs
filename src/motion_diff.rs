//! The in-memory, one-file subset of Patchling used by Motion director.
//! See docs/SPEC-motion-diff.md. All positions refer to the original plan.
//! No partial result, file access, execution, or second request on failure.

use crate::step::empty_result;
use crate::unset::{js_space, js_trim};
use crate::{NanoodleError, Result};
use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

const GIT: &str = "diff --git a/motion.json b/motion.json";
const END: &str = "\\ No newline at end of file";

fn cannot_apply() -> NanoodleError {
    empty_result("Motion director could not apply this edit. Try a smaller change.")
}

/// The caller supplies the canonical plan and validates the resulting JSON.
pub(crate) fn apply(plan: &str, answer: &str) -> Result<String> {
    if crate::motion_plan::too_long(answer) {
        return Err(empty_result("Motion director needs a text reply of at most 16,384 characters. Try a smaller change."));
    }
    let diff = extract(answer);
    if js_trim(&diff).is_empty() {
        return Err(empty_result("Motion director returned no diff. Ask for a specific change."));
    }
    if !one_file(&diff) {
        return Err(empty_result("Motion director needs a diff for motion.json alone."));
    }
    if diff.contains('\0') {
        return Err(cannot_apply());
    }

    let text = logical_lines(&diff);
    let Some(section) = file_section(&text) else { return Ok(plan.to_owned()) };
    let patch = logical_lines(section);
    let hunks = parse(&patch)?;
    let file: Vec<_> = plan.split('\n').collect();
    if let Some(lines) = exact(&file, &hunks)? {
        return Ok(lines.join("\n"));
    }

    // Even in a mixed diff where CR can be data, an EOF marker alone
    // between JS line terminators disables both fuzzy passes.
    let marked = patch.split(['\n', '\r', '\u{2028}', '\u{2029}']).any(|line| line == END);
    if marked {
        if let Some(lines) = edits(&file, &hunks, nearest) {
            return Ok(lines.join("\n"));
        }
    }
    let recover = hunks.len() > 1 && mixed(section);
    let mut aligned = None;
    if recover || (!marked && hunks.iter().any(Hunk::can_rename)) {
        let mut alignment = Alignment::default();
        aligned = edits(&file, &hunks, |file, h, cursor| align(file, h, cursor, &mut alignment));
        if let Some(lines) = aligned.as_ref().filter(|_| !marked && alignment.renamed) {
            let mut result = lines.join("\n");
            if alignment.terminated {
                result.push('\n');
            }
            return Ok(result);
        }
    }
    if !marked {
        if let Some(lines) = edits(&file, &hunks, changes_only) {
            return Ok(lines.join("\n"));
        }
    }
    if recover {
        if let Some(lines) = edits(&file, &hunks, single_hunk) {
            let agrees = match aligned {
                Some(expected) => expected == lines,
                None => accounts_for_changes(&file, &lines, &hunks),
            };
            if agrees {
                return Ok(lines.join("\n"));
            }
        }
    }
    Err(cannot_apply())
}

// If any header uses LF, a CR in another row is data. Apply this rule
// separately to the answer, the extracted patch, and each isolated hunk.
fn mixed(text: &str) -> bool {
    text.contains('\r') && text.split_inclusive('\n').any(|line| {
        line.ends_with('\n') && line.rsplit('\r').next().unwrap().split(['\u{2028}', '\u{2029}'])
            .any(|s| s.starts_with("diff --git ") || s.starts_with("--- ") || s.starts_with("@@"))
    })
}

fn logical_lines(text: &str) -> Cow<'_, str> {
    if !text.contains('\r') || mixed(text) {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    }
}

fn without_reasoning(mut text: &str) -> String {
    let mut out = String::new();
    while let Some((at, _)) = text.match_indices('>').find(|(i, _)| text[*i + 1..].trim_start_matches(js_space).starts_with("Reasoning")) {
        let Some((_, rest)) = text[at..].split_once("Reasoned") else { break };
        let Some((_, rest)) = rest.split_once("seconds") else { break };
        out.push_str(&text[..at]);
        text = rest;
    }
    out.push_str(text);
    out
}

fn opens(line: &str) -> bool {
    js_trim(line).strip_prefix("```").is_some_and(|tail| js_trim(tail) == "diff")
}

fn extract(answer: &str) -> String {
    let answer = js_trim(answer);
    let wrapped;
    let text = if (answer.starts_with("diff --git ") || answer.starts_with("--- ")) && !answer.contains("```") {
        wrapped = format!("```diff\n{answer}\n```");
        &wrapped
    } else {
        answer
    };
    let stripped = without_reasoning(text);
    let text = logical_lines(js_trim(&stripped));
    let mut diff = String::new();
    let mut seen = false;
    let mut indent = None;
    for line in text.split('\n') {
        if let Some(prefix) = indent {
            let end = line.trim_end_matches(js_space);
            if end == "```" || end.strip_suffix("```") == Some(prefix) {
                indent = None;
            } else {
                diff.push_str(line);
                diff.push('\n');
            }
        } else if opens(line) {
            if seen {
                diff.push('\n');
            }
            seen = true;
            indent = Some(&line[..line.find("```").unwrap()]);
        }
    }
    diff
}

fn is_index(line: &str) -> bool {
    let Some((word, hashes)) = line.split_once(' ') else { return false };
    if !word.eq_ignore_ascii_case("index") {
        return false;
    }
    let hashes = if let Some((hashes, mode)) = hashes.split_once(' ') {
        if mode.is_empty() || !mode.bytes().all(|b| matches!(b, b'0'..=b'7')) {
            return false;
        }
        hashes
    } else {
        hashes
    };
    let hex = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit());
    hashes.split_once("..").is_some_and(|(a, b)| hex(a) && hex(b))
}

/// Check the envelope before trying to locate anything. A second pair of
/// file headers cannot hide inside the hunk as added or removed lines.
fn one_file(diff: &str) -> bool {
    let mut lines = js_trim(diff).lines().peekable();
    lines.next_if_eq(&GIT);
    lines.next_if(|l| is_index(l));
    matches!(lines.next(), Some("--- a/motion.json" | "--- motion.json"))
        && matches!(lines.next(), Some("+++ b/motion.json" | "+++ motion.json"))
        && lines.peek().is_some_and(|line| line.starts_with("@@"))
        && lines.all(|line| match line.as_bytes().first() {
            None | Some(b' ') => true,
            Some(b'+' | b'-') => !line[1..].starts_with(['+', '-']),
            _ => line.starts_with("@@") || line == END,
        })
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Keep,
    Remove,
    Add,
}
use Kind::*;

#[derive(Clone, Copy)]
struct Op<'a> {
    kind: Kind,
    text: &'a str,
    end: bool,
}

struct Hunk<'a> {
    header: &'a str,
    hint: u64,
    ops: Vec<Op<'a>>,
}

impl<'a> Hunk<'a> {
    // If the hunk reaches the end of the plan, only the original final row
    // and explicitly marked additions retain the missing line ending.
    fn terminated(&self) -> bool {
        self.ops.last().is_some_and(|op| op.kind != Keep) && !self.ops.iter().any(|op| op.kind != Remove && op.end)
    }

    fn can_rename(&self) -> bool {
        let has_word = |kind| self.ops.iter().any(|op| op.kind == kind && words(op.text).next().is_some());
        has_word(Add) && has_word(Keep)
    }

    fn old(&self) -> Vec<&'a str> {
        self.ops.iter().filter(|op| op.kind != Add).map(|op| op.text).collect()
    }

    fn new_lines(&self) -> Vec<&'a str> {
        self.ops.iter().filter(|op| op.kind != Remove).map(|op| op.text).collect()
    }
}

fn coordinate(range: &str) -> Option<(u64, u64)> {
    fn number(s: &str) -> Option<u64> {
        if s.len() > 32 || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse().ok().filter(|&n| n < 1_u64 << 53)
    }
    let (first, count) = range.split_once(',').unwrap_or((range, "1"));
    let (first, count) = (number(first)?, number(count)?);
    (first != 0 || count == 0).then_some((first, count))
}

fn parse_hunk<'a>(header: &'a str, lines: &[&'a str], indexed: bool) -> Option<Hunk<'a>> {
    let mut ops: Vec<Op> = Vec::with_capacity(lines.len());
    let (mut old, mut new) = (0, 0);
    let (mut old_end, mut new_end) = (false, false);
    for &line in lines {
        if line == END {
            let op = ops.last_mut()?;
            if op.end {
                return None;
            }
            op.end = true;
            old_end |= op.kind != Add;
            new_end |= op.kind != Remove;
            continue;
        }
        let kind = match line.as_bytes().first()? {
            b' ' => Keep,
            b'+' => Add,
            b'-' => Remove,
            _ => return None,
        };
        if (old_end && kind != Add) || (new_end && kind != Remove) {
            return None;
        }
        old += u64::from(kind != Add);
        new += u64::from(kind != Remove);
        ops.push(Op { kind, text: &line[1..], end: false });
    }
    if old == 0 || ops.iter().all(|op| op.kind == Keep) {
        return None;
    }
    let mut hint = 0;
    if header != "@@" {
        let (ranges, _) = header.strip_prefix("@@ -")?.split_once(" @@")?;
        let (a, b) = ranges.split_once(" +")?;
        let (start, before) = coordinate(a)?;
        let (_, after) = coordinate(b)?;
        if indexed && (old != before || new != after) {
            return None;
        }
        // Patchling recognizes the insertion offset only for a literal
        // ",0". A padded zero still means zero rows for the count check.
        hint = if a.ends_with(",0") { start } else { start.saturating_sub(1) };
    }
    Some(Hunk { header, hint, ops })
}

// Discard an unrecognized preamble, including an indented Git header.
// Patchling splits this section into lines again. It can have different
// line endings once that preamble and one final newline are gone.
fn file_section(text: &str) -> Option<&str> {
    if js_trim(text).get(..6).is_some_and(|s| s.eq_ignore_ascii_case("index ")) && text.split('\n').any(opens) {
        return None;
    }
    let mut section = text.strip_suffix('\n').unwrap_or(text);
    while !section.starts_with("diff --git ") && !section.starts_with("--- ") {
        section = section.split_once('\n')?.1;
    }
    Some(section)
}

fn parse(text: &str) -> Result<Vec<Hunk<'_>>> {
    let lines: Vec<_> = text.split_terminator('\n').collect();
    let start = lines.iter().position(|line| line.starts_with("@@")).ok_or_else(cannot_apply)?;
    if start < 2 {
        return Err(cannot_apply());
    }
    let prefix = &lines[..start - 2];
    let git = prefix.iter().any(|line| line.starts_with("diff --git "));
    if git && (lines[start - 2].ends_with('\r') || lines[start - 1].ends_with('\r')) {
        return Err(cannot_apply());
    }
    let indexed = git && prefix.iter().any(|line| is_index(line.trim_end_matches('\r')) && !line.bytes().any(|b| b.is_ascii_uppercase()));
    let mut hunks = Vec::new();
    for group in lines[start..].chunk_by(|_, next| !next.starts_with("@@")) {
        hunks.push(parse_hunk(group[0], &group[1..], indexed).ok_or_else(cannot_apply)?);
    }
    Ok(hunks)
}

/// A place that no other candidate ties for first.
fn winner(scores: impl Iterator<Item = (usize, usize)>) -> Option<usize> {
    let mut best = None;
    let mut high = 0;
    for (pos, score) in scores {
        if score > high {
            high = score;
            best = Some(pos);
        } else if score == high {
            best = None;
        }
    }
    best
}

/// An old block that almost fits can veto an unsafe edit. Its votes only
/// constrain the ordering of hunks, never authorize a replacement.
fn estimate(file: &[&str], old: &[&str]) -> Result<Option<usize>> {
    let mut cursor = 0;
    let mut gap = false;
    for (i, line) in old.iter().enumerate() {
        let Some(next) = file[cursor..].iter().position(|s| s == line) else {
            gap = false;
            break;
        };
        gap |= i != 0 && next != 0;
        cursor += next + 1;
    }
    let place = winner(file.windows(old.len()).enumerate().filter_map(|(pos, rows)| {
        let count = rows.iter().zip(old).filter(|(a, b)| a == b).count();
        (count > 0).then_some((pos, count))
    }));
    if gap || place.is_some_and(|pos| file[pos..].starts_with(old)) {
        return Err(cannot_apply());
    }
    Ok(place)
}

/// Pass 1. A uniquely anchored block may already have been applied. Check
/// for ambiguity on both sides and for crossed hunks even after a miss.
fn exact(file: &[&str], hunks: &[Hunk<'_>]) -> Result<Option<Vec<String>>> {
    let mut out = Vec::new();
    let mut cursor = 0;
    let mut missing = false;
    for h in hunks {
        let old = h.old();
        let new = h.new_lines();
        let old_end = h.ops.iter().any(|op| op.kind != Add && op.end);
        let new_end = h.ops.iter().any(|op| op.kind != Remove && op.end);
        let check_new = [h.ops.first(), h.ops.last()].iter().all(|op| op.is_some_and(|o| o.kind == Keep))
            && (old != new || old_end != new_end)
            && (!h.ops.iter().any(|o| o.kind == Add) || h.ops.iter().any(|o| o.kind == Add && !js_trim(o.text).is_empty()));
        let mut hit = None;
        let previous = (old.as_slice(), old_end || new_end);
        let applied = check_new.then_some((new.as_slice(), new_end));
        for (rows, end) in std::iter::once(previous).chain(applied) {
            for (pos, part) in file.windows(rows.len()).enumerate() {
                if part == rows && (!end || pos + rows.len() == file.len()) {
                    if hit.is_some() {
                        return Err(cannot_apply());
                    }
                    hit = Some(pos..pos + rows.len());
                }
            }
        }
        let span = if let Some(span) = hit {
            span
        } else {
            missing = true;
            let Some(pos) = estimate(file, &old)? else { continue };
            pos..pos + old.len()
        };
        if span.start < cursor {
            return Err(cannot_apply());
        }
        out.extend(file[cursor..span.start].iter().copied().map(String::from));
        out.extend(new.into_iter().map(String::from));
        if span.end == file.len() && h.terminated() {
            out.push(String::new());
        }
        cursor = span.end;
    }
    out.extend(file[cursor..].iter().copied().map(String::from));
    Ok((!missing).then_some(out))
}

struct Edit {
    span: Range<usize>,
    rows: Vec<String>,
}

/// Each pass starts over from the immutable plan and must place every hunk.
fn edits(file: &[&str], hunks: &[Hunk<'_>], mut locate: impl FnMut(&[&str], &Hunk<'_>, usize) -> Option<Edit>) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut cursor = 0;
    for h in hunks {
        let edit = locate(file, h, cursor)?;
        out.extend(file[cursor..edit.span.start].iter().copied().map(String::from));
        out.extend(edit.rows);
        cursor = edit.span.end;
    }
    out.extend(file[cursor..].iter().copied().map(String::from));
    Some(out)
}

/// Pass 2. End marks permit the nearest exact occurrence, never a fuzzy one.
fn nearest(file: &[&str], h: &Hunk<'_>, cursor: usize) -> Option<Edit> {
    let old = h.old();
    let (pos, _) = file.windows(old.len()).enumerate().skip(cursor).filter(|(_, lines)| *lines == old)
        .min_by_key(|(pos, _)| h.hint.abs_diff(*pos as u64))?;
    let mut rows: Vec<_> = h.new_lines().into_iter().map(String::from).collect();
    if pos + old.len() == file.len() && h.terminated() {
        rows.push(String::new());
    }
    Some(Edit { span: pos..pos + old.len(), rows })
}

fn dots(line: &str) -> bool {
    matches!(js_trim(line), ".." | "..." | "...." | "…")
}

fn key(line: &str) -> String {
    let mut s: String = line.chars().filter(|&c| !js_space(c)).collect();
    s.truncate(s.trim_end_matches(';').len());
    s
}

// SequenceMatcher with no autojunk. Prefer the first longest common
// substring, and then do the same on both sides. Only the plan limits the
// depth of recursion: its lines are short, even for a 16-point path.
fn matching(a: &[u16], b: &[u16]) -> usize {
    let (mut size, mut ai, mut bi) = (0, 0, 0);
    let mut prev = vec![0; b.len() + 1];
    for (i, x) in a.iter().enumerate() {
        let mut diagonal = 0;
        for (j, y) in b.iter().enumerate() {
            let n = if x == y { diagonal + 1 } else { 0 };
            diagonal = std::mem::replace(&mut prev[j + 1], n);
            if n > size {
                (size, ai, bi) = (n, i + 1 - n, j + 1 - n);
            }
        }
    }
    if size == 0 {
        return 0;
    }
    size + matching(&a[..ai], &b[..bi]) + matching(&a[ai + size..], &b[bi + size..])
}

/// The two callers require either > 0.55 or >= 0.91. A long context line
/// which could not reach the threshold needs no character comparison.
fn similar(text: &str, file: &[&str], positions: impl Iterator<Item = usize>, naming: bool) -> Option<usize> {
    // The plan is ASCII. A lone surrogate in the reply cannot match it,
    // but must count as one UTF-16 unit when computing the similarity.
    let a: Vec<_> = key(&crate::json_text::readable(text)).encode_utf16().collect();
    let mut high = if naming { 0.55 } else { 0.91 };
    let mut best = None;
    for i in positions {
        let b: Vec<_> = key(file[i]).encode_utf16().collect();
        if a == b {
            return Some(i);
        }
        let shorter = a.len().min(b.len());
        let total = (a.len() + b.len()) as f64;
        if shorter < 4 || (2 * shorter) as f64 / total < high {
            continue;
        }
        let score = (2 * matching(&a, &b)) as f64 / total;
        if score > high || (!naming && best.is_none() && score == high) {
            high = score;
            best = Some(i);
        }
    }
    best
}

// Match ASCII identifiers, even when a digit or non-ASCII letter precedes
// them. Keep their offsets so that renames preserve punctuation verbatim.
fn words(mut text: &str) -> impl Iterator<Item = (usize, &str)> {
    let len = text.len();
    std::iter::from_fn(move || {
        let start = text.find(|c: char| c.is_ascii_alphabetic() || c == '_')?;
        text = &text[start..];
        let at = len - text.len();
        let end = text.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(text.len());
        let (word, rest) = text.split_at(end);
        text = rest;
        Some((at, word))
    })
}

// A conflicting name maps to None. A removed name that the context might
// silently restore is left out entirely.
type Names<'a> = HashMap<&'a str, Option<&'a str>>;

fn names<'a>(file: &[&'a str], h: &Hunk<'a>, span: &Range<usize>) -> Names<'a> {
    let mut map = Names::new();
    if !h.can_rename() {
        return map;
    }
    let near = span.start.saturating_sub(40)..file.len().min(span.end + 40);
    for op in h.ops.iter().filter(|op| op.kind == Keep && !dots(op.text)) {
        let left: Vec<_> = words(op.text).collect();
        if left.is_empty() {
            continue;
        }
        let Some(i) = similar(op.text, file, near.clone(), true) else { continue };
        let right: Vec<_> = words(file[i]).collect();
        if left.len() != right.len() {
            continue;
        }
        for ((_, a), (_, b)) in left.into_iter().zip(right) {
            if a != b {
                let name = map.entry(a).or_insert(Some(b));
                if *name != Some(b) {
                    *name = None;
                }
            }
        }
    }
    if !map.is_empty() {
        let ids = |kind| h.ops.iter().filter(|op| op.kind == kind)
            .flat_map(|op| words(op.text).map(|(_, word)| word)).collect::<HashSet<_>>();
        let (old, new) = (ids(Remove), ids(Add));
        map.retain(|source, dest| dest.is_none_or(|name| !old.contains(name) || new.contains(name) || old.contains(source)));
    }
    map
}

fn rename(line: &str, names: &Names<'_>, reject_conflicts: bool) -> Option<String> {
    let mut out = String::new();
    let mut copied = 0;
    for (i, word) in words(line) {
        match names.get(word) {
            Some(Some(value)) => {
                out.push_str(&line[copied..i]);
                out.push_str(value);
                copied = i + word.len();
            }
            Some(None) if reject_conflicts => return None,
            _ => (),
        }
    }
    out.push_str(&line[copied..]);
    Some(out)
}

// The canonical plan uses spaces alone. A tab in a model line can never
// be moved into a matching position by shifting it sideways.
fn delta(line: &str, target: &str) -> Option<isize> {
    (line.trim_start_matches(' ') == target.trim_start_matches(' ')).then_some(target.len() as isize - line.len() as isize)
}

fn shift(line: &str, by: isize) -> Option<String> {
    if by >= 0 {
        Some(" ".repeat(by as usize) + line)
    } else {
        let n = by.unsigned_abs();
        (line.len() - line.trim_start_matches(' ').len() >= n).then(|| line[n..].to_owned())
    }
}

#[derive(Default)]
struct Alignment {
    renamed: bool,
    terminated: bool,
}

/// Pass 3. Fit every deletion, skipping stale context as needed. For a
/// given indentation shift, one backwards pass finds the furthest end
/// reachable from each start. A tie takes the earlier context. Avoid a
/// recursive search over the model's potentially thousands of lines.
fn align(file: &[&str], h: &Hunk<'_>, cursor: usize, alignment: &mut Alignment) -> Option<Edit> {
    let first_deletion = h.ops.iter().find(|op| op.kind == Remove);
    let mut deltas = vec![0];
    for op in h.ops.iter().filter(|op| op.kind != Add) {
        for &line in file {
            if let Some(by) = delta(op.text, line) {
                if !deltas.contains(&by) {
                    deltas.push(by);
                }
            }
        }
    }

    let width = file.len() + 1;
    let mut best = None;
    for by in deltas {
        if first_deletion.is_some_and(|op| !file[cursor..].iter().any(|line| delta(op.text, line) == Some(by))) {
            continue;
        }
        if by < 0 && h.ops.iter().any(|op| op.kind == Add && shift(op.text, by).is_none()) {
            continue;
        }
        let mut end: Vec<_> = (0..width).map(Some).collect();
        let mut keep = vec![false; h.ops.len() * width];
        for (row, op) in h.ops.iter().enumerate().rev() {
            if op.kind == Add {
                continue;
            }
            for i in cursor..width {
                let matched = if i < file.len() && delta(op.text, file[i]) == Some(by) { end[i + 1] } else { None };
                if op.kind == Remove || (matched.is_some() && matched >= end[i]) {
                    end[i] = matched;
                    keep[row * width + i] = true;
                }
            }
        }
        let mut place = None;
        for (start, &end) in end.iter().enumerate().skip(cursor) {
            let Some(end) = end else { continue };
            let rank = (end - start, Reverse(h.hint.abs_diff(start as u64)), Reverse(start));
            if place.as_ref().is_none_or(|(score, _)| rank > *score) {
                place = Some((rank, start..end));
            }
        }
        if let Some((score, span)) = place.filter(|(rank, _)| best.as_ref().is_none_or(|(score, _, _, _)| rank > score)) {
            best = Some((score, span, by, keep));
            if by == 0 {
                break;
            }
        }
    }

    let (_, span, by, keep) = best?;
    if span.is_empty() {
        return None;
    }
    let map = names(file, h, &span);
    let mut rows = Vec::new();
    let mut pos = span.start;
    alignment.terminated = span.end == file.len();
    for (row, op) in h.ops.iter().enumerate() {
        match op.kind {
            Add => {
                let raw = shift(op.text, by)?;
                let text = rename(&raw, &map, false)?;
                alignment.renamed |= text != raw;
                alignment.terminated = span.end == file.len();
                rows.push(text);
            }
            Remove => pos += 1,
            Keep if keep[row * width + pos] => {
                rows.push(file[pos].to_owned());
                pos += 1;
                if pos == file.len() {
                    alignment.terminated = false;
                }
            }
            _ => (),
        }
    }
    Some(Edit { span, rows })
}

fn confirmations(context: &[Op<'_>], mut file: &[&str]) -> usize {
    let mut count = 0;
    for op in context.iter().filter(|op| !dots(op.text)) {
        let needle = key(op.text);
        if let Some(i) = file.iter().position(|line| key(line) == needle) {
            file = &file[i + 1..];
            count += 1;
        }
    }
    count
}

fn indent(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

fn body(line: &str) -> &str {
    line.trim_matches([' ', '\t']).trim_end_matches(';')
}

/// Pass 4a. Anchor a contiguous block of changed lines. A common prefix
/// translation must account for the indentation of every removed line.
fn changes_only(file: &[&str], h: &Hunk<'_>, cursor: usize) -> Option<Edit> {
    let removed: Vec<_> = h.ops.iter().filter(|op| op.kind == Remove).map(|op| op.text).collect();
    if removed.is_empty() {
        return insertions(file, h, cursor);
    }
    let first = h.ops.iter().position(|op| op.kind != Keep)?;
    let last = h.ops.iter().rposition(|op| op.kind != Keep)?;
    if h.ops[first..=last].iter().any(|op| op.kind == Keep) {
        return None;
    }
    let size = removed.len();
    let fits: Vec<_> = file.windows(size).enumerate().skip(cursor)
        .filter(|(_, part)| part.iter().zip(&removed).all(|(a, b)| body(a) == body(b)))
        .map(|(i, _)| i)
        .collect();
    let start = match fits.as_slice() {
        [] => return None,
        [only] => *only,
        _ => winner(fits.into_iter().map(|i| {
            let before = confirmations(&h.ops[..first], &file[cursor..i]);
            let after = confirmations(&h.ops[last + 1..], &file[i + size..]);
            (i, before + after + 1)
        }))?,
    };
    let span = start..start + size;
    let (from, to) = (indent(removed[0]), indent(file[start]));
    let same = from.bytes().rev().zip(to.bytes().rev()).take_while(|(a, b)| a == b).count();
    let (from, to) = (&from[..from.len() - same], &to[..to.len() - same]);
    for (line, actual) in removed.iter().zip(&file[span.clone()]) {
        if indent(line).strip_prefix(from)? != indent(actual).strip_prefix(to)? {
            return None;
        }
    }
    let map = names(file, h, &span);
    let mut rows = Vec::new();
    for op in h.ops.iter().filter(|op| op.kind == Add) {
        let text = if op.text.is_empty() { String::new() } else { to.to_owned() + op.text.strip_prefix(from)? };
        rows.push(rename(&text, &map, true)?);
    }
    Some(Edit { span, rows })
}

/// Pass 4b. Each addition must land at the same place when following
/// context from either direction. Dots never count toward the coverage.
fn insertions(file: &[&str], h: &Hunk<'_>, cursor: usize) -> Option<Edit> {
    let sites = |backwards: bool| {
        let mut at = if backwards { file.len() } else { cursor };
        let (mut tried, mut found, mut pending) = (0, 0, 0);
        let mut sites = Vec::new();
        for i in 0..h.ops.len() {
            let op = h.ops[if backwards { h.ops.len() - 1 - i } else { i }];
            if op.kind == Add {
                pending += 1;
            } else if !dots(op.text) {
                tried += 1;
                let pos = if backwards {
                    similar(op.text, file, (cursor..at).rev(), false)
                } else {
                    similar(op.text, file, at..file.len(), false)
                };
                if let Some(p) = pos {
                    found += 1;
                    sites.extend(std::iter::repeat_n(p + usize::from(backwards), pending));
                    pending = 0;
                    at = p + usize::from(!backwards);
                }
            }
        }
        if found == 0 || found * 2 < tried {
            return None;
        }
        sites.extend(std::iter::repeat_n(at, pending));
        if backwards {
            sites.reverse();
        }
        Some(sites)
    };
    let forward = sites(false)?;
    if forward != sites(true)? {
        return None;
    }
    let start = *forward.first()?;
    let mut end = start;
    let mut rows = Vec::new();
    for (at, op) in forward.into_iter().zip(h.ops.iter().filter(|op| op.kind == Add)) {
        rows.extend(file[end..at].iter().copied().map(String::from));
        rows.push(op.text.to_owned());
        end = at;
    }
    Some(Edit { span: start..end, rows })
}

/// Pass 5. A model may have copied some hunks with CRLF into an LF diff.
/// Read each one in isolation. Only an exact old block, uniquely located
/// by its informative lines alone, permits this last recovery.
fn single_hunk(file: &[&str], h: &Hunk<'_>, cursor: usize) -> Option<Edit> {
    let mut raw = format!("{}\n", h.header);
    for op in &h.ops {
        raw.push(match op.kind { Add => '+', Remove => '-', Keep => ' ' });
        raw.push_str(op.text);
        raw.push('\n');
        if op.end {
            raw.push_str(END);
            raw.push('\n');
        }
    }
    let text = logical_lines(&raw);
    let mut lines = text.split_terminator('\n');
    let local = parse_hunk(lines.next()?, &lines.collect::<Vec<_>>(), false)?;
    let old = local.old();
    let mut starts = file.windows(old.len()).enumerate().filter(|(_, rows)| {
        rows.iter().zip(&old).all(|(line, need)| {
            !need.bytes().any(|b| b.is_ascii_alphanumeric() || b == b'_')
                || js_trim(line) == js_trim(need).replace('\'', "\"")
        })
    });
    let (start, matched) = starts.next()?;
    if start < cursor || starts.next().is_some() || matched != old {
        return None;
    }
    let mut rows = Vec::new();
    for line in local.new_lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.contains('\r') {
            return None;
        }
        rows.push(line.to_owned());
    }
    Some(Edit { span: start..start + old.len(), rows })
}

fn change_key(text: &str) -> String {
    key(text).replace('"', "'")
}

fn take(counts: &mut HashMap<String, usize>, text: &str) -> bool {
    let Some(n) = counts.get_mut(text) else { return false };
    *n -= 1;
    if *n == 0 {
        counts.remove(text);
    }
    true
}

/// When the whole diff could not be aligned, check each new row against
/// the additions and each missing row against the removals. Unchanged rows
/// must survive in order. A row echoed on both sides can cancel itself.
fn accounts_for_changes(file: &[&str], lines: &[String], hunks: &[Hunk<'_>]) -> bool {
    let mut removed = HashMap::new();
    let mut added = HashMap::new();
    let ops = || hunks.iter().flat_map(|h| &h.ops);
    for op in ops() {
        match op.kind {
            Remove => {
                let mut text = op.text;
                if !file.contains(&text) {
                    let wanted = change_key(text);
                    let mut fits = file.iter().filter(|line| change_key(line) == wanted);
                    if let (Some(line), None) = (fits.next(), fits.next()) {
                        text = line;
                    }
                }
                *removed.entry(text.to_owned()).or_default() += 1;
            }
            Add => *added.entry(change_key(op.text)).or_default() += 1,
            Keep => (),
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < file.len() || j < lines.len() {
        if i < file.len() && j < lines.len() && file[i] == lines[j] {
            i += 1;
            j += 1;
        } else if j < lines.len() && take(&mut added, &change_key(&lines[j])) {
            j += 1;
        } else if i < file.len() && take(&mut removed, file[i]) {
            i += 1;
        } else {
            return false;
        }
    }
    let mut present = HashMap::new();
    for line in file {
        *present.entry((*line).to_owned()).or_default() += 1;
    }
    for op in ops().filter(|op| op.kind == Add) {
        if removed.contains_key(op.text) && take(&mut present, op.text) && take(&mut added, &change_key(op.text)) {
            take(&mut removed, op.text);
        }
    }
    added.is_empty() && removed.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{motion_plan, values::pretty_json, ErrorCode};

    const HEAD: &str = "--- a/motion.json\n+++ b/motion.json\n";
    const EDIT: &str = "@@\n-  \"cycles\": 1,\n+  \"cycles\": 3,";

    fn plan() -> String {
        pretty_json(&motion_plan::read(None).unwrap())
    }

    fn failure(answer: &str) -> String {
        let error = apply(&plan(), answer).unwrap_err();
        assert_eq!(error.code, Some(ErrorCode::EmptyResult));
        error.message
    }

    #[test]
    fn accepts_raw_and_fenced_replies_with_reasoning() {
        let before = plan();
        let expected = before.replace("\"cycles\": 1", "\"cycles\": 3");
        for answer in [
            format!("\u{feff}{HEAD}{EDIT}\n"),
            format!("Here is the change.\n  ``` diff\n{HEAD}{EDIT}\n  ```").replace('\n', "\r\n"),
            format!("> Reasoning ```diff\nbad\n``` Reasoned in 5 seconds\n```diff\n{HEAD}{EDIT}\n```"),
        ] {
            assert_eq!(apply(&before, &answer).unwrap(), expected);
        }
    }

    #[test]
    fn counts_utf16_units_before_extracting_the_diff() {
        let answer = format!("\n```diff\n{HEAD}{EDIT}\n```");
        let extra = 16_384 - answer.len();
        let padded = format!("{}{}{answer}", "🚀".repeat(extra / 2), " ".repeat(extra % 2));
        assert!(apply(&plan(), &padded).is_ok());
        assert!(failure(&(padded + " ")).contains("16,384"));
    }

    #[test]
    fn rejects_another_file_before_attempting_any_hunk() {
        for answer in [
            format!("{HEAD}{EDIT}\n{HEAD}{EDIT}"),
            format!("{HEAD}{EDIT}").replace("b/motion.json", "b/other.json"),
            format!("{HEAD}{EDIT}\n+++ b/motion.json"),
        ] {
            assert!(failure(&answer).contains("motion.json alone"));
        }
        assert!(failure("plain text").contains("no diff"));
        assert!(failure("```json\n{}\n```").contains("no diff"));
        assert!(failure(&format!("{HEAD}{EDIT}\0")).contains("could not apply"));
    }

    #[test]
    fn counts_are_hints_unless_the_git_header_has_an_index() {
        let changed = EDIT.replace("@@", "@@ -15,2 +15 @@");
        assert!(apply(&plan(), &format!("{GIT}\n{HEAD}{changed}")).is_ok());
        assert!(failure(&format!("{GIT}\nindex 1a..2b 100644\n{HEAD}{changed}")).contains("could not apply"));
        for header in ["@@ -0 +1 @@", "@@ -9007199254740992 +2 @@", "@@ -3, +4 @@"] {
            assert!(failure(&format!("{HEAD}{}", EDIT.replace("@@", header))).contains("could not apply"));
        }
    }

    #[test]
    fn a_complete_postimage_can_be_preserved_alongside_a_change() {
        let before = plan();
        let applied = "@@\n   \"y\": 50,\n-  \"size\": 30,\n+  \"size\": 42,\n   \"travel\": 18,";
        let after = apply(&before, &format!("{HEAD}{applied}\n{EDIT}")).unwrap();
        assert_eq!(after, before.replace("\"cycles\": 1", "\"cycles\": 3"));
    }

    #[test]
    fn a_gap_overlap_or_stale_removal_invalidates_the_whole_edit() {
        for hunk in [
            "@@\n   \"y\": 50,\n-  \"cycles\": 1,\n+  \"cycles\": 2,",
            "@@\n-  \"size\": 42,\n+  \"size\": 30,",
            "@@\n-  \"trail\": 9,\n+  \"trail\": 2,",
            EDIT,
        ] {
            assert!(failure(&format!("{HEAD}{EDIT}\n{hunk}")).contains("could not apply"));
        }
    }

    #[test]
    fn only_an_end_mark_can_disambiguate_two_identical_old_rows_by_hint() {
        let file = "[\n  50,\n  50,\n  70\n]";
        let diff = format!("{HEAD}@@ -3 +3 @@\n-  50,\n+  40,");
        assert!(apply(file, &diff).is_err());
        assert_eq!(apply(file, &format!("{diff}\n{END}")).unwrap(), "[\n  50,\n  40,\n  70\n]");
        assert!(apply(file, &format!("{diff}\n{END}\n{END}")).is_err());
    }

    #[test]
    fn only_a_literal_zero_count_uses_the_insertion_hint() {
        let file = "[\n  50,\n  50,\n  70\n]";
        let diff = format!("{HEAD}@@ -2,0 +3 @@\n-  50,\n+  40,\n{END}");
        assert_eq!(apply(file, &diff).unwrap(), "[\n  50,\n  40,\n  70\n]");
        assert_eq!(apply(file, &diff.replace("-2,0", "-2,00")).unwrap(), "[\n  40,\n  50,\n  70\n]");
    }

    #[test]
    fn an_embedded_end_mark_disables_fuzzy_placement() {
        let hunk = EDIT.replace("@@", "@@\n ..");
        assert!(failure(&format!("{HEAD}{hunk}\r{END}")).contains("could not apply"));
    }

    #[test]
    fn a_replacement_at_the_end_gets_a_newline_unless_marked() {
        let before = plan();
        let patch = format!("{HEAD}@@\n-}}\n+}}");
        assert_eq!(apply(&before, &patch).unwrap(), format!("{before}\n"));
        assert_eq!(apply(&before, &format!("{patch}\n{END}")).unwrap(), before);
    }

    #[test]
    fn a_discarded_git_header_does_not_set_the_remaining_line_endings() {
        let before = plan();
        let header = "--- a/motion.json\r\n+++ b/motion.json\n";
        let hunk = EDIT.replacen('\n', "\r\n", 1);
        let reply = format!("```diff\n\t\r{GIT}\n{header}{hunk}\n```");
        assert_eq!(apply(&before, &reply).unwrap(), before.replace("\"cycles\": 1", "\"cycles\": 3"));
    }

    #[test]
    fn a_shifted_hunk_can_infer_names_from_stale_context() {
        let before = plan();
        let hunks = "@@\n-  \"tilt\": 0,\n@@\n  \"tilts\": 5,\n+ \"tilts\": 9,\n- \"cycles\": 1,\n  \"trail\": 0,\n+ \"cycles\": 2,";
        let actual = apply(&before, &format!("{HEAD}{hunks}")).unwrap();
        let expected = before.replace("  \"cycles\": 1,\n", "").replace("\"tilt\": 0", "\"tilt\": 9")
            .replace("\"trail\": 0,", "\"trail\": 0,\n  \"cycles\": 2,");
        assert_eq!(actual, expected);
    }

    #[test]
    fn a_renamed_final_row_preserves_the_emitted_line_ending() {
        let before = plan();
        let hunks = "@@\n-  \"size\": 42,\n@@\n   \"sizes\": 40,\n-  \"points\": []\n-}\n+  \"sizes\": 22,\n+  \"points\": []\n+}";
        let changed = apply(&before, &format!("{HEAD}{hunks}")).unwrap();
        assert!(changed.ends_with("  \"size\": 22,\n  \"points\": []\n}\n"));
    }

    #[test]
    fn similarity_counts_a_stored_surrogate_half_as_one_unit() {
        let c = crate::json_text::stand_in(0xd800);
        assert_eq!(similar(&format!("12345{c}6"), &["123456"], 0..1, false), Some(0));
        assert_eq!(similar("12345🚀6", &["123456"], 0..1, false), None);
    }

    #[test]
    fn a_change_alone_can_match_through_tabs_and_semicolons() {
        let before = plan();
        let hunk = "@@\n not in the plan\n-\t\"cycles\": 1,;\n+\t\"cycles\": 3,";
        let actual = apply(&before, &format!("{HEAD}{hunk}")).unwrap();
        assert_eq!(actual, before.replace("\"cycles\": 1", "\"cycles\": 3"));
    }

    #[test]
    fn insertion_context_must_agree_from_both_directions() {
        let before = plan();
        let hunks = "@@\n-  \"tilt\": 0,\n   \"cycles\": 1,\n@@\n   \"cycles\": 1 ,\n+  \"tilt\": 9,\n   \"trail\": 0 ,";
        let after = apply(&before, &format!("{HEAD}{hunks}")).unwrap();
        assert_eq!(after, before.replace("  \"tilt\": 0,\n", "").replace("\"trail\":", "\"tilt\": 9,\n  \"trail\":"));
        let separated = hunks.replace("\"trail\": 0 ,", "\"effect\": \"none\" ,");
        assert!(apply(&before, &format!("{HEAD}{separated}")).is_err());
    }

    #[test]
    fn mixed_line_endings_can_be_recovered_per_hunk() {
        let before = plan();
        let first = "@@ -5,2 +5,2 @@\r\n-  \"size\": 42,\r\n+  \"size\": 30,\r\n   \"travel\": 18,\r\n";
        let second = "@@ -7,3 +7,3 @@\n   \"tilt\": 0,\n-  \"cycles\": 1,\n+  \"cycles\": 3,\n   \"trail\": 0,";
        let diff = format!("{HEAD}{first}{second}");
        let expected = before.replace("\"size\": 42", "\"size\": 30").replace("\"cycles\": 1", "\"cycles\": 3");
        assert_eq!(apply(&before, &diff).unwrap(), expected);
        assert!(apply(&before, &diff.replace("\"size\": 42", "\"size\": 43")).is_err());
    }
}
