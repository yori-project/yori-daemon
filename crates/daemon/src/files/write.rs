//! Writes and edits (see the module docs): the bytes go to a temporary file
//! next to the file, flushed and renamed over it, with an "only if
//! unchanged since" stamp checked as the write begins and again just before
//! the rename.

use super::put::{PutFolder, link_free};
use super::target::Target;
use super::temp_file::TempFile;
use super::{AlreadyExists, NEW_FILE_MODE, info, io_error, open_file, real, resolve, stamp, still, uid};
use anyhow::{Context as _, Result, bail};
use rustix::fs;
use rustix::io::Errno;
use std::fs::{File, Metadata, Permissions};
use std::io::{ErrorKind, Read as _, Write as _};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};
use yori_proto::{FileInfo, MAX_WRITE, Replace, Stamp};

/// A write begun: its temporary file, open for the bytes, and where it goes.
pub struct Upload {
    pub file: File,
    pub(super) temp: TempFile,
    pub(super) to: Destination,
}

/// Where an upload goes.
pub(super) enum Destination {
    /// Over the file there (a symlink followed), if there is one.
    Replace { target: Target, mode: u32, unchanged: Option<Stamp> },
    /// Where nothing is, not even as it ends.
    New(Target),
    /// The terminal's folder, under the name it asked for or the next free.
    Put { folder: PutFolder, name: String },
}

/// The file a write of `path` (resolved against `home`) replaces or makes,
/// and the mode it gets: an existing file is followed to what it is (its
/// symlinks), and must be a regular file of this user's that they may
/// write (a rename would make another's file theirs, and would replace a
/// read-only one); a new one must be in a folder that is one.
fn target(path: &str, home: &Path) -> Result<(PathBuf, Option<Metadata>)> {
    let path = resolve(path, home)?;
    match std::fs::metadata(&path) {
        Ok(meta) => {
            let target = real(&path)?;
            if meta.is_dir() {
                bail!("{} is a folder", target.display());
            }
            if !meta.is_file() {
                bail!("{} isn't a regular file", target.display());
            }
            if meta.uid() != uid() {
                bail!(
                    "{} belongs to another user: replacing it would make it yours, so it isn't written",
                    target.display()
                );
            }
            if meta.permissions().mode() & 0o200 == 0 {
                bail!("{} is read-only: make it writable first if you mean to change it", target.display());
            }
            Ok((target, Some(meta)))
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            // A new file: its folder must be one, and its name a name.
            let name = match path.components().next_back() {
                Some(Component::Normal(name)) => name.to_owned(),
                _ => bail!("{} doesn't name a file", path.display()),
            };
            let parent = path.parent().context("a file has a folder")?;
            let folder = real(parent)?;
            if !folder.is_dir() {
                bail!("{} isn't a folder", folder.display());
            }
            Ok((folder.join(name), None))
        }
        Err(e) => Err(io_error(e, &path)),
    }
}

/// Begin writing to the file at `path` (resolved against `home`), only if
/// it is still as `unchanged` says: the temporary file the bytes go to.
pub fn begin_write(path: &str, home: &Path, unchanged: Option<Stamp>) -> Result<Upload> {
    let (path, meta) = target(path, home)?;
    still(&path, unchanged)?;
    let mode = meta.map_or(NEW_FILE_MODE, |m| m.permissions().mode() & 0o7777);
    begin(Target::at(&path)?, |target| Destination::Replace { target, mode, unchanged })
}

/// Begin writing a new file at `path` (resolved against `home`), refused
/// with [`AlreadyExists`] if anything is there now or as it ends, a
/// symlink that leads nowhere included.
pub fn begin_new(path: &str, home: &Path) -> Result<Upload> {
    let target = Target::named(path, home)?;
    target.told()?;
    target.refuse_existing()?;
    begin(target, Destination::New)
}

fn begin(target: Target, to: impl FnOnce(Target) -> Destination) -> Result<Upload> {
    let folder = target.path.parent().context("a file has a folder")?;
    let (temp, file) = TempFile::in_folder(&target.folder, folder, &target.name.to_string_lossy())?;
    Ok(Upload { file, temp, to: to(target) })
}

/// Put the bytes written to `upload` in place, its file flushed to disk
/// first and its folder after: renamed over the file (a write, if it is
/// still unchanged), or linked under its name (a new file) or the first
/// free one (a put). The file as it is now.
pub fn finish(upload: Upload) -> Result<FileInfo> {
    let Upload { file, temp, to } = upload;
    file.sync_all().context("flushing the file to disk")?;
    match to {
        Destination::Replace { target, mode, unchanged } => {
            still(&target.path, unchanged)?;
            set_mode(&file, mode, &target)?;
            commit_replace(file, temp, &target)
        }
        Destination::New(target) => {
            set_mode(&file, NEW_FILE_MODE, &target)?;
            commit_new(file, temp, &target)
        }
        Destination::Put { folder, name } => commit_put(file, temp, folder, &name),
    }
}

fn set_mode(file: &File, mode: u32, target: &Target) -> Result<()> {
    file.set_permissions(Permissions::from_mode(mode)).map_err(|e| io_error(e, &target.path))
}

fn commit_replace(written: File, temp: TempFile, target: &Target) -> Result<FileInfo> {
    fs::renameat(&*target.folder, temp.name(), &*target.folder, &target.name)
        .map_err(|e| io_error(e.into(), &target.path))?;
    temp.keep();
    placed(&written, target)
}

/// Linked, since a link never replaces: the temporary name goes once the
/// file has its own. Where the file system has no links, renamed.
fn commit_new(written: File, temp: TempFile, target: &Target) -> Result<FileInfo> {
    match temp.link_to(&target.folder, &target.name) {
        Ok(()) => drop(temp),
        Err(Errno::EXIST) => return Err(AlreadyExists { path: target.path.clone() }.into()),
        Err(e) if lacks_links(e) => {
            temp.entry().rename_to_free(target)?;
            temp.keep();
        }
        Err(e) => return Err(io_error(e.into(), &target.path)),
    }
    placed(&written, target)
}

/// Whether `e` says the file system (or the system) has no hard links.
fn lacks_links(e: Errno) -> bool {
    matches!(e, Errno::PERM | Errno::NOSYS | Errno::MLINK) || e == Errno::NOTSUP || e == Errno::OPNOTSUPP
}

/// The file now at `target`, its folder flushed so its name survives a
/// crash; read by the handle written through, never by a path that could
/// lead elsewhere by now.
fn placed(written: &File, target: &Target) -> Result<FileInfo> {
    target.flush_folder();
    let meta = written.metadata().map_err(|e| io_error(e, &target.path))?;
    Ok(info(&target.path, &meta))
}

fn commit_put(written: File, temp: TempFile, folder: PutFolder, name: &str) -> Result<FileInfo> {
    let placed = link_free(&temp, &folder, name)?;
    // Linked under its own name: the temporary name goes (dropped).
    drop(temp);
    // So the link itself survives a crash: the folder as opened.
    let _ = fs::fsync(&*folder.fd);
    // The file as linked, by the handle written through, never by
    // a path that could lead elsewhere by now.
    let meta = written.metadata().map_err(|e| io_error(e, &placed))?;
    Ok(info(&placed, &meta))
}

/// Make every replacement in `edits` in the file at `path`, in order, each
/// one's old text occurring exactly once in the file as the edits before it
/// left it, then write it atomically (keeping its mode); all or none. Only
/// if it is still as `unchanged` says, both before and just before the
/// rename. The file as it is now.
pub fn edit(path: &str, home: &Path, edits: &[Replace], unchanged: Option<Stamp>) -> Result<FileInfo> {
    if edits.is_empty() {
        bail!("no edits were given");
    }
    let (target, meta) = target(path, home)?;
    let Some(meta) = meta else { return Err(io_error(ErrorKind::NotFound.into(), &target)) };
    still(&target, unchanged)?;
    if meta.len() > MAX_WRITE {
        bail!("{} is too big to edit: at most {MAX_WRITE} bytes", target.display());
    }
    let read = stamp(&meta);
    let mut text = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    let (file, _) = open_file(&target)?;
    file.take(MAX_WRITE + 1).read_to_end(&mut text).map_err(|e| io_error(e, &target))?;
    for (n, r) in edits.iter().enumerate() {
        let n = n + 1;
        if r.old.is_empty() {
            bail!("edit {n}: its old text is empty");
        }
        let at = match occurrences(&text, r.old.as_bytes()).as_slice() {
            [] => bail!("edit {n}: its old text isn't in {}; nothing was changed", target.display()),
            [at] => *at,
            _ => bail!(
                "edit {n}: its old text occurs more than once in {}, not once; nothing was changed",
                target.display()
            ),
        };
        text.splice(at..at + r.old.len(), r.new.bytes());
        if text.len() as u64 > MAX_WRITE {
            bail!("the edits would make {} bigger than {MAX_WRITE} bytes; nothing was changed", target.display());
        }
    }
    let mode = meta.permissions().mode() & 0o7777;
    // Unchanged since it was read here, whatever the caller asked.
    let mut upload =
        begin(Target::at(&target)?, |target| Destination::Replace { target, mode, unchanged: Some(read) })?;
    upload.file.write_all(&text).map_err(|e| io_error(e, &target))?;
    finish(upload)
}

/// Where `needle` starts in `haystack` (overlapping places too), the first
/// two at most: two are enough to know it isn't there once.
pub(super) fn occurrences(haystack: &[u8], needle: &[u8]) -> Vec<usize> {
    // A linear search (`memmem`), not a compare at every place: an edit's
    // old text and its file may both be megabytes.
    if needle.is_empty() {
        return Vec::new();
    }
    let Some(first) = memchr::memmem::find(haystack, needle) else { return Vec::new() };
    // The second may overlap the first ("aa" twice in "aaa").
    match memchr::memmem::find(&haystack[first + 1..], needle) {
        Some(next) => vec![first, first + 1 + next],
        None => vec![first],
    }
}

#[cfg(test)]
mod tests;
