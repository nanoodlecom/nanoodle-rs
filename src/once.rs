//! What several steps of a run need and one of them makes.

use crate::stop;
use crate::Result;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

/// Values by name, each made once. The lock of a value is held while it is
/// made. A step that is stopped leaves nothing, and the next in line makes it.
pub(crate) struct Once<T>(Mutex<HashMap<String, Slot<T>>>);

type Slot<T> = Arc<Mutex<Option<T>>>;

impl<T> Default for Once<T> {
    fn default() -> Self {
        Once(Mutex::default())
    }
}

impl<T: Clone> Once<T> {
    pub fn get(&self, name: String, make: impl FnOnce() -> T) -> Result<T> {
        let slot = self.0.lock().unwrap_or_else(PoisonError::into_inner).entry(name).or_default().clone();
        let mut value = stop::current().lock(&slot)?;
        if let Some(made) = &*value {
            return Ok(made.clone());
        }
        let made = make();
        if stop::current().check().is_ok() {
            *value = Some(made.clone());
        }
        Ok(made)
    }

    /// Is one of them being made?
    #[cfg(test)]
    pub fn is_at_work(&self) -> bool {
        self.0.lock().unwrap().values().any(|slot| slot.try_lock().is_err())
    }
}
