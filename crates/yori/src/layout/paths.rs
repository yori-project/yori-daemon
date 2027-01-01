//! The local app's state and configuration are independent of YORI_HOME.

use anyhow::{Context as _, Result};
use std::{env, path::PathBuf};

pub(super) fn layouts() -> Result<PathBuf> {
    let config = match folder("YORI_CONFIG_HOME") {
        Some(path) => path,
        None if cfg!(windows) => required("APPDATA")?.join("Yori"),
        None => xdg("XDG_CONFIG_HOME", ".config")?,
    };
    Ok(config.join("layouts"))
}

pub(super) fn socket() -> Result<PathBuf> {
    let state = match folder("YORI_APP_HOME") {
        Some(path) => path,
        None if cfg!(target_os = "macos") => required("HOME")?.join("Library/Application Support/Yori"),
        None if cfg!(windows) => required("LOCALAPPDATA")?.join("Yori/state"),
        None => xdg("XDG_STATE_HOME", ".local/state")?,
    };
    Ok(state.join("app.sock"))
}

fn xdg(name: &str, default: &str) -> Result<PathBuf> {
    let base = match folder(name).filter(|p| p.is_absolute()) {
        Some(base) => base,
        None => required("HOME")?.join(default),
    };
    Ok(base.join("yori"))
}

fn required(name: &str) -> Result<PathBuf> {
    folder(name).with_context(|| format!("{name} is not set"))
}

fn folder(name: &str) -> Option<PathBuf> {
    env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}
