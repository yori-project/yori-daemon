//! Shell integration for interactive login shells Yori starts.
//!
//! - For `zsh`, Yori prepares `<home>/shell/zsh/` with a `.zshenv` shim,
//!   `shift-select.zsh`, and `prompt-marks.zsh` (OSC 133 A/B/C/D). The holder
//!   points `ZDOTDIR` there only when spawning an interactive default `zsh`,
//!   saving any existing `ZDOTDIR` in `YORI_ORIG_ZDOTDIR`.
//! - For `bash`, Yori prepares `<home>/shell/bash/init.bash` which sources the
//!   user's login profile and installs OSC 133 A/B/C/D hooks, passed via
//!   `--rcfile` when spawning an interactive default `bash`.
//! - `fish` runs [`FISH_INIT`] after its own configuration.
//!
//! Each also puts Yori's programs folder back at the front of `PATH`
//! ([`crate::programs_folder`]), after the user's startup files.
//!
//! Set `YORI_SHELL_INTEGRATION=0` to disable shell integration.

mod scripts;

use anyhow::{Context as _, Result};
use scripts::{BASH_INIT, FISH_INIT, SHIFT_SELECT, ZSH_PROMPT_MARKS, ZSHENV};
use std::ffi::{OsStr, OsString};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Internal hand-off variable carrying `<home>/shell/zsh` from the daemon to
/// the holder; always stripped before the child process starts.
pub(crate) const ZSH_DIR_VAR: &str = "YORI_ZSH_DIR";
/// Internal hand-off variable carrying `<home>/shell/bash/init.bash` from the
/// daemon to the holder; always stripped before the child process starts.
pub(crate) const BASH_RC_VAR: &str = "YORI_BASH_RC";
/// Preserves the caller's original `ZDOTDIR` across the `.zshenv` shim.
const ORIG_ZDOTDIR_VAR: &str = "YORI_ORIG_ZDOTDIR";
/// Setting this to `"0"` turns off Yori's shell integration.
const DISABLE_VAR: &str = "YORI_SHELL_INTEGRATION";

/// An automatic resume must fail if its original folder disappeared.
/// Only interpreted in the daemon's extra environment and stripped by the holder.
pub(crate) const REQUIRE_FOLDER: &str = "YORI_REQUIRE_FOLDER";

/// Prepare the shell integration env entries for an interactive default shell
/// when the daemon has a home directory; empty for explicit commands, in-memory
/// daemons, or if writing fails (shell startup still proceeds).
pub(crate) async fn env_for_spawn(
    home: &Option<PathBuf>,
    command: &Option<Vec<String>>,
    by: Option<&yori_proto::Person>,
) -> Vec<(String, String)> {
    if command.is_some() && by.is_none() {
        return vec![(REQUIRE_FOLDER.into(), "1".into())];
    }
    let (None, Some(home)) = (command, home) else { return Vec::new() };
    let h = home.clone();
    tokio::task::spawn_blocking(move || ensure_shell_env(&h)).await.ok().unwrap_or_default()
}

fn ensure_shell_env(home: &Path) -> Vec<(String, String)> {
    let mut env = Vec::new();
    if let Ok(dir) = ensure_zsh_dir(home) {
        env.push((ZSH_DIR_VAR.into(), dir.to_string_lossy().into_owned()));
    }
    if let Ok(rc) = ensure_bash_rc(home) {
        env.push((BASH_RC_VAR.into(), rc.to_string_lossy().into_owned()));
    }
    env
}

/// Ensure `<home>/shell/zsh/` holds the current startup shim, shift-select, and
/// OSC 133 prompt-marks scripts, returning the directory path for `ZDOTDIR`.
pub(crate) fn ensure_zsh_dir(home: &Path) -> Result<PathBuf> {
    let dir = ensure_private_dir(&home.join("shell").join("zsh"))?;
    write_if_changed(&dir.join(".zshenv"), ZSHENV.as_bytes())?;
    write_if_changed(&dir.join("shift-select.zsh"), SHIFT_SELECT.as_bytes())?;
    write_if_changed(&dir.join("prompt-marks.zsh"), ZSH_PROMPT_MARKS.as_bytes())?;
    Ok(dir)
}

/// Ensure `<home>/shell/bash/init.bash` holds the current bash OSC 133 startup
/// script, returning its path for `bash --rcfile`.
pub(crate) fn ensure_bash_rc(home: &Path) -> Result<PathBuf> {
    let dir = ensure_private_dir(&home.join("shell").join("bash"))?;
    let rc = dir.join("init.bash");
    write_if_changed(&rc, BASH_INIT.as_bytes())?;
    Ok(rc)
}

fn ensure_private_dir(dir: &Path) -> Result<PathBuf> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .with_context(|| format!("creating {}", dir.display()))?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    Ok(dir.to_path_buf())
}

/// Atomically write `content` to `path` (mode `0600`) when missing or stale.
fn write_if_changed(path: &Path, content: &[u8]) -> Result<()> {
    if std::fs::read(path).ok().as_deref() == Some(content) {
        return Ok(());
    }
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let temp = path.with_file_name(format!(".{name}.tmp.{}.{n}", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)
        .with_context(|| format!("writing {}", temp.display()))?;
    use std::io::Write as _;
    let written = file.write_all(content).and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&temp);
        return Err(e).with_context(|| format!("writing {}", path.display()));
    }
    std::fs::rename(&temp, path).with_context(|| format!("installing {}", path.display()))?;
    Ok(())
}

/// Whether `env` asks for no shell integration.
pub(crate) fn turned_off(env: &[(OsString, OsString)]) -> bool {
    env.iter().rev().find(|(k, _)| k == DISABLE_VAR).is_some_and(|(_, v)| v == "0")
}

/// Apply Yori's shell integration to `env` when spawning an interactive default
/// shell, always stripping internal hand-off variables. Returns the arguments
/// that shell is started with: none when it needs none, or isn't integrated.
pub(crate) fn apply_shell_env(
    env: &mut Vec<(OsString, OsString)>,
    shell: &Path,
    is_default_shell: bool,
) -> Vec<OsString> {
    let zsh_dir = take(env, ZSH_DIR_VAR);
    let bash_rc = take(env, BASH_RC_VAR);
    if !is_default_shell || turned_off(env) {
        return Vec::new();
    }
    let name = shell.file_name().and_then(OsStr::to_str).unwrap_or_default().trim_start_matches('-');
    match (name, zsh_dir, bash_rc) {
        ("zsh", Some(dir), _) => {
            apply_zsh(env, dir);
            Vec::new()
        }
        ("bash", _, Some(rc)) => vec!["--rcfile".into(), rc, "-i".into()],
        ("fish", ..) => ["--login", "--init-command", FISH_INIT].map(OsString::from).to_vec(),
        _ => Vec::new(),
    }
}

fn apply_zsh(env: &mut Vec<(OsString, OsString)>, zsh_dir: OsString) {
    let orig = take(env, "ZDOTDIR");
    take(env, ORIG_ZDOTDIR_VAR);
    if let Some(orig) = orig {
        env.push((OsString::from(ORIG_ZDOTDIR_VAR), orig));
    }
    env.push((OsString::from("ZDOTDIR"), zsh_dir));
}

fn take(env: &mut Vec<(OsString, OsString)>, key: &str) -> Option<OsString> {
    let mut value = None;
    env.retain(|(k, v)| {
        if k == key {
            value = Some(v.clone());
            false
        } else {
            true
        }
    });
    value
}

#[cfg(test)]
mod tests;
