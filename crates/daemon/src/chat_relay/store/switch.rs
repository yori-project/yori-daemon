//! How a change to a chat is written:
//! the parts nothing names yet first (each new item and a new cold file,
//! written to a temp file, synced, renamed, then the folder synced), then
//! the switch, the one rename after which the change has happened (the
//! new `hot` renamed over the old, then the folder synced; for an open,
//! the opening folder renamed into place, then `state/chat-relay/`
//! synced). What it supersedes (a cold file, items let go) is removed
//! only once that last sync succeeded: if it failed, a power loss could
//! bring back the old `hot` that names them.
//!
//! A failure before the switch's rename is done is a change that didn't
//! happen (`Err`): what was written for it is named by nothing, and is
//! removed now, best effort, else at the next read. Not the items a
//! conversion wrote again in this release's file major: they are the only
//! copies, and read alike whichever cold file is named. One after it is a
//! change that stands in this boot ([`Switched::Unsynced`]), which
//! nothing after it makes lasting: a power loss may undo it. `rename` is
//! trusted to say whether it happened: true of local filesystems, not of
//! network ones, which chat doesn't support.

use super::{HOT_FILE, Store, cold_name, formats, item_file};
use crate::chat_relay::disk::Disk;
use crate::chat_relay::held::Held;
use anyhow::{Context as _, Result, anyhow};
use std::path::{Path, PathBuf};

/// The file a write is tried with, to learn whether the disk records
/// ([`Store::try_a_write`]).
pub(in crate::chat_relay) const TRY: &str = ".write-test";

/// A change to a chat's files.
pub(in crate::chat_relay) struct Change<'a> {
    /// The items held since it was last written.
    pub items: Vec<&'a Held>,
    /// The items a legacy reader read, written again in their place in
    /// this release's file major.
    pub converted: Vec<&'a Held>,
    /// The new generation of its cold file and its bytes, when it changed.
    pub cold: Option<(u64, Vec<u8>)>,
    pub hot: Vec<u8>,
    /// What it supersedes, removed once the switch is lasting.
    pub superseded: Superseded,
}

/// What a change supersedes: the cold file it replaces, the items let go.
#[derive(Default)]
pub(in crate::chat_relay) struct Superseded {
    pub cold: Option<u64>,
    pub items: Vec<u64>,
}

/// A change whose switch is done: it stands for the rest of this boot.
#[derive(Debug)]
pub(in crate::chat_relay) enum Switched {
    /// Lasting, and what it superseded removed (best effort).
    Synced,
    /// The sync after the switch failed, and why: what it superseded stays.
    Unsynced(anyhow::Error),
}

impl Store {
    /// Write `change` to `session`'s chat: `Err` when it didn't happen.
    pub fn switch(&self, session: u64, change: Change<'_>) -> Result<Switched> {
        let folder = self.folder(session);
        let mut named = Vec::new();
        let switched = self.write_unnamed(&folder, &change, &mut named).and_then(|()| {
            let hot = folder.join(HOT_FILE);
            write_renamed(&*self.disk, &hot, &change.hot).map_err(|e| e.context("switching the chat's hot file"))
        });
        if let Err(why) = switched {
            named.iter().for_each(|path| drop(self.disk.remove(path)));
            return Err(why);
        }
        if let Err(why) = sync_dir(&*self.disk, &folder) {
            return Ok(Switched::Unsynced(why));
        }
        let Superseded { cold, items } = change.superseded;
        if let Some(generation) = cold {
            let _ = self.disk.remove(&folder.join(cold_name(generation)));
        }
        self.let_go(session, &items);
        Ok(Switched::Synced)
    }

    /// The parts written first: each item a conversion writes again in its
    /// place, then each new item and the new cold file, named by nothing
    /// until the hot file is; then the folder synced. What nothing named
    /// before is noted in `named`.
    fn write_unnamed(&self, folder: &Path, change: &Change<'_>, named: &mut Vec<PathBuf>) -> Result<()> {
        for item in &change.converted {
            write_renamed(&*self.disk, &item_file(folder, item.order), &formats::encode_item(item)?)?;
        }
        for item in &change.items {
            let path = item_file(folder, item.order);
            let bytes = formats::encode_item(item)?;
            write_renamed(&*self.disk, &path, &bytes)?;
            named.push(path);
        }
        if let Some((generation, bytes)) = &change.cold {
            let path = folder.join(cold_name(*generation));
            write_renamed(&*self.disk, &path, bytes)?;
            named.push(path);
        }
        if named.is_empty() && change.converted.is_empty() {
            return Ok(());
        }
        sync_dir(&*self.disk, folder)
    }

    /// Open `session`'s chat with its first cold file and its hot file:
    /// made whole under another name, each file and that folder synced,
    /// then renamed into place, then `state/chat-relay/` synced. `Err`
    /// when it isn't in place.
    pub fn open(&self, session: u64, cold: &[u8], hot: &[u8]) -> Result<Switched> {
        self.make_dir()?;
        let opening = self.dir.join(format!("{session:016x}{}{}", super::OPENING, random_hex()?));
        self.disk.make_dir(&opening).with_context(|| format!("making {}", opening.display()))?;
        let switched = self.fill_opening(&opening, cold, hot).and_then(|()| {
            let place = self.folder(session);
            self.disk.rename(&opening, &place).with_context(|| format!("renaming {} into place", opening.display()))
        });
        if let Err(why) = switched {
            let _ = self.disk.remove(&opening);
            return Err(why);
        }
        Ok(match sync_dir(&*self.disk, &self.dir) {
            Ok(()) => Switched::Synced,
            Err(why) => Switched::Unsynced(why),
        })
    }

    fn fill_opening(&self, opening: &Path, cold: &[u8], hot: &[u8]) -> Result<()> {
        for (name, bytes) in [(cold_name(1), cold), (HOT_FILE.to_string(), hot)] {
            let path = opening.join(name);
            self.disk.write_synced(&path, bytes).with_context(|| format!("writing {}", path.display()))?;
        }
        sync_dir(&*self.disk, opening)
    }

    /// Replace the file `name` of the folder of the relayed chats with
    /// `bytes`, lasting before this returns: a temp file, synced, renamed,
    /// the folder synced.
    pub fn write_whole(&self, name: &str, bytes: &[u8]) -> Result<()> {
        self.make_dir()?;
        write_renamed(&*self.disk, &self.dir.join(name), bytes)?;
        sync_dir(&*self.disk, &self.dir)
    }

    /// Whether the disk records a write now, through every operation a
    /// change makes: a file written, synced and renamed, the folder
    /// synced, then the file removed.
    /// The file is removed whatever came of the rest.
    pub fn try_a_write(&self) -> Result<()> {
        let written = self.write_whole(TRY, b"");
        let path = self.dir.join(TRY);
        let removed = match self.disk.remove(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            removed => removed.with_context(|| format!("removing {}", path.display())),
        };
        written.and(removed)
    }

    /// Make the folder of the relayed chats (0700) if it isn't there,
    /// synced into the folder that holds it.
    fn make_dir(&self) -> Result<()> {
        match self.disk.make_dir(&self.dir) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(()),
            made => made.with_context(|| format!("making {}", self.dir.display()))?,
        }
        let parent = self.dir.parent().context("the folder of relayed chats has a parent")?;
        sync_dir(&*self.disk, parent)
    }
}

/// `bytes` written to a temp file beside `path`, synced, and renamed to
/// it. A temp left by a failure is removed.
fn write_renamed(disk: &dyn Disk, path: &Path, bytes: &[u8]) -> Result<()> {
    let name = path.file_name().context("a file needs a name")?.to_string_lossy();
    let temp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let written = disk.write_synced(&temp, bytes).and_then(|()| disk.rename(&temp, path));
    if written.is_err() {
        let _ = disk.remove(&temp);
    }
    written.with_context(|| format!("writing {}", path.display()))
}

fn sync_dir(disk: &dyn Disk, dir: &Path) -> Result<()> {
    disk.sync_dir(dir).with_context(|| format!("syncing {}", dir.display()))
}

/// 16 hex digits from the system's random source: a name nothing else
/// has, for a chat's folder being opened or renamed out of its place.
pub(super) fn random_hex() -> Result<String> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|e| anyhow!("the OS gave no random numbers: {e}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}
