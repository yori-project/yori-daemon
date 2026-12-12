//! Which files and hunks a read lets be discarded, and the discard of each:
//! only one the script can check against that read.

use super::{Discard, DiscardKind, What};
use crate::git::changes::{Changes, Compare, MAX_INPUT, WorkTree};
use crate::git::diff::{self, Change, FileDiff};
use crate::git::{File, FileKind};

/// Why a read doesn't let a file or a hunk be discarded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotOffered {
    /// The read isn't of what isn't committed.
    NotUncommitted,
    /// The path isn't in the Not staged list.
    NotListed,
    /// It is a conflict: resolved, never discarded.
    Conflict,
    /// It is a submodule's entry: its changes are inside it.
    Submodule,
    /// It is a nested repository (a new folder with a repository of its own).
    NestedRepository,
    /// It is an intent-to-add entry (`git add -N`).
    IntentToAdd,
    /// It is a rename or a copy in the Not staged list.
    Renamed,
    /// Its name isn't UTF-8, so the read couldn't name it exactly.
    NotUtf8,
    /// The read was cut before its diff came whole, or the hunk's file is
    /// the one the cut ended in.
    NotReadWhole,
    /// Over the size a read hashes, or past what one read hashes in all.
    TooBig,
    /// The read couldn't take its facts (it changed while it was read).
    NotChecked,
    /// It is no file or symlink (a tracked file's path a folder now, too).
    NotAFile,
    /// A hunk only of a changed regular file with text hunks.
    NotModified,
    /// The file has no hunk of that number.
    NoSuchHunk,
    /// The hunk's patch is over the 1 MiB an exec takes as its input.
    HunkTooBig,
}

impl Changes {
    /// The discard of `path`'s not-staged changes, as this read shows them,
    /// or why it isn't offered.
    pub fn discard_file(&self, path: &str) -> Result<Discard, NotOffered> {
        let (file, diffs) = self.not_staged(path)?;
        let kind = kind(file)?;
        let what = match kind {
            DiscardKind::Delete => What::Delete,
            DiscardKind::Restore => What::Restore,
            _ => What::Changes,
        };
        self.discard(file, &diffs, kind, what)
    }

    /// The discard of hunk `hunk` of `path`'s not-staged diff, or why it
    /// isn't offered: only of a changed regular file whose diff came whole.
    pub fn discard_hunk(&self, path: &str, hunk: usize) -> Result<Discard, NotOffered> {
        let (file, diffs) = self.not_staged(path)?;
        let diff = hunks_of(file, &diffs)?;
        let patch = diff::hunk_patch(diff, hunk).ok_or(NotOffered::NoSuchHunk)?;
        if patch.len() > MAX_INPUT {
            return Err(NotOffered::HunkTooBig);
        }
        self.discard(file, &diffs, DiscardKind::Hunk, What::Hunk(patch))
    }

    /// `path`'s entry in the Not staged list and its diffs there (two for a
    /// change of type), or why a discard of it isn't offered.
    fn not_staged(&self, path: &str) -> Result<(&File, Vec<&FileDiff>), NotOffered> {
        if self.compare != Compare::Uncommitted {
            return Err(NotOffered::NotUncommitted);
        }
        if !self.names_exactly(path) {
            return Err(NotOffered::NotUtf8);
        }
        if self.conflicts.iter().any(|d| d.path == path) {
            return Err(NotOffered::Conflict);
        }
        let file = self.status.files.iter().find(|f| f.path == path && not_staged(f)).ok_or(NotOffered::NotListed)?;
        let diffs: Vec<&FileDiff> = self.unstaged.iter().filter(|d| d.path == path).collect();
        if self.cut && !whole(&diffs) {
            return Err(NotOffered::NotReadWhole);
        }
        Ok((file, diffs))
    }

    /// The discard of `file` as `kind` does it: what the read found in the
    /// work tree and the ids its diffs gave.
    fn discard(&self, file: &File, diffs: &[&FileDiff], kind: DiscardKind, what: What) -> Result<Discard, NotOffered> {
        let work = self.work_word(&file.path, kind)?;
        let (diff_index, diff_work) = diff_ids(file, diffs);
        Ok(Discard {
            path: file.path.clone(),
            what,
            index: file.index.clone(),
            work,
            diff_index,
            diff_work,
            raw: file.kind == FileKind::New,
        })
    }

    /// What the read found at `path` in the work tree, as the check says
    /// it, or why a discard of `kind` can't be checked against it.
    fn work_word(&self, path: &str, kind: DiscardKind) -> Result<String, NotOffered> {
        let found =
            self.work_ids.get(path).ok_or(if self.cut { NotOffered::NotReadWhole } else { NotOffered::NotChecked })?;
        match found {
            WorkTree::Folder if kind == DiscardKind::Delete => Err(NotOffered::NestedRepository),
            WorkTree::Folder => Err(NotOffered::NotAFile),
            WorkTree::Special => Err(NotOffered::NotAFile),
            WorkTree::TooBig => Err(NotOffered::TooBig),
            // Only a deleted file is restored, and only it is gone.
            _ if (*found == WorkTree::Gone) != (kind == DiscardKind::Restore) => Err(NotOffered::NotChecked),
            _ => found.word().ok_or(NotOffered::NotChecked),
        }
    }
}

/// Whether `file` is in the Not staged list: new, or tracked with changes
/// not staged.
fn not_staged(file: &File) -> bool {
    file.kind == FileKind::New || (file.kind != FileKind::Unmerged && file.unstaged != '.')
}

/// Whether a cut read carried a file's not-staged `diffs` whole.
fn whole(diffs: &[&FileDiff]) -> bool {
    !diffs.is_empty() && diffs.iter().all(|d| d.whole)
}

/// The one diff whose hunks `file` can have discarded: a changed regular
/// file's text diff, carried whole.
fn hunks_of<'a>(file: &File, diffs: &[&'a FileDiff]) -> Result<&'a FileDiff, NotOffered> {
    let regular = file.index.as_ref().is_some_and(|e| e.mode == "100644" || e.mode == "100755");
    let [diff] = diffs else { return Err(NotOffered::NotModified) };
    if kind(file)? != DiscardKind::Changes || !regular || diff.change != Change::Modified || diff.binary {
        return Err(NotOffered::NotModified);
    }
    if !diff.whole {
        return Err(NotOffered::NotReadWhole);
    }
    Ok(diff)
}

/// What a discard of `file` does, from git's letter for its not-staged
/// change, or why it isn't offered.
fn kind(file: &File) -> Result<DiscardKind, NotOffered> {
    if file.kind == FileKind::New {
        return Ok(DiscardKind::Delete);
    }
    match file.index.as_ref().map(|e| e.mode.as_str()) {
        Some("160000") => return Err(NotOffered::Submodule),
        Some("000000") => return Err(NotOffered::IntentToAdd),
        None => return Err(NotOffered::NotListed),
        Some(_) => {}
    }
    match file.unstaged {
        'M' | 'T' => Ok(DiscardKind::Changes),
        'D' => Ok(DiscardKind::Restore),
        'A' => Err(NotOffered::IntentToAdd),
        'R' | 'C' => Err(NotOffered::Renamed),
        _ => Err(NotOffered::NotListed),
    }
}

/// The ids `file`'s `diffs` gave (two for a change of type: its deleted
/// side and its new one): the index's blob, the first not all zeroes; the
/// work tree's likewise. All zeroes where every one said none. Where none
/// said (a change of mode only), both are the index entry's id: the diff
/// showed the work tree's content as the index's, and the check holds it
/// to that; empty only for a file with no entry and no ids.
fn diff_ids(file: &File, diffs: &[&FileDiff]) -> (String, String) {
    let pick = |ids: Vec<&String>| -> String {
        let named = ids.iter().find(|id| id.bytes().any(|b| b != b'0'));
        named.or(ids.first()).map(|id| id.to_string()).unwrap_or_default()
    };
    let index = pick(diffs.iter().filter_map(|d| d.old_id.as_ref()).collect());
    let work = pick(diffs.iter().filter_map(|d| d.new_id.as_ref()).collect());
    match &file.index {
        Some(entry) if index.is_empty() && work.is_empty() => (entry.id.clone(), entry.id.clone()),
        _ => (index, work),
    }
}
