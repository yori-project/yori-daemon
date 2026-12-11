//! A change to a repository, from the changes view or the branch
//! switcher: staging and unstaging a file or a hunk, committing, switching
//! branch, or a git menu action, and how its exec ended.

use super::work_ids::{self, WORK_FACTS};
use super::{COMMIT_TIMEOUT, MAX_INPUT, PRELUDE, SWITCH_TIMEOUT, reason, sh};
use crate::git::READ_TIMEOUT;
use crate::git::diff;
use crate::{Exec, ExecOutput};
use bytes::Bytes;
use std::path::Path;

/// A change to a repository, from the changes view or the branch switcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Write {
    /// Apply one hunk's patch to the index: staging a hunk of the work
    /// tree's changes, or unstaging one of the index's. Refused,
    /// staging nothing, when the file changed since it was read.
    Hunk {
        /// The patch ([`diff::hunk_patch`]).
        patch: Vec<u8>,
        /// Its file, from the repository's top.
        path: String,
        /// Which way.
        direction: diff::Direction,
        /// The blob the index must still have for it (all zeroes: none).
        index_id: String,
        /// For staging, what the work tree's file must still hash to (all
        /// zeroes: it must be gone).
        work_id: Option<String>,
        /// The file is new: hash it as it is, with no filters (as `git
        /// diff --no-index` did).
        raw: bool,
    },
    /// `git add -- <paths>`: stage a file.
    StageFile(Vec<String>),
    /// `git reset -q -- <paths>`: unstage one (a rename's both names).
    UnstageFile(Vec<String>),
    /// `git commit -F -`: commit what is staged, with this message, its
    /// hooks run as git runs them.
    Commit(String),
    /// `git switch <branch>` (with `create`, `-c`, from `HEAD`), never
    /// forced: git refuses when changed files would be overwritten.
    Switch {
        /// The branch.
        branch: String,
        /// Make it first.
        create: bool,
    },
    /// A git menu action.
    Action(crate::git::action::Action),
}

/// Why a branch name can't be used, before git is asked: one git would
/// read as an option, or that has no characters to it.
pub fn bad_branch_name(name: &str) -> Option<String> {
    if name.trim().is_empty() {
        return Some("a branch needs a name".into());
    }
    if name.starts_with('-') || name.chars().any(|c| c.is_control() || c == ' ') {
        return Some(format!("{name:?} can't be a branch name"));
    }
    None
}

/// The exit code a write's shell line uses for a file changed since it was read.
pub(super) const CHANGED: u32 = 5;
/// The exit code for a branch name git doesn't take.
const BAD_NAME: u32 = 6;

/// The shell function `diff_ids FILE PATH INDEX WORK HOW`: whether the
/// index's blob for `PATH` is `INDEX` (all zeroes: it has none; empty: not
/// asked) and `FILE` hashes, as git would store it at `PATH` (`HOW` `raw`:
/// as it is), to `WORK` (all zeroes: nothing is there; empty: not asked):
/// the ids a diff gave. A symlink hashes as its target.
pub(super) const DIFF_IDS: &str = r#"diff_ids() {
  have=$(g rev-parse -q --verify ":0:$2" 2>/dev/null) || have=
  case $3 in '') ;; *[!0]*) [ "$have" = "$3" ] || return 1;; *) [ -z "$have" ] || return 1;; esac
  case $4 in
    '') ;;
    *[!0]*) if [ -L "$1" ]; then work=$(link_id "$1")
      elif [ "$5" = raw ]; then work=$(g hash-object --no-filters -- "./$1" 2>/dev/null)
      else work=$(g hash-object --path="$2" -- "./$1" 2>/dev/null); fi
      [ "$work" = "$4" ] || return 1;;
    *) [ ! -e "$1" ] && [ ! -L "$1" ] || return 1;;
  esac
}
"#;

const HUNK: &str = r#"p=$2
diff_ids "$p" "$p" "$3" "$4" "$5" || exit 5
if [ "$6" = yes ]; then g apply --cached -R --whitespace=nowarn -; else g apply --cached --whitespace=nowarn -; fi"#;

/// The paths a file's change names: at least one, none empty.
fn named(paths: &[String]) -> Result<Vec<String>, String> {
    if paths.is_empty() || paths.iter().any(|p| p.is_empty()) {
        return Err("which file?".into());
    }
    Ok(paths.to_vec())
}

impl Write {
    /// Its exec in the repository at `root` (absolute, on that machine),
    /// or why it can't be run at all.
    pub fn exec(&self, root: &Path) -> Result<Exec, String> {
        let root = root.display().to_string();
        match self {
            Write::Hunk { patch, path, direction, index_id, work_id, raw } => {
                if patch.len() > MAX_INPUT {
                    return Err("that hunk is too big to stage on its own: stage the file".into());
                }
                let reverse = if *direction == diff::Direction::Unstage { "yes" } else { "no" };
                let args = vec![
                    root,
                    path.clone(),
                    index_id.clone(),
                    work_id.clone().unwrap_or_default(),
                    if *raw { "raw".into() } else { "filtered".into() },
                    reverse.into(),
                ];
                let script = format!("{PRELUDE}{}{WORK_FACTS}{DIFF_IDS}{HUNK}", work_ids::tools());
                Ok(sh(script, args, Some(Bytes::from(patch.clone())), READ_TIMEOUT))
            }
            Write::StageFile(ps) => files_exec("g add -- \"$@\"", root, ps),
            Write::UnstageFile(ps) => files_exec("g reset -q -- \"$@\"", root, ps),
            Write::Commit(message) => commit_exec(root, message),
            Write::Switch { branch, create } => switch_exec(root, branch, *create),
            Write::Action(action) => action.exec(Path::new(&root)),
        }
    }

    /// How its exec ended: what git said it made (a commit's short id),
    /// or why it didn't, in git's words.
    pub fn parse(&self, out: &ExecOutput) -> Result<String, String> {
        if let Write::Action(action) = self {
            return action.parse(out);
        }
        if out.timed_out {
            let limit = match self {
                Write::Commit(_) => COMMIT_TIMEOUT,
                Write::Switch { .. } => SWITCH_TIMEOUT,
                _ => READ_TIMEOUT,
            };
            return Err(format!("git took longer than {} s, and was ended", limit.as_secs()));
        }
        match (out.code, self) {
            (Some(0), _) => Ok(String::from_utf8_lossy(&out.stdout).trim().to_string()),
            (Some(CHANGED), Write::Hunk { .. }) => Err("changed since it was read: read again".into()),
            (Some(BAD_NAME), Write::Switch { branch, .. }) => Err(format!("{branch:?} can't be a branch name")),
            (Some(127), _) => Err("git isn't installed there".into()),
            (Some(3), _) => Err("that folder isn't in a repository any more".into()),
            _ => Err(reason(out, "git failed")),
        }
    }
}

/// `git <command>` on the files `paths` names, in the repository at `root`.
fn files_exec(command: &str, root: String, paths: &[String]) -> Result<Exec, String> {
    let mut args = vec![root];
    args.extend(named(paths)?);
    Ok(sh(format!("{PRELUDE}shift; {command}"), args, None, READ_TIMEOUT))
}

/// Committing what is staged in the repository at `root`, with `message`.
fn commit_exec(root: String, message: &str) -> Result<Exec, String> {
    if message.trim().is_empty() {
        return Err("a commit needs a message".into());
    }
    if message.len() > MAX_INPUT {
        return Err("that message is too long".into());
    }
    let script = format!("{PRELUDE}g commit -q -F - || exit $?\ng rev-parse --short HEAD");
    Ok(sh(script, vec![root], Some(Bytes::from(message.to_string())), COMMIT_TIMEOUT))
}

/// Switching the repository at `root` to `branch`, made first with `create`.
fn switch_exec(root: String, branch: &str, create: bool) -> Result<Exec, String> {
    if let Some(why) = bad_branch_name(branch) {
        return Err(why);
    }
    let switch = if create { "g switch -q -c \"$2\"" } else { "g switch -q \"$2\"" };
    let script = format!("{PRELUDE}g check-ref-format --branch \"$2\" >/dev/null 2>&1 || exit 6\n{switch}");
    Ok(sh(script, vec![root, branch.to_string()], None, SWITCH_TIMEOUT))
}
