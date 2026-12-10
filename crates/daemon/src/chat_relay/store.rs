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

mod formats;
pub(super) mod legacy;
pub(super) mod switch;

use super::disk::{Disk, Read};
use super::held::Held;
use super::session_chat::{Carried, Legacy, ReadBack};
use super::store::switch::Switched;
use anyhow::{Context as _, Result};
pub(crate) use formats::file_kinds;
use formats::{Decode, Decoded, MAX_COLD, MAX_HOT, MAX_ITEM, Major, NotDecoded};
pub(super) use formats::{Encoded, encode_cold, encode_hot, hot_kind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use yori_proto::FileLeftAlone;

pub(super) const HOT_FILE: &str = "hot";
pub(super) const COLD_PREFIX: &str = "cold-";
const ITEM_SUFFIX: &str = ".item";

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
        /// The files nothing names (what writes that died left), for
        /// [`Store::tidy`] once the chat is had back.
        unnamed: Vec<String>,
    },
    /// None in its place.
    NoChat,
    /// A later release's (a file of a newer file major, or one needing a
    /// feature this release lacks): which file, and what it is: left where
    /// it is, never written.
    Newer(String, FileLeftAlone),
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

    /// What is kept of `session`'s chat, and what writes that died left
    /// (temp files, cold files the hot file doesn't name, items at or past
    /// the next order). Nothing is removed: a chat left alone keeps every
    /// file.
    pub fn read(&self, session: u64) -> Kept {
        let folder = self.folder(session);
        let names = match self.disk.list(&folder) {
            Ok(entries) => entries.into_iter().map(|entry| entry.name).collect::<Vec<_>>(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Kept::NoChat,
            Err(e) => return Kept::Unreadable(format!("its folder can't be listed: {e}")),
        };
        let hot = match self.read_file(&folder, HOT_FILE, MAX_HOT, formats::decode_hot) {
            Framed::Read(hot) => hot,
            Framed::Missing => return Kept::Damaged("it has no hot file".into()),
            Framed::Not(kept) => return kept,
        };
        let cold_name = cold_name(hot.value.generation);
        let cold = match self.read_file(&folder, &cold_name, MAX_COLD, formats::decode_cold) {
            Framed::Read(cold) => cold,
            Framed::Missing => return Kept::Damaged(format!("its hot file names {cold_name}, which isn't there")),
            Framed::Not(kept) => return kept,
        };
        let counted = Counted { next_order: hot.value.next_order(), cold_name: &cold_name, cold: cold.read.major() };
        let ItemsRead { items, legacy_items, lost, unnamed } = match self.items(&folder, &names, &counted) {
            Ok(read) => read,
            Err(kept) => return kept,
        };
        let legacy = Legacy {
            hot: hot.read.major() == Major::Legacy,
            cold: cold.read.major() == Major::Legacy,
            items: legacy_items,
        };
        let carried = Carried { hot: hot.read.into_kept(), cold: cold.read.into_kept() };
        let read = ReadBack { hot: hot.value, cold: cold.value, items, carried, legacy };
        Kept::Chat { read: Box::new(read), lost, unnamed }
    }

    /// Remove the files of `session`'s chat `unnamed` names, which nothing
    /// names: best effort, why each couldn't be, for the caller to say.
    pub fn tidy(&self, session: u64, unnamed: &[String]) -> Vec<String> {
        let folder = self.folder(session);
        let removed = unnamed.iter().map(|name| self.remove_any(&folder.join(name)));
        removed.filter_map(Result::err).map(|why| format!("{why:#}")).collect()
    }

    /// The file `name` of `folder`, at most `most` bytes, as `decode`
    /// reads it.
    fn read_file<T, W>(&self, folder: &Path, name: &str, most: u64, decode: Decode<T, W>) -> Framed<Decoded<T, W>> {
        let bytes = match self.disk.read(&folder.join(name), most) {
            Read::Bytes(bytes) => bytes,
            Read::Missing => return Framed::Missing,
            Read::Unreadable(why) => return Framed::Not(Kept::Unreadable(format!("{name}: {why}"))),
            Read::NoFile(why) => return Framed::Not(Kept::Damaged(format!("{name}: {why}"))),
        };
        match decode(&bytes) {
            Ok(decoded) => Framed::Read(decoded),
            Err(not) => Framed::Not(not_decoded(name, not)),
        }
    }

    /// The items `counted` says the hot file counts, the orders of those
    /// that read whole and aren't items (lost), and the files nothing
    /// names. One that can't be read now (an I/O error), or that is a
    /// later release's, leaves the whole chat alone, `Err` saying what
    /// that makes of it: it may read again, and nobody is behind for it.
    fn items(&self, folder: &Path, names: &[String], counted: &Counted<'_>) -> Result<ItemsRead, Kept> {
        let mut read = ItemsRead::default();
        for name in names {
            if counted.names_nothing(name) {
                read.unnamed.push(name.clone());
                continue;
            }
            let Some(order) = item_order(name) else { continue };
            match read_item(&*self.disk, &folder.join(name), counted.cold) {
                ItemRead::Item(item, major) if item.order == order => {
                    read.items.push(item);
                    if major == Major::Legacy {
                        read.legacy_items.push(order);
                    }
                }
                ItemRead::Item(..) | ItemRead::NoItem => read.lost.push(order),
                ItemRead::Unreadable(why) => return Err(Kept::Unreadable(format!("{name}: {why}"))),
                ItemRead::Newer(file) => return Err(Kept::Newer(name.to_string(), file)),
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

/// What reading a file found, short of the value itself.
enum Framed<T> {
    Read(T),
    Missing,
    /// Not a value: what that makes of the chat.
    Not(Kept),
}

/// What a file that isn't read makes of its chat: a later release's is
/// left alone, anything else is damage.
fn not_decoded(name: &str, not: NotDecoded) -> Kept {
    match not {
        NotDecoded::Newer(file) => Kept::Newer(name.into(), file),
        NotDecoded::Damaged(why) => Kept::Damaged(format!("{name}: {why}")),
    }
}

/// What the hot file read says of the items: the order the next gets, the
/// cold file it names, and the format that was read in.
struct Counted<'a> {
    next_order: u64,
    cold_name: &'a str,
    cold: Major,
}

impl Counted<'_> {
    /// Whether the hot file names nothing by the file `name`: a cold file
    /// it doesn't name, a temp file, or an item at or past the next order.
    fn names_nothing(&self, name: &str) -> bool {
        (name.starts_with(COLD_PREFIX) && name != self.cold_name)
            || crate::state::is_stale_temp(name)
            || item_order(name).is_some_and(|order| order >= self.next_order)
    }
}

/// What reading a chat's items found.
#[derive(Default)]
struct ItemsRead {
    items: Vec<Held>,
    /// The orders of those a legacy reader read.
    legacy_items: Vec<u64>,
    lost: Vec<u64>,
    unnamed: Vec<String>,
}

/// What reading one item's file found.
enum ItemRead {
    /// An item, and the format it was read in.
    Item(Held, Major),
    /// It read whole and isn't an item (it doesn't decode, it is too big,
    /// it isn't a file), or it went meanwhile: lost.
    NoItem,
    /// It couldn't be read now (an I/O error), and why.
    Unreadable(String),
    /// A later release's.
    Newer(FileLeftAlone),
}

/// The item at `path`, of a cold file in `cold`'s format.
fn read_item(disk: &dyn Disk, path: &Path, cold: Major) -> ItemRead {
    match disk.read(path, MAX_ITEM) {
        Read::Bytes(bytes) => match formats::decode_item(&bytes, cold) {
            Ok((item, major)) => ItemRead::Item(item, major),
            Err(NotDecoded::Newer(file)) => ItemRead::Newer(file),
            Err(NotDecoded::Damaged(_)) => ItemRead::NoItem,
        },
        Read::Unreadable(why) => ItemRead::Unreadable(why),
        Read::Missing | Read::NoFile(_) => ItemRead::NoItem,
    }
}

fn cold_name(generation: u64) -> String {
    format!("{COLD_PREFIX}{generation:016x}")
}

pub(super) fn item_order(name: &str) -> Option<u64> {
    u64::from_str_radix(name.strip_suffix(ITEM_SUFFIX)?, 16).ok()
}

fn item_file(folder: &Path, order: u64) -> PathBuf {
    folder.join(format!("{order:016x}{ITEM_SUFFIX}"))
}

/// The session a folder is named after: 16 hex digits, nothing else (one
/// renamed out of place isn't).
pub(super) fn session_named(name: &str) -> Option<u64> {
    (name.len() == 16).then(|| u64::from_str_radix(name, 16).ok()).flatten()
}
