//! This machine's **usage ID** ([`UsageId`]), kept in `usage.id` in the home
//! (16 bytes, 0600): random, made the first time an owner's client asks for
//! it, and the same from then on, so the app's anonymous usage counts count
//! the machine once however many of its owner's installs report it. The
//! daemon does nothing else with it and sends it to no host.
//!
//! An ID that couldn't be kept is never told: the next daemon would make
//! another, and the machine would count as a new one.

use crate::log::{Log, log};
use anyhow::{Context as _, Result, bail};
use std::path::Path;
use std::sync::Mutex;
use yori_net::fs;
use yori_proto::UsageId;

/// The usage ID's file in the home.
pub const USAGE_ID_FILE: &str = "usage.id";

/// The usage ID as this daemon knows it.
#[derive(Default)]
pub(crate) struct Kept(Mutex<Known>);

#[derive(Default)]
enum Known {
    /// Nobody has asked for it.
    #[default]
    NotAsked,
    Is(UsageId),
    /// It couldn't be read or made when last asked for, and the log says why.
    Unavailable,
}

impl Kept {
    /// The ID kept in `home`, made there if it has none. `None` with no
    /// home, or while it can't be read or kept: `log` says why the first
    /// time, and each later ask tries again. Blocks on the disk.
    pub(crate) fn get_or_make(&self, home: Option<&Path>, log: &Log) -> Option<UsageId> {
        let home = home?;
        // Held while the file is read or made, so two owners asking at once
        // are told the same one.
        let mut known = self.0.lock().unwrap();
        if let Known::Is(id) = *known {
            return Some(id);
        }
        match read_or_make(home, log) {
            Ok(id) => {
                *known = Known::Is(id);
                Some(id)
            }
            Err(why) => {
                if !matches!(*known, Known::Unavailable) {
                    log!(log, "yori: this machine has no usage ID, so usage counts can't match it: {why:#}");
                }
                *known = Known::Unavailable;
                None
            }
        }
    }
}

/// The ID in `home`, made if there is none. A damaged file is set aside
/// first, and `log` says so.
fn read_or_make(home: &Path, log: &Log) -> Result<UsageId> {
    let path = home.join(USAGE_ID_FILE);
    fs::clean_temps(home, &[USAGE_ID_FILE]);
    if is_damaged(&path) {
        let aside = fs::set_aside(&path)?;
        log!(log, "yori: {USAGE_ID_FILE} was damaged: moved to {}, and a new one is made", aside.display());
    }
    if let Some(id) = read(&path)? {
        return Ok(id);
    }
    let mut random = [0u8; UsageId::BYTES];
    getrandom::fill(&mut random).context("making a usage ID")?;
    if fs::write_new(&path, &random)? {
        return Ok(UsageId(random));
    }
    // Another daemon in the same home made it meanwhile.
    read(&path)?.context("it was there, and is gone again")
}

/// The ID in the file at `path`: `None` if there is no file.
fn read(path: &Path) -> Result<Option<UsageId>> {
    match fs::read_capped(path, UsageId::BYTES as u64) {
        fs::Read::Missing => Ok(None),
        fs::Read::Unreadable(why) => bail!("{USAGE_ID_FILE}: {why}"),
        fs::Read::Bytes(bytes) => match bytes.as_slice().try_into() {
            Ok(id) => Ok(Some(UsageId(id))),
            Err(_) => bail!("{USAGE_ID_FILE} is {} bytes, not {}", bytes.len(), UsageId::BYTES),
        },
    }
}

/// Whether `path` is a regular file that can't be an ID: of another length.
fn is_damaged(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|file| file.is_file() && file.len() != UsageId::BYTES as u64)
}

#[cfg(test)]
mod tests;
