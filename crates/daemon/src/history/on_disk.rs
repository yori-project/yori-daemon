//! The history files on disk: where they are, their header and their
//! length-delimited entries, each file written whole, and read back with a
//! torn last entry cut off.

use super::{BEFORE_CONVERSATION, FORMAT, SessionLog, cut};
use anyhow::{Context as _, bail};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use yori_net::file_format::{FileFormat, NotThisFormat};
use yori_proto::{Happened, HistoryEntry};

/// What a history file starts with (`yorihist`, then its format): this
/// build writes [`FORMAT`] and reads every format a released build wrote,
/// [`BEFORE_CONVERSATION`] and [`FORMAT`]; a newer build's is left as it is.
pub(super) const FILE_FORMAT: FileFormat =
    FileFormat { magic: b"yorihist", writes: FORMAT, reads: BEFORE_CONVERSATION..=FORMAT, what: "a session history" };

/// The longest one entry may be on disk; anything claiming more is damage.
const MAX_ENTRY: usize = 64 << 10;

/// The most of a session's name a file's header keeps, in bytes.
const MAX_NAME: usize = 256;

/// The folder of a home's histories.
pub fn dir(home: &Path) -> PathBuf {
    home.join("state").join("history")
}

/// Session `id`'s history file in `dir`.
pub(super) fn file(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("{id:016x}.log"))
}

/// Session `id`'s typing entries' file in `dir`.
pub(super) fn typing_file(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("{id:016x}{TYPING_SUFFIX}"))
}

/// How a typing entries' file's name ends, after its session's id.
pub(super) const TYPING_SUFFIX: &str = ".typing.log";

/// One entry as it is on disk: its length (a big-endian `u32`), then it.
pub(super) fn encode(entry: &HistoryEntry) -> Vec<u8> {
    let body = postcard::to_stdvec(&Stored::from(entry)).unwrap_or_default();
    let mut bytes = u32::try_from(body.len()).unwrap_or(u32::MAX).to_be_bytes().to_vec();
    bytes.extend(body);
    bytes
}

/// What a file holds of an entry: the protocol's, as it is now. Its own
/// type, so the file's shape never follows a peer's version.
#[derive(Serialize, Deserialize)]
struct Stored {
    number: u64,
    at: u64,
    what: Happened,
}

impl From<&HistoryEntry> for Stored {
    fn from(e: &HistoryEntry) -> Stored {
        Stored { number: e.number, at: e.at, what: e.what.clone() }
    }
}

/// `log`'s whole file: its header (the format, then its session's name,
/// set once, its length a big-endian `u16` first), then every entry.
pub(super) fn whole_file(log: &SessionLog) -> Vec<u8> {
    file_bytes(&log.name, &log.entries)
}

/// `log`'s typing entries' whole file, in the same format (`None`: it has
/// none, so none).
pub(super) fn typing_whole(log: &SessionLog) -> Option<Vec<u8>> {
    (!log.typing.is_empty()).then(|| file_bytes(&log.name, &log.typing))
}

/// A file of `entries`, for a session called `name`.
fn file_bytes(name: &str, entries: &VecDeque<(HistoryEntry, usize)>) -> Vec<u8> {
    let mut bytes = FILE_FORMAT.frame(&[]);
    let name = cut(name.to_string(), MAX_NAME);
    bytes.extend(u16::try_from(name.len()).unwrap_or(0).to_be_bytes());
    bytes.extend(name.as_bytes());
    for (e, _) in entries {
        bytes.extend(encode(e));
    }
    bytes
}

/// What a history file holds: its session's name, its entries, whether
/// its last was torn (a crash while it was written: cut off), and whether
/// it is in an older format: either way it is written whole again.
pub(super) struct Read {
    pub(super) name: String,
    pub(super) entries: Vec<HistoryEntry>,
    pub(super) torn: bool,
    pub(super) older: bool,
}

/// Why a history file isn't read.
#[derive(Debug)]
pub(super) enum Unread {
    /// A newer build wrote it, in this format: it is left as it is.
    Newer(u32),
    /// It isn't a history this build can read.
    Damaged(anyhow::Error),
}

/// The history file at `path`, its body read by the format it says.
pub(super) fn read_file(path: &Path) -> Result<Read, Unread> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display())).map_err(Unread::Damaged)?;
    match FILE_FORMAT.unframe(&bytes) {
        Ok(framed) => read_body(framed.format, framed.body).map_err(Unread::Damaged),
        Err(NotThisFormat::Newer(format)) => Err(Unread::Newer(format)),
        Err(NotThisFormat::Unreadable(why)) => Err(Unread::Damaged(anyhow::anyhow!(why))),
    }
}

/// What a history file in `format` holds after its first bytes: its
/// entries are the protocol's as the version that wrote that format
/// encoded them.
fn read_body(format: u32, mut rest: &[u8]) -> anyhow::Result<Read> {
    // The formats [`FILE_FORMAT`] reads: the one before and this build's.
    let shape = match format {
        BEFORE_CONVERSATION => yori_proto::CONVERSATION_SINCE - 1,
        _ => yori_proto::PROTOCOL_VERSION,
    };
    let older = format != FORMAT;
    let Some((len, after)) = rest.split_first_chunk::<2>() else { bail!("it ends in its header") };
    let len = usize::from(u16::from_be_bytes(*len));
    if len > MAX_NAME || after.len() < len {
        bail!("its session's name can't be read");
    }
    let (name, after) = after.split_at(len);
    let name = std::str::from_utf8(name).context("its session's name isn't UTF-8")?.to_string();
    rest = after;
    let mut entries: Vec<HistoryEntry> = Vec::new();
    while !rest.is_empty() {
        let Some((len, after)) = rest.split_first_chunk::<4>() else {
            return Ok(Read { name, entries, torn: true, older });
        };
        let len = u32::from_be_bytes(*len) as usize;
        if len > MAX_ENTRY {
            bail!("an entry claims {len} bytes");
        }
        if after.len() < len {
            return Ok(Read { name, entries, torn: true, older });
        }
        let (body, after) = after.split_at(len);
        let read = yori_proto::shape::with_peer(shape, || postcard::from_bytes::<Stored>(body));
        let s = read.context("an entry can't be read")?;
        if entries.last().is_some_and(|e| e.number >= s.number) || s.number == u64::MAX {
            bail!("its entries are out of order");
        }
        entries.push(HistoryEntry { number: s.number, at: s.at, what: s.what });
        rest = after;
    }
    Ok(Read { name, entries, torn: false, older })
}

/// Every history kept in `home`, as a starting daemon would read it: each
/// session's id, name and entries (any file that can't be read left out).
/// For tests and tools; a daemon keeps its own in memory.
pub fn read_all(home: &Path) -> Vec<(u64, String, Vec<HistoryEntry>)> {
    let Ok(entries) = std::fs::read_dir(dir(home)) else { return Vec::new() };
    let mut all: Vec<(u64, String, Vec<HistoryEntry>)> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let id = u64::from_str_radix(name.strip_suffix(".log")?, 16).ok()?;
            let mut read = read_file(&e.path()).ok()?;
            // Its typing entries, in their places by number.
            if let Ok(typing) = read_file(&typing_file(&dir(home), id)) {
                read.entries.extend(typing.entries);
                read.entries.sort_by_key(|e| e.number);
            }
            Some((id, read.name, read.entries))
        })
        .collect();
    all.sort_by_key(|(id, _, _)| *id);
    all
}
