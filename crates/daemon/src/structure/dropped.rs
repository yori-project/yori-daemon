//! The sessions whose entry left the structure file's contents (unshared,
//! ended, or forgotten as the daemon started) since a write took that in.
//! A write carries what the file last read or written held for each
//! session it writes, so one of these back before that write lands would
//! regain what its old entry had; the write leaves out what it carried for
//! these first.

use std::collections::{BTreeMap, BTreeSet};

/// Each session dropped, by when it was noted.
#[derive(Debug, Default)]
pub struct Dropped {
    sessions: BTreeMap<u64, u64>,
    noted: u64,
}

impl Dropped {
    /// Session `id`'s entry went.
    pub fn note(&mut self, id: u64) {
        self.noted += 1;
        self.sessions.insert(id, self.noted);
    }

    /// Every session noted so far, and the mark to give
    /// [`Dropped::written`] once a write has taken them in.
    pub fn noted(&self) -> (BTreeSet<u64>, u64) {
        (self.sessions.keys().copied().collect(), self.noted)
    }

    /// A write that took in those noted up to `mark` landed: they are
    /// forgotten, and any noted again since are kept for the next.
    pub fn written(&mut self, mark: u64) {
        self.sessions.retain(|_, noted| *noted > mark);
    }
}

#[cfg(test)]
mod tests {
    use super::Dropped;

    #[test]
    fn a_session_noted_again_after_a_write_took_it_in_is_kept_for_the_next() {
        let mut dropped = Dropped::default();
        dropped.note(7);
        dropped.note(8);
        let (noted, mark) = dropped.noted();
        assert_eq!(noted, [7, 8].into());
        dropped.note(7);
        dropped.written(mark);
        assert_eq!(dropped.noted().0, [7].into(), "noted again while the write was made");
        let (_, mark) = dropped.noted();
        dropped.written(mark);
        assert!(dropped.noted().0.is_empty());
    }
}
