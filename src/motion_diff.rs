//! The in-memory, one-file subset of Patchling used by Motion director.
//! See docs/SPEC-motion-diff.md. All positions refer to the original plan.
//! No partial result, file access, execution, or second request on failure.

use crate::step::empty_result;
use crate::unset::{js_space, js_trim};
use crate::{NanoodleError, Result};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

const GIT: &str = "diff --git a/motion.json b/motion.json";
const END: &str = "\\ No newline at end of file";
/// What Patchling takes for blank in a diff.
const BLANKS: [char; 6] = [' ', '\t', '\r', '\n', '\u{b}', '\u{c}'];

fn cannot_apply() -> NanoodleError {
    empty_result("Motion director could not apply this edit. Try a smaller change.")
}

/// The caller supplies the canonical plan and validates the resulting JSON.
pub(crate) fn apply(plan: &str, answer: &str) -> Result<String> {
    if crate::motion_plan::too_long(answer) {
        return Err(empty_result("Motion director needs a text reply of at most 16,384 characters. Try a smaller change."));
    }
    let (diff, closed) = extract(answer);
    if js_trim(&diff).is_empty() {
        return Err(empty_result("Motion director returned no diff. Ask for a specific change."));
    }
    if !one_file(&diff) {
        return Err(empty_result("Motion director needs a diff for motion.json alone."));
    }
    if diff.contains('\0') {
        return Err(cannot_apply());
    }

    let hunks = parse(&diff, closed).ok_or_else(cannot_apply)?;
    let file: Vec<_> = plan.split('\n').collect();
    if let Some(lines) = exact(&file, &hunks)? {
        return Ok(lines.join("\n"));
    }
    if diff.split(['\n', '\r']).any(|line| line == END) {
        return Err(cannot_apply());
    }
    let mut edits: Vec<Edit> = Vec::new();
    for h in &hunks {
        let cursor = edits.last().map_or(0, |edit| edit.span.end);
        edits.push(drifted(&file, h, cursor).ok_or_else(cannot_apply)?);
    }
    Ok(write(&file, edits).join("\n"))
}

// If any header uses LF, a CR in another row is data.
fn mixed(text: &str) -> bool {
    text.contains('\r') && text.split_inclusive('\n').any(|line| {
        line.ends_with('\n') && line.rsplit('\r').next().unwrap().split(['\u{2028}', '\u{2029}'])
            .any(|s| ["diff --git ", "--- ", "@@", "*** Begin Patch"].iter().any(|start| s.starts_with(start)))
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

/// The diff, and whether the answer itself closes the last fence. An open one may have been cut off.
fn extract(answer: &str) -> (String, bool) {
    let answer = js_trim(answer);
    let wrapped;
    let fenced = answer.contains("```");
    let text = if (answer.starts_with("diff --git ") || answer.starts_with("--- ")) && !fenced {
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
    (diff, fenced && indent.is_none())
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

type Row<'a> = (Kind, &'a str);

struct Hunk<'a> {
    /// Index of the line that the header names.
    hint: Option<usize>,
    rows: Vec<Row<'a>>,
    /// An end mark on the last old line, and on the last new one.
    old_end: bool,
    new_end: bool,
    /// The first and the last row that is no context.
    first: usize,
    last: usize,
}

fn without<'a>(rows: &[Row<'a>], kind: Kind) -> Vec<&'a str> {
    rows.iter().filter(|row| row.0 != kind).map(|row| row.1).collect()
}

fn only<'a>(rows: &[Row<'a>], kind: Kind) -> Vec<&'a str> {
    rows.iter().filter(|row| row.0 == kind).map(|row| row.1).collect()
}

impl<'a> Hunk<'a> {
    fn old(&self) -> Vec<&'a str> {
        without(&self.rows, Add)
    }

    fn removed(&self) -> Vec<&'a str> {
        only(&self.rows, Remove)
    }

    fn added(&self) -> Vec<&'a str> {
        only(&self.rows, Add)
    }

    /// Whether context stands between its changes.
    fn is_split(&self) -> bool {
        self.rows[self.first..=self.last].iter().any(|row| row.0 == Keep)
    }

    /// The line of each row when all old lines stand one below the other. An
    /// added row has the line that it goes before.
    fn in_order(&self, mut start: usize) -> Vec<Option<usize>> {
        self.rows.iter().map(|row| {
            let at = start;
            start += usize::from(row.0 != Add);
            Some(at)
        }).collect()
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

/// The line hint, and how many old and new lines the hunk should have. Some(None) without numbers.
fn parse_header(header: &str) -> Option<Option<(usize, u64, u64)>> {
    if header.trim_end_matches(BLANKS) == "@@" || header.starts_with("@@ @@") {
        return Some(None);
    }
    let (ranges, _) = header.strip_prefix("@@ -")?.split_once(" @@")?;
    let (a, b) = ranges.split_once(" +")?;
    let ((start, old), (_, new)) = (coordinate(a)?, coordinate(b)?);
    // Only the literal ",0" means the position after the given line. A plan
    // is far shorter than the limit, which keeps sums in range.
    let hint = if a.ends_with(",0") { start } else { start.saturating_sub(1) };
    Some(Some((hint.min(1 << 20) as usize, old, new)))
}

fn parse_hunk<'a>(header: &str, mut lines: &[&'a str], indexed: bool, open_end: bool) -> Option<Hunk<'a>> {
    let numbers = parse_header(header)?;
    while let [rest @ .., ""] = lines {
        lines = rest;
    }
    let mut rows: Vec<Row> = Vec::with_capacity(lines.len());
    let (mut old_end, mut new_end) = (false, false);
    for (i, &line) in lines.iter().enumerate() {
        if line == END {
            if i == 0 || matches!(lines[i - 1], "" | END) {
                return None;
            }
            let kind = rows.last()?.0;
            old_end |= kind != Add;
            new_end |= kind != Remove;
            continue;
        }
        let row = match line.as_bytes().first() {
            None => (Keep, ""), // an editor can strip the space of an empty context line
            Some(b' ') => (Keep, &line[1..]),
            Some(b'-') => (Remove, &line[1..]),
            Some(b'+') => (Add, &line[1..]),
            _ => return None,
        };
        if (old_end && row.0 != Add) || (new_end && row.0 != Remove) {
            return None;
        }
        rows.push(row);
    }
    let first = rows.iter().position(|row| row.0 != Keep)?;
    let last = rows.iter().rposition(|row| row.0 != Keep)?;
    let count = |kind| rows.iter().filter(|row| row.0 != kind).count() as u64;
    let (old, new) = (count(Add), count(Remove));
    if old == 0 {
        return None;
    }
    if let Some((_, want_old, want_new)) = numbers {
        let cut = open_end && last + 1 == rows.len() && want_old >= old && want_new >= new && want_old - old != want_new - new;
        if cut || (indexed && (want_old, want_new) != (old, new)) {
            return None;
        }
    }
    Some(Hunk { hint: numbers.map(|(hint, ..)| hint), rows, old_end, new_end, first, last })
}

/// A lone carriage return, or a line that is replaced by itself with another
/// end, makes each carriage return in the diff a part of its line.
fn keeps_returns(diff: &str) -> bool {
    if diff.split('\r').skip(1).any(|rest| !rest.starts_with('\n')) {
        return true;
    }
    let (mut removed, mut added) = (HashSet::new(), HashSet::new());
    for line in diff.split('\n') {
        let (own, other) = match line.as_bytes().first() {
            Some(b'-') => (&mut removed, &added),
            Some(b'+') => (&mut added, &removed),
            Some(b'@') => {
                removed.clear();
                added.clear();
                continue;
            }
            _ => continue,
        };
        let text = line[1..].to_owned();
        let twin = text.strip_suffix('\r').map_or_else(|| format!("{text}\r"), str::to_owned);
        if other.contains(&twin) {
            return true;
        }
        own.insert(text);
    }
    false
}

fn parse(diff: &str, closed: bool) -> Option<Vec<Hunk<'_>>> {
    let bare = |line| str::strip_suffix(line, '\r').unwrap_or(line);
    let keep = keeps_returns(diff);
    let lines: Vec<_> = diff.split('\n').map(|line| if keep { line } else { bare(line) }).collect();
    let (headers, rows) = lines.split_at(lines.iter().position(|line| line.starts_with("@@"))?);
    let git = headers.iter().any(|line| bare(line) == GIT);
    if !git && headers.iter().any(|line| line.contains(GIT)) {
        return None; // spaces in front make it text outside the edit
    }
    let indexed = git && headers.iter().any(|line| line.starts_with("index ") && !line.bytes().any(|b| b.is_ascii_uppercase()));
    let mut groups = rows.chunk_by(|_, next| !next.starts_with("@@")).peekable();
    let mut hunks = Vec::new();
    while let Some(group) = groups.next() {
        hunks.push(parse_hunk(bare(group[0]), &group[1..], indexed, groups.peek().is_none() && !closed)?);
    }
    Some(hunks)
}

/// Where a block of lines stands, from a line on.
fn places(file: &[&str], block: &[&str], from: usize) -> Vec<usize> {
    file.windows(block.len()).enumerate().skip(from).filter(|(_, part)| *part == block).map(|(i, _)| i).collect()
}

/// An edit of some lines of the original plan.
struct Edit {
    span: Range<usize>,
    rows: Vec<String>,
}

fn write(file: &[&str], edits: Vec<Edit>) -> Vec<String> {
    let mut out = Vec::new();
    let mut cursor = 0;
    for edit in edits {
        out.extend(file[cursor..edit.span.start].iter().copied().map(String::from));
        out.extend(edit.rows);
        cursor = edit.span.end;
    }
    out.extend(file[cursor..].iter().copied().map(String::from));
    out
}

/// Where a hunk that fits nowhere would stand. Its votes only constrain the
/// ordering of hunks, never authorize a replacement.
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
    let votes: Vec<_> = file.windows(old.len()).map(|rows| rows.iter().zip(old).filter(|(a, b)| a == b).count()).collect();
    let most = votes.iter().copied().max().unwrap_or(0);
    let mut best = (0..votes.len()).filter(|&i| most > 0 && votes[i] == most);
    let place = best.next();
    // When all lines fit, only an end mark contradicts them.
    if gap || best.next().is_some() || most == old.len() {
        return Err(cannot_apply());
    }
    Ok(place)
}

/// Whether the file already has the added lines there. The span holds the old lines of these rows.
fn is_there(file: &[&str], rows: &[Row<'_>], span: &Range<usize>) -> bool {
    let new = without(rows, Remove);
    let overlaps = |i: usize| i < span.end && i + new.len() > span.start && (i < span.start || i + new.len() > span.end);
    if rows.iter().any(|row| row.0 == Add) && places(file, &new, 0).into_iter().any(overlaps) {
        return true;
    }
    if rows.iter().any(|row| row.0 == Remove) {
        return false;
    }
    // Lines at an edge of the hunk have no context beyond them.
    let above = rows.iter().take_while(|row| row.0 == Add).count();
    let below = rows.iter().rev().take_while(|row| row.0 == Add).count();
    (above > 0 && file[..span.start].ends_with(&new[..above])) || (below > 0 && file[span.end..].starts_with(&new[new.len() - below..]))
}

/// Pass 1. Match complete hunks, including those that are in the file already.
/// Check for ambiguity on both sides and for crossed hunks even after a miss.
fn exact(file: &[&str], hunks: &[Hunk<'_>]) -> Result<Option<Vec<String>>> {
    let mut edits = Vec::new();
    let mut cursor = 0;
    let mut missing = false;
    for h in hunks {
        let mut rows = h.rows.as_slice();
        let mut old = h.old();
        let new = without(rows, Remove);
        let mut hits = places(file, &old, 0);
        if h.old_end || h.new_end {
            hits.retain(|i| i + old.len() == file.len());
        }
        let mut done = Vec::new();
        if h.first > 0 && h.last + 1 < rows.len() && (old != new || h.old_end != h.new_end) {
            done = places(file, &new, 0);
            done.retain(|i| !h.new_end || i + new.len() == file.len());
        }
        if h.hint.is_none() && hits.iter().chain(&done).any(|&i| i >= cursor) {
            hits.retain(|&i| i >= cursor);
            done.retain(|&i| i >= cursor);
        }
        if hits.len() + done.len() > 1 {
            return Err(cannot_apply());
        }
        // Models copy blank lines that are past the end of the file.
        while hits.is_empty() && done.is_empty() && !h.old_end && old.len() > 1 {
            let [rest @ .., (Keep, text)] = rows else { break };
            if !text.trim_matches(BLANKS).is_empty() {
                break;
            }
            rows = rest;
            old.pop();
            if file.ends_with(&old) {
                hits.push(file.len() - old.len());
            }
        }
        let span = if let Some(&start) = hits.first() {
            let span = start..start + old.len();
            if is_there(file, rows, &span) {
                return Err(cannot_apply());
            }
            span
        } else if let Some(&start) = done.first() {
            start..start + new.len()
        } else {
            missing = true;
            let old = h.old();
            let Some(start) = estimate(file, &old)? else { continue };
            start..start + old.len()
        };
        if span.start < cursor {
            return Err(cannot_apply());
        }
        cursor = span.end;
        edits.push(Edit { span, rows: without(rows, Remove).into_iter().map(String::from).collect() });
    }
    Ok((!missing).then(|| write(file, edits)))
}

fn dots(line: &str) -> bool {
    matches!(js_trim(line), ".." | "..." | "...." | "…")
}

fn key(line: &str) -> String {
    let mut s: String = line.chars().filter(|&c| !js_space(c)).collect();
    s.truncate(s.trim_end_matches(';').len());
    s
}

fn indent(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

fn body(line: &str) -> &str {
    line.trim_matches([' ', '\t']).trim_end_matches(';')
}

/// Whether the line has a letter or a digit.
fn telling(line: &str) -> bool {
    line.bytes().any(|b| b.is_ascii_alphanumeric())
}

/// The line without what its words are.
fn shape(line: &str) -> String {
    let line = body(line);
    let mut out = String::new();
    let mut copied = 0;
    for (i, word) in words(line) {
        out.push_str(&line[copied..i]);
        out.push('\0');
        copied = i + word.len();
    }
    out + &line[copied..]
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

const SAME_NAMES: f64 = 0.55;
const SAME_LINE: f64 = 0.91;

/// How much of both lines matches. 0 when that cannot be as much as the least.
fn alike(text: &str, line: &str, least: f64) -> f64 {
    // The plan is ASCII. A lone surrogate in the reply cannot match it,
    // but must count as one UTF-16 unit when computing the similarity.
    let a: Vec<_> = key(&crate::json_text::readable(text)).encode_utf16().collect();
    let b: Vec<_> = key(line).encode_utf16().collect();
    if a == b {
        return 1.0;
    }
    let shorter = a.len().min(b.len());
    let total = (a.len() + b.len()) as f64;
    if shorter < 4 || (2 * shorter) as f64 / total < least {
        return 0.0;
    }
    (2 * matching(&a, &b)) as f64 / total
}

/// The line that is most alike, the first of several.
fn closest(text: &str, file: &[&str], places: impl Iterator<Item = usize>, least: f64) -> Option<(usize, f64)> {
    let mut best: Option<(usize, f64)> = None;
    for i in places {
        let score = alike(text, file[i], least);
        if best.is_none_or(|(_, high)| score > high) {
            best = Some((i, score));
        }
        if score == 1.0 {
            break;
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

/// A word, whether it has quotes, and whether it is a key. A key and a value
/// can have the same word, but different names.
type Use<'a> = (&'a str, bool, bool);

fn uses(text: &str) -> impl Iterator<Item = (usize, Use<'_>)> {
    words(text).map(move |(at, word)| {
        let rest = &text[at + word.len()..];
        let quote = text[..at].chars().next_back().filter(|c| matches!(c, '"' | '\'' | '`'));
        let inside = quote.and_then(|c| rest.strip_prefix(c));
        let tail = inside.unwrap_or(rest).trim_start_matches([' ', '\t']).strip_prefix(':');
        (at, (word, inside.is_some(), tail.is_some_and(|s| !s.starts_with(':'))))
    })
}

fn uses_in<'a>(lines: &[&'a str]) -> HashSet<Use<'a>> {
    lines.iter().flat_map(|line| uses(line)).map(|(_, found)| found).collect()
}

/// What replaces the start of an added line, so that the old rows get the indentation of their lines.
struct Shift<'a> {
    from: &'a str,
    to: &'a str,
}

impl<'a> Shift<'a> {
    const NONE: Self = Shift { from: "", to: "" };

    fn between(rows: &[&'a str], lines: &[&'a str]) -> Option<Self> {
        let first = rows.iter().position(|row| !body(row).is_empty()).unwrap_or(0);
        let (from, to) = (indent(rows[first]), indent(lines[first]));
        let same = from.bytes().rev().zip(to.bytes().rev()).take_while(|(a, b)| a == b).count();
        let (from, to) = (&from[..from.len() - same], &to[..to.len() - same]);
        rows.iter().zip(lines).filter(|(row, _)| !body(row).is_empty()).all(|(row, line)| {
            indent(row).strip_prefix(from).is_some_and(|rest| indent(line).strip_prefix(to) == Some(rest))
        }).then_some(Shift { from, to })
    }

    fn apply(&self, text: &str) -> Option<String> {
        if text.is_empty() {
            return Some(String::new());
        }
        text.strip_prefix(self.from).map(|rest| self.to.to_owned() + rest)
    }
}

/// The line of each row, None for context without one, and how far the added lines move sideways.
struct Place<'a> {
    at: Vec<Option<usize>>,
    shift: Shift<'a>,
}

/// Pass 2a. The one place where the old lines differ from the file only in
/// what they call one or two things.
fn under_names<'a>(file: &[&'a str], h: &Hunk<'a>, cursor: usize) -> Option<Place<'a>> {
    if h.rows.iter().all(|row| row.0 != Keep) {
        return None;
    }
    let old: Vec<_> = h.rows.iter().filter(|row| row.0 != Add).collect();
    let texts = h.old();
    let mut found = None;
    for (start, part) in file.windows(old.len()).enumerate().skip(cursor) {
        let mut names = HashMap::new();
        let mut same = false;
        let fits = old.iter().zip(part).all(|((kind, text), line)| {
            if body(text) == body(line) {
                same |= telling(text);
            } else if *kind == Remove || file.iter().any(|l| body(l) == body(text)) || shape(text) != shape(line) {
                return false;
            }
            words(text).zip(words(line)).all(|((_, a), (_, b))| a == b || *names.entry(a).or_insert(b) == b)
        });
        if !fits || !same || names.len() > 2 {
            continue;
        }
        let Some(shift) = Shift::between(&texts, part) else { continue };
        if found.is_some() {
            return None;
        }
        found = Some((start, names, shift));
    }
    let (start, names, shift) = found?;
    if h.is_split() && !h.added().iter().any(|text| words(text).any(|(_, word)| names.contains_key(word))) {
        return None;
    }
    Some(Place { at: h.in_order(start), shift })
}

fn confirmations(context: &[Row<'_>], mut file: &[&str]) -> usize {
    let mut count = 0;
    for (_, text) in context.iter().filter(|row| !dots(row.1)) {
        let needle = key(text);
        if let Some(i) = file.iter().position(|line| key(line) == needle) {
            file = &file[i + 1..];
            count += 1;
        }
    }
    count
}

/// Whether the context tells of another point of the path, and no line of it
/// speaks for this place.
fn other_point(file: &[&str], h: &Hunk<'_>, span: &Range<usize>) -> bool {
    let depth = |i: usize| indent(file[i]).len();
    let here = depth(span.start);
    let mut elsewhere = false;
    for (k, (kind, text)) in h.rows.iter().enumerate() {
        if *kind != Keep || !telling(text) || dots(text) {
            continue;
        }
        let needle = key(text);
        let hits: Vec<_> = (0..file.len()).filter(|&i| key(file[i]) == needle).collect();
        let is_above = k < h.first;
        let near = hits.iter().any(|&i| if is_above {
            i < span.start && span.start - i <= 2 * (h.first - k) + 3
        } else {
            i >= span.end && i + 1 - span.end <= 2 * (k - h.last) + 3
        });
        let ends = |head: usize| (head + 1..span.start).any(|i| {
            depth(i) < here && depth(i) <= depth(head) && !matches!(file[i].trim_matches([' ', ',']), "]" | "}")
        });
        match hits[..] {
            [head] if is_above && head < span.start && (!near || depth(head) < here) && ends(head) => elsewhere = true,
            _ if near => return false,
            _ => (),
        }
    }
    elsewhere
}

/// Whether more old lines fit away from there, where the removed ones are
/// only similar. Then those have changed. The start can lie before the file.
fn changed_elsewhere(file: &[&str], h: &Hunk<'_>, start: isize) -> bool {
    let old: Vec<_> = h.rows.iter().filter(|row| row.0 != Add).collect();
    let bodies: Vec<_> = file.iter().map(|line| body(line)).collect();
    let mut fits: HashMap<isize, usize> = HashMap::new();
    for (j, (_, text)) in old.iter().enumerate().filter(|(_, row)| telling(row.1)) {
        for i in (0..file.len()).filter(|&i| bodies[i] == body(text)) {
            *fits.entry(i as isize - j as isize).or_default() += 1;
        }
    }
    let is_near = |i: isize| (i - start).unsigned_abs() < old.len();
    let here = fits.iter().filter(|(i, _)| is_near(**i)).map(|(_, n)| *n).max().unwrap_or(0);
    fits.iter().any(|(&i, &n)| {
        n > here && !is_near(i) && old.iter().zip(i..).all(|((kind, text), at)| {
            *kind == Keep || usize::try_from(at).ok().and_then(|at| file.get(at)).is_some_and(|line| alike(text, line, SAME_NAMES) > SAME_NAMES)
        })
    })
}

/// Pass 2b. Anchor a contiguous block of changed lines by those that it removes.
fn by_removed<'a>(file: &[&'a str], h: &Hunk<'a>, cursor: usize) -> Option<Place<'a>> {
    if h.is_split() {
        return None;
    }
    let removed = h.removed();
    let size = removed.len();
    let bodies = |lines: &[&'a str]| lines.iter().map(|line| body(line)).collect::<Vec<_>>();
    let mut best = Vec::new();
    let mut high = 0;
    for i in places(&bodies(file), &bodies(&removed), cursor) {
        let score = confirmations(&h.rows[..h.first], &file[cursor..i]) + confirmations(&h.rows[h.last + 1..], &file[i + size..]);
        if score > high {
            high = score;
            best.clear();
        }
        if score == high {
            best.push(i);
        }
    }
    if best.len() > 1 {
        best.retain(|&i| file[i..].starts_with(&removed)); // the same indentation decides
    }
    let [start] = best[..] else { return None };
    let span = start..start + size;
    let shift = Shift::between(&removed, &file[span.clone()])?;
    if changed_elsewhere(file, h, start as isize - h.first as isize) || other_point(file, h, &span) {
        return None;
    }
    let mut at = vec![None; h.rows.len()];
    let mut next = start;
    for k in h.first..=h.last {
        at[k] = Some(next);
        next += usize::from(h.rows[k].0 == Remove);
    }
    // Context counts where it stands right beside the change.
    for (k, i) in (0..h.first).rev().zip((0..start).rev()).take_while(|&(k, i)| h.rows[k].1 == file[i]) {
        at[k] = Some(i);
    }
    for (k, i) in (h.last + 1..h.rows.len()).zip(span.end..file.len()).take_while(|&(k, i)| h.rows[k].1 == file[i]) {
        at[k] = Some(i);
    }
    Some(Place { at, shift })
}

/// Pass 2c. Each added line has to go to the same place, whether the context
/// is followed down or up. Dots never count toward the coverage.
fn by_context<'a>(file: &[&'a str], h: &Hunk<'a>, cursor: usize) -> Option<Place<'a>> {
    let contexts = h.old().iter().filter(|text| !dots(text)).count();
    // At least half of the lines of a long hunk have to find a line of their own.
    if contexts > 2 * (file.len() - cursor) {
        return None;
    }
    let follow = |up: bool| {
        let mut at = vec![None; h.rows.len()];
        let mut edge = if up { file.len() } else { cursor };
        let mut pending = Vec::new();
        let mut found = 0;
        for i in 0..h.rows.len() {
            let k = if up { h.rows.len() - 1 - i } else { i };
            let (kind, text) = h.rows[k];
            if kind == Add {
                pending.push(k);
            } else if !dots(text) {
                let best = if up {
                    closest(text, file, (cursor..edge).rev(), SAME_LINE)
                } else {
                    closest(text, file, edge..file.len(), SAME_LINE)
                };
                if let Some((place, _)) = best.filter(|(_, score)| *score >= SAME_LINE) {
                    found += 1;
                    at[k] = Some(place);
                    for add in pending.drain(..) {
                        at[add] = Some(place + usize::from(up));
                    }
                    edge = place + usize::from(!up);
                }
            }
        }
        for add in pending {
            at[add] = Some(edge);
        }
        (found > 0 && 2 * found >= contexts).then_some(at)
    };
    let (down, up) = (follow(false)?, follow(true)?);
    // One of the lines right beside has to hold an added line in place.
    let is_held = |k: usize| {
        let above = h.rows[..k].iter().rposition(|row| row.0 == Keep);
        let below = h.rows[k..].iter().position(|row| row.0 == Keep).map(|i| k + i);
        let holds = |beside: Option<usize>, offset| beside.is_some_and(|i| down[i].is_some() && down[i] == up[i] && down[i].map(|n| n + offset) == down[k]);
        holds(above, 1) || holds(below, 0)
    };
    if (0..h.rows.len()).any(|k| h.rows[k].0 == Add && (down[k] != up[k] || !is_held(k))) {
        return None;
    }
    if changed_elsewhere(file, h, down[h.first]? as isize - h.first as isize) {
        return None;
    }
    Some(Place { at: down, shift: Shift::NONE })
}

/// Whether the added lines are between or beside their context already, each
/// block of several on its own.
fn is_between(file: &[&str], h: &Hunk<'_>, span: &Range<usize>) -> bool {
    let bodies: Vec<_> = file.iter().map(|line| body(line)).collect();
    h.rows.chunk_by(|a, b| a.0 == b.0).filter(|block| block[0].0 == Add).all(|block| {
        let block: Vec<_> = block.iter().map(|row| body(row.1)).collect();
        block.len() > 1 && block.iter().any(|text| telling(text))
            && places(&bodies, &block, span.start.saturating_sub(block.len())).first().is_some_and(|&i| i <= span.end)
    })
}

/// Whether the numbers point to lines that are nearly the same, away from the place that was found.
fn named_elsewhere(file: &[&str], h: &Hunk<'_>, start: isize) -> bool {
    let Some(hint) = h.hint else { return false };
    let old = h.old();
    file.windows(old.len()).enumerate().filter(|(i, _)| i.abs_diff(hint) <= 3).any(|(i, part)| {
        let pairs = || old.iter().zip(part);
        (i as isize - start).unsigned_abs() > old.len()
            && pairs().any(|(text, line)| telling(text) && shape(text) == shape(line))
            && pairs().all(|(text, line)| alike(text, line, SAME_NAMES) > SAME_NAMES)
    })
}

/// The line of the file for each old row, from the changes outwards.
fn pairs(file: &[&str], h: &Hunk<'_>, at: &[Option<usize>]) -> Vec<Option<usize>> {
    let mut found: Vec<_> = h.rows.iter().zip(at).map(|(row, &i)| i.filter(|_| row.0 == Remove)).collect();
    for up in [false, true] {
        // Going up, `expected` is the line below the one that comes next.
        let mut expected = None;
        let mut reach = 3;
        for i in 0..h.rows.len() {
            let k = if up { h.rows.len() - 1 - i } else { i };
            let (kind, text) = h.rows[k];
            if kind != Keep {
                expected = at[k].map(|n| n + usize::from(!up && kind == Remove));
                reach = 3;
                continue;
            }
            let Some(edge) = expected else { continue };
            if found[k].is_none() {
                found[k] = at[k].filter(|n| (n + usize::from(up)).abs_diff(edge) <= reach);
            }
            if found[k].is_none() && telling(text) {
                let best = if up {
                    closest(text, file, (edge.saturating_sub(reach + 1)..edge).rev(), SAME_NAMES)
                } else {
                    closest(text, file, edge..file.len().min(edge + reach + 1), SAME_NAMES)
                };
                found[k] = best.filter(|(_, score)| *score > SAME_NAMES).map(|(i, _)| i);
            }
            match found[k] {
                Some(n) => (expected, reach) = (Some(n + usize::from(!up)), 3),
                None => reach += 1,
            }
        }
    }
    found
}

type Names<'a> = HashMap<Use<'a>, &'a str>;

/// What the file calls the words of the added lines. None when that is not certain.
fn names<'a>(file: &[&'a str], h: &Hunk<'a>, at: &[Option<usize>]) -> Option<Names<'a>> {
    let mut called: HashMap<Use, HashSet<&str>> = HashMap::new();
    let mut kept = HashSet::new();
    for ((kind, text), line) in h.rows.iter().zip(pairs(file, h, at)) {
        let Some(line) = line.filter(|_| *kind != Add).map(|i| file[i]) else { continue };
        let here: Vec<_> = uses(text).map(|(_, word)| word).collect();
        let there: Vec<_> = uses(line).map(|(_, word)| word).collect();
        if *kind == Remove && body(text) == body(line) {
            kept.extend(here.iter().copied());
        }
        if here.len() == there.len() {
            for (word, name) in here.into_iter().zip(there) {
                called.entry(word).or_default().insert(name.0);
            }
        } else {
            for word in here.into_iter().filter(|word| there.contains(word)) {
                called.entry(word).or_default().insert(word.0);
            }
        }
    }
    let added = h.added();
    let all = |lines: &[&'a str]| uses_in(lines).into_iter().map(|word| word.0).collect::<HashSet<_>>();
    let (old, removed, new) = (all(&h.old()), all(&h.removed()), all(&added));
    let present = uses_in(file);
    let mut names = Names::new();
    for word in uses_in(&added) {
        if !old.contains(word.0) || kept.contains(&word) {
            continue;
        }
        let (found, still) = match called.get(&word) {
            Some(found) => (found.clone(), present.contains(&word)),
            // Another use of the word can tell.
            None => (called.iter().filter(|(other, _)| other.0 == word.0).flat_map(|(_, found)| found).copied().collect(),
                present.iter().any(|other| other.0 == word.0)),
        };
        if found.len() > 1 {
            return None;
        }
        match found.into_iter().next() {
            // A name that the edit itself removes is no new name.
            Some(name) if name == word.0 || (removed.contains(name) && !new.contains(name)) => (),
            Some(name) if !still => _ = names.insert(word, name),
            None if still => (),
            _ => return None,
        }
    }
    Some(names)
}

fn rename(line: &str, names: &Names<'_>) -> String {
    let mut out = String::new();
    let mut copied = 0;
    for (i, word) in uses(line) {
        if let Some(name) = names.get(&word) {
            out.push_str(&line[copied..i]);
            out.push_str(name);
            copied = i + word.0.len();
        }
    }
    out + &line[copied..]
}

/// Pass 2. Place a hunk by what it changes, where the lines around it may be wrong.
fn drifted(file: &[&str], h: &Hunk<'_>, cursor: usize) -> Option<Edit> {
    let old = h.old();
    let literal = h.hint.filter(|&i| file.get(i..).is_some_and(|rest| rest.starts_with(&old)));
    let (place, names) = if let Some(start) = literal {
        (Place { at: h.in_order(start), shift: Shift::NONE }, Names::new())
    } else {
        let adds_only = h.rows.iter().all(|row| row.0 != Remove);
        let is_held = |row: &Row| row.0 == Keep && telling(row.1);
        if adds_only || (is_held(&h.rows[0]) && is_held(h.rows.last()?)) {
            let stands = |block: &[&str]| file.windows(block.len()).any(|part| part.iter().zip(block).all(|(a, b)| body(a) == body(b)));
            if stands(&without(&h.rows, Remove)) && !stands(&old) {
                return None;
            }
        }
        let locate = if adds_only { by_context } else { by_removed };
        let place = under_names(file, h, cursor).or_else(|| locate(file, h, cursor))?;
        if named_elsewhere(file, h, place.at[h.first]? as isize - h.first as isize) {
            return None;
        }
        let names = names(file, h, &place.at)?;
        (place, names)
    };
    let start = place.at[h.first].filter(|&start| start >= cursor)?;
    let mut end = start;
    let mut rows: Vec<(Kind, String)> = Vec::new();
    for (&(kind, text), at) in h.rows.iter().zip(&place.at) {
        if kind == Keep {
            continue;
        }
        let at = (*at)?;
        rows.extend(file[end..at].iter().map(|line| (Keep, (*line).to_owned()))); // what stands between the changes
        end = at;
        if kind == Remove {
            rows.push((Remove, file[end].to_owned()));
            end += 1;
        } else {
            rows.push((Add, rename(&place.shift.apply(text)?, &names)));
        }
    }
    if literal.is_none() {
        let mut held = h.rows.iter().zip(&place.at).filter(|(row, _)| row.0 == Keep).filter_map(|(_, at)| *at);
        let low = held.next();
        let high = held.last().or(low);
        let around = start.min(low.unwrap_or(start))..end.max(high.map_or(end, |i| i + 1));
        let context = |lines: Range<usize>| file[lines].iter().map(|line| (Keep, *line));
        let all: Vec<_> = context(around.start..start).chain(rows.iter().map(|(kind, text)| (*kind, text.as_str())))
            .chain(context(end..around.end)).collect();
        if is_there(file, &all, &around) || (rows.iter().all(|row| row.0 != Remove) && is_between(file, h, &around)) {
            return None;
        }
    }
    Some(Edit { span: start..end, rows: rows.into_iter().filter(|row| row.0 != Remove).map(|row| row.1).collect() })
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
        let changed = EDIT.replace("@@", "@@ -15,2 +15,2 @@");
        assert!(apply(&plan(), &format!("{GIT}\n{HEAD}{changed}")).is_ok());
        assert!(failure(&format!("{GIT}\nindex 1a..2b 100644\n{HEAD}{changed}")).contains("could not apply"));
        // Here the numbers count a row that is not there.
        assert!(failure(&format!("{GIT}\n{HEAD}{}", EDIT.replace("@@", "@@ -15,2 +15 @@"))).contains("could not apply"));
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
    fn neither_a_number_nor_an_end_mark_picks_one_of_two_identical_rows() {
        let file = "[\n  50,\n  50,\n  70\n]";
        for range in ["-2 +2", "-3 +3", "-2,0 +3", "-2,00 +3"] {
            let diff = format!("{HEAD}@@ {range} @@\n-  50,\n+  40,");
            assert!(apply(file, &diff).is_err());
            assert!(apply(file, &format!("{diff}\n{END}")).is_err());
            assert!(apply(file, &format!("{diff}\n{END}\n{END}")).is_err());
        }
        let diff = format!("{HEAD}@@\n-  50,\n+  40,\n   70");
        assert_eq!(apply(file, &diff).unwrap(), "[\n  50,\n  40,\n  70\n]");
    }

    #[test]
    fn only_a_literal_zero_count_names_the_line_behind() {
        for (range, hint) in [("-2,0 +3", 2), ("-2,00 +3", 1), ("-2 +3", 1), ("-0,0 +1", 0)] {
            assert_eq!(parse_header(&format!("@@ {range} @@ text")).unwrap().unwrap().0, hint);
        }
        for bare in ["@@", "@@ \t", "@@ @@", "@@ @@ text"] {
            assert!(parse_header(bare).unwrap().is_none());
        }
        for odd in ["@@@", "@@ text", "@@ -1 @@", "@@ +1 @@", "@@ -1 +1", "@@-1 +1 @@"] {
            assert!(parse_header(odd).is_none());
        }
    }

    #[test]
    fn an_embedded_end_mark_disables_fuzzy_placement() {
        let hunk = EDIT.replace("@@", "@@\n ..");
        assert!(failure(&format!("{HEAD}{hunk}\r{END}")).contains("could not apply"));
    }

    #[test]
    fn the_line_end_behind_the_last_row_does_not_matter() {
        let before = plan();
        let patch = format!("{HEAD}@@\n-}}\n+}}");
        for answer in [patch.clone(), format!("{patch}\n{END}"), patch.replace("-}", &format!("-}}\n{END}"))] {
            assert_eq!(apply(&before, &answer).unwrap(), before);
        }
        assert!(failure(&format!("{HEAD}{EDIT}\n{END}")).contains("could not apply"));
    }

    #[test]
    fn a_git_header_behind_spaces_is_an_edit_beside_the_diff() {
        let before = plan();
        let header = "--- a/motion.json\r\n+++ b/motion.json\n";
        let hunk = EDIT.replacen('\n', "\r\n", 1);
        let reply = format!("```diff\n{header}{hunk}\n```");
        assert_eq!(apply(&before, &reply).unwrap(), before.replace("\"cycles\": 1", "\"cycles\": 3"));
        assert!(failure(&reply.replace("diff\n", &format!("diff\n\t\r{GIT}\n"))).contains("could not apply"));
    }

    #[test]
    fn a_last_hunk_that_lost_rows_is_cut_off() {
        let size = "@@ -5,4 +5,5 @@\n-  \"size\": 42,\n+  \"size\": 30,";
        assert!(failure(&format!("{HEAD}{size}")).contains("could not apply"));
        assert!(failure(&format!("```diff\n{HEAD}{size}")).contains("could not apply"));
        assert!(apply(&plan(), &format!("{HEAD}{size}\n{EDIT}")).unwrap().contains("\"size\": 30"));
        // The fence shows that the answer is whole, and that only the numbers are wrong.
        assert!(apply(&plan(), &format!("```diff\n{HEAD}{size}\n```")).unwrap().contains("\"size\": 30"));
    }

    #[test]
    fn context_tells_how_the_plan_calls_things() {
        let before = plan();
        let edit = |hunk: &str| apply(&before, &format!("{HEAD}@@\n{hunk}"));
        let kept = "   \"glow\": \"none\",\n-  \"points\": []\n+  \"glow\": \"stars\",\n+  \"points\": []\n }";
        assert_eq!(edit(kept).unwrap(), before.replace("  \"points\"", "  \"effect\": \"stars\",\n  \"points\""));
        // A key and a value can have the same word.
        let both = "   \"drift\": \"drift\",\n-  \"x\": 50,\n+  \"x\": 40,\n+  \"note\": \"drift\",\n   \"y\": 50,";
        assert_eq!(edit(both).unwrap(), before.replace("\"x\": 50,", "\"x\": 40,\n  \"note\": \"drift\","));
        // The row beside the change tells the name, also where another name looks more alike.
        // motion_plan then refuses the repeated setting.
        let last = "@@\n-  \"size\": 42,\n@@\n   \"sizes\": 40,\n-  \"points\": []\n-}\n+  \"sizes\": 22,\n+  \"points\": []\n+}";
        let twice = apply(&before, &format!("{HEAD}{last}")).unwrap();
        assert!(twice.contains("  \"tilt\": 0,") && twice.ends_with("  \"tilt\": 22,\n  \"points\": []\n}"), "{twice}");
        // A removed line has to be in the plan.
        assert!(edit("-  \"tilt\": 0,\n@@\n  \"tilts\": 5,\n+ \"tilts\": 9,\n- \"cycles\": 1,\n  \"trail\": 0,\n+ \"cycles\": 2,").is_err());
        assert!(edit("   \"trail\": 0,\n-  \"glow\": \"none\",\n+  \"glow\": \"stars\",\n   \"points\": []").is_err());
    }

    #[test]
    fn added_rows_are_not_added_again() {
        let before = plan();
        let edit = |hunk: &str| apply(&before, &format!("{HEAD}@@\n{hunk}"));
        // With rows on both sides it is clear that the edit is made. Otherwise the plan can want the row twice.
        let again = "   \"x\": 50,\n+  \"y\": 50,";
        assert_eq!(edit(&format!("{again}\n   \"size\": 42,")).unwrap(), before);
        assert!(edit(again).is_err());
        assert!(edit(&again.replace("50,\n", "50 ,\n")).is_err());
        assert!(edit("   \"xs\": 50,\n+  \"y\": 50,\n+  \"size\": 42,\n   \"travel\": 18,").is_err());
    }

    #[test]
    fn an_added_row_is_held_by_the_row_beside_it() {
        for stale in ["   \"note\": 1,", " ", " ["] {
            assert!(apply(&plan(), &format!("{HEAD}@@\n   \"y\": 50,\n{stale}\n+  \"note\": 2,")).is_err());
        }
    }

    #[test]
    fn a_removed_row_goes_to_the_point_that_the_context_names() {
        let value = serde_json::json!({"path": "custom", "points": [[0, 50, 20], [20, 60, 20], [40, 50, 20]]});
        let before = pretty_json(&motion_plan::read(Some(&value)).unwrap());
        let edit = "@@\n       40,\n       51,\n-      20\n+      25\n     ]";
        let after = apply(&before, &format!("{HEAD}{edit}")).unwrap();
        assert!(after.ends_with("      40,\n      50,\n      25\n    ]\n  ]\n}"));
        assert!(apply(&before, &format!("{HEAD}{}", edit.replace("40", "41"))).is_err());
        // The row that should go has another value there. The same row in the next point is not meant.
        let gone = "@@ -14,3 +14,2 @@\n       0,\n-      60,\n       20";
        assert!(apply(&before, &format!("{HEAD}{gone}")).is_err());
    }

    #[test]
    fn similarity_counts_a_stored_surrogate_half_as_one_unit() {
        let c = crate::json_text::stand_in(0xd800);
        assert!(alike(&format!("12345{c}6"), "123456", SAME_LINE) >= SAME_LINE);
        assert!(alike("12345🚀6", "123456", SAME_LINE) < SAME_LINE);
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
        // A row that only gets another end shows that the ends are meant as they are.
        let same = "@@\n   \"trail\": 0,\n-  \"effect\": \"none\",\n+  \"effect\": \"none\",\r\n+  \"note\": 1,\r\n";
        assert_eq!(apply(&before, &format!("{HEAD}{same}")).unwrap(), before.replace("\"none\",", "\"none\",\r\n  \"note\": 1,"));
    }
}
