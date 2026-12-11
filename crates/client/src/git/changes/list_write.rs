//! Staging or unstaging a list of paths in one exec, any number of them:
//! Stage all and Unstage all. The paths go on the exec's input, so the
//! list isn't held by the 256 KiB its arguments may take, and `xargs`
//! hands them to git in batches.

use super::{Changes, MAX_INPUT, PRELUDE, WRITE_TIMEOUT, find, nonce, sh};
use crate::git::outcome;
use crate::{Exec, ExecOutput};
use bytes::Bytes;
use std::path::Path;

/// A change to a list of paths, from the repository's top, made from the
/// read that listed them ([`Changes::stage_list`],
/// [`Changes::unstage_list`]), which knows which names it holds exactly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListWrite {
    list: List,
    /// The paths the read named exactly: the ones sent.
    paths: Vec<String>,
    /// How many it couldn't name.
    unnamed: usize,
    /// The marker's nonce, before which the output counts nothing.
    nonce: String,
}

/// Which list a list's write is: what it does with each path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    /// Stage all: `git add --` each path of the Not staged list.
    Stage,
    /// Unstage all: `git reset -q --` each path of the Staged list.
    Unstage,
}

/// What a list's write did besides its staging or unstaging.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Listed {
    /// Listed paths gone since the read, passed over.
    pub gone: usize,
    /// Listed paths the read couldn't name exactly (their names aren't
    /// UTF-8, so the crate holds them with U+FFFD): not sent, and not
    /// counted as gone.
    pub unnamed: usize,
}

impl Changes {
    /// `git add --` each of `paths` (the Not staged list's), as this read
    /// names them. One gone since the read (neither in the work tree nor
    /// in the index), a listed file that is now a folder, or a listed
    /// nested repository (`dir/`) that is no longer one, is passed over
    /// and counted.
    pub fn stage_list(&self, paths: Vec<String>) -> ListWrite {
        self.list(List::Stage, paths)
    }

    /// `git reset -q --` each of `paths` (the Staged list's, a rename's
    /// both names), as this read names them. Git passes over a path it no
    /// longer has, and nothing is counted gone.
    pub fn unstage_list(&self, paths: Vec<String>) -> ListWrite {
        self.list(List::Unstage, paths)
    }

    fn list(&self, list: List, paths: Vec<String>) -> ListWrite {
        let (paths, unnamed): (Vec<String>, Vec<String>) = paths.into_iter().partition(|p| self.names_exactly(p));
        ListWrite { list, paths, unnamed: unnamed.len(), nonce: nonce() }
    }
}

/// Whether `paths` fit one exec's input, each ended by a NUL.
pub fn list_fits(paths: &[String]) -> bool {
    paths.iter().map(|p| p.len() + 1).sum::<usize>() <= MAX_INPUT
}

/// Each batch of a list to stage: the paths there go on (to fd 4), a
/// folder only as a submodule the index holds or as git listed one
/// (`dir/`, a nested repository) while it is still a repository's top,
/// anything else gone (a newline on fd 3); the paths not there go to
/// `$I`, which keeps those the index has (a deletion to stage).
const KEEP: &str = r#"[ $# -gt 0 ] || exit 0
top() { [ "$(cd "./$1" && $G rev-parse --is-inside-work-tree --show-cdup 2>/dev/null)" = true ]; }
{ for f; do
    if [ -L "$f" ]; then printf '%s\0' "$f" >&4
    elif [ -d "$f" ]; then
      case $f in
        */) if top "$f"; then printf '%s\0' "$f" >&4; else echo >&3; fi;;
        *) case $($G ls-files -s -- "$f") in "160000 "*) printf '%s\0' "$f" >&4;; *) echo >&3;; esac;;
      esac
    elif [ -e "$f" ]; then printf '%s\0' "$f" >&4
    else printf '%s\0' "$f"; fi
  done | xargs -0 sh -c "$I" sh; } 4>&1"#;

/// The paths not in the work tree that the index has, to stdout; a
/// newline on fd 3 for each it hasn't. One git for the batch, then one
/// for each path only when some aren't there.
const INDEXED: &str = r#"[ $# -gt 0 ] || exit 0
if $G ls-files --error-unmatch -- "$@" >/dev/null 2>&1; then printf '%s\0' "$@"; exit 0; fi
for f; do
  if $G ls-files --error-unmatch -- "$f" >/dev/null 2>&1; then printf '%s\0' "$f"; else echo >&3; fi
done"#;

/// Staging the list on the input: the marker `NUL @<nonce>-gone NUL`
/// first (a login shell may print before it), then what is kept goes to
/// `git add --` in batches, never with no path, and each gone path is a
/// newline on stdout. A batch git refuses stops the rest.
const STAGE: &str = r#"K=$2; I=$3; export G I
printf '\0@%s-gone\0' "$4"
exec 3>&1
xargs -0 sh -c "$K" sh | xargs -0 sh -c '[ $# -gt 0 ] || exit 0; $G add -- "$@" >&2 || exit 255' sh"#;

/// Unstaging the list on the input, in batches, never with no path.
const UNSTAGE: &str = r#"export G
xargs -0 sh -c '[ $# -gt 0 ] || exit 0; $G reset -q -- "$@" || exit 255' sh"#;

impl ListWrite {
    /// Which list it is.
    pub fn list(&self) -> List {
        self.list
    }

    /// The paths it sends, from the repository's top: those of the list
    /// the read named exactly, in the list's order.
    pub fn paths(&self) -> &[String] {
        &self.paths
    }

    /// Its exec in the repository at `root` (absolute, on that machine),
    /// or why it can't be run: an empty list, a path that is empty or
    /// holds a NUL, or a list past what one exec takes ([`list_fits`]).
    pub fn exec(&self, root: &Path) -> Result<Exec, String> {
        let word = match self.list {
            List::Stage => "stage",
            List::Unstage => "unstage",
        };
        let paths = &self.paths;
        if (paths.is_empty() && self.unnamed == 0) || paths.iter().any(|p| p.is_empty() || p.contains('\0')) {
            return Err("which files?".into());
        }
        if !list_fits(paths) {
            return Err(format!("too many files to {word} at once: {word} them in a terminal"));
        }
        let input: Vec<u8> = paths.iter().flat_map(|p| p.bytes().chain([0])).collect();
        let (root, stdin) = (root.display().to_string(), Some(Bytes::from(input)));
        Ok(match self.list {
            List::Stage => {
                let args = vec![root, KEEP.into(), INDEXED.into(), self.nonce.clone()];
                sh(format!("{PRELUDE}{STAGE}"), args, stdin, WRITE_TIMEOUT)
            }
            List::Unstage => sh(format!("{PRELUDE}{UNSTAGE}"), vec![root], stdin, WRITE_TIMEOUT),
        })
    }

    /// How its exec ended: what it passed over, or why it failed, in
    /// git's words (batches before the one git refused are done).
    pub fn parse(&self, out: &ExecOutput) -> Result<Listed, String> {
        if out.timed_out {
            return Err(outcome::timed_out(WRITE_TIMEOUT));
        }
        if out.code != Some(0) {
            return Err(outcome::failure(out));
        }
        Ok(Listed { gone: self.gone(out)?, unnamed: self.unnamed })
    }

    /// The gone paths' newlines after the marker; none for an unstaging.
    fn gone(&self, out: &ExecOutput) -> Result<usize, String> {
        if self.list == List::Unstage {
            return Ok(0);
        }
        let marker = format!("\0@{}-gone\0", self.nonce);
        let at = find(&out.stdout, marker.as_bytes()).ok_or("the staging said nothing: read again")?;
        Ok(out.stdout[at + marker.len()..].iter().filter(|b| **b == b'\n').count())
    }
}

#[cfg(test)]
mod tests;
