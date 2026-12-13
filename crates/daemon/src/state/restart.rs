//! `restart.state`: every terminal's screen as a daemon
//! handed over, its event epoch and `seq`, and the forwards it held,
//! saved for the next daemon and read back, legacy's formats included.

mod body;
mod v1;
mod v10;
mod v11;
pub(super) mod v15;
mod v5;
mod v9;

use super::file::{FILE_MAJOR, Found, LAST_LEGACY_FORMAT, Loaded, not_understood, read_file, state_kind, write_file};
use crate::file_body::file_body;
use crate::wire::yori::files::m1 as wire;
use anyhow::{Context as _, Result, bail};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use yori_proto::keeping::{FileBody, FileKind, Kept, NotUnderstood, OnDisk};

/// The screens a daemon saved for the next one.
pub fn restart_file(home: &Path) -> PathBuf {
    home.join("state").join("restart.state")
}

/// Every terminal's screen at the moment a daemon handed over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restart {
    pub saved_by: SavedBy,
    pub screens: Vec<SavedScreen>,
    /// Where the handing-over daemon's events were: the next one
    /// carries them on, in the same epoch. `None` once a daemon has taken the
    /// file over and keeps only the screens of unreachable terminals in it: a
    /// daemon that then starts after a crash starts a new epoch.
    pub events: Option<Carried>,
    /// The forwards it held, for the next daemon to listen for again:
    /// none once a daemon has taken the file over, as after a crash.
    pub forwards: Vec<SavedForward>,
}

/// A forward a daemon held as it handed over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SavedForward {
    /// The machine's key.
    pub key: [u8; 32],
    /// The port on the machine.
    pub port: u16,
    /// The port here it listened at.
    pub local: u16,
}

/// The build that saved the file, for people reading it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedBy {
    pub release: String,
    pub build: String,
}

impl From<&yori_proto::BuildInfo> for SavedBy {
    fn from(build: &yori_proto::BuildInfo) -> SavedBy {
        SavedBy { release: build.version.clone(), build: build.build.clone() }
    }
}

/// A daemon's event epoch and the `seq` of its last event, for the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Carried {
    pub epoch: u64,
    pub seq: u64,
}

/// The largest `restart.state` a daemon reads (many terminals' snapshots).
pub const MAX_RESTART_FILE: u64 = 4 << 30;

/// One terminal's screen and the output position it reflects.
#[derive(Debug, Clone, PartialEq, Eq)]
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
    pub socket: Option<PathBuf>,
    /// Its program's status records and turns, the own record's words,
    /// when its state began and which program wrote it.
    pub agent: crate::agent::SavedRecords,
}

/// How a screen is saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SavedImage {
    /// libghostty-vt's full snapshot (`yori_vt::Screen::snapshot`): both
    /// screens and all the scrollback.
    /// The snapshot format has no compatibility promise across Ghostty
    /// builds, so it says which format version (`yori_vt::snapshot_format`)
    /// and Ghostty commit (`yori_vt::GHOSTTY_COMMIT`) wrote it.
    Snapshot { format: u16, ghostty: String, bytes: Vec<u8> },
    /// A redraw (the visible screen only, no scrollback): what legacy's
    /// first format holds, and what is saved if a snapshot can't be taken.
    Redraw(Vec<u8>),
}

/// What a restart file read had that this release doesn't understand,
/// for its next write: nothing for a file this release starts.
#[derive(Debug, Clone, Default)]
pub struct RestartKept(Option<Kept<wire::RestartFile>>);

impl RestartKept {
    /// How many items of the file read this release can't understand: kept
    /// whole, written back, and never acted on.
    pub fn not_understood(&self) -> usize {
        not_understood(self.0.as_ref())
    }
}

/// What a daemon found in `restart.state` when it started.
pub type LoadedRestart = Loaded<Restart, RestartKept>;

/// Save `restart` for the next daemon, with what `kept` holds of the file
/// it read carried in; `kept` then holds what this file does. Returns each
/// item kept whole that one of this release's at its key replaced.
pub fn save_restart(home: &Path, restart: &Restart, kept: &mut RestartKept) -> Result<Vec<NotUnderstood>> {
    write_file(&restart_file(home), MAX_RESTART_FILE, restart_body(), &mut kept.0, &body::to_wire(restart))
}

/// What `restart` says of itself once a hand-over saves it new, as the
/// hand-over's check reads a restart file: the file major, and the
/// features what is written requires.
pub fn restart_on_disk(restart: &Restart) -> Result<OnDisk> {
    let body = restart_body().write_new(&body::to_wire(restart)).context("writing the restart file")?;
    let file = [&FILE_MAJOR.to_be_bytes()[..], &body].concat();
    restart_kind().on_disk(&mut file.as_slice())?.context("the restart file as written doesn't read as one")
}

/// Read `restart.state`, if there is one. A file this build can't decode
/// is an error; one of a newer file major, or needing a feature this
/// release lacks, is left alone.
pub fn load_restart(home: &Path) -> Result<LoadedRestart> {
    let path = restart_file(home);
    let read = |found| -> Result<LoadedRestart> {
        Ok(match found {
            Found::Legacy(format, rest) => {
                let value = legacy(format, &rest)?;
                Loaded::Read { value, kept: RestartKept::default() }
            }
            Found::Read(body, kept) => Loaded::Read { value: body::from_wire(body)?, kept: RestartKept(Some(kept)) },
            Found::LeftAlone(why) => Loaded::LeftAlone(why),
        })
    };
    let found = read_file(&path, MAX_RESTART_FILE, restart_body())?;
    found.map_or(Ok(Loaded::None), read).with_context(|| format!("decoding {}", path.display()))
}

/// The first state format the restart file was written in.
const OLDEST_FORMAT: u32 = 1;

/// A file in legacy's `format`, read and turned into Yori's own.
fn legacy(format: u32, rest: &[u8]) -> Result<Restart> {
    let read = match format {
        ..OLDEST_FORMAT => bail!("it is in state format {format}, which no build wrote it in"),
        OLDEST_FORMAT => postcard::from_bytes::<v1::Restart>(rest).map(v15::Restart::from),
        2..=5 => postcard::from_bytes::<v5::Restart>(rest).map(v15::Restart::from),
        6..=9 => postcard::from_bytes::<v9::Restart>(rest).map(v15::Restart::from),
        10 => postcard::from_bytes::<v10::Restart>(rest).map(v15::Restart::from),
        11 | 12 => postcard::from_bytes::<v11::Restart>(rest).map(v15::Restart::from),
        13..=LAST_LEGACY_FORMAT => postcard::from_bytes::<v15::Restart>(rest),
        _ => bail!("no build wrote it in state format {format}"),
    };
    Ok(read?.into())
}

/// The restart file as it lies on disk: legacy's formats from the first
/// it was written in.
pub(crate) fn restart_kind() -> FileKind {
    state_kind(restart_body(), OLDEST_FORMAT, |home| Ok(vec![restart_file(home)]))
}

/// The restart file's body, as its schema describes it.
fn restart_body() -> &'static FileBody<wire::RestartFile> {
    static BODY: OnceLock<FileBody<wire::RestartFile>> = OnceLock::new();
    BODY.get_or_init(file_body)
}

/// The saved screens were all taken over: remove the file.
pub fn consumed_restart(home: &Path) {
    let _ = std::fs::remove_file(restart_file(home));
}
