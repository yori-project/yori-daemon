//! What a changes view's read says of each not-staged file in the work
//! tree, before any diff: its kind and, for a read of what isn't committed,
//! the blob id of its bytes as they are (never through a filter), so a
//! discard can check the file is still what was shown. A file too big to
//! hash in a read gets no id. The read lists new files from here too.

use super::Changes;
use crate::git::{File, FileKind, text_of};

/// The biggest file a read hashes for its id: well under git's own 512 MiB
/// threshold for big files, and a small part of the read's time.
pub const ID_FILE_LIMIT: u64 = 64 << 20;
/// The most a read hashes for ids in all, so it stays within its timeout
/// (about 2.3 s for each GiB, from the page cache).
pub const ID_READ_BUDGET: u64 = 1 << 30;

/// A not-staged path in the work tree, as the read found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkTree {
    /// A file: the blob id of its bytes as they are, and its owner's exec bit.
    File {
        /// Its id.
        id: String,
        /// It is executable.
        executable: bool,
    },
    /// A symlink: the blob id of its target, as git stores a link.
    Link {
        /// Its id.
        id: String,
    },
    /// Nothing is there.
    Gone,
    /// A folder: a nested repository, or a submodule's.
    Folder,
    /// Something that is no file, symlink or folder.
    Special,
    /// A file over [`ID_FILE_LIMIT`], or past the read's [`ID_READ_BUDGET`]:
    /// not hashed.
    TooBig,
    /// Its size, mode or id couldn't be taken (it changed while it was
    /// read, or the machine's `stat` isn't one this knows).
    Unchecked,
}

impl WorkTree {
    /// How the discard's check says it (`f <id>`, `x <id>`, `l <id>`, `-`);
    /// `None` for one that can't be checked.
    pub(super) fn word(&self) -> Option<String> {
        match self {
            WorkTree::File { id, executable: false } => Some(format!("f {id}")),
            WorkTree::File { id, executable: true } => Some(format!("x {id}")),
            WorkTree::Link { id } => Some(format!("l {id}")),
            WorkTree::Gone => Some("-".into()),
            _ => None,
        }
    }
}

/// The shell functions that take a path's work-tree facts, for the read's
/// lists and for a discard's check alike, so both take them by one rule.
/// They need `G` (git), `H` (git's raw hash of files, `--` last), `ST`
/// (`stat` printing `size:mode` for each file) and `LIMIT`.
/// `kind_of` sets `k`: `l` symlink, `r` regular file, `d` folder, `?`
/// anything else, `-` nothing there. `stat_kind` reads a `stat` line into
/// `s` (its size) and `k`: `f`, `x` (executable), `B` (over the limit), `u`
/// (unreadable). `link_id` prints a symlink's id: its target, through a
/// pipe that drops only the newline `readlink` adds. `work_of` sets `w` to
/// a path's facts as [`WorkTree::word`] says them, or its kind letter.
pub(super) const WORK_FACTS: &str = r#"kind_of() {
  if [ -L "$1" ]; then k=l
  elif [ -f "$1" ]; then k=r
  elif [ -d "$1" ]; then k=d
  elif [ -e "$1" ]; then k='?'
  else k=-; fi
}
stat_kind() {
  s=${1%%:*}; m=${1#*:}
  case $s:$m in *[!0-9:]*|:*|*:) k=u; return;; esac
  [ "$s" -le "$LIMIT" ] || { k=B; return; }
  m=${m%??}; m=${m#"${m%?}"}
  case $m in [1357]) k=x;; *) k=f;; esac
}
link_id() { readlink "./$1" | awk 'NR > 1 { printf "\n" } { printf "%s", $0 }' | $G hash-object --stdin; }
work_of() {
  kind_of "$1"
  case $k in
    l) w="l $(link_id "$1")";;
    r) stat_kind "$($ST "./$1" 2>/dev/null)"
       case $k in f|x) w="$k $($H "./$1")";; *) w=$k;; esac;;
    *) w=$k;;
  esac
}
"#;

/// The shell lines that set what [`WORK_FACTS`] needs: `H`, `LIMIT`, and
/// `ST`, the form of `stat` this machine has (GNU's or BSD's; `false`, so
/// nothing is read, when neither works).
pub(super) fn tools() -> String {
    format!(
        r#"H="$G hash-object --no-filters --"; LIMIT={ID_FILE_LIMIT}; BUDGET={ID_READ_BUDGET}
if stat -c %s:%a . >/dev/null 2>&1; then ST='stat -c %s:%a'
elif stat -f %z:%Lp . >/dev/null 2>&1; then ST='stat -f %z:%Lp'
else ST=false; fi
export G H LIMIT BUDGET ST
"#
    )
}

/// One batch of paths as a read's section `$0`: its paths, each ended by a
/// NUL; one kind letter for each, ended by a NUL; then, when `IDS` is
/// `yes`, the regular files' ids a line each, a line `.`, and each
/// symlink's id a line each (`x` where it failed). Each path is classified
/// once; a regular file's size and mode come from one `stat` for the
/// batch, and the bytes hashed so far in the read from the file `T`.
const BATCH: &str = r#"[ $# -gt 0 ] || exit 0
printf '\0@%s-%s\0' "$N" "$0"
printf '%s\0' "$@"
K=
for f; do kind_of "$f"; K=$K$k; done
if [ "$IDS" != yes ]; then printf '%s\0' "$K"; exit 0; fi
NL='
'
S=$(R=$K; for f; do c=${R%"${R#?}"}; R=${R#?}; [ "$c" != r ] || printf '%s\0' "./$f"; done | xargs -0 $ST 2>/dev/null)
nr=$(($(printf %s "$K" | tr -cd r | wc -c))); ns=$(printf '%s\n' "$S" | grep -c .)
used=; [ -z "$T" ] || read -r used < "$T"
case $used in ''|*[!0-9]*) used=;; esac
[ "$nr" -eq "$ns" ] || used=
S=$S$NL; R=$K; K=
for f; do
  c=${R%"${R#?}"}; R=${R#?}
  if [ "$c" = r ]; then
    if [ -z "$used" ]; then c=u
    else
      stat_kind "${S%%"$NL"*}"; S=${S#*"$NL"}; c=$k
      case $c in f|x) if [ $((used + s)) -gt "$BUDGET" ]; then c=B; else used=$((used + s)); fi;; esac
    fi
  fi
  K=$K$c
done
[ -z "$used" ] || echo "$used" > "$T"
printf '%s\0' "$K"
R=$K; for f; do c=${R%"${R#?}"}; R=${R#?}; case $c in f|x) printf '%s\0' "./$f";; esac; done | xargs -0 $H
echo .
R=$K; for f; do c=${R%"${R#?}"}; R=${R#?}; [ "$c" != l ] || link_id "$f" || echo x; done
exit 0"#;

/// The script each batch of a read's lists runs: [`WORK_FACTS`], then
/// [`BATCH`].
pub(super) fn batch_script() -> String {
    format!("{WORK_FACTS}{BATCH}")
}

/// The read's lines that list the work tree's not-staged and new files,
/// each batch through the script in `$5`: in a read of what isn't
/// committed (`$2`), the tracked files with not-staged changes, with ids,
/// then the new ones; in any other, the new ones only, with no ids. The
/// bytes hashed so far are kept in a temporary file for the read, removed
/// when it ends.
pub(super) fn lines() -> String {
    format!(
        r#"{tools}IDS=no; T=
if [ "$2" = uncommitted ]; then
  IDS=yes
  T=$(mktemp 2>/dev/null) && echo 0 > "$T" || T=
fi
trap 'rm -f "$T"' EXIT; trap 'exit 129' HUP INT TERM
export IDS T
[ "$IDS" != yes ] || g diff --no-renames --name-only -z -- | xargs -0 sh -c "$5" work
g ls-files -z --others --exclude-standard | xargs -0 sh -c "$5" listed
"#,
        tools = tools()
    )
}

/// Every kind letter a batch can say.
const KINDS: &[u8] = b"fxl-d?Bur";

/// What one batch of a read's section `work` or `listed` says: each path,
/// as git printed it, and what was found there. A batch the output's cut
/// ended in gives its whole paths, and nothing of them.
pub(super) fn parse_batch(body: &[u8]) -> Vec<(&[u8], WorkTree)> {
    let parts: Vec<&[u8]> = body.split(|b| *b == 0).collect();
    let n = parts.len().saturating_sub(2);
    let kinds = parts.get(n).copied().unwrap_or_default();
    if parts.len() < 2 || kinds.len() != n || !kinds.iter().all(|k| KINDS.contains(k)) {
        let whole = &parts[..parts.len().saturating_sub(1)];
        return whole.iter().map(|p| (*p, WorkTree::Unchecked)).collect();
    }
    let (regular, links) = ids(parts[n + 1], kinds);
    let mut regular = regular.into_iter();
    let mut links = links.into_iter();
    parts[..n].iter().zip(kinds).map(|(path, kind)| (*path, found(*kind, &mut regular, &mut links))).collect()
}

/// The regular files' ids and the symlinks' in `rest`, each `None` when
/// they don't number the files of `kinds` they are for (a file went while
/// it was read, or the output was cut).
fn ids(rest: &[u8], kinds: &[u8]) -> (Vec<Option<String>>, Vec<Option<String>>) {
    let text = String::from_utf8_lossy(rest);
    let lines: Vec<&str> = text.lines().collect();
    let Some(dot) = lines.iter().position(|l| *l == ".") else { return (Vec::new(), Vec::new()) };
    let count = |of: &[u8]| kinds.iter().filter(|k| of.contains(k)).count();
    let take = |part: &[&str], want: usize| -> Vec<Option<String>> {
        if part.len() != want {
            return Vec::new();
        }
        part.iter().map(|id| Some(id.to_string()).filter(|id| is_id(id))).collect()
    };
    (take(&lines[..dot], count(b"fx")), take(&lines[dot + 1..], count(b"l")))
}

/// What kind letter `kind` says, with the next id of `regular` or
/// `links` for a file or a symlink.
fn found(
    kind: u8,
    regular: &mut impl Iterator<Item = Option<String>>,
    links: &mut impl Iterator<Item = Option<String>>,
) -> WorkTree {
    match kind {
        b'f' | b'x' => match regular.next().flatten() {
            Some(id) => WorkTree::File { id, executable: kind == b'x' },
            None => WorkTree::Unchecked,
        },
        b'l' => match links.next().flatten() {
            Some(id) => WorkTree::Link { id },
            None => WorkTree::Unchecked,
        },
        b'-' => WorkTree::Gone,
        b'd' => WorkTree::Folder,
        b'?' => WorkTree::Special,
        b'B' => WorkTree::TooBig,
        _ => WorkTree::Unchecked,
    }
}

/// A blob id as git prints one: 40 or 64 hex digits.
fn is_id(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A read's batch of section `name` into `changes`: each path's facts,
/// and each new file a `listed` batch found there as a status entry.
pub(super) fn section(name: &[u8], body: &[u8], changes: &mut Changes) {
    for (path, found) in parse_batch(body) {
        if name == b"listed" && found == WorkTree::Gone {
            continue;
        }
        let path = text_of(path, &mut changes.unnamed);
        if name == b"listed" {
            changes.status.files.push(File {
                path: path.clone(),
                from: None,
                staged: '?',
                unstaged: '?',
                kind: FileKind::New,
                index: None,
            });
        }
        changes.work_ids.insert(path, found);
    }
}

#[cfg(test)]
mod tests;
