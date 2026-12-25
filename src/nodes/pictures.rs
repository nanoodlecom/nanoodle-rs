//! Pictures in a request. NanoGPT has no upload: they travel inside a body of
//! limited size, beside each other and beside clips, sounds and long texts.

use crate::local_media::{fit_image_inline, model_image, Fitted, PictureLimit, INLINE_IMAGE_BUDGET};
use crate::media::{Sizes, MEDIA_INLINE_MAX};
use crate::nodes::model_of;
use crate::step::Step;
use crate::values::{has_prefix, json_bytes};
use crate::{ErrorCode, Event, NanoodleError, Node, Result};
use std::borrow::Cow;

/// A picture is not worth sending in fewer characters than this.
const MIN_PICTURE: usize = 16 * 1024;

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

/// Pictures as the step's model takes them, before they share the room in the
/// request.
pub(crate) fn model_pictures<'p>(step: &Step, node: &Node, pictures: &[Named<'p>]) -> Result<Vec<Option<Cow<'p, str>>>> {
    let limit = PictureLimit::of(step, node);
    pictures.iter().map(|&(url, what)| {
        let Some(url) = url else { return Ok(None) };
        let Some(made) = model_image(url, limit.as_ref())? else { return Ok(Some(url.into())) };
        let Fitted { url, from, to } = made;
        if from != to {
            step.warn(ErrorCode::ImageResized, format!(
                "{what} made smaller for {}, which takes no larger one: {}×{} instead of {}×{}", model_of(node), to.0, to.1, from.0, from.1
            ));
        }
        Ok(Some(url.into()))
    }).collect()
}

/// Send a request with pictures in it, as the step's model takes them. When
/// everything fits, they go out like that. Otherwise they are made to fit
/// into the room that the rest of the request leaves, each into the same
/// share of it.
///
/// `beside` is what the sound, clips and long texts beside them take, which
/// are never made smaller. `send` posts the request, once: it is only asked
/// again when the body was too large and nothing went out. `refused` can give
/// a better error when it cannot be made to fit.
pub(crate) fn send_pictures<T>(
    step: &Step,
    node: &Node,
    given: &[Named],
    beside: Sizes,
    send: impl Fn(Vec<Option<Cow<str>>>) -> Result<T>,
    refused: impl Fn(Option<NanoodleError>) -> Option<NanoodleError>,
) -> Result<T> {
    let other = beside.total();
    let drawn = model_pictures(step, node, given)?;
    let pictures: Vec<Named> = drawn.iter().zip(given).map(|(url, (_, what))| (url.as_deref(), *what)).collect();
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
    // Pictures can be made smaller, so they are only to blame when they have
    // most of the room.
    let no_room = || if other > INLINE_IMAGE_BUDGET / 2 { beside } else { Sizes { image: usize::MAX, ..beside } }.too_large();
    if share < MIN_PICTURE {
        let without_pictures = cause.clone().filter(|_| inline == 0);
        return Err(refused(cause).or(without_pictures).unwrap_or_else(no_room));
    }

    let mut urls = Vec::with_capacity(pictures.len());
    let mut changed = Vec::new();
    for &(url, what) in &pictures {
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
            let e = NanoodleError::with_code(
                ErrorCode::BodyTooLarge, "image is too large to send inline even after resizing (~4 MB max) — use a smaller image",
            );
            return Err(if alone { e } else { refused(Some(e)).unwrap_or_else(no_room) });
        };
        changed.push((what, fitted.from, fitted.to));
        urls.push(Some(fitted.url.into()));
    }
    for (what, from, to) in changed {
        if from == to {
            step.report(Event::NodeProgress { message: format!("{what} compressed to fit the ~4 MB send limit, still {}×{}", to.0, to.1) });
        } else {
            step.warn(ErrorCode::ImageResized, format!(
                "{what} made smaller to fit the ~4 MB send limit: {}×{} instead of {}×{}", to.0, to.1, from.0, from.1
            ));
        }
    }
    send(urls)
}

/// A picture as the step's model takes it when it is alone in a request.
pub(crate) fn picture_for_model(step: &Step, node: &Node, url: &str, what: &str) -> Result<String> {
    send_pictures(step, node, &[(Some(url), what)], Sizes::default(), |urls| Ok(urls.into_iter().flatten().collect()), |_| None)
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
