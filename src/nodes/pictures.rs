//! Pictures in a request. NanoGPT has no upload: they travel inside a body of
//! limited size, beside each other and beside clips, sounds and long texts.

use crate::local_media::{drawn_for_models, fit_image_inline, INLINE_IMAGE_BUDGET};
use crate::media::MEDIA_INLINE_MAX;
use crate::step::Step;
use crate::values::{has_prefix, json_bytes};
use crate::{ErrorCode, Event, NanoodleError, Result};
use std::borrow::Cow;

/// A picture is not worth sending in fewer characters than this.
const MIN_PICTURE: usize = 16 * 1024;
const ALONE_TOO_LARGE: &str = "image is too large to send inline even after resizing (~4 MB max) — use a smaller image";

/// A picture for a request, when the step has it, and what messages call it.
pub(crate) type Named<'a> = (Option<&'a str>, &'a str);

/// The characters that a file takes in a request. A link takes next to none.
pub(crate) fn inline_length(url: &str) -> usize {
    if has_prefix(url, "data:") { url.len() } else { 0 }
}

/// The bytes that a text takes in a request.
pub(crate) fn text_length(text: &str) -> usize {
    json_bytes(&text.into()).len()
}

/// The most characters that each picture may have when they have to share the
/// room that `other` leaves. One that needs less than an equal part leaves the
/// rest to the others. None when all fit as they are.
fn equal_share(mut lengths: Vec<usize>, other: usize) -> Option<usize> {
    let Some(mut room) = INLINE_IMAGE_BUDGET.checked_sub(other) else { return Some(0) };
    lengths.retain(|length| *length > 0);
    lengths.sort_unstable();
    for (index, length) in lengths.iter().enumerate() {
        let share = room / (lengths.len() - index);
        if *length > share {
            return Some(share);
        }
        room -= length;
    }
    None
}

fn too_large(message: &str) -> NanoodleError {
    NanoodleError::with_code(ErrorCode::BodyTooLarge, message)
}

/// Send a request with pictures in it. They go out as they are when
/// everything fits. Otherwise the originals are made to fit into the room
/// that the rest of the request leaves, each into the same share of it.
///
/// `other` is what the sound, clips and long texts beside them take, which
/// are never made smaller. `send` posts the request, once: it is only asked
/// again when the body was too large and nothing went out. `refused` can give
/// a better error when it cannot be made to fit.
pub(crate) fn send_pictures<T>(
    step: &Step,
    pictures: &[Named],
    other: usize,
    send: impl Fn(Vec<Option<Cow<str>>>) -> Result<T>,
    refused: impl Fn(Option<NanoodleError>) -> Option<NanoodleError>,
) -> Result<T> {
    let lengths: Vec<usize> = pictures.iter().map(|(url, _)| url.map_or(0, inline_length)).collect();
    let inline: usize = lengths.iter().sum();
    let as_they_are = || pictures.iter().map(|(url, _)| url.map(Cow::from)).collect();
    let Some(share) = equal_share(lengths.clone(), other) else { return send(as_they_are()) };

    // A little more than the room still fits when the rest is short.
    let mut cause = None;
    if lengths.iter().all(|length| *length <= INLINE_IMAGE_BUDGET) && (inline == 0 || inline + other <= MEDIA_INLINE_MAX) {
        match send(as_they_are()) {
            // This is our own check of the size. What NanoGPT answers has another code.
            Err(e) if e.code == Some(ErrorCode::BodyTooLarge) => cause = Some(e),
            done => return done,
        }
    }
    let no_room = || too_large(
        "the files of this step are too large to send in one request (~4 MB limit) — use fewer, smaller or shorter ones, or hosted links",
    );
    if share < MIN_PICTURE {
        let without_pictures = cause.clone().filter(|_| inline == 0);
        return Err(refused(cause).or(without_pictures).unwrap_or_else(no_room));
    }

    let mut urls = Vec::with_capacity(pictures.len());
    let mut changed = Vec::new();
    for (url, what) in pictures {
        let Some(large) = url.filter(|url| inline_length(url) > share) else {
            urls.push(url.map(Cow::from));
            continue;
        };
        // A picture that is alone in a request is what is wrong with it.
        let alone = share >= INLINE_IMAGE_BUDGET;
        let fitted = match fit_image_inline(large, share) {
            Err(e) if !alone && e.code == Some(ErrorCode::BodyTooLarge) => return Err(refused(Some(e.clone())).unwrap_or(e)),
            fitted => fitted?,
        };
        let Some(fitted) = fitted else {
            let e = too_large(ALONE_TOO_LARGE);
            return Err(if alone { e } else { refused(Some(e)).unwrap_or_else(no_room) });
        };
        changed.push((what, fitted.from, fitted.to));
        urls.push(Some(fitted.url.into()));
    }
    changed.into_iter().for_each(|(what, from, to)| tell_fitted(step, what, from, to));
    send(urls)
}

fn tell_fitted(step: &Step, what: &str, from: (u32, u32), to: (u32, u32)) {
    if from == to {
        step.report(Event::NodeProgress { message: format!("{what} compressed to fit the ~4 MB send limit, still {}×{}", to.0, to.1) });
    } else {
        step.warn(ErrorCode::ImageResized, format!(
            "{what} made smaller to fit the ~4 MB send limit: {}×{} instead of {}×{}", to.0, to.1, from.0, from.1
        ));
    }
}

/// A picture as a chat model can read it, small enough to be alone in a
/// request.
pub(crate) fn picture_for_model(step: &Step, url: String, what: &str) -> Result<String> {
    let url = drawn_for_models(&url)?.unwrap_or(url);
    if inline_length(&url) <= INLINE_IMAGE_BUDGET {
        return Ok(url);
    }
    let fitted = fit_image_inline(&url, INLINE_IMAGE_BUDGET)?.ok_or_else(|| too_large(ALONE_TOO_LARGE))?;
    tell_fitted(step, what, fitted.from, fitted.to);
    Ok(fitted.url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_picture_leaves_its_part_of_the_room_to_the_others() {
        let beside = INLINE_IMAGE_BUDGET - 4_400_000;
        assert_eq!(equal_share(vec![6_000_000, 0, 400_000, 5_000_000], beside), Some(2_000_000));
        assert_eq!(equal_share(vec![400_000, 4_000_000], beside), None);
        assert_eq!(equal_share(vec![400_000, 4_000_001], beside), Some(4_000_000));
        assert_eq!(equal_share(vec![0], INLINE_IMAGE_BUDGET), None);
        assert_eq!(equal_share(vec![0], INLINE_IMAGE_BUDGET + 1), Some(0));
        assert_eq!(text_length("\"ä\n"), 8);
    }
}
