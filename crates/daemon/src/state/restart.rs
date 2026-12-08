//! `restart.state`: every terminal's screen as a daemon
//! handed over, and its event epoch and `seq`, saved for the next daemon
//! and read back, older formats included.

mod v1;
mod v10;
mod v11;
mod v5;
mod v9;

use super::write_atomic;
use crate::version::STATE_FORMAT;
use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use yori_proto::BuildInfo;

/// The screens a daemon saved for the next one.
pub fn restart_file(home: &Path) -> PathBuf {
    home.join("state").join("restart.state")
}

/// Every terminal's screen at the moment a daemon handed over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Restart {
    pub saved_by: BuildInfo,
    pub screens: Vec<SavedScreen>,
    /// Where the handing-over daemon's events were (format 6): the next one
    /// carries them on, in the same epoch. `None` once a daemon has taken the
    /// file over and keeps only the screens of unreachable terminals in it: a
    /// daemon that then starts after a crash starts a new epoch.
    pub events: Option<Carried>,
}

/// A daemon's event epoch and the `seq` of its last event, for the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Carried {
    pub epoch: u64,
    pub seq: u64,
}

/// The largest `restart.state` a daemon reads (many terminals' snapshots).
pub const MAX_RESTART_FILE: u64 = 4 << 30;

/// One terminal's screen and the output position it reflects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedScreen {
    /// The build of the holder the terminal runs in (for people reading).
    pub holder: String,
    /// That holder's instance id (its hello) and the terminal's id in it:
    /// together they say which terminal this is. Holders of one build all
    /// number their terminals from 1, so the build alone wouldn't.
    pub instance: u64,
    pub terminal: u64,
    pub name: String,
    pub cols: u16,
    pub rows: u16,
    /// Every output byte before this offset is in `screen`.
    pub offset: u64,
    pub screen: SavedImage,
    /// Why the screen was already approximate when it was saved, if it was.
    pub approximate: Option<String>,
    /// The program, as `yori ls` shows it.
    pub command: String,
    /// The file name of its holder's socket in `YORI_HOME/holders/`: if
    /// that holder still listens but doesn't answer the next daemon, the
    /// terminal is kept, **unreachable**, until it does.
    pub socket: Option<String>,
    /// Its program's status records and turns (format 10);
    /// the own record's words, when its state began and which program
    /// wrote it (format 11).
    pub agent: crate::agent::SavedRecords,
}

/// How a screen is saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SavedImage {
    /// libghostty-vt's full snapshot (`yori_vt::Screen::snapshot`): both
    /// screens and all the scrollback.
    /// The snapshot format has no compatibility promise across Ghostty
    /// builds, so it says which format version (`yori_vt::snapshot_format`)
    /// and Ghostty commit (`yori_vt::GHOSTTY_COMMIT`) wrote it.
    Snapshot { format: u16, ghostty: String, bytes: Vec<u8> },
    /// A redraw (the visible screen only, no scrollback): what format 1
    /// files hold, and what is saved if a snapshot can't be taken.
    Redraw(Vec<u8>),
}

/// Save `restart` for the next daemon.
pub fn save_restart(home: &Path, restart: &Restart) -> Result<()> {
    let mut bytes = STATE_FORMAT.to_be_bytes().to_vec();
    bytes.extend(postcard::to_stdvec(restart).context("encoding the saved screens")?);
    write_atomic(&restart_file(home), &bytes)
}

/// What a daemon found in `restart.state` when it started.
#[derive(Debug)]
pub enum Loaded {
    None,
    Restart(Restart),
    /// A newer build wrote it, in a format this one can't read. It is left
    /// where it is (state only moves forward, and is never silently reset).
    TooNew(u32),
}

/// Read `restart.state`, if there is one. A file this build can't decode
/// is an error; one in a newer format is [`Loaded::TooNew`].
pub fn load_restart(home: &Path) -> Result<Loaded> {
    let path = restart_file(home);
    match std::fs::metadata(&path) {
        Ok(m) if m.len() > MAX_RESTART_FILE => {
            bail!("{} is {} bytes, more than the {MAX_RESTART_FILE} a daemon reads", path.display(), m.len())
        }
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Loaded::None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    }
    let bytes = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    let Some((format, rest)) = bytes.split_first_chunk::<4>() else {
        bail!("{} is too short to have a format version", path.display());
    };
    let format = u32::from_be_bytes(*format);
    if format > STATE_FORMAT {
        return Ok(Loaded::TooNew(format));
    }
    // Older formats are migrated forward here.
    let restart = match format {
        1 => postcard::from_bytes::<v1::Restart>(rest).map(Restart::from),
        2..=5 => postcard::from_bytes::<v5::Restart>(rest).map(Restart::from),
        6..=9 => postcard::from_bytes::<v9::Restart>(rest).map(Restart::from),
        10 => postcard::from_bytes::<v10::Restart>(rest).map(Restart::from),
        11 | 12 => postcard::from_bytes::<v11::Restart>(rest).map(Restart::from),
        _ => postcard::from_bytes(rest),
    };
    Ok(Loaded::Restart(restart.with_context(|| format!("decoding {}", path.display()))?))
}

/// The saved screens were all taken over: remove the file.
pub fn consumed_restart(home: &Path) {
    let _ = std::fs::remove_file(restart_file(home));
}
