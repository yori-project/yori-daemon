//! Writes and edits (see the module docs): the bytes go to a temporary file
//! next to the file, flushed and renamed over it, with an "only if
//! unchanged since" stamp checked as the write begins and again just before
//! the rename.

use super::put::{PutFolder, link_free};
use super::{NEW_FILE_MODE, info, io_error, open_file, random_hex, real, resolve, stamp, still, uid};
use anyhow::{Context as _, Result, bail};
use rustix::fs;
use std::fs::{File, Metadata};
use std::io::{ErrorKind, Read as _, Write as _};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use yori_proto::{FileInfo, MAX_WRITE, Replace, Stamp};

/// A temporary file being written, removed when dropped unless it was
/// [`TempFile::keep`]ed (renamed or linked into place).
pub struct TempFile {
    pub(super) path: PathBuf,
    pub(super) kept: bool,
    /// For a put: the folder it was made in, as opened, and its name there,
    /// so it is removed from that folder whatever its path leads to now.
    pub(super) at: Option<(Arc<OwnedFd>, String)>,
}

impl TempFile {
    /// A new temporary file next to `target` (in its folder), 0600: its
    /// guard and the file, open for writing.
    fn next_to(target: &Path) -> Result<(TempFile, File)> {
        let folder = target.parent().context("a file has a folder")?;
        let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        // Kept short enough for any name: at most the name's first 64
        // bytes (cut where a character starts), then the random part.
        let mut cut = name.len().min(64);
        while !name.is_char_boundary(cut) {
            cut -= 1;
        }
        let short = &name[..cut];
        for _ in 0..8 {
            let path = folder.join(format!(".{short}.yori-{}", random_hex()));
            match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path) {
                Ok(file) => return Ok((TempFile { path, kept: false, at: None }, file)),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(io_error(e, folder)),
            }
        }
        bail!("no temporary file could be made in {}", folder.display())
    }

    fn keep(mut self) {
        self.kept = true;
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if self.kept {
            return;
        }
        match &self.at {
            Some((folder, name)) => {
                let _ = fs::unlinkat(folder, name.as_str(), fs::AtFlags::empty());
            }
            None => {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
}

/// A write begun: its temporary file, open for the bytes, and where it goes.
pub struct Upload {
    pub file: File,
    pub(super) temp: TempFile,
    /// Where it goes: for a write, the file it replaces (a symlink
    /// followed); for a put, the terminal's folder and the name it asked for.
    pub(super) to: Destination,
}

pub(super) enum Destination {
    Write { target: PathBuf, mode: u32, unchanged: Option<Stamp> },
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

/// Begin writing `size` bytes to `path` (resolved against `home`), only if
/// it is still as `unchanged` says: the temporary file the bytes go to.
pub fn begin_write(path: &str, home: &Path, size: u64, unchanged: Option<Stamp>) -> Result<Upload> {
    if size > MAX_WRITE {
        bail!("{} is too big to write: at most {MAX_WRITE} bytes", crate::bytes(size));
    }
    let (target, meta) = target(path, home)?;
    still(&target, unchanged)?;
    let mode = meta.map_or(NEW_FILE_MODE, |m| m.permissions().mode() & 0o7777);
    let (temp, file) = TempFile::next_to(&target)?;
    Ok(Upload { file, temp, to: Destination::Write { target, mode, unchanged } })
}

/// Put the bytes written to `upload` in place: flushed to disk, then
/// renamed over the file (a write, if it is still unchanged) or linked
/// under the first free name (a put), then the folder flushed. The file
/// as it is now.
pub fn finish(upload: Upload) -> Result<FileInfo> {
    let Upload { file, temp, to } = upload;
    file.sync_all().context("flushing the file to disk")?;
    let written = file;
    let (placed, folder) = match to {
        Destination::Write { target, mode, unchanged } => {
            still(&target, unchanged)?;
            std::fs::set_permissions(&temp.path, std::fs::Permissions::from_mode(mode))
                .map_err(|e| io_error(e, &temp.path))?;
            std::fs::rename(&temp.path, &target).map_err(|e| io_error(e, &target))?;
            temp.keep();
            let folder = target.parent().map(Path::to_path_buf);
            (target, folder)
        }
        Destination::Put { folder, name } => {
            let placed = link_free(&temp, &folder, &name)?;
            // Linked under its own name: the temporary name goes (dropped).
            drop(temp);
            // So the link itself survives a crash: the folder as opened.
            let _ = fs::fsync(&*folder.fd);
            // The file as linked, by the handle written through, never by
            // a path that could lead elsewhere by now.
            let meta = written.metadata().map_err(|e| io_error(e, &placed))?;
            return Ok(info(&placed, &meta));
        }
    };
    if let Some(folder) = folder {
        // So the rename itself survives a crash.
        let _ = File::open(&folder).and_then(|f| f.sync_all());
    }
    let meta = std::fs::metadata(&placed).map_err(|e| io_error(e, &placed))?;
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
    let (temp, mut file) = TempFile::next_to(&target)?;
    file.write_all(&text).map_err(|e| io_error(e, &temp.path))?;
    // Unchanged since it was read here, whatever the caller asked.
    finish(Upload { file, temp, to: Destination::Write { target, mode, unchanged: Some(read) } })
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
