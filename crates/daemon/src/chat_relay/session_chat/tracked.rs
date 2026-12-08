//! A part of a chat that is written only when it changed:
//! read freely, changed only through [`Tracked::change`], which says so.
//! Shared between a chat and the copy a change is built on until one of
//! them changes it, so a copy costs nothing for a part it doesn't touch.

use std::ops::Deref;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub(super) struct Tracked<T> {
    value: Arc<T>,
    changed: bool,
}

impl<T: Clone> Tracked<T> {
    /// `value`, unchanged.
    pub fn new(value: T) -> Tracked<T> {
        Tracked { value: Arc::new(value), changed: false }
    }

    /// The value, to change: it counts as changed from now on.
    pub fn change(&mut self) -> &mut T {
        self.changed = true;
        Arc::make_mut(&mut self.value)
    }

    /// Whether it changed since this was last asked, and unchanged from now on.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }
}

impl<T> Deref for Tracked<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

#[cfg(test)]
mod tests {
    use super::Tracked;

    #[test]
    fn only_a_change_counts_and_a_copy_changes_apart() {
        let mut kept = Tracked::new(vec![1]);
        assert_eq!(kept.len(), 1);
        assert!(!kept.take_changed(), "read only");
        let mut copy = kept.clone();
        copy.change().push(2);
        assert!(copy.take_changed() && !copy.take_changed());
        assert_eq!((kept.as_slice(), copy.as_slice()), (&[1][..], &[1, 2][..]));
        assert!(!kept.take_changed());
    }
}
