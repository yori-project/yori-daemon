//! The changes view's git: reading a
//! repository's changes, staging and unstaging a file, a hunk or a list
//! of files ([`ListWrite`]), discarding a file's or a hunk's not-staged
//! changes ([`Discard`]), committing what is staged, and listing and
//! switching branches. Each is one exec on the repository's machine,
//! through the user's login shell (protocol.md, Exec), which its daemon
//! allows an Owner of the machine only and ends at its timeout; its
//! output is cut at 1 MiB, said so.
//!
//! Nothing here stages behind the person's back: it stages the paths it is
//! given, every one listed by a read, never `-A`, `-a`, `.`, `-u`,
//! `--no-verify`, `--force` or `--discard-changes`. A discard is made only
//! from the read that showed the file, and refused when the file changed
//! since. Pull, push, fetch, stashes, a branch's rename,
//! delete and merge, and amending or undoing the last commit are the git
//! menu's actions, each in a sibling module and run from here
//! as [`Write::Action`]; a read also says what that menu needs to know
//! ([`Changes::facts`]) and lists unmerged files ([`Changes::conflicts`]).

mod branches;
mod discard;
mod list_write;
mod read;
mod sides;
#[cfg(feature = "test-hooks")]
mod test_hooks;
pub mod work_ids;
mod write;

pub use branches::{Branch, Branches, branches_exec, parse_branches};
pub use discard::{Discard, DiscardKind, NotDiscarded, NotOffered};
pub use list_write::{List, ListWrite, Listed, list_fits};
pub use read::{changes_exec, parse_changes};
pub use sides::{Side, blob_exec, parse_sizes, sizes_exec};
pub use work_ids::WorkTree;
pub use write::{Write, bad_branch_name};

use super::Status;
use super::diff::FileDiff;
use crate::worktrees::ComparedWith;
use crate::{Exec, ExecOutput};
use bytes::Bytes;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

/// How long a commit may take, its hooks included.
pub const COMMIT_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a switch may take (a big checkout writes many files).
pub const SWITCH_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a list's staging or a discard may take (many or big files'
/// objects written, a smudge filter run).
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(60);
/// The most new files whose contents a read shows (each is one more git
/// run there); the rest are listed by name only.
pub const NEW_FILES_SHOWN: usize = 200;
/// The most branches listed of each kind, local and remote.
pub const BRANCHES: usize = 200;
/// The most a hunk's patch, or a commit message, may be: the exec's input.
pub const MAX_INPUT: usize = 1 << 20;

/// What a changes view compares.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Compare {
    /// Staged against `HEAD`, and not staged against the index.
    #[default]
    Uncommitted,
    /// The branch against its merge base with the default branch.
    Branch,
    /// The working tree against what its machine's daemon compared the
    /// worktree with, as its list says: what the branch committed since
    /// and what isn't committed, new files too (the worktrees tab). The daemon
    /// found that base for its counts, so the diff shows the lines they count;
    /// nothing here finds one (D27).
    WorkingTree(ComparedWith),
}

/// The common start of every shell line here: the repository's top folder
/// (or why there is none, exit 3), and `g`, git without optional locks,
/// colours, or any setting that changes how a patch is written, taking
/// every pathspec as the file it names (`*` is the file called `*`).
pub(super) const PRELUDE: &str = r#"top=$(git --no-optional-locks -C "$1" rev-parse --show-toplevel 2>&1) || { printf '%s\n' "$top" >&2; exit 3; }
cd "$top" || exit 3
G='git --no-optional-locks --literal-pathspecs -c core.quotepath=off -c color.ui=never -c diff.noprefix=false -c diff.mnemonicPrefix=false -c diff.relative=false -c diff.external='
g() { $G "$@"; }
D='diff -M --full-index --no-ext-diff --no-textconv --no-color --src-prefix=a/ --dst-prefix=b/'
"#;

pub(super) fn sh(script: String, args: Vec<String>, stdin: Option<Bytes>, timeout: Duration) -> Exec {
    let mut argv = vec!["/bin/sh".into(), "-c".into(), script, "sh".into()];
    argv.extend(args);
    Exec {
        argv,
        cwd: None,
        env: vec![
            ("LC_ALL".into(), "C".into()),
            ("GIT_OPTIONAL_LOCKS".into(), "0".into()),
            ("GIT_LITERAL_PATHSPECS".into(), "1".into()),
        ],
        stdin,
        timeout: Some(timeout),
    }
}

/// A new read's nonce: 128 bits no file's contents can guess, in hex.
fn nonce() -> String {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static READS: AtomicU64 = AtomicU64::new(0);
    let n = READS.fetch_add(1, Ordering::Relaxed);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    // Each `RandomState` has keys of its own, from the system's randomness.
    let half = |i: u8| {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(n);
        h.write_u128(now);
        h.write_u8(i);
        h.finish()
    };
    format!("{:016x}{:016x}", half(0), half(1))
}

/// Where `needle` first is in `hay`.
fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

/// What a changes view's read found, read through its accessors: a
/// discard is made from one read, so nothing outside the crate builds or
/// changes one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Changes {
    pub(crate) status: Status,
    pub(crate) compare: Compare,
    pub(crate) staged: Vec<FileDiff>,
    pub(crate) unstaged: Vec<FileDiff>,
    pub(crate) base: Option<String>,
    pub(crate) branch: Vec<FileDiff>,
    pub(crate) facts: super::facts::Facts,
    pub(crate) conflicts: Vec<FileDiff>,
    pub(crate) cut: bool,
    pub(crate) work_ids: BTreeMap<String, WorkTree>,
    /// The paths whose names weren't UTF-8, as the read holds them (with
    /// U+FFFD in their place): they name no file.
    pub(crate) unnamed: BTreeSet<String>,
}

impl Changes {
    /// The repository's status: its top folder, branch, ahead and behind,
    /// each changed and new file.
    pub fn status(&self) -> &Status {
        &self.status
    }

    /// What it compares.
    pub fn compare(&self) -> &Compare {
        &self.compare
    }

    /// Staged changes against `HEAD` (Uncommitted).
    pub fn staged(&self) -> &[FileDiff] {
        &self.staged
    }

    /// Changes not staged, against the index, then each new file in full
    /// (Uncommitted).
    pub fn unstaged(&self) -> &[FileDiff] {
        &self.unstaged
    }

    /// The branch compared against, for Branch vs main: the default
    /// branch, else `main`, else `master`; `None` when there is none.
    pub fn base(&self) -> Option<&str> {
        self.base.as_deref()
    }

    /// The branch's changes since its merge base with `base`; for
    /// [`Compare::WorkingTree`], the working tree's since what it names,
    /// then each new file in full.
    pub fn branch(&self) -> &[FileDiff] {
        &self.branch
    }

    /// What the git menu needs to know.
    pub fn facts(&self) -> &super::facts::Facts {
        &self.facts
    }

    /// Unmerged files, each with its diff against HEAD's side, git's
    /// markers in it.
    pub fn conflicts(&self) -> &[FileDiff] {
        &self.conflicts
    }

    /// The output was cut at 1 MiB: the lists or a diff are partial.
    pub fn cut(&self) -> bool {
        self.cut
    }

    /// Each not-staged and new file's facts in the work tree, by path,
    /// taken before its diff: what a discard checks.
    pub fn work_ids(&self) -> &BTreeMap<String, WorkTree> {
        &self.work_ids
    }

    /// Whether `path`, as this read holds it, names its file exactly: a
    /// name that isn't UTF-8 is held with U+FFFD in its place and names
    /// nothing there, while a UTF-8 name may hold U+FFFD of its own.
    pub fn names_exactly(&self, path: &str) -> bool {
        !self.unnamed.contains(path)
    }
}

/// What a read of a changes view found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangesRead {
    /// The folder is in a repository.
    Repository(Box<Changes>),
    /// It isn't (or isn't there).
    NotARepository,
    /// The machine has no git.
    NoGit,
}

/// Git's reason for a failure, from its output: its last `fatal:` or
/// `error:` line, else its first line, else `fallback`.
pub fn reason(out: &ExecOutput, fallback: &str) -> String {
    let text = format!("{}\n{}", String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout));
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let line = lines
        .iter()
        .rev()
        .find(|l| l.starts_with("fatal:") || l.starts_with("error:"))
        .or(lines.first())
        .map(|l| l.to_string())
        .unwrap_or_else(|| fallback.to_string());
    line.chars().take(400).collect()
}

#[cfg(test)]
mod tests;
