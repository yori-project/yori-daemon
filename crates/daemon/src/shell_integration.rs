//! Shell integration for interactive login shells Yori starts.
//!
//! For `zsh`, Yori prepares `<home>/shell/zsh/` with a `.zshenv` shim and a
//! `shift-select.zsh` script. The holder points `ZDOTDIR` there only when
//! spawning an interactive login `zsh` (never for explicit commands or execs),
//! saving any existing `ZDOTDIR` in `YORI_ORIG_ZDOTDIR`. The shim immediately
//! restores `ZDOTDIR`, sources the user's own `.zshenv`, and installs a
//! one-shot `precmd` hook so Shift+Arrow / Shift+Option+Arrow selection binds
//! after `.zshrc` and `.zlogin` finish (without touching vi-mode or any key
//! the user already bound). Set `YORI_SHELL_INTEGRATION=0` to disable it.

use anyhow::{Context as _, Result};
use std::ffi::{OsStr, OsString};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Internal hand-off variable carrying `<home>/shell/zsh` from the daemon to
/// the holder; always stripped before the child process starts.
pub(crate) const ZSH_DIR_VAR: &str = "YORI_ZSH_DIR";
/// Preserves the caller's original `ZDOTDIR` across the `.zshenv` shim.
const ORIG_ZDOTDIR_VAR: &str = "YORI_ORIG_ZDOTDIR";
/// Setting this to `"0"` turns off Yori's shell integration.
const DISABLE_VAR: &str = "YORI_SHELL_INTEGRATION";

const ZSHENV: &str = r#"# Yori zsh startup shim: restores ZDOTDIR, runs the user .zshenv, and
# installs shift-select once .zshrc and .zlogin have finished.
if [[ -n ${YORI_ORIG_ZDOTDIR+x} ]]; then
  builtin export ZDOTDIR=$YORI_ORIG_ZDOTDIR
  builtin unset YORI_ORIG_ZDOTDIR
else
  builtin unset ZDOTDIR
fi

{
  builtin typeset _yori_user_zshenv="${ZDOTDIR:-$HOME}/.zshenv"
  [[ -r $_yori_user_zshenv ]] && builtin source -- "$_yori_user_zshenv"
} always {
  builtin unset _yori_user_zshenv
  if [[ -o interactive ]]; then
    builtin typeset -g _yori_shell_dir="${${(%):-%x}:A:h}"
    builtin typeset -ga precmd_functions
    _yori_shell_init() {
      precmd_functions=(${precmd_functions:#_yori_shell_init})
      builtin unfunction -- _yori_shell_init 2>/dev/null
      builtin typeset _yori_script="$_yori_shell_dir/shift-select.zsh"
      builtin unset _yori_shell_dir
      [[ -r $_yori_script ]] && builtin source -- "$_yori_script"
    }
    precmd_functions+=(_yori_shell_init)
  fi
}
"#;

const SHIFT_SELECT: &str = r#"# Shift+Arrow / Shift+Option+Arrow text selection for zsh emacs mode.
[[ $(builtin bindkey -lL main 2>/dev/null) == *emacs* ]] || return 0
builtin bindkey -l shiftselect >/dev/null 2>&1 && return 0

_yori_shift_move() {
  emulate -L zsh
  if (( !REGION_ACTIVE )); then
    zle set-mark-command
    zle -K shiftselect
  fi
  zle "${WIDGET#_yori_shift_}"
  if (( MARK == CURSOR )); then
    REGION_ACTIVE=0
    zle -K main
  fi
}

_yori_shift_delete() {
  emulate -L zsh
  if (( MARK == CURSOR )); then
    REGION_ACTIVE=0
    zle -K main
    zle -U -- "$KEYS"
  else
    zle kill-region -w
    zle -K main
  fi
}

_yori_shift_replace() {
  emulate -L zsh
  zle kill-region -w
  zle -K main
  zle -U -- "$KEYS"
}

_yori_shift_deselect() {
  emulate -L zsh
  REGION_ACTIVE=0
  zle -K main
  zle -U -- "$KEYS"
}

_yori_shift_cancel() {
  emulate -L zsh
  REGION_ACTIVE=0
  zle -K main
}

_yori_shift_paste() {
  emulate -L zsh
  zle kill-region -w
  zle -K main
  zle bracketed-paste
}

builtin bindkey -N shiftselect
builtin bindkey -M shiftselect -R "^@"-"^Z" _yori_shift_deselect
builtin bindkey -M shiftselect -R "^\\"-"^_" _yori_shift_deselect
builtin bindkey -M shiftselect -R " "-"~" _yori_shift_replace
builtin bindkey -M shiftselect -R "\M-^@"-"\M-^?" _yori_shift_replace
builtin bindkey -M shiftselect "^?" _yori_shift_delete
builtin bindkey -M shiftselect "^H" _yori_shift_delete
builtin bindkey -M shiftselect "\e[3~" _yori_shift_delete
builtin bindkey -M shiftselect "\e^?" _yori_shift_delete
builtin bindkey -M shiftselect "\e^H" _yori_shift_delete
builtin bindkey -M shiftselect "\ed" _yori_shift_delete
builtin bindkey -M shiftselect "\e[3;3~" _yori_shift_delete
builtin bindkey -M shiftselect "\e[200~" _yori_shift_paste
builtin bindkey -M shiftselect "^[" _yori_shift_cancel
builtin bindkey -M shiftselect "^G" _yori_shift_cancel
for _yori_k in "\e[D" "\e[C" "\e[A" "\e[B" "\eOD" "\eOC" "\eOA" "\eOB" "\eb" "\ef" "\e[H" "\e[F" "\eOH" "\eOF"; do
  builtin bindkey -M shiftselect "$_yori_k" _yori_shift_deselect
done

zle -N _yori_shift_delete
zle -N _yori_shift_replace
zle -N _yori_shift_deselect
zle -N _yori_shift_cancel
zle -N _yori_shift_paste

builtin typeset -a _yori_shift_keys
_yori_shift_keys=(
  "\e[1;2D" backward-char
  "\e[1;2C" forward-char
  "\e[1;2A" up-line
  "\e[1;2B" down-line
  "\e[1;4D" backward-word
  "\e[1;4C" forward-word
  "\e[1;6D" backward-word
  "\e[1;6C" forward-word
  "\e[1;2H" beginning-of-line
  "\e[1;2F" end-of-line
)
builtin typeset _yori_seq _yori_target
for _yori_seq _yori_target in "${_yori_shift_keys[@]}"; do
  zle -N "_yori_shift_${_yori_target}" _yori_shift_move
  builtin bindkey -M shiftselect "$_yori_seq" "_yori_shift_${_yori_target}"
  if [[ $(builtin bindkey -M emacs "$_yori_seq" 2>/dev/null) == *"undefined-key"* ]]; then
    builtin bindkey -M emacs "$_yori_seq" "_yori_shift_${_yori_target}"
  fi
done
builtin unset _yori_k _yori_seq _yori_target _yori_shift_keys
"#;

/// Prepare the `zsh` startup directory env entry for an interactive default
/// shell when the daemon has a home directory; `None` for explicit commands,
/// in-memory daemons, or if writing fails (shell startup still proceeds).
pub(crate) async fn env_for_spawn(home: &Option<PathBuf>, command: &Option<Vec<String>>) -> Option<(String, String)> {
    let (None, Some(home)) = (command, home) else { return None };
    let h = home.clone();
    let dir = tokio::task::spawn_blocking(move || ensure_zsh_dir(&h)).await.ok()?.ok()?;
    Some((ZSH_DIR_VAR.into(), dir.to_string_lossy().into_owned()))
}

/// Ensure `<home>/shell/zsh/` holds the current startup shim and shift-select
/// script, returning the directory path to hand to `zsh` as `ZDOTDIR`.
pub(crate) fn ensure_zsh_dir(home: &Path) -> Result<PathBuf> {
    let dir = home.join("shell").join("zsh");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .with_context(|| format!("creating {}", dir.display()))?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    write_if_changed(&dir.join(".zshenv"), ZSHENV.as_bytes())?;
    write_if_changed(&dir.join("shift-select.zsh"), SHIFT_SELECT.as_bytes())?;
    Ok(dir)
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

/// Apply Yori's `zsh` `ZDOTDIR` shim to `env` when spawning an interactive
/// default `zsh` shell, and always strip the internal hand-off variable.
pub(crate) fn apply_zsh_env(env: &mut Vec<(OsString, OsString)>, shell: &Path, is_default_shell: bool) {
    let zsh_dir = take(env, ZSH_DIR_VAR);
    let disabled = env.iter().rev().find(|(k, _)| k == DISABLE_VAR).is_some_and(|(_, v)| v == "0");
    let is_zsh = shell.file_name().and_then(OsStr::to_str).is_some_and(|name| name.trim_start_matches('-') == "zsh");
    if !is_default_shell || !is_zsh || disabled {
        return;
    }
    let Some(zsh_dir) = zsh_dir else { return };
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
