//! A separate pair of observations per launch. Only the holder writes the active one.

use super::{Active, ForkOrigin, Report};
use crate::holder::sweep::TokenHash;
use anyhow::Result;
use serde::{Serialize, de::DeserializeOwned};
use std::collections::BTreeSet;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use yori_net::fs::{Read, read_capped, write_private};

const LIMIT: u64 = 1024;

/// Private observation paths and the exclusion held for the lifetime of a launch.
pub(crate) struct Files {
    base: PathBuf,
    /// The launch's private parent, independent of the current foreground program.
    pub(super) exclusion: Option<ForkOrigin>,
}

fn dir(home: &Path) -> PathBuf {
    home.join("state/kept-chats")
}

fn key(hash: TokenHash) -> String {
    crate::terminal_token::hex(&hash.0)
}

impl Files {
    /// Open a launch's observations for reading or hook reporting.
    pub(super) fn new(home: &Path, hash: TokenHash) -> Self {
        Self { base: dir(home).join(key(hash)), exclusion: None }
    }

    /// The holder's writer retains lineage even after the first program changes.
    pub(crate) fn for_launch(
        home: &Path,
        hash: TokenHash,
        command: &[String],
        env: &[(String, String)],
    ) -> Result<Self> {
        Ok(Self { exclusion: ForkOrigin::launch(command, env)?, ..Self::new(home, hash) })
    }

    pub(super) fn active(&self) -> Option<Active> {
        read(&self.base.with_extension("active"))
    }

    pub(super) fn report(&self) -> Option<Report> {
        read(&self.base.with_extension("report"))
    }

    pub(super) fn observe(&self, active: &Active) -> Result<()> {
        write(&self.base.with_extension("active"), active)
    }

    pub(super) fn remember(&self, report: &Report) -> Result<()> {
        write(&self.base.with_extension("report"), report)
    }

    // An arriving agent may already have sent its hook when the
    // outgoing agent's last foreground change reaches the holder.
    pub(super) fn clear_active(&self) -> std::io::Result<()> {
        remove(&self.base.with_extension("active"))
    }

    pub(crate) fn clear(&self) -> std::io::Result<()> {
        self.clear_active()?;
        remove(&self.base.with_extension("report"))
    }
}

fn write(path: &Path, value: &impl Serialize) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new().mode(0o700).create(parent).or_else(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists && parent.symlink_metadata()?.is_dir() {
                Ok(())
            } else {
                Err(e)
            }
        })?;
    }
    write_private(path, &serde_json::to_vec(value)?)
}

fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    if !path.parent()?.symlink_metadata().ok()?.is_dir() {
        return None;
    }
    let Read::Bytes(bytes) = read_capped(path, LIMIT) else { return None };
    serde_json::from_slice(&bytes).ok()
}

fn remove(path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        match parent.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            result => ensure_directory(result?)?,
        }
    }
    match std::fs::remove_file(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn ensure_directory(metadata: std::fs::Metadata) -> std::io::Result<()> {
    if metadata.is_dir() {
        return Ok(());
    }
    Err(std::io::ErrorKind::NotADirectory.into())
}

/// After adoption, only current and uncertain launches can still report.
pub(crate) fn prune(home: &Path, hashes: Vec<TokenHash>) -> std::io::Result<()> {
    let live: BTreeSet<_> = hashes.into_iter().map(key).collect();
    if !dir(home).symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Ok(());
    }
    crate::state::clean_temps(&dir(home));
    let entries = match std::fs::read_dir(dir(home)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    for entry in entries {
        let path = entry?.path();
        if is_orphan(&path, &live) {
            remove(&path)?;
        }
    }
    Ok(())
}

fn is_orphan(path: &Path, live: &BTreeSet<String>) -> bool {
    let Some(stem) = path.file_stem().and_then(|n| n.to_str()) else { return false };
    !live.contains(stem)
        && stem.len() == 64
        && stem.bytes().all(|b| b.is_ascii_hexdigit())
        && matches!(path.extension().and_then(|x| x.to_str()), Some("active" | "report"))
}
