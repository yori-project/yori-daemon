//! Where a machine keeps the chats it relays ("How the relay
//! writes"): `state/chat-relay/<session id>/` (0700) holds a live chat,
//! and only a live one, as `hot` (how far each device got, what comes
//! next, the messages taken lately, and the generation of its cold file),
//! `cold-<generation>` (the relay's state, the asks, the reports, the key
//! packages) and one `<order>.item` for each item held (each file 0600).
//! Beside it, what is renamed out of place: a chat being opened
//! (`.opening-<random>`), one that ended (`.ended-<random>`), one an owner
//! dropped (`.dropped-<random>`, kept as it was, never read again) and one
//! moved aside (`.corrupt-<seconds>`). Nothing here opens a message, and nothing kept
//! could: it is what devices sealed, and the chat's public state.
//!
//! Every file operation goes through [`Disk`]; how a change is written,
//! and in which order, is [`switch`]'s. A chat is read only when the
//! daemon starts and when one left alone is read again: a file that can't
//! be read now (an I/O error) leaves it alone, and only files that read
//! whole and don't decode, or a chat a power loss could not have left (no
//! `hot`, or a `hot` naming a cold file that isn't there), are damage.

pub(super) mod switch;

use super::disk::{Disk, Read};
use super::held::Held;
use super::session_chat::{ColdFile, HotFile, ReadBack};
use super::store::switch::Switched;
use anyhow::{Context as _, Result, bail};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use yori_net::file_format::{FileFormat, NotThisFormat};

/// What a hot file starts with: `yorichat` format 1, redefined by the
/// hot and cold split (unreleased).
const HOT_FORMAT: FileFormat = FileFormat { magic: b"yorichat", writes: 1, reads: 1..=1, what: "a chat's hot file" };

/// What a cold file starts with: format 1, the only one there has been.
/// Its items are of the same format.
const COLD_FORMAT: FileFormat =
    FileFormat { magic: b"yorichgr", writes: 1, reads: 1..=1, what: "a generation of a chat's cold file" };

const HOT_FILE: &str = "hot";
const COLD_PREFIX: &str = "cold-";
const ITEM_SUFFIX: &str = ".item";

/// The most read of a hot file: its followers and the messages taken
/// lately, with room.
const MAX_HOT: u64 = 1 << 20;

/// The most read of a cold file: a chat's public state grows with its
/// devices, and its key packages are bounded.
const MAX_COLD: u64 = 16 << 20;

/// The most read of one item: the longest thing passed, and its framing.
const MAX_ITEM: u64 = (yori_proto::chat::MAX_CHAT_CHANGE as u64) + 1024;

/// What follows a session's id in the name of a chat renamed out of place
/// as it ended, being opened, or moved aside.
const ENDED: &str = ".ended-";
const OPENING: &str = ".opening-";
const DROPPED: &str = ".dropped-";
const ASIDE: &str = ".corrupt-";

/// Why a chat's folder is renamed out of its place, which records it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Out {
    /// The chat ended: the folder is removed after.
    Ended,
    /// An owner dropped it, stuck: kept as it was, never read again.
    Dropped,
}

/// The folder of a home's relayed chats.
pub(super) fn dir(home: &Path) -> PathBuf {
    home.join("state").join("chat-relay")
}

/// What reading one session's chat found.
pub(super) enum Kept {
    Chat {
        read: Box<ReadBack>,
        /// The orders of the items it counts that read whole and aren't
        /// items.
        lost: Vec<u64>,
        /// Why each file nothing names (what writes that died left)
        /// couldn't be removed: tried again at the next read.
        unremoved: Vec<String>,
    },
    /// None in its place.
    NoChat,
    /// A newer build's: left where it is.
    TooNew(u32),
    /// It couldn't be read now (an I/O error), and why: left where it is.
    Unreadable(String),
    /// It can't be had back, and why.
    Damaged(String),
}

pub(super) struct Store {
    dir: PathBuf,
    disk: Arc<dyn Disk>,
}

impl Store {
    pub fn new(home: &Path, disk: Arc<dyn Disk>) -> Store {
        Store { dir: dir(home), disk }
    }

    /// The file operations it goes through, for the home's other relay
    /// files (its relay key).
    pub fn disk(&self) -> &dyn Disk {
        &*self.disk
    }

    /// The sessions something is kept for: a chat, or anything of one
    /// renamed out of place.
    pub fn sessions(&self) -> Vec<u64> {
        let Ok(entries) = self.disk.list(&self.dir) else { return Vec::new() };
        let named = |name: &str| session_named(name.split('.').next().unwrap_or(name));
        let sessions: std::collections::BTreeSet<u64> = entries.iter().filter_map(|entry| named(&entry.name)).collect();
        sessions.into_iter().collect()
    }

    /// What is kept of `session`'s chat. What writes that died left (temp
    /// files, cold files the hot file doesn't name, items at or past the
    /// next order) is removed, best effort.
    pub fn read(&self, session: u64) -> Kept {
        let folder = self.folder(session);
        let names = match self.disk.list(&folder) {
            Ok(entries) => entries.into_iter().map(|entry| entry.name).collect::<Vec<_>>(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Kept::NoChat,
            Err(e) => return Kept::Unreadable(format!("its folder can't be listed: {e}")),
        };
        let hot: HotFile = match read_framed(&*self.disk, &folder.join(HOT_FILE), &HOT_FORMAT, MAX_HOT) {
            Framed::Read(hot) => hot,
            Framed::Missing => return Kept::Damaged("it has no hot file".into()),
            Framed::Not(kept) => return kept,
        };
        let cold_name = cold_name(hot.generation);
        let cold: ColdFile<'static> = match read_framed(&*self.disk, &folder.join(&cold_name), &COLD_FORMAT, MAX_COLD) {
            Framed::Read(cold) => cold,
            Framed::Missing => return Kept::Damaged(format!("its hot file names {cold_name}, which isn't there")),
            Framed::Not(kept) => return kept,
        };
        match self.items(&folder, &names, &hot, &cold_name) {
            Ok(ItemsRead { items, lost, unremoved }) => {
                Kept::Chat { read: Box::new(ReadBack { hot, cold, items }), lost, unremoved }
            }
            Err(why) => Kept::Unreadable(why),
        }
    }

    /// The items `hot` counts, and the orders of those that read whole and
    /// aren't items (lost); what nothing names is removed on the way, and
    /// what couldn't be is said. One
    /// that can't be read now (an I/O error) leaves the whole chat alone,
    /// `Err` saying why: it may read again, and nobody is behind for it.
    fn items(&self, folder: &Path, names: &[String], hot: &HotFile, cold_name: &str) -> Result<ItemsRead, String> {
        let mut read = ItemsRead::default();
        for name in names {
            let named_by_nothing = (name.starts_with(COLD_PREFIX) && name != cold_name)
                || crate::state::is_stale_temp(name)
                || item_order(name).is_some_and(|order| order >= hot.next_order());
            if named_by_nothing {
                if let Err(why) = self.remove_any(&folder.join(name)) {
                    read.unremoved.push(format!("{why:#}"));
                }
                continue;
            }
            let Some(order) = item_order(name) else { continue };
            match read_item(&*self.disk, &folder.join(name)) {
                ItemRead::Item(item) if item.order == order => read.items.push(item),
                ItemRead::Item(_) | ItemRead::NoItem => read.lost.push(order),
                ItemRead::Unreadable(why) => return Err(format!("{name}: {why}")),
            }
        }
        Ok(read)
    }

    /// Remove `session`'s items at these orders, which no device is owed
    /// any more: best effort, as anything left is removed at the next read.
    pub fn let_go(&self, session: u64, orders: &[u64]) {
        let folder = self.folder(session);
        for order in orders {
            let _ = self.disk.remove(&item_file(&folder, *order));
        }
    }

    /// Remove what writes that died left in the folder of the relayed
    /// chats itself, and every chat being opened or that ended whose
    /// removal a daemon didn't finish: none is ever read. What couldn't be
    /// removed, each why, for the caller to say.
    pub fn clean_temps(&self) -> Vec<anyhow::Error> {
        let Ok(entries) = self.disk.list(&self.dir) else { return Vec::new() };
        let left = |name: &str| {
            crate::state::is_stale_temp(name) || name.contains(ENDED) || name.contains(OPENING) || name == switch::TRY
        };
        let gone =
            entries.iter().filter(|entry| left(&entry.name)).map(|entry| self.remove_any(&self.dir.join(&entry.name)));
        gone.filter_map(Result::err).collect()
    }

    /// `session`'s chat's folder renamed out of its place, as `out` says,
    /// then `state/chat-relay/` synced: the one switch of an end or a drop.
    /// `Err` when the rename isn't done (none in place is done already);
    /// else where it went, and whether the sync after it failed (it stands
    /// in this boot).
    pub fn move_out(&self, session: u64, out: Out) -> Result<(PathBuf, Switched)> {
        let kind = match out {
            Out::Ended => ENDED,
            Out::Dropped => DROPPED,
        };
        let to = self.dir.join(format!("{session:016x}{kind}{}", switch::random_hex()?));
        match self.disk.rename(&self.folder(session), &to) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((to, Switched::Synced)),
            moved => moved.context("moving a session's chat out of its place")?,
        }
        Ok(match self.disk.sync_dir(&self.dir) {
            Ok(()) => (to, Switched::Synced),
            Err(e) => (to, Switched::Unsynced(anyhow::Error::from(e).context("syncing the relayed chats"))),
        })
    }

    /// Nothing is kept of `session`'s chat any more. Its folder is moved
    /// out of the chat's place first, in one rename, so a removal that
    /// stops part way leaves nothing that reads back as a chat; what is
    /// left goes at the next start.
    pub fn delete_chat(&self, session: u64) -> Result<()> {
        let (ended, _) = self.move_out(session, Out::Ended)?;
        self.remove_any(&ended)
    }

    /// Remove what stands at `path`, a chat's folder that ended: best
    /// effort, `Err` saying why it is left for the next start.
    pub fn remove_ended(&self, path: &Path) -> Result<()> {
        self.remove_any(path)
    }

    /// Nothing is kept of `session` any more: what was moved aside or
    /// dropped of it, then its chat.
    pub fn delete(&self, session: u64) -> Result<()> {
        let aside = format!("{session:016x}.");
        let entries = match self.disk.list(&self.dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            entries => entries.context("listing the relayed chats")?,
        };
        for entry in entries.iter().filter(|entry| entry.name.starts_with(&aside)) {
            self.remove_any(&self.dir.join(&entry.name))?;
        }
        self.delete_chat(session)
    }

    /// Move what is kept of `session`'s chat out of the way, as damage:
    /// where it went.
    pub fn set_aside(&self, session: u64) -> Result<PathBuf> {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let aside = self.free_name(&format!("{session:016x}{ASIDE}{secs}"))?;
        let folder = self.folder(session);
        self.disk.rename(&folder, &aside).with_context(|| format!("moving {} aside", folder.display()))?;
        Ok(aside)
    }

    /// Whether a chat's files stand in `session`'s place.
    pub fn holds_chat(&self, session: u64) -> bool {
        let name = format!("{session:016x}");
        self.disk.list(&self.dir).is_ok_and(|entries| entries.iter().any(|entry| entry.name == name))
    }

    /// `name` in the folder of the relayed chats if nothing has it, else
    /// with the first `-<n>` after it that nothing has.
    fn free_name(&self, name: &str) -> Result<PathBuf> {
        let taken: Vec<String> = match self.disk.list(&self.dir) {
            Ok(entries) => entries.into_iter().map(|entry| entry.name).collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e).context("listing the relayed chats"),
        };
        let free = std::iter::once(name.to_string()).chain((1..).map(|n| format!("{name}-{n}")));
        let free = free.take(taken.len() + 1).find(|candidate| !taken.contains(candidate));
        Ok(self.dir.join(free.context("a free name")?))
    }

    /// Remove what stands at `path`, a file or a folder; none is fine.
    fn remove_any(&self, path: &Path) -> Result<()> {
        match self.disk.remove(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            removed => removed.with_context(|| format!("deleting {}", path.display())),
        }
    }

    fn folder(&self, session: u64) -> PathBuf {
        self.dir.join(format!("{session:016x}"))
    }
}

/// A hot file's bytes: never more than is read back.
pub(super) fn encode_hot(hot: &HotFile) -> Result<Vec<u8>> {
    encode(&HOT_FORMAT, hot, MAX_HOT)
}

/// A cold file's bytes: never more than is read back.
pub(super) fn encode_cold(cold: &ColdFile<'_>) -> Result<Vec<u8>> {
    encode(&COLD_FORMAT, cold, MAX_COLD)
}

fn encode(format: &FileFormat, value: &impl serde::Serialize, most: u64) -> Result<Vec<u8>> {
    let bytes = format.frame(&postcard::to_stdvec(value).with_context(|| format!("encoding {}", format.what))?);
    if bytes.len() as u64 > most {
        bail!("{} would be {} bytes, more than the {most} read back", format.what, bytes.len());
    }
    Ok(bytes)
}

/// What reading a framed file found, short of the value itself.
enum Framed<T> {
    Read(T),
    Missing,
    /// Not a value: what that makes of the chat.
    Not(Kept),
}

fn read_framed<T: serde::de::DeserializeOwned>(
    disk: &dyn Disk,
    path: &Path,
    format: &FileFormat,
    most: u64,
) -> Framed<T> {
    let name = path.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let bytes = match disk.read(path, most) {
        Read::Bytes(bytes) => bytes,
        Read::Missing => return Framed::Missing,
        Read::Unreadable(why) => return Framed::Not(Kept::Unreadable(format!("{name}: {why}"))),
        Read::NoFile(why) => return Framed::Not(Kept::Damaged(format!("{name}: {why}"))),
    };
    let body = match format.unframe(&bytes) {
        Ok(framed) => framed.body,
        Err(NotThisFormat::Newer(newer)) => return Framed::Not(Kept::TooNew(newer)),
        Err(NotThisFormat::Unreadable(why)) => return Framed::Not(Kept::Damaged(format!("{name}: {why}"))),
    };
    match postcard::from_bytes(body) {
        Ok(value) => Framed::Read(value),
        Err(e) => Framed::Not(Kept::Damaged(format!("{name} doesn't decode: {e}"))),
    }
}

/// What reading a chat's items found.
#[derive(Default)]
struct ItemsRead {
    items: Vec<Held>,
    lost: Vec<u64>,
    unremoved: Vec<String>,
}

/// What reading one item's file found.
enum ItemRead {
    Item(Held),
    /// It read whole and isn't an item (it doesn't decode, it is too big,
    /// it isn't a file), or it went meanwhile: lost.
    NoItem,
    /// It couldn't be read now (an I/O error), and why.
    Unreadable(String),
}

fn read_item(disk: &dyn Disk, path: &Path) -> ItemRead {
    match disk.read(path, MAX_ITEM) {
        Read::Bytes(bytes) => postcard::from_bytes(&bytes).map_or(ItemRead::NoItem, ItemRead::Item),
        Read::Unreadable(why) => ItemRead::Unreadable(why),
        Read::Missing | Read::NoFile(_) => ItemRead::NoItem,
    }
}

fn cold_name(generation: u64) -> String {
    format!("{COLD_PREFIX}{generation:016x}")
}

fn item_order(name: &str) -> Option<u64> {
    u64::from_str_radix(name.strip_suffix(ITEM_SUFFIX)?, 16).ok()
}

fn item_file(folder: &Path, order: u64) -> PathBuf {
    folder.join(format!("{order:016x}{ITEM_SUFFIX}"))
}

/// The session a folder is named after: 16 hex digits, nothing else (one
/// renamed out of place isn't).
fn session_named(name: &str) -> Option<u64> {
    (name.len() == 16).then(|| u64::from_str_radix(name, 16).ok()).flatten()
}
