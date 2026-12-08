//! The changes view's git: reading a
//! repository's changes, staging and unstaging a file or a hunk,
//! committing what is staged, and listing and switching branches. Each is
//! one exec on the repository's machine, through the user's login shell
//! (protocol.md, Exec), which its daemon allows an Owner of the machine
//! only and ends at its timeout; its output is cut at 1 MiB, said so.
//!
//! Nothing here stages behind the person's back: there is no "add
//! everything", never `-a`, `--no-verify`, `--force` or
//! `--discard-changes`. Pull, push, fetch, stashes, a branch's rename,
//! delete and merge, and amending or undoing the last commit are the git
//! menu's actions, each in a sibling module and run from here
//! as [`Write::Action`]; a read also says what that menu needs to know
//! ([`Changes::facts`]) and lists unmerged files ([`Changes::conflicts`]).

mod branches;
mod sides;
mod write;

pub use branches::{Branch, Branches, branches_exec, parse_branches};
pub use sides::{Side, blob_exec, parse_sizes, sizes_exec};
pub use write::{Write, bad_branch_name};

use super::diff::{self, FileDiff};
use super::{FileKind, READ_TIMEOUT, Status};
use crate::worktrees::ComparedWith;
use crate::{Exec, ExecOutput};
use bytes::Bytes;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a commit may take, its hooks included.
pub const COMMIT_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a switch may take (a big checkout writes many files).
pub const SWITCH_TIMEOUT: Duration = Duration::from_secs(60);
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

/// A changes view's read: the nonce it was given, the top folder and the
/// status (each new file listed), each ended by a NUL; then each section,
/// after its marker `NUL @<nonce>-<name> NUL`: `facts`, then `base` and
/// `branch` (the branch against its merge base), or `branch` and `new`
/// once for each new file (the working tree against `$4`: a commit, or
/// nothing, which is the empty tree), or
/// `staged`, `unstaged`, and `new` once for each new file. A diff may have
/// NULs of its own, and anything a file holds, but never the nonce, which
/// is new each read.
const READ: &str = r#"N=$3
printf '%s\0%s\0' "$N" "$top"
g status --porcelain=v2 --branch -z -uall || exit 4
printf '\0@%s-facts\0' "$N"; FACTS
if [ "$2" = branch ]; then
  base=$(g symbolic-ref -q --short refs/remotes/origin/HEAD 2>/dev/null) || base=
  [ -z "$base" ] || g rev-parse -q --verify "refs/remotes/$base" >/dev/null || base=
  if [ -z "$base" ]; then
    if g rev-parse -q --verify refs/heads/main >/dev/null; then base=main
    elif g rev-parse -q --verify refs/heads/master >/dev/null; then base=master; fi
  fi
  printf '\0@%s-base\0%s' "$N" "$base"
  mb=
  [ -z "$base" ] || mb=$(g merge-base "$base" HEAD 2>/dev/null) || mb=
  [ -n "$mb" ] || exit 0
  printf '\0@%s-branch\0' "$N"
  g $D "$mb" HEAD --
  exit 0
fi
if [ "$2" = tree ]; then
  from=$4
  [ -n "$from" ] || from=$(g hash-object -t tree /dev/null)
  printf '\0@%s-branch\0' "$N"
  g $D "$from" -- || exit 4
else
  printf '\0@%s-staged\0' "$N"
  g $D --cached --
  printf '\0@%s-unstaged\0' "$N"
  g $D --ours --
fi
export G D N
g ls-files -z --others --exclude-standard | xargs -0 -n NEW sh -c 'for f; do
  case $f in */) continue;; esac
  printf "\0@%s-new\0" "$N"
  $G $D --no-index -- /dev/null "$f"
done
exit 255' sh 2>/dev/null
exit 0"#;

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

/// `hay` cut at each `sep`, without them.
fn split_at_each<'a>(mut hay: &'a [u8], sep: &[u8]) -> Vec<&'a [u8]> {
    let mut parts = Vec::new();
    while let Some(i) = find(hay, sep) {
        parts.push(&hay[..i]);
        hay = &hay[i + sep.len()..];
    }
    parts.push(hay);
    parts
}

/// The exec of a changes view's read of `folder` (absolute, on that machine).
pub fn changes_exec(folder: &Path, compare: &Compare) -> Exec {
    let (what, from) = match compare {
        Compare::Uncommitted => ("uncommitted", ""),
        Compare::Branch => ("branch", ""),
        Compare::WorkingTree(ComparedWith::MergeBase { commit, .. }) => ("tree", commit.as_str()),
        Compare::WorkingTree(ComparedWith::Head) => ("tree", "HEAD"),
        Compare::WorkingTree(ComparedWith::Nothing) => ("tree", ""),
    };
    let script = format!(
        "{PRELUDE}{}",
        READ.replace("NEW", &NEW_FILES_SHOWN.to_string()).replace("FACTS", &super::facts::script())
    );
    sh(script, vec![folder.display().to_string(), what.into(), nonce(), from.into()], None, READ_TIMEOUT)
}

/// What a changes view's read found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Changes {
    /// The repository's status: its top folder, branch, ahead and behind,
    /// each changed and new file.
    pub status: Status,
    /// What it compares.
    pub compare: Compare,
    /// Staged changes against `HEAD` (Uncommitted).
    pub staged: Vec<FileDiff>,
    /// Changes not staged, against the index, then each new file in full
    /// (Uncommitted).
    pub unstaged: Vec<FileDiff>,
    /// The branch compared against, for Branch vs main: the default
    /// branch, else `main`, else `master`; `None` when there is none.
    pub base: Option<String>,
    /// The branch's changes since its merge base with `base`; for
    /// [`Compare::WorkingTree`], the working tree's since what it names,
    /// then each new file in full.
    pub branch: Vec<FileDiff>,
    /// What the git menu needs to know.
    pub facts: super::facts::Facts,
    /// Unmerged files, each with its diff against HEAD's side, git's markers in
    /// it.
    pub conflicts: Vec<FileDiff>,
    /// The output was cut at 1 MiB: the lists or a diff are partial.
    pub cut: bool,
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

/// Exit 3 with why (no git, or not a repository), as the pane bar's read.
fn no_repository(out: &ExecOutput) -> Option<ChangesRead> {
    if out.code == Some(127) {
        return Some(ChangesRead::NoGit);
    }
    (out.code == Some(3)).then(|| {
        let why = String::from_utf8_lossy(&out.stderr);
        if why.contains("git: not found") || why.contains("command not found") {
            ChangesRead::NoGit
        } else {
            ChangesRead::NotARepository
        }
    })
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

/// What a changes view's read's exec found (`Err` with why for one that failed otherwise).
pub fn parse_changes(out: &ExecOutput, compare: &Compare) -> Result<ChangesRead, String> {
    if out.timed_out {
        return Err(format!("git took longer than {} s", READ_TIMEOUT.as_secs()));
    }
    if let Some(r) = no_repository(out) {
        return Ok(r);
    }
    if out.code != Some(0) {
        return Err(reason(out, "git failed"));
    }
    let (head, sections) = head_and_sections(&out.stdout)?;
    let mut records = head.split(|b| *b == 0);
    let root = records.next().filter(|r| !r.is_empty()).ok_or("git said no top folder")?;
    let mut changes = Changes {
        status: Status {
            root: PathBuf::from(String::from_utf8_lossy(root).trim_end_matches('\n')),
            cut: out.stdout_cut,
            ..Status::default()
        },
        compare: compare.clone(),
        cut: out.stdout_cut,
        ..Changes::default()
    };
    super::status_records(&mut records, &mut changes.status);
    let mut new = Vec::new();
    for section in sections {
        read_section(section, &mut changes, &mut new);
    }
    list_new_files(&mut changes, new);
    Ok(ChangesRead::Repository(Box::new(super::conflicts::split(changes))))
}

/// A read's output cut in two: the nonce first, then the top folder and
/// the status, up to the first marker; and the sections after it.
fn head_and_sections(stdout: &[u8]) -> Result<(&[u8], Vec<&[u8]>), String> {
    let (nonce, rest) = match stdout.iter().position(|b| *b == 0) {
        Some(i) if i > 0 => (&stdout[..i], &stdout[i + 1..]),
        _ => return Err("git said no top folder".into()),
    };
    let sep = [&b"\0@"[..], nonce, b"-"].concat();
    Ok(match find(rest, &sep) {
        Some(i) => (&rest[..i], split_at_each(&rest[i + sep.len()..], &sep)),
        None => (rest, Vec::new()),
    })
}

/// One section of a read, `<name> NUL <body>`, into what `changes` holds;
/// each new file's patch into `new`.
fn read_section(section: &[u8], changes: &mut Changes, new: &mut Vec<FileDiff>) {
    let (name, body) = match section.iter().position(|b| *b == 0) {
        Some(i) => (&section[..i], &section[i + 1..]),
        None => (section, &b""[..]),
    };
    match name {
        b"staged" => changes.staged = diff::parse(body),
        b"unstaged" => changes.unstaged = diff::parse(body),
        b"new" => new.extend(diff::parse(body)),
        b"base" => changes.base = Some(String::from_utf8_lossy(body).into_owned()).filter(|b| !b.is_empty()),
        b"branch" => changes.branch = diff::parse(body),
        _ => super::facts::section(name, body, &mut changes.facts),
    }
}

/// Add the `new` files' patches to what `changes` lists (not staged; for
/// the working tree against its merge base, with the branch's), then each
/// new file past those shown by name only, with no content.
fn list_new_files(changes: &mut Changes, new: Vec<FileDiff>) {
    let in_tree = matches!(changes.compare, Compare::WorkingTree(_));
    let listed = if in_tree { &mut changes.branch } else { &mut changes.unstaged };
    listed.extend(new);
    for f in changes.status.files.iter().filter(|f| f.kind == FileKind::New) {
        if !listed.iter().any(|d| d.path == f.path) {
            listed.push(FileDiff {
                path: f.path.clone(),
                from: None,
                change: diff::Change::New,
                old_id: None,
                new_id: None,
                mode: None,
                binary: false,
                hunks: Vec::new(),
            });
        }
    }
}

#[cfg(test)]
mod tests;
