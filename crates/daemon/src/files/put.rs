//! Put: where puts go on this machine, each terminal's
//! private folder under that base, opened part by part as this user's own,
//! and a put's file linked into it under the first name free.

use super::write::{Destination, TempFile};
use super::{Upload, io_error, mode_of, random_hex, uid};
use anyhow::{Context as _, Result, bail};
use rustix::fs::{self, Mode};
use rustix::io::Errno;
use std::fs::File;
use std::os::fd::OwnedFd;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use yori_proto::{MAX_NAME, id_address};

/// Link `temp` into `folder` under `name`, or the first free one after it
/// (`shot-2.png`, `shot-3.png`): never over a file already there. Both in
/// the folder as it was opened ([`put_folder`]).
pub(super) fn link_free(temp: &TempFile, folder: &PutFolder, name: &str) -> Result<PathBuf> {
    let Some((at, temp_name)) = &temp.at else { bail!("a put's temporary file is in its folder") };
    let (stem, ext) = match name.rfind('.') {
        Some(dot) if dot > 0 => (&name[..dot], &name[dot..]),
        _ => (name, ""),
    };
    for n in 1..=1000 {
        let candidate = if n == 1 { name.to_string() } else { format!("{stem}-{n}{ext}") };
        if candidate.len() > MAX_NAME {
            break;
        }
        let path = folder.path.join(&candidate);
        match fs::linkat(&**at, temp_name.as_str(), &*folder.fd, candidate.as_str(), fs::AtFlags::empty()) {
            Ok(()) => return Ok(path),
            Err(e) if e == Errno::EXIST => continue,
            Err(e) => return Err(io_error(e.into(), &path)),
        }
    }
    bail!("no free name for {name} in {}", folder.path.display())
}

/// A put's name checked: a plain file name of at most [`MAX_NAME`] bytes,
/// with no control character (C0 or DEL) to trick whoever prints it.
pub fn check_name(name: &str) -> Result<()> {
    if name.is_empty() {
        bail!("the file needs a name");
    }
    if name.len() > MAX_NAME {
        bail!("the name is longer than {MAX_NAME} bytes");
    }
    if name.chars().any(|c| c < ' ' || c == '\x7f') {
        bail!("{name:?} isn't a file name: no control characters");
    }
    if name == "." || name == ".." || name.contains('/') {
        bail!("{name:?} isn't a file name: no `/`, and not `.` or `..`");
    }
    Ok(())
}

/// Where puts go on this machine: `XDG_RUNTIME_DIR` when it is set and a
/// private folder of this user's (no other user can reach in), else
/// `TMPDIR`, else `/tmp`. Whichever it is, each put checks it again
/// ([`put_folder`]): a `TMPDIR` others may write to, and isn't sticky, is
/// refused.
pub fn put_base(runtime: Option<PathBuf>, tmp: Option<PathBuf>) -> PathBuf {
    if let Some(dir) = runtime.filter(|d| d.is_absolute())
        && std::fs::symlink_metadata(&dir)
            .is_ok_and(|m| m.is_dir() && m.uid() == uid() && m.permissions().mode() & 0o077 == 0)
    {
        return dir;
    }
    tmp.filter(|t| t.is_absolute()).unwrap_or_else(|| PathBuf::from("/tmp"))
}

/// A put folder, opened: everything a put does in it (its temporary file,
/// the link to its name, the flush) is done through this handle, never by
/// its path again, so nothing renamed or swapped in along the path
/// meanwhile can lead a put anywhere else. `path` is for saying where.
#[derive(Debug)]
pub struct PutFolder {
    pub(super) fd: Arc<OwnedFd>,
    pub(super) path: PathBuf,
}

/// Open `base`, where put folders go, and check it: a folder that belongs
/// to this user or to root, which nobody else may write to unless it is
/// sticky (as `/tmp` is), so no one else can rename what is in it. The
/// base itself may be reached through a symlink (`/tmp` often is); nothing
/// below it is.
fn open_base(base: &Path) -> Result<OwnedFd> {
    let fd = fs::openat(fs::CWD, base, fs::OFlags::RDONLY | fs::OFlags::DIRECTORY | fs::OFlags::CLOEXEC, Mode::empty())
        .map_err(|e| io_error(e.into(), base))?;
    let st = fs::fstat(&fd).map_err(|e| io_error(e.into(), base))?;
    let mode = mode_of(&st);
    if st.st_uid != uid() && st.st_uid != 0 {
        bail!("{} belongs to another user: put won't use it", base.display());
    }
    if mode & 0o022 != 0 && mode & 0o1000 == 0 {
        bail!("{} can be written by others and isn't sticky: put won't use it", base.display());
    }
    Ok(fd)
}

/// Open `name` in `parent` as a folder of this user's, never through a
/// symlink: made first (0700) with `make`, and made private (`fchmod` on
/// it as opened) if it isn't. Without `make`, `None` if it isn't there or
/// isn't a folder of this user's that nobody else may write to.
fn open_part(parent: &OwnedFd, name: &str, path: &Path, make: bool) -> Result<Option<OwnedFd>> {
    if make {
        match fs::mkdirat(parent, name, Mode::from_raw_mode(0o700)) {
            Ok(()) => {}
            Err(e) if e == Errno::EXIST => {}
            Err(e) => return Err(io_error(e.into(), path)),
        }
    }
    let flags = fs::OFlags::RDONLY | fs::OFlags::DIRECTORY | fs::OFlags::NOFOLLOW | fs::OFlags::CLOEXEC;
    let fd = match fs::openat(parent, name, flags, Mode::empty()) {
        Ok(fd) => fd,
        Err(_) if !make => return Ok(None),
        Err(e) if e == Errno::LOOP || e == Errno::NOTDIR => {
            bail!("{} isn't a folder (it may be a symlink): put won't use it", path.display())
        }
        Err(e) => return Err(io_error(e.into(), path)),
    };
    let st = fs::fstat(&fd).map_err(|e| io_error(e.into(), path))?;
    let mode = mode_of(&st);
    if st.st_uid != uid() {
        if !make {
            return Ok(None);
        }
        bail!("{} belongs to another user: put won't use it", path.display());
    }
    if mode & 0o077 != 0 {
        if !make {
            // Others may have written into it: walk no further.
            if mode & 0o022 != 0 {
                return Ok(None);
            }
        } else {
            fs::fchmod(&fd, Mode::from_raw_mode(0o700)).map_err(|e| io_error(e.into(), path))?;
        }
    }
    Ok(Some(fd))
}

/// The parts of terminal `terminal`'s put folder under a base.
fn put_parts(terminal: u64) -> [String; 3] {
    [format!("yori-{}", uid()), "put".into(), id_address(terminal).trim_start_matches('#').to_string()]
}

/// The private folder for terminal `terminal`'s puts, under `base` (see
/// [`put_base`]): `<base>/yori-<uid>/put/<terminal id>/`, opened, each part
/// made 0700 if it isn't there and opened as itself (never through a
/// symlink), checked to be this user's, and made private if it isn't; the
/// base checked first ([`open_base`]).
pub fn put_folder(base: &Path, terminal: u64) -> Result<PutFolder> {
    let mut fd = open_base(base)?;
    let mut path = base.to_path_buf();
    for part in put_parts(terminal) {
        path.push(&part);
        fd = open_part(&fd, &part, &path, true)?.context("a folder made is there")?;
    }
    Ok(PutFolder { fd: Arc::new(fd), path })
}

/// Begin putting a file called `name` into `folder` (from [`put_folder`]):
/// the temporary file its bytes go to, made in the folder as opened
/// (`O_CREAT|O_EXCL|O_NOFOLLOW`, 0600).
pub fn begin_put(folder: PutFolder, name: &str) -> Result<Upload> {
    check_name(name)?;
    let mut cut = name.len().min(64);
    while !name.is_char_boundary(cut) {
        cut -= 1;
    }
    let flags = fs::OFlags::WRONLY | fs::OFlags::CREATE | fs::OFlags::EXCL | fs::OFlags::NOFOLLOW | fs::OFlags::CLOEXEC;
    for _ in 0..8 {
        let temp_name = format!(".{}.yori-{}", &name[..cut], random_hex());
        let path = folder.path.join(&temp_name);
        // 0600, by its bits: `mode_t` is narrower on macOS.
        match fs::openat(&*folder.fd, temp_name.as_str(), flags, Mode::RUSR | Mode::WUSR) {
            Ok(fd) => {
                let temp = TempFile { path: path.clone(), kept: false, at: Some((folder.fd.clone(), temp_name)) };
                // Whatever the umask left.
                fs::fchmod(&fd, Mode::RUSR | Mode::WUSR).map_err(|e| io_error(e.into(), &path))?;
                let file = File::from(fd);
                return Ok(Upload { file, temp, to: Destination::Put { folder, name: name.to_string() } });
            }
            Err(e) if e == Errno::EXIST => continue,
            Err(e) => return Err(io_error(e.into(), &path)),
        }
    }
    bail!("no temporary file could be made in {}", folder.path.display())
}

/// Remove terminal `terminal`'s put folder under `base`, if it has one.
/// It opens `yori-<uid>`, `put` and the terminal's folder one inside the
/// other, each as itself (never through a symlink) and without making
/// anything, each checked to be a folder of this user's that no one else
/// may write into; anything else on the way stops it, and nothing is
/// removed. Then, in the terminal's folder as opened, it removes the files
/// (a symlink there is removed, never what it leads to; a folder, which a
/// put never makes, is left), and the folder from `put` as opened, once
/// empty. A path renamed or swapped meanwhile changes none of this.
pub fn remove_put_folder(base: &Path, terminal: u64) {
    let Ok(base_fd) = open_base(base) else { return };
    let [mine, put, id] = put_parts(terminal);
    let open = |parent: &OwnedFd, name: &str| open_part(parent, name, base, false).ok().flatten();
    let Some(mine) = open(&base_fd, &mine) else { return };
    let Some(put) = open(&mine, &put) else { return };
    let Some(folder) = open(&put, &id) else { return };
    let Ok(dir) = fs::Dir::read_from(&folder) else { return };
    for entry in dir.flatten() {
        let name = entry.file_name().to_owned();
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        let is_folder = fs::statat(&folder, name.as_c_str(), fs::AtFlags::SYMLINK_NOFOLLOW)
            .is_ok_and(|st| fs::FileType::from_raw_mode(st.st_mode) == fs::FileType::Directory);
        if !is_folder {
            let _ = fs::unlinkat(&folder, name.as_c_str(), fs::AtFlags::empty());
        }
    }
    let _ = fs::unlinkat(&put, id.as_str(), fs::AtFlags::REMOVEDIR);
}
