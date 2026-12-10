//! What exec, files and put name and answer, each way: a file as the
//! daemon found it, a stamp of one, a replacement in it, and a folder's
//! listing.

use super::super::checked::required;
use crate::wire::yori::client::m1 as wire;
use crate::{Entry, EntryKind, FileInfo, Modified, Replace, ServerMsg, Stamp};
use anyhow::{Result, bail};
use wire::folder_entry::Kind;

/// A file the message requires.
pub(super) fn file_of(file: Option<wire::FileInfo>) -> Result<FileInfo> {
    let f = required("the file", file)?;
    Ok(FileInfo {
        path: f.path,
        size: f.size,
        modified: modified_of("when the file was modified", f.modified)?,
        mode: f.mode,
        inode: f.inode,
        changed: modified_of("when the file's inode changed", f.changed)?,
    })
}

pub(super) fn wire_file(f: &FileInfo) -> wire::FileInfo {
    wire::FileInfo {
        path: f.path.clone(),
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
        modified: modified_of("when the file was modified", s.modified)?,
        inode: s.inode,
        changed: modified_of("when the file's inode changed", s.changed)?,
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

pub(super) fn replace_of(r: wire::Replace) -> Replace {
    Replace { old: r.old, new: r.new }
}

pub(super) fn wire_replace(r: &Replace) -> wire::Replace {
    wire::Replace { old: r.old.clone(), new: r.new.clone() }
}

/// A folder's listing, answering request `id`.
pub(super) fn listing_of(id: u64, l: wire::FolderListing) -> Result<ServerMsg> {
    let entries = l.entries.into_iter().map(entry_of).collect::<Result<_>>()?;
    Ok(ServerMsg::Listing { id, folder: l.folder, entries, cut: l.cut })
}

pub(super) fn wire_listing(folder: &str, entries: &[Entry], cut: bool) -> wire::FolderListing {
    wire::FolderListing { folder: folder.to_string(), entries: entries.iter().map(wire_entry).collect(), cut }
}

/// A folder's entry. A kind this build doesn't know (a later release's)
/// is read as `Other`, which is anything that isn't a file or a folder.
fn entry_of(e: wire::FolderEntry) -> Result<Entry> {
    let kind = match Kind::try_from(e.kind) {
        Ok(Kind::File) => EntryKind::File,
        Ok(Kind::Folder) => EntryKind::Folder,
        Ok(Kind::Other) | Err(_) => EntryKind::Other,
        Ok(Kind::Unspecified) => bail!("what the entry {:?} is is missing", e.name),
    };
    Ok(Entry { name: e.name, kind, size: e.size, link: e.link })
}

fn wire_entry(e: &Entry) -> wire::FolderEntry {
    let kind = match e.kind {
        EntryKind::File => Kind::File,
        EntryKind::Folder => Kind::Folder,
        EntryKind::Other => Kind::Other,
    };
    wire::FolderEntry { name: e.name.clone(), kind: kind.into(), size: e.size, link: e.link }
}
