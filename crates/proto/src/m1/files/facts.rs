//! What exec, files and put name and answer, each way: a file as the
//! daemon found it, a stamp of one, a replacement in it, and a folder's
//! listing.

use super::super::checked::required;
use crate::utf8_bytes::text_of_bytes;
use crate::wire::yori::client::m1 as wire;
use crate::{Entry, EntryKind, FileInfo, Modified, Replace, ServerMsg, Stamp};
use anyhow::{Result, bail};
use wire::folder_entry::Kind;

/// A file the message requires.
pub(super) fn file_of(file: Option<wire::FileInfo>) -> Result<FileInfo> {
    let f = required("the file", file)?;
    Ok(FileInfo {
        path: text_of_bytes("the file's path", f.path)?,
        size: f.size,
        modified: modified_of("the file's modification time", f.modified)?,
        mode: f.mode,
        inode: f.inode,
        changed: modified_of("the file's inode change time", f.changed)?,
    })
}

pub(super) fn wire_file(f: &FileInfo) -> wire::FileInfo {
    wire::FileInfo {
        path: f.path.clone().into_bytes(),
        size: f.size,
        modified: Some(wire_modified(f.modified)),
        mode: f.mode,
        inode: f.inode,
        changed: Some(wire_modified(f.changed)),
    }
}

/// A stamp, if one is given.
pub(super) fn stamp_of(stamp: Option<wire::Stamp>) -> Result<Option<Stamp>> {
    let Some(s) = stamp else { return Ok(None) };
    Ok(Some(Stamp {
        size: s.size,
        modified: modified_of("the file's modification time", s.modified)?,
        inode: s.inode,
        changed: modified_of("the file's inode change time", s.changed)?,
    }))
}

pub(super) fn wire_stamp(s: Stamp) -> wire::Stamp {
    wire::Stamp {
        size: s.size,
        modified: Some(wire_modified(s.modified)),
        inode: s.inode,
        changed: Some(wire_modified(s.changed)),
    }
}

/// The most nanoseconds a time's second holds.
const MOST_NANOS: u32 = 999_999_999;

/// A time the message requires, the field `name`: exact, so a stamp
/// compares alike. Nanoseconds past a second's refuse it: no file has
/// such a time, and it would never compare alike with one.
fn modified_of(name: &str, modified: Option<wire::Modified>) -> Result<Modified> {
    let m = required(name, modified)?;
    if m.nanos > MOST_NANOS {
        bail!("{name} has {} nanoseconds, past {MOST_NANOS}", m.nanos);
    }
    Ok(Modified { secs: m.secs, nanos: m.nanos })
}

fn wire_modified(m: Modified) -> wire::Modified {
    wire::Modified { secs: m.secs, nanos: m.nanos }
}

pub(super) fn replace_of(r: wire::Replace) -> Result<Replace> {
    Ok(Replace {
        old: text_of_bytes("the text an edit replaces", r.old)?,
        new: text_of_bytes("an edit's new text", r.new)?,
    })
}

pub(super) fn wire_replace(r: &Replace) -> wire::Replace {
    wire::Replace { old: r.old.clone().into_bytes(), new: r.new.clone().into_bytes() }
}

/// A folder's listing, answering request `id`.
pub(super) fn listing_of(id: u64, l: wire::FolderListing) -> Result<ServerMsg> {
    let entries = l.entries.into_iter().map(entry_of).collect::<Result<_>>()?;
    Ok(ServerMsg::Listing { id, folder: text_of_bytes("the folder", l.folder)?, entries, cut: l.cut })
}

pub(super) fn wire_listing(folder: &str, entries: &[Entry], cut: bool) -> wire::FolderListing {
    wire::FolderListing { folder: folder.as_bytes().to_vec(), entries: entries.iter().map(wire_entry).collect(), cut }
}

/// A folder's entry. A kind this build doesn't know (a later release's)
/// is read as `Other`, which is anything that isn't a file or a folder.
fn entry_of(e: wire::FolderEntry) -> Result<Entry> {
    let name = text_of_bytes("a folder entry's name", e.name)?;
    let kind = match Kind::try_from(e.kind) {
        Ok(Kind::File) => EntryKind::File,
        Ok(Kind::Folder) => EntryKind::Folder,
        Ok(Kind::Other) | Err(_) => EntryKind::Other,
        Ok(Kind::Unspecified) => bail!("what the entry {name:?} is is missing"),
    };
    Ok(Entry { name, kind, size: e.size, link: e.link })
}

fn wire_entry(e: &Entry) -> wire::FolderEntry {
    let kind = match e.kind {
        EntryKind::File => Kind::File,
        EntryKind::Folder => Kind::Folder,
        EntryKind::Other => Kind::Other,
    };
    wire::FolderEntry { name: e.name.clone().into_bytes(), kind: kind.into(), size: e.size, link: e.link }
}
