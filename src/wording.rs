//! What an English description in the catalog says where its row has no field
//! for it. nanoodle-js has patterns for this in `src/video-reference.mjs`.
//! The texts are given in lowercase, except to `enabled_name`.

use crate::source_shape::digits;
use crate::unset::js_space;

/// May the character stand in a word?
pub(crate) fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The places where a word starts with `start`, each as its start and end.
fn places<'t>(text: &'t str, start: &'t str) -> impl Iterator<Item = (usize, usize)> + 't {
    text.match_indices(start).map(|(at, found)| (at, at + found.len())).filter(|(at, _)| !text[..*at].ends_with(is_word))
}

/// Does a word start like this?
pub(crate) fn starts_word(text: &str, start: &str) -> bool {
    places(text, start).next().is_some()
}

/// Do these whole words stand in the text?
pub(crate) fn says(text: &str, words: &str) -> bool {
    places(text, words).any(|(_, end)| !text[end..].starts_with(is_word))
}

/// Does one sentence have a word that starts with one of `first`, and later
/// one that starts with one of `then`? With `whole`, that is the whole word.
pub(crate) fn follows(text: &str, first: &[&str], then: &[&str], whole: bool) -> bool {
    text.split('.').any(|sentence| {
        let Some(from) = first.iter().filter_map(|word| Some(places(sentence, word).next()?.1)).min() else { return false };
        then.iter().any(|word| places(sentence, word).any(|(at, end)| at >= from && !(whole && sentence[end..].starts_with(is_word))))
    })
}

/// Do reference images and start or end keyframes share a maximum?
pub(crate) fn joint_limit(text: &str) -> bool {
    text.split('.').filter_map(|sentence| sentence.split_once("images and ")).any(|(_, rest)| {
        let from = ["start", "end"].iter().filter_map(|word| Some(rest.find(word)? + word.len())).min();
        from.is_some_and(|from| places(rest, "share").any(|(at, end)| at >= from && !rest[end..].starts_with(is_word)))
    })
}

/// The number in "share a 9 image maximum".
pub(crate) fn shared_limit(text: &str) -> Option<usize> {
    places(text, "share a ").find_map(|(_, end)| text[end..end + digits(&text[end..])].parse().ok()).filter(|most| *most > 0)
}

/// The jobs in front of the first "mode": "image or extend" of "in image or
/// extend mode".
pub(crate) fn named_modes(text: &str) -> Option<&str> {
    let job_before = |end: usize| ["text", "image", "reference", "edit", "extend"].iter().find_map(|job| text[..end].strip_suffix(job)).map(str::len);
    text.match_indices(" mode").filter(|(at, mode)| !text[at + mode.len()..].starts_with(is_word)).find_map(|(end, _)| {
        let mut start = job_before(end)?;
        let earlier = |start: usize| ["/", " or ", " and "].iter().find_map(|link| job_before(text[..start].strip_suffix(link)?.len()));
        while let Some(before) = earlier(start) {
            start = before;
        }
        Some(&text[start..end])
    })
}

/// The number in "up to 3 images", "2-4 reference photos" or "one, two or
/// three clips".
pub(crate) fn most_files(text: &str) -> Option<usize> {
    const NUMBERS: [&str; 9] = ["two", "three", "four", "five", "six", "seven", "eight", "nine", "ten"];
    const FILES: [&str; 7] = ["image", "photo", "video", "clip", "file", "audio", "url"];
    let anywhere = ["up to", "–", "-"].iter().flat_map(|words| text.match_indices(words)).map(|(at, words)| at + words.len());
    let mut starts: Vec<usize> = anywhere.chain(places(text, "or").map(|(_, end)| end)).collect();
    starts.sort_unstable();
    starts.into_iter().find_map(|start| {
        let text = text[start..].trim_start_matches(js_space);
        let (number, mut rest) = match digits(text) {
            0 => NUMBERS.iter().zip(2..).find_map(|(word, number)| Some((number, text.strip_prefix(word)?)))?,
            length => (text[..length].parse().unwrap_or(usize::MAX), &text[length..]),
        };
        // Up to three words may stand between the number and what it counts.
        for _ in 0..4 {
            let next = rest.trim_start_matches(js_space);
            let is_file = |file: &&str| next.strip_prefix(*file).is_some_and(|rest| !rest.strip_prefix('s').unwrap_or(rest).starts_with(is_word));
            if next.len() == rest.len() {
                return None;
            }
            if FILES.iter().any(is_file) {
                return Some(number);
            }
            rest = next.trim_start_matches(|c| is_word(c) || c == '/');
            if rest.len() == next.len() {
                return None;
            }
        }
        None
    })
}

/// The number in "up to 5 images" or "up to 5 reference images".
pub(crate) fn most_images(text: &str) -> Option<usize> {
    places(text, "up to ").find_map(|(_, end)| {
        let (number, rest) = text[end..].split_at(digits(&text[end..]));
        let rest = rest.strip_prefix(' ')?;
        let rest = rest.strip_prefix("reference ").unwrap_or(rest).strip_prefix("images")?;
        number.parse().ok().filter(|_| !rest.starts_with(is_word))
    })
}

/// The name after the first "Enable" that has one. This text is as it stands
/// in the catalog, because the name is one of its keys.
pub(crate) fn enabled_name(text: &str) -> Option<&str> {
    places(text, "Enable ").find_map(|(_, end)| {
        let name = &text[end..];
        Some(&name[..name.find(|c| !is_word(c)).unwrap_or(name.len())]).filter(|name| !name.is_empty())
    })
}

/// Does the model animate somebody from a reference picture that has to be
/// there: "a clip with one reference photo"?
pub(crate) fn asks_for_photo(text: &str) -> bool {
    const PHOTOS: [&str; 3] = ["reference photo", "reference image", "reference picture"];
    let has_whole = |text: &str, word: &str| places(text, word).map(|(_, end)| end).find(|end| !text[*end..].starts_with(is_word));
    let asks = text.split(['.', ';']).any(|part| {
        let start = ["using", "with"].iter().filter_map(|word| has_whole(part, word)).min();
        start.is_some_and(|start| PHOTOS.iter().any(|words| places(part, words).any(|(at, _)| at >= start)))
    });
    let is_optional = |sentence: &str| sentence.split_once("optional ").is_some_and(|(_, rest)| starts_word(rest, "image"));
    asks && !text.split('.').any(is_optional)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the patterns of nanoodle-js say of the same texts.
    #[test]
    fn texts_are_read_like_the_patterns_of_the_reference() {
        for (text, most) in [
            ("up to 30 reference images", Some(30)), ("2–4 photos", Some(4)), ("2-4 clips", Some(4)), ("one, two or three files", Some(3)),
            ("up to 2 https image urls", Some(2)), ("up to 9 a b c images", Some(9)), ("up to 9 a b c d images", None), ("up to 9images", None),
            ("exactly 6 images", None), ("up to 5 imagery", None), ("for 5 images", None), ("up to a, or 4 clips", Some(4)), ("", None),
        ] {
            assert_eq!(most_files(text), most, "{text}");
        }
        for (text, most) in [("takes up to 5 images", Some(5)), ("up to 7 reference images.", Some(7)), ("up to 7 big images", None), ("up to images", None)] {
            assert_eq!(most_images(text), most, "{text}");
        }
        for (text, modes) in [
            ("only in image or extend mode", Some("image or extend")), ("reference/edit mode only", Some("reference/edit")),
            ("the mode. text and image mode", Some("text and image")), ("edit modes", None), ("extended mode", None), ("", None),
        ] {
            assert_eq!(named_modes(text), modes, "{text}");
        }
        assert!(follows("the first frame counts as a reference", &["first"], &["reference"], true));
        assert!(!follows("the first frame. a reference", &["first"], &["reference"], true));
        assert!(!follows("a reference, then the first frame", &["first"], &["reference"], true));
        assert!(!follows("the first of the referenced", &["first"], &["reference"], true));
        assert!(joint_limit("images and start or end keyframes share a maximum of 6"));
        assert!(!joint_limit("images and the end frame are shared"));
        assert!(starts_word("it extends a clip", "extend") && !starts_word("to coextend", "extend"));
        assert!(says("https links", "https") && !says("publicly", "public"));
        assert!(asks_for_photo("animates a face with a single reference photo.") && asks_for_photo("optional audio, using one reference photo"));
        for text in [
            "with a prompt. one reference photo", "without a reference photo", "using a reference image or an optional image", "a reference photo with it",
            "optional audio, using one reference image",
        ] {
            assert!(!asks_for_photo(text), "{text}");
        }
    }
}
