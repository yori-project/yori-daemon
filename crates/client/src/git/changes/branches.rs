//! A repository's branches, as the branch switcher lists them.

use super::read::no_repository;
use super::{BRANCHES, PRELUDE, reason, sh};
use crate::git::READ_TIMEOUT;
use crate::{Exec, ExecOutput};
use std::path::{Path, PathBuf};

/// One branch, as the switcher lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    /// Its short name (`feat/x`, or `origin/feat/x` for a remote one).
    pub name: String,
    /// Its upstream, if it has one.
    pub upstream: Option<String>,
    /// Its last commit's time, in seconds since 1970.
    pub when: u64,
    /// It is checked out.
    pub current: bool,
}

/// A repository's branches: local ones by most recent commit, then
/// remote ones not checked out locally, each at most [`BRANCHES`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Branches {
    /// Its top folder.
    pub root: PathBuf,
    /// Local branches, most recent first.
    pub local: Vec<Branch>,
    /// Remote-only branches, most recent first: switching to one makes
    /// the local branch that tracks it.
    pub remote: Vec<Branch>,
    /// Remote branches a local one tracks or is named after, most recent
    /// first: not offered to switch to, but merged from.
    pub tracked: Vec<Branch>,
}

const BRANCHES_SCRIPT: &str = r#"printf '%s\n' "$top"
F='%(refname)%00%(refname:short)%00%(upstream:short)%00%(committerdate:unix)%00%(HEAD)'
printf '@local\n'; g for-each-ref --sort=-committerdate --count=COUNT --format="$F" refs/heads
printf '@remote\n'; g for-each-ref --sort=-committerdate --count=MORE --format="$F" refs/remotes"#;

/// The exec that lists the branches of the repository `folder` is in.
pub fn branches_exec(folder: &Path) -> Exec {
    let script = format!(
        "{PRELUDE}{}",
        BRANCHES_SCRIPT.replace("COUNT", &BRANCHES.to_string()).replace("MORE", &(2 * BRANCHES + 8).to_string())
    );
    sh(script, vec![folder.display().to_string()], None, READ_TIMEOUT)
}

/// The branches its exec listed.
pub fn parse_branches(out: &ExecOutput) -> Result<Option<Branches>, String> {
    if out.timed_out {
        return Err(format!("git took longer than {} s", READ_TIMEOUT.as_secs()));
    }
    if no_repository(out).is_some() {
        return Ok(None);
    }
    if out.code != Some(0) {
        return Err(reason(out, "git failed"));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines = text.lines();
    let mut b = Branches { root: PathBuf::from(lines.next().unwrap_or_default()), ..Branches::default() };
    let mut remote = false;
    for line in lines {
        match line {
            "@local" => remote = false,
            "@remote" => remote = true,
            _ => {
                let Some(branch) = branch(line) else { continue };
                if remote {
                    b.remote.push(branch);
                } else if b.local.len() < BRANCHES {
                    b.local.push(branch);
                }
            }
        }
    }
    set_apart_tracked(&mut b);
    Ok(Some(b))
}

/// One `for-each-ref` line: a branch, unless it is a remote's `HEAD` or
/// has no name.
fn branch(line: &str) -> Option<Branch> {
    let f: Vec<&str> = line.split('\0').collect();
    let [full, name, upstream, when, head] = f.as_slice() else { return None };
    if full.ends_with("/HEAD") || name.is_empty() {
        return None;
    }
    Some(Branch {
        name: name.to_string(),
        upstream: (!upstream.is_empty()).then(|| upstream.to_string()),
        when: when.parse().unwrap_or(0),
        current: head.trim() == "*",
    })
}

/// A remote branch a local one tracks, or of the same name, is that one:
/// moved from `remote` to `tracked`, and `remote` cut to [`BRANCHES`].
fn set_apart_tracked(b: &mut Branches) {
    let local: Vec<(String, Option<String>)> = b.local.iter().map(|l| (l.name.clone(), l.upstream.clone())).collect();
    (b.tracked, b.remote) = std::mem::take(&mut b.remote).into_iter().partition(|r| {
        let short = r.name.split_once('/').map(|(_, s)| s).unwrap_or(&r.name);
        local.iter().any(|(n, up)| up.as_deref() == Some(r.name.as_str()) || n == short)
    });
    b.remote.truncate(BRANCHES);
}
