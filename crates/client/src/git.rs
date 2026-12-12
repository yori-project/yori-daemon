//! Git on a machine, read through an exec there: the pane
//! bar's branch, ahead and behind, and diff counts for a folder, and what
//! the changes view builds on, each file's status and counts. The
//! daemon decides who may run it (an Owner of the machine only, D3), runs
//! it on its machine through the user's login shell, and ends it at its
//! timeout; this module only says what to run and reads what came back.
//!
//! One exec per read: `git rev-parse --show-toplevel`, `git status
//! --porcelain=v2 --branch -z` and `git diff --numstat -z HEAD --` in one
//! shell line, each with `--no-optional-locks` (so a read never takes a
//! lock an agent's git needs) and `-C <folder>`, in the C locale.

pub mod action;
pub mod branch;
pub mod changes;
mod conflicts;
pub mod diff;
pub mod facts;
pub mod last_commit;
mod outcome;
pub mod remote;
mod requests;
#[cfg(test)]
mod scratch;
pub mod side;
pub mod stash;

pub use action::Action;
pub use changes::{
    Branch, Branches, Changes, ChangesRead, Compare, Discard, DiscardKind, List, ListWrite, Listed, NotDiscarded,
    NotOffered, WorkTree, Write, list_fits,
};

use crate::{Exec, ExecOutput};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a read may take before the daemon ends it.
pub const READ_TIMEOUT: Duration = Duration::from_secs(10);

/// What separates the status from the diff counts in a read's output: a
/// record no status line can be (each starts `#`, `1`, `2`, `u`, `?` or `!`).
const NUMSTAT: &[u8] = b"@numstat";

/// The shell line of a read: the repository's top folder (or why there is
/// none, on stderr, exit 3), then the status, then the counts.
const READ: &str = r#"d=$1
top=$(git --no-optional-locks -C "$d" rev-parse --show-toplevel 2>&1) || { printf '%s\n' "$top" >&2; exit 3; }
printf '%s\0' "$top"
git --no-optional-locks -C "$d" status --porcelain=v2 --branch -z || exit 4
printf '@numstat\0'
git --no-optional-locks -C "$d" diff --numstat -z HEAD -- 2>/dev/null
exit 0"#;

/// The shell line that says whether git is installed: exit 0 if so.
const CHECK: &str = "command -v git >/dev/null 2>&1";

/// The exec of a read of `folder` (absolute, on that machine).
pub fn read_exec(folder: &Path) -> Exec {
    Exec {
        argv: vec!["/bin/sh".into(), "-c".into(), READ.into(), "sh".into(), folder.display().to_string()],
        cwd: None,
        env: vec![("LC_ALL".into(), "C".into()), ("GIT_OPTIONAL_LOCKS".into(), "0".into())],
        stdin: None,
        timeout: Some(READ_TIMEOUT),
    }
}

/// The exec that says whether the machine has git.
pub fn check_exec() -> Exec {
    Exec {
        argv: vec!["/bin/sh".into(), "-c".into(), CHECK.into()],
        cwd: None,
        env: Vec::new(),
        stdin: None,
        timeout: Some(READ_TIMEOUT),
    }
}

/// What a read of a folder found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitRead {
    /// The folder is in a repository.
    Repository(Status),
    /// The folder isn't in a repository (or isn't there): no branch and
    /// no diff, and nothing said.
    NotARepository,
    /// The machine has no git: no branch or diff anywhere there.
    NoGit,
}

/// A repository as a read found it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Status {
    /// Its top folder, on its machine: every folder in it reads the same.
    pub root: PathBuf,
    /// The branch checked out; `None` when `HEAD` is detached.
    pub branch: Option<String>,
    /// The commit `HEAD` names; `None` before the first commit.
    pub head: Option<String>,
    /// The branch's upstream, if it has one.
    pub upstream: Option<String>,
    /// Commits ahead of its upstream (what the repository already knows:
    /// nothing is fetched).
    pub ahead: u32,
    /// Commits behind it.
    pub behind: u32,
    /// Lines added in tracked files against `HEAD`, staged and not:
    /// the pane bar's `+48`.
    pub added: u64,
    /// Lines removed: its `−12`.
    pub removed: u64,
    /// Each changed, new or unmerged file, as git listed it.
    pub files: Vec<File>,
    /// Each tracked file's counts against `HEAD`.
    pub counts: Vec<Count>,
    /// The output was cut at the exec's bound (1 MiB): the lists are partial.
    pub cut: bool,
}

/// One file in `git status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    /// Its path from the repository's top folder.
    pub path: String,
    /// Where it was renamed or copied from, if it was.
    pub from: Option<String>,
    /// Its state in the index against `HEAD` (`.` unchanged, `M`, `A`,
    /// `D`, `R`, `C`, `T`, `U`), git's letter.
    pub staged: char,
    /// Its state in the work tree against the index, the same way.
    pub unstaged: char,
    /// What kind of entry.
    pub kind: FileKind,
    /// Its entry in the index as git listed it (the status's `mI` and
    /// `hI`); `None` for a new file and an unmerged one.
    pub index: Option<IndexEntry>,
}

/// A file's entry in the index: what a discard must still find there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEntry {
    /// Its mode, as git prints it (`100644`, `100755`, `120000`, `160000`
    /// for a submodule, `000000` for an intent-to-add entry).
    pub mode: String,
    /// Its object id.
    pub id: String,
}

/// What kind of entry a [`File`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    /// Changed (git's `1`).
    Changed,
    /// Renamed or copied (`2`).
    Renamed,
    /// Unmerged (`u`).
    Unmerged,
    /// Not tracked (`?`).
    New,
}

/// One tracked file's lines added and removed against `HEAD`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Count {
    /// Its path (the new one, for a rename).
    pub path: String,
    /// Where it was renamed from.
    pub from: Option<String>,
    /// Lines added; `None` for a binary file.
    pub added: Option<u64>,
    /// Lines removed; `None` for a binary file.
    pub removed: Option<u64>,
}

/// Whether a check's exec found git.
pub fn has_git(out: &ExecOutput) -> bool {
    out.code == Some(0)
}

/// What a read's exec found. `Err` with why for a read that failed in
/// another way (it timed out, git failed): the fields keep what they had.
pub fn parse_read(out: &ExecOutput) -> Result<GitRead, String> {
    if out.timed_out {
        return Err(format!("git took longer than {} s", READ_TIMEOUT.as_secs()));
    }
    match out.code {
        Some(0) => parse(&out.stdout, out.stdout_cut).map(GitRead::Repository),
        // The login shell found no `sh`… or no git: git can go meanwhile.
        Some(127) => Ok(GitRead::NoGit),
        Some(3) => {
            let why = String::from_utf8_lossy(&out.stderr);
            if why.contains("git: not found") || why.contains("command not found") {
                Ok(GitRead::NoGit)
            } else {
                // Not a repository, or not a folder there: nothing said.
                Ok(GitRead::NotARepository)
            }
        }
        _ => {
            let why = String::from_utf8_lossy(&out.stderr);
            let why = why.lines().find(|l| !l.trim().is_empty()).unwrap_or("git failed").trim().to_string();
            Err(why)
        }
    }
}

/// A read's output: the top folder, the status records, `@numstat`, the counts.
pub fn parse(stdout: &[u8], cut: bool) -> Result<Status, String> {
    let mut records = stdout.split(|b| *b == 0);
    let root = records.next().filter(|r| !r.is_empty()).ok_or("git said no top folder")?;
    let mut status =
        Status { root: PathBuf::from(String::from_utf8_lossy(root).trim_end_matches('\n')), cut, ..Status::default() };
    let text = |r: &[u8]| String::from_utf8_lossy(r).into_owned();
    if status_records(&mut records, &mut status, &mut BTreeSet::new()) != Some(NUMSTAT) {
        return Ok(status);
    }
    numstat(&mut records, &mut status, text);
    Ok(status)
}

/// The status's records (`git status --porcelain=v2 --branch -z`) into
/// `status`, up to the first record that starts with `@` (a marker, which
/// no status record can be): that marker, or `None` at the end. Each path
/// whose name isn't UTF-8 goes into `unnamed` too, as `status` holds it.
pub(crate) fn status_records<'a>(
    records: &mut impl Iterator<Item = &'a [u8]>,
    status: &mut Status,
    unnamed: &mut BTreeSet<String>,
) -> Option<&'a [u8]> {
    loop {
        let record = records.next()?;
        if record.first() == Some(&b'@') {
            return Some(record);
        }
        if record.is_empty() {
            continue;
        }
        let line = String::from_utf8_lossy(record).into_owned();
        if let Some(header) = line.strip_prefix("# ") {
            branch_header(header, status);
            continue;
        }
        let Some(file) = file_record(&line, records, unnamed) else { continue };
        // Every field but the path is ASCII.
        if std::str::from_utf8(record).is_err() {
            unnamed.insert(file.path.clone());
        }
        status.files.push(file);
    }
}

/// `bytes` as text; when they aren't UTF-8, with U+FFFD in place of what
/// isn't, and that text in `unnamed`.
pub(crate) fn text_of(bytes: &[u8], unnamed: &mut BTreeSet<String>) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => {
            let text = String::from_utf8_lossy(bytes).into_owned();
            unnamed.insert(text.clone());
            text
        }
    }
}

/// A `# branch.<key> <value>` header: where the branch is, its upstream,
/// and how far ahead and behind it.
fn branch_header(header: &str, status: &mut Status) {
    let (key, value) = header.split_once(' ').unwrap_or((header, ""));
    match key {
        "branch.oid" if value != "(initial)" => status.head = Some(value.to_string()),
        "branch.head" if value != "(detached)" => status.branch = Some(value.to_string()),
        "branch.upstream" => status.upstream = Some(value.to_string()),
        "branch.ab" => ahead_behind(value, status),
        _ => {}
    }
}

/// `+<ahead> -<behind>`.
fn ahead_behind(value: &str, status: &mut Status) {
    for part in value.split(' ') {
        if let Some(n) = part.strip_prefix('+') {
            status.ahead = n.parse().unwrap_or(0);
        } else if let Some(n) = part.strip_prefix('-') {
            status.behind = n.parse().unwrap_or(0);
        }
    }
}

/// The file a status record names, if it is one this reads: a rename's
/// old path is the record after it, taken whether or not its own reads.
/// A path in a record that isn't UTF-8 goes into `unnamed`.
fn file_record<'a>(
    line: &str,
    records: &mut impl Iterator<Item = &'a [u8]>,
    unnamed: &mut BTreeSet<String>,
) -> Option<File> {
    match line.as_bytes().first() {
        // `1 XY sub mH mI mW hH hI path`
        Some(b'1') => match line.splitn(9, ' ').collect::<Vec<_>>().as_slice() {
            [_, code, _, _, mode, _, _, id, path] => {
                Some(File { index: Some(entry(mode, id)), ..file(path, None, code, FileKind::Changed) })
            }
            _ => None,
        },
        // `2 XY sub mH mI mW hH hI Xscore path`, then its old path.
        Some(b'2') => {
            let from = records.next().map(|r| text_of(r, unnamed));
            match line.splitn(10, ' ').collect::<Vec<_>>().as_slice() {
                [_, code, _, _, mode, _, _, id, _, path] => {
                    Some(File { index: Some(entry(mode, id)), ..file(path, from, code, FileKind::Renamed) })
                }
                _ => None,
            }
        }
        // `u XY sub m1 m2 m3 mW h1 h2 h3 path`
        Some(b'u') => match line.splitn(11, ' ').collect::<Vec<_>>().as_slice() {
            f @ [_, code, .., path] if f.len() == 11 => Some(file(path, None, code, FileKind::Unmerged)),
            _ => None,
        },
        Some(b'?') => Some(File {
            path: line[2.min(line.len())..].to_string(),
            from: None,
            staged: '?',
            unstaged: '?',
            kind: FileKind::New,
            index: None,
        }),
        // Ignored files aren't asked for; anything else is skipped.
        _ => None,
    }
}

/// A file of `kind` at `path`, its staged and unstaged states from its `XY` code.
fn file(path: &str, from: Option<String>, code: &str, kind: FileKind) -> File {
    let mut c = code.chars();
    let (staged, unstaged) = (c.next().unwrap_or('.'), c.next().unwrap_or('.'));
    File { path: path.to_string(), from, staged, unstaged, kind, index: None }
}

/// The index entry a status record's `mI` and `hI` name.
fn entry(mode: &str, id: &str) -> IndexEntry {
    IndexEntry { mode: mode.to_string(), id: id.to_string() }
}

/// The counts: `added\tremoved\tpath`, or for a rename `added\tremoved\t`,
/// then its old path and its new one.
fn numstat<'a>(
    records: &mut impl Iterator<Item = &'a [u8]>,
    status: &mut Status,
    text: impl Fn(&[u8]) -> String + Copy,
) {
    while let Some(record) = records.next() {
        if record.is_empty() {
            continue;
        }
        let line = text(record);
        let mut f = line.splitn(3, '\t');
        let (Some(a), Some(r), Some(path)) = (f.next(), f.next(), f.next()) else { continue };
        let (added, removed) = (a.parse::<u64>().ok(), r.parse::<u64>().ok());
        let (path, from) = if path.is_empty() {
            let from = records.next().map(text);
            let to = records.next().map(text).unwrap_or_default();
            (to, from)
        } else {
            (path.to_string(), None)
        };
        status.added += added.unwrap_or(0);
        status.removed += removed.unwrap_or(0);
        status.counts.push(Count { path, from, added, removed });
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) mod testing;
