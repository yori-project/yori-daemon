//! A changes view's read: one exec whose output is the status, then
//! sections marked by a nonce, and its parse into [`Changes`].

use super::{Changes, ChangesRead, Compare, NEW_FILES_SHOWN, PRELUDE, find, nonce, reason, sh, work_ids};
use crate::git::diff::{self, FileDiff};
use crate::git::{FileKind, READ_TIMEOUT, Status};
use crate::worktrees::ComparedWith;
use crate::{Exec, ExecOutput};
use std::path::{Path, PathBuf};

/// A changes view's read: the nonce it was given, the top folder and the
/// status of tracked files, each ended by a NUL; then each section,
/// after its marker `NUL @<nonce>-<name> NUL`: `facts`; `work` (for
/// `uncommitted`) and `listed`, the work tree's facts of each not-staged
/// and each new file, a section for each batch ([`work_ids`]); then `base` and
/// `branch` (the branch against its merge base), or `branch` and `new`
/// once for each new file (the working tree against `$4`: a commit, or
/// nothing, which is the empty tree), or
/// `staged`, `unstaged`, and `new` once for each new file. A diff may have
/// NULs of its own, and anything a file holds, but never the nonce, which
/// is new each read.
const READ: &str = r#"N=$3
printf '%s\0%s\0' "$N" "$top"
g status --porcelain=v2 --branch -z -uno || exit 4
printf '\0@%s-facts\0' "$N"; FACTS
export N
LISTSif [ "$2" = branch ]; then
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
        READ.replace("NEW", &NEW_FILES_SHOWN.to_string())
            .replace("FACTS", &crate::git::facts::script())
            .replace("LISTS", &work_ids::lines())
    );
    let args = vec![folder.display().to_string(), what.into(), nonce(), from.into(), work_ids::batch_script()];
    sh(script, args, None, READ_TIMEOUT)
}

/// Exit 3 with why (no git, or not a repository), as the pane bar's read.
pub(super) fn no_repository(out: &ExecOutput) -> Option<ChangesRead> {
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
    crate::git::status_records(&mut records, &mut changes.status, &mut changes.unnamed);
    let mut new = Vec::new();
    let mut last = &b""[..];
    for section in sections {
        last = read_section(section, &mut changes, &mut new);
    }
    if out.stdout_cut {
        cut_in(last, &mut changes, &mut new);
    }
    list_new_files(&mut changes, new);
    Ok(ChangesRead::Repository(Box::new(crate::git::conflicts::split(changes))))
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
/// each new file's patch into `new`. Its name.
fn read_section<'a>(section: &'a [u8], changes: &mut Changes, new: &mut Vec<FileDiff>) -> &'a [u8] {
    let (name, body) = match section.iter().position(|b| *b == 0) {
        Some(i) => (&section[..i], &section[i + 1..]),
        None => (section, &b""[..]),
    };
    match name {
        b"work" | b"listed" => work_ids::section(name, body, changes),
        b"staged" => changes.staged = diff::parse(body),
        b"unstaged" => changes.unstaged = diff::parse(body),
        b"new" => new.extend(diff::parse(body)),
        b"base" => changes.base = Some(String::from_utf8_lossy(body).into_owned()).filter(|b| !b.is_empty()),
        b"branch" => changes.branch = diff::parse(body),
        _ => crate::git::facts::section(name, body, &mut changes.facts),
    }
    name
}

/// Marks the patch the output's cut ended in, the last of section `last`,
/// as not whole.
fn cut_in(last: &[u8], changes: &mut Changes, new: &mut [FileDiff]) {
    let patches = match last {
        b"staged" => &mut changes.staged[..],
        b"unstaged" => &mut changes.unstaged[..],
        b"branch" => &mut changes.branch[..],
        b"new" => new,
        _ => return,
    };
    if let Some(file) = patches.last_mut() {
        file.whole = false;
    }
}

/// Add the `new` files' patches to what `changes` lists (not staged; for
/// the working tree against its merge base, with the branch's), then each
/// new file past those shown by name only, with no content (not whole).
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
                whole: false,
            });
        }
    }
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
