//! Discarding a file's or a hunk's not-staged changes: the work tree made
//! to match the index, never the index written, checked against what the
//! read showed just before and just after the write. A [`Discard`] is made
//! only by [`Changes::discard_file`](super::Changes::discard_file) and
//! [`Changes::discard_hunk`](super::Changes::discard_hunk), from one read.

mod offer;

pub use offer::NotOffered;

use super::work_ids::{self, WORK_FACTS};
use super::write::{CHANGED, DIFF_IDS};
use super::{PRELUDE, WRITE_TIMEOUT, nonce, reason, sh};
use crate::git::{IndexEntry, outcome};
use crate::{Exec, ExecOutput};
use bytes::Bytes;
use std::path::Path;

/// What a discard does, as its button says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscardKind {
    /// **Discard changes**: a changed file (its content, mode, type, or a
    /// symlink's target) written back from the index.
    Changes,
    /// **Delete file**: a new file deleted.
    Delete,
    /// **Restore file**: a deleted file written back from the index.
    Restore,
    /// **Discard hunk**: one hunk of a changed file taken back out.
    Hunk,
}

/// A discard a read offered, carrying what that read found, which the
/// file must still be when it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discard {
    path: String,
    what: What,
    /// The index's entry the read listed (`None`: it had none).
    index: Option<IndexEntry>,
    /// The work tree's facts, as [`work_ids::WorkTree::word`] says them.
    work: String,
    /// The ids the file's diff gave: the index's blob, and the work tree's
    /// as git would store it (empty: not asked; all zeroes: none).
    diff_index: String,
    diff_work: String,
    /// The work tree's diff id is of the bytes as they are (a new file's).
    raw: bool,
}

/// What a discard writes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum What {
    Changes,
    Delete,
    Restore,
    /// A hunk's patch, applied in reverse to the work tree.
    Hunk(Vec<u8>),
}

/// Why a discard didn't do what it was asked, besides a failure in git's
/// or the shell's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotDiscarded {
    /// The file isn't what the read showed any more: nothing was written.
    Changed,
    /// The file's line endings or filter don't give its bytes back (git's
    /// clean, then smudge, of it isn't it), so taking one hunk out would
    /// rewrite the rest: nothing was written; the whole file can be.
    NotRoundTrip,
    /// The write failed after the file was set aside, and what the file
    /// was couldn't be put back at its path: it was kept as `copy` (from
    /// the repository's top). `why`, in git's or the shell's words.
    Kept {
        /// The set-aside copy, holding what the file was.
        copy: String,
        /// Why the write or the put-back failed.
        why: String,
    },
}

/// The exit code for a hunk whose file couldn't be linked to, to keep the
/// one it was.
const NO_LINK: u32 = 10;
/// The exit code for a set-aside copy that couldn't be put back; its name
/// is the last of the output, after a NUL.
const KEPT: u32 = 11;
/// The exit code for a file git's filters don't give back byte for byte.
const NOT_ROUND_TRIP: u32 = 12;

/// A discard's shell lines, after [`WORK_FACTS`] and [`DIFF_IDS`]: the
/// index's entry for `$2` must be `$4` (`<mode> <id>`, or none), the work
/// tree's `$5`, its diff's ids `$6` and `$7` (`$8` `raw` for a new file's);
/// then `$3` is done. What the index has is written beside the file first
/// (`checkout-index --prefix`, in a folder `$t` of the file's own folder),
/// so a write that fails leaves the file alone. A file is then moved aside
/// (`$a`, named by `$9`) and checked there, so a write to the path after
/// the move is a new file of its own, and the new copy is linked into
/// place, never over a file that appeared. A hunk's file is kept by a hard
/// link, checked after. Any check failing puts the copy back by a link
/// (never over a file) and exits 5; a copy that can't be put back is kept,
/// named, exit 11. `lnk` links a symlink itself, not what it points at.
const DISCARD: &str = r#"p=$2; what=$3; want_index=$4; want_work=$5; diff_index=$6; diff_work=$7; how=$8
TAB=$(printf '\t')
a=.yori-discard-$9; case $p in */*) a=${p%/*}/$a;; esac
t=$a.new
e=$(g ls-files -s -- "$p")
case $want_index in
  '') [ -z "$e" ] || exit 5;;
  *) case $e in "$want_index 0$TAB"*) ;; *) exit 5;; esac;;
esac
same() { work_of "$1"; [ "$w" = "$want_work" ] && diff_ids "$1" "$p" "$diff_index" "$diff_work" "$how"; }
there() { [ -e "$1" ] || [ -L "$1" ]; }
lnk() { if [ -L "$1" ]; then ln -P "$1" "$2"; else ln "$1" "$2"; fi; }
kept() { printf '\0%s' "$a"; exit 11; }
put_back() { lnk "./$a" "./$p" || kept; rm -f "./$a"; }
fresh() { g checkout-index --prefix="$t/" -- "$p" || { code=$?; rm -rf "./$t"; exit "$code"; }; }
case $what in
  restore)
    same "$p" || exit 5
    fresh
    lnk "./$t/$p" "./$p" || { code=$?; rm -rf "./$t"; ! there "$p" || exit 5; exit "$code"; }
    rm -rf "./$t"; exit 0;;
  hunk)
    same "$p" || exit 5
    b=$(g hash-object -w --path="$p" -- "./$p") || exit 1
    g cat-file --filters --path="$p" "$b" | cmp -s - "./$p" || exit 12
    ln "./$p" "./$a" || exit 10
    g apply -R --whitespace=nowarn - || { code=$?; [ "./$p" -ef "./$a" ] || { rm -f "./$p"; put_back; }; rm -f "./$a"; exit "$code"; }
    if same "$a"; then rm -f "./$a"; exit 0; fi
    rm -f "./$p"; put_back; exit 5;;
esac
there "$p" || exit 5
[ "$what" = delete ] || fresh
mv "./$p" "./$a" || { code=$?; rm -rf "./$t"; exit "$code"; }
same "$a" || { rm -rf "./$t"; put_back; exit 5; }
if [ "$what" = changes ]; then
  lnk "./$t/$p" "./$p" || { rm -rf "./$t"; kept; }
  rm -rf "./$t"
fi
rm -f "./$a"
[ "$what" = delete ] || exit 0
q=$p
while :; do
  case $q in */*) q=${q%/*};; *) exit 0;; esac
  rmdir "./$q" 2>/dev/null || exit 0
done"#;

impl Discard {
    /// The file, from the repository's top.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// What it does, as its button says.
    pub fn kind(&self) -> DiscardKind {
        match self.what {
            What::Changes => DiscardKind::Changes,
            What::Delete => DiscardKind::Delete,
            What::Restore => DiscardKind::Restore,
            What::Hunk(_) => DiscardKind::Hunk,
        }
    }

    /// Its exec in the repository at `root` (absolute, on that machine).
    pub fn exec(&self, root: &Path) -> Exec {
        let (what, patch) = match &self.what {
            What::Changes => ("changes", None),
            What::Delete => ("delete", None),
            What::Restore => ("restore", None),
            What::Hunk(patch) => ("hunk", Some(Bytes::from(patch.clone()))),
        };
        let index = self.index.as_ref().map(|e| format!("{} {}", e.mode, e.id)).unwrap_or_default();
        let args = vec![
            root.display().to_string(),
            self.path.clone(),
            what.into(),
            index,
            self.work.clone(),
            self.diff_index.clone(),
            self.diff_work.clone(),
            if self.raw { "raw".into() } else { "filtered".into() },
            nonce(),
        ];
        let script = format!("{PRELUDE}{}{WORK_FACTS}{DIFF_IDS}{DISCARD}", work_ids::tools());
        sh(script, args, patch, WRITE_TIMEOUT)
    }

    /// How its exec ended: done, not done as [`NotDiscarded`] says, or
    /// `Err` with why it failed otherwise, in git's words (nothing of the
    /// file lost).
    pub fn parse(&self, out: &ExecOutput) -> Result<Result<(), NotDiscarded>, String> {
        if out.timed_out {
            return Err(outcome::timed_out(WRITE_TIMEOUT));
        }
        match out.code {
            Some(0) => Ok(Ok(())),
            Some(CHANGED) => Ok(Err(NotDiscarded::Changed)),
            Some(NOT_ROUND_TRIP) => Ok(Err(NotDiscarded::NotRoundTrip)),
            Some(KEPT) => kept(out).map(Err),
            Some(NO_LINK) => Err("the file couldn't be linked to, to check it: discard the hunk in a terminal".into()),
            _ => Err(outcome::failure(out)),
        }
    }
}

/// The copy a discard kept, named after the last NUL of its output (a
/// login shell may print before it), and why.
fn kept(out: &ExecOutput) -> Result<NotDiscarded, String> {
    let at = out.stdout.iter().rposition(|b| *b == 0).ok_or_else(|| outcome::failure(out))?;
    let copy = String::from_utf8_lossy(&out.stdout[at + 1..]).into_owned();
    Ok(NotDiscarded::Kept { copy, why: reason(out, "the file couldn't be written") })
}

#[cfg(test)]
mod tests;
