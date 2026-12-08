//! The git fence: every
//! git process started for a source, and Zig, whose build runs git, sees
//! only the source's own repository, or none, never one around it or one a
//! git hook's `GIT_DIR` names.

use std::path::Path;
use std::process::{Command, Stdio};

/// What `git rev-parse --local-env-vars` lists (as of git 2.50): the
/// variables that point git at a repository other than the one it would
/// find itself. A constant rather than asking git, since a download's build
/// may run where no git is installed; a test holds it to git's own list.
pub const GIT_LOCAL_ENV_VARS: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
];

/// `command`, fenced to the source at `source`: git's location variables
/// removed, no search above the source, a commit read as its own objects
/// (a replace ref can't swap in other bytes), and the source trusted
/// whoever owns it (`safe.directory`, from the command's own
/// configuration, the only kind git takes it from besides the user's).
pub fn fenced<'a>(command: &'a mut Command, source: &Path) -> &'a mut Command {
    for var in GIT_LOCAL_ENV_VARS {
        command.env_remove(var);
    }
    if let Some(parent) = source.parent() {
        command.env("GIT_CEILING_DIRECTORIES", parent);
    }
    command
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "safe.directory")
        .env("GIT_CONFIG_VALUE_0", source)
}

/// git, run in `source`, fenced.
pub fn git(source: &Path) -> Command {
    let mut command = Command::new("git");
    command.current_dir(source);
    fenced(&mut command, source);
    command
}

/// Run `command` (git), returning its standard output, or an error naming
/// the folder and what git said.
pub fn run_git(command: &mut Command) -> Result<Vec<u8>, String> {
    let args: Vec<_> = command.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
    let folder = command.get_current_dir().map(|d| d.display().to_string()).unwrap_or_default();
    let out = command.stdin(Stdio::null()).output().map_err(|e| {
        format!(
            "running git in {folder}: {e} (a source holding .git needs git; set YORI_VT_GHOSTTY to a copy without it)"
        )
    })?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        return Err(format!("git {} failed in {folder}: {}", args.join(" "), said.trim()));
    }
    Ok(out.stdout)
}

/// The commit checked out in `source`, in full: git reads packed and
/// worktree refs, which reading the files would miss.
pub fn checkout_commit(source: &Path) -> Result<String, String> {
    let out = run_git(git(source).args(["rev-parse", "--verify", "HEAD"]))?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

#[cfg(test)]
#[path = "tests/git_fence.rs"]
mod tests;
