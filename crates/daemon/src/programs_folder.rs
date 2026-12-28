//! `YORI_HOME/bin`, the folder that puts `yori` on `PATH` in everything this
//! daemon starts. It holds one link, `yori`, to the binary the daemon was
//! installed as: never to a build's private copy, which is pruned and which
//! `yori update` must not replace.
//!
//! The daemon names the folder in [`FOLDER_VAR`]. The holder puts it first on
//! `PATH` ([`put_first`]), and what runs after a person's startup files, which
//! often rebuild `PATH`, puts it back: the shell integration at a prompt, and
//! the login shell's command for an exec.

use crate::shell_integration;
use anyhow::{Context as _, Result, bail};
use std::ffi::OsString;
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt as _, symlink};
use std::path::{Path, PathBuf};

/// Names the folder in a terminal's environment. Never inherited: a daemon
/// started inside another home's terminal would pass on that home's.
pub(crate) const FOLDER_VAR: &str = "YORI_PROGRAMS";

const PATH_VAR: &str = "PATH";

fn folder(home: &Path) -> PathBuf {
    home.join("bin")
}

/// Make `YORI_HOME/bin/yori` lead to `installed`. Anything there that isn't a
/// link is the person's, and is left alone.
pub(crate) fn link_yori(home: &Path, installed: &Path) -> Result<()> {
    // A daemon started through this very link would point it at itself.
    let target = std::fs::canonicalize(installed).with_context(|| format!("finding {}", installed.display()))?;
    let folder = folder(home);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)
        .with_context(|| format!("making {}", folder.display()))?;
    let link = folder.join("yori");
    match std::fs::read_link(&link) {
        Ok(now) if now == target => return Ok(()),
        Err(e) if e.kind() == ErrorKind::InvalidInput => bail!("{} isn't a link: left as it is", link.display()),
        _ => {}
    }
    let new = folder.join(".yori.new");
    let _ = std::fs::remove_file(&new);
    symlink(&target, &new).with_context(|| format!("linking {}", new.display()))?;
    std::fs::rename(&new, &link).with_context(|| format!("putting {} in place", link.display()))
}

/// The link itself: it stays where it is when Yori is updated.
pub(crate) fn yori(home: &Path) -> Result<PathBuf> {
    Ok(std::path::absolute(folder(home).join("yori"))?)
}

/// The entry that names the folder to a holder, once `yori` is in it.
pub(crate) fn environment(home: Option<&Path>) -> Option<(String, String)> {
    let folder = std::path::absolute(folder(home?)).ok()?;
    folder.join("yori").symlink_metadata().ok()?;
    Some((FOLDER_VAR.into(), folder.into_os_string().into_string().ok()?))
}

/// Put the folder `env` names first on its `PATH`, and nowhere else in it.
/// With shell integration turned off, `env` stops naming it, so nothing
/// touches that `PATH` again.
pub(crate) fn put_first(env: &mut Vec<(OsString, OsString)>) {
    let Some(folder) = last(env, FOLDER_VAR) else { return };
    let path = last(env, PATH_VAR).filter(|path| !path.is_empty());
    let others = path.iter().flat_map(std::env::split_paths).filter(|dir| *dir != folder);
    // A folder with a `:` in it can't be on any `PATH`.
    let Ok(joined) = std::env::join_paths(std::iter::once(PathBuf::from(&folder)).chain(others)) else { return };
    env.retain(|(key, _)| key != PATH_VAR);
    env.push((PATH_VAR.into(), joined));
    if shell_integration::turned_off(env) {
        env.retain(|(key, _)| key != FOLDER_VAR);
    }
}

fn last(env: &[(OsString, OsString)], key: &str) -> Option<OsString> {
    env.iter().rev().find(|(name, _)| name == key).map(|(_, value)| value.clone())
}

#[cfg(test)]
mod tests;
