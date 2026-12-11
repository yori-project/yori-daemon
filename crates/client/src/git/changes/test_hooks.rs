//! Tests only (the `test-hooks` feature): a [`Changes`] read built field by
//! field, for a test's fixtures, starting from [`Changes::default`].
//!
//! A real read holds together what a discard relies on: each listed file's
//! work-tree facts under its path in `work_ids`, a diff's `whole` mark for
//! the patch a cut ended in, `cut` with it, and every name as the read held
//! it. A read built here holds only what its test sets, and takes every
//! name as exact (UTF-8). A [`Discard`](super::Discard) or a
//! [`ListWrite`](super::ListWrite) made from one is the test's
//! responsibility.

use super::{Changes, Compare, WorkTree};
use crate::git::Status;
use crate::git::diff::FileDiff;
use crate::git::facts::Facts;
use std::collections::BTreeMap;

impl Changes {
    /// Its status, to set.
    pub fn status_mut(&mut self) -> &mut Status {
        &mut self.status
    }

    /// What it compares, to set.
    pub fn compare_mut(&mut self) -> &mut Compare {
        &mut self.compare
    }

    /// Its staged changes, to set.
    pub fn staged_mut(&mut self) -> &mut Vec<FileDiff> {
        &mut self.staged
    }

    /// Its changes not staged, to set.
    pub fn unstaged_mut(&mut self) -> &mut Vec<FileDiff> {
        &mut self.unstaged
    }

    /// The branch it compares against, to set.
    pub fn base_mut(&mut self) -> &mut Option<String> {
        &mut self.base
    }

    /// The branch's changes, to set.
    pub fn branch_mut(&mut self) -> &mut Vec<FileDiff> {
        &mut self.branch
    }

    /// What the git menu needs to know, to set.
    pub fn facts_mut(&mut self) -> &mut Facts {
        &mut self.facts
    }

    /// Its unmerged files, to set.
    pub fn conflicts_mut(&mut self) -> &mut Vec<FileDiff> {
        &mut self.conflicts
    }

    /// Whether its output was cut.
    pub fn set_cut(&mut self, cut: bool) {
        self.cut = cut;
    }

    /// Each listed file's work-tree facts, to set.
    pub fn work_ids_mut(&mut self) -> &mut BTreeMap<String, WorkTree> {
        &mut self.work_ids
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::diff::{self, FileDiff};

    /// A patch of `path` with nothing in it.
    fn patch(path: &str) -> FileDiff {
        FileDiff {
            path: path.into(),
            from: None,
            change: diff::Change::Modified,
            old_id: None,
            new_id: None,
            mode: None,
            binary: false,
            hunks: Vec::new(),
            whole: true,
        }
    }

    #[test]
    fn a_test_builds_a_read_field_by_field_and_reads_it_back() {
        let mut changes = Changes::default();
        changes.status_mut().branch = Some("main".into());
        *changes.compare_mut() = Compare::Branch;
        changes.staged_mut().push(patch("staged.txt"));
        changes.unstaged_mut().push(patch("notes.txt"));
        *changes.base_mut() = Some("main".into());
        changes.branch_mut().push(patch("branch.txt"));
        changes.facts_mut().first_commit = true;
        changes.conflicts_mut().push(patch("both.txt"));
        changes.set_cut(true);
        changes.work_ids_mut().insert("notes.txt".into(), WorkTree::Gone);
        assert_eq!(changes.status().branch.as_deref(), Some("main"));
        assert_eq!(changes.compare(), &Compare::Branch);
        assert_eq!(changes.staged()[0].path, "staged.txt");
        assert_eq!(changes.unstaged()[0].path, "notes.txt");
        assert_eq!(changes.base(), Some("main"));
        assert_eq!(changes.branch()[0].path, "branch.txt");
        assert!(changes.facts().first_commit);
        assert_eq!(changes.conflicts()[0].path, "both.txt");
        assert!(changes.cut());
        assert_eq!(changes.work_ids()["notes.txt"], WorkTree::Gone);
        assert!(changes.names_exactly("notes.txt"), "every name taken as exact");
    }
}
