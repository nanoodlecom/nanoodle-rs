//! Picture models that take the mask of an Inpaint step under a name of their
//! own. The picture that comes back has the size of the source, so no size and
//! no shape goes out with one.

use crate::model_rules::lookup;
use crate::video_jobs::is_set;
use serde_json::{Map, Value};

/// How such a model takes a mask.
#[derive(Clone, Copy)]
pub(crate) struct OwnMask {
    /// Black marks what to change, not white.
    pub is_black: bool,
    /// Settings that do not go with a mask.
    pub without: &'static [&'static str],
    /// It also needs this setting, with this value, and a switch for the mask.
    mode: Option<(&'static str, &'static str, &'static str)>,
}

const OWN_MASKS: &[(&str, OwnMask)] = &[
    ("ideogram/v4.5/edit", OwnMask { is_black: true, without: &[], mode: None }),
    ("ideogram/v4.6", OwnMask { is_black: true, without: &["background"], mode: None }),
    ("bria/fibo-2", OwnMask { is_black: false, without: &["fibo2_mode"], mode: Some(("fibo2_mode", "edit", "fibo2_masked_edit")) }),
];

/// None for a model that reads a mask as all others do.
pub(crate) fn own_mask(model: &str) -> Option<OwnMask> {
    lookup(OWN_MASKS, model)
}

impl OwnMask {
    /// The options of a step that give way to its mask: each with the value
    /// that is used, or None for the model's own.
    pub fn lost<'o>(&self, options: &'o Map<String, Value>) -> Vec<(&'static str, &'o Value, Option<&'static str>)> {
        let used = |key: &str| self.mode.filter(|(mode, ..)| *mode == key).map(|(_, value, _)| value);
        self.dropped().filter_map(|key| Some((key, options.get(key).filter(|value| is_set(value))?, used(key))))
            .filter(|(_, value, used)| used.is_none_or(|used| *value != used)).collect()
    }

    fn dropped(&self) -> impl Iterator<Item = &'static str> {
        std::iter::once("aspect_ratio").chain(self.without.iter().copied())
    }

    /// Put the mask into the body of a picture request, under the name that
    /// the model reads.
    pub fn name(&self, body: &mut Map<String, Value>, mask: Value) {
        self.dropped().for_each(|key| drop(body.shift_remove(key)));
        if let Some((key, value, switch)) = self.mode {
            body.insert(key.into(), value.into());
            body.insert(switch.into(), true.into());
        }
        body.insert("size".into(), "auto".into());
        body.insert("mask_url".into(), mask);
    }
}
