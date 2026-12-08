//! Stashes: stashing the changes, and applying,
//! popping or dropping one stash by its index. There is no "drop all",
//! and a stash that applies with conflicts is left as git leaves it.

use super::changes::{PRELUDE, SWITCH_TIMEOUT, sh};
use super::conflicts;
use super::outcome::{failure, timed_out};
use crate::{Exec, ExecOutput};
use std::path::Path;

/// The most stashes a read lists.
pub const STASHES: usize = 50;

/// The most a stash's message may be, in bytes. It goes to git as an
/// argument, and an exec's arguments and environment together are bounded
/// ([`yori_proto::MAX_EXEC_ARGS`]); a quarter of that leaves room for the
/// shell line beside it, and is within what a system takes as one argument.
pub const MAX_MESSAGE: usize = yori_proto::MAX_EXEC_ARGS / 4;

/// What git prints, exiting 0, when there was nothing to stash.
const NOTHING: &str = "No local changes to save";

/// `git stash` as these run it: its pathspecs not taken literally, as
/// every other git here takes them. Stashing new files (`-u`) names the
/// whole work tree to git's own helpers with a pathspec of its making,
/// and with literal pathspecs it saves the new files but never removes
/// them, so the stash can't be applied again. No path is ever given here.
const STASH: &str = "GIT_LITERAL_PATHSPECS=0 git stash";

/// A stash action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stash {
    /// `git stash push`: the staged and not-staged changes of tracked files.
    Save {
        /// Its message; git's own ("WIP on …") with none, or only spaces.
        message: Option<String>,
        /// New files too (`-u`).
        new_files: bool,
    },
    /// `git stash apply stash@{n}`.
    Apply(u32),
    /// `git stash pop stash@{n}`: applied, then dropped unless it conflicted.
    Pop(u32),
    /// `git stash drop stash@{n}`.
    Drop(u32),
}

/// One stash, as the picker lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StashEntry {
    /// Its place in git's list: 0 is the newest.
    pub index: u32,
    /// What git calls it: `WIP on main: 3f2a9c1 tidy`, or `On main: ` and
    /// its message.
    pub subject: String,
    /// How long ago it was made, in git's words: `2 hours ago`.
    pub age: String,
}

impl StashEntry {
    /// Its name in git: `stash@{1}`.
    pub fn name(&self) -> String {
        stash_name(self.index)
    }
}

/// The name git gives the stash at `index`: `stash@{1}`.
pub fn stash_name(index: u32) -> String {
    format!("stash@{{{index}}}")
}

impl Stash {
    /// Its exec in the repository at `root`, or why it can't be run.
    pub fn exec(&self, root: &Path) -> Result<Exec, String> {
        let mut args = vec![root.display().to_string()];
        let script = match self {
            Stash::Save { message, new_files } => {
                let mut command = format!("{STASH} push");
                if *new_files {
                    command.push_str(" -u");
                }
                if let Some(message) = one_line(message.as_deref())? {
                    command.push_str(" -m \"$2\"");
                    args.push(message.to_string());
                }
                command
            }
            Stash::Apply(index) => {
                args.push(stash_name(*index));
                conflicts::counting(&format!("{STASH} apply \"$2\""), ":")
            }
            Stash::Pop(index) => {
                args.push(stash_name(*index));
                conflicts::counting(&format!("{STASH} pop \"$2\""), ":")
            }
            Stash::Drop(index) => {
                args.push(stash_name(*index));
                format!("{STASH} drop \"$2\"")
            }
        };
        Ok(sh(format!("{PRELUDE}{script}"), args, None, SWITCH_TIMEOUT))
    }

    /// How its exec ended: nothing to say, or why it didn't happen, or
    /// what it left.
    pub fn parse(&self, out: &ExecOutput) -> Result<String, String> {
        if out.timed_out {
            return Err(timed_out(SWITCH_TIMEOUT));
        }
        match (out.code, self) {
            (Some(0), Stash::Save { .. }) if String::from_utf8_lossy(&out.stdout).contains(NOTHING) => {
                Err("there's nothing to stash".into())
            }
            (Some(0), _) => Ok(String::new()),
            (Some(conflicts::LEFT), Stash::Apply(index)) => {
                Err(format!("{} applied with conflicts in {}", stash_name(*index), conflicts::files(out)))
            }
            (Some(conflicts::LEFT), Stash::Pop(index)) => Err(format!(
                "{} applied with conflicts in {}: the stash is kept",
                stash_name(*index),
                conflicts::files(out)
            )),
            _ => Err(failure(out)),
        }
    }
}

/// A stash's message as git is given it: `None` for none or only spaces,
/// refused when it is more than one line or too long.
fn one_line(message: Option<&str>) -> Result<Option<&str>, String> {
    let Some(message) = message.map(str::trim).filter(|m| !m.is_empty()) else { return Ok(None) };
    if message.len() > MAX_MESSAGE {
        return Err(format!("a stash's message is at most {} KiB", MAX_MESSAGE >> 10));
    }
    if message.chars().any(char::is_control) {
        return Err("a stash's message is one line".into());
    }
    Ok(Some(message))
}

#[cfg(test)]
#[path = "stash_tests.rs"]
mod tests;
