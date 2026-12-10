//! The home's chat folder: `YORI_HOME/chat/`, a 0700
//! folder of 0600 files that only clients open, never a daemon. One
//! client works it at a time: every step takes the folder's lock, reads
//! what it needs, writes what it changed and lets go, so the app and a
//! `yori chat` of one home never seal from one state twice. A step is a
//! few file reads and one MLS step and never waits for the network, so
//! whoever comes second waits for the lock rather than being refused.

use crate::session_chat::events::{ChatFileKind, Failure, Replaced};
use std::fs::File;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use yori_proto::keeping::NotUnderstood;

/// The folder's name in the home.
const FOLDER: &str = "chat";
const LOCK_FILE: &str = "lock";
const PRIVATE_FOLDER: u32 = 0o700;
const PRIVATE_FILE: u32 = 0o600;
/// The most one file of the folder is read as: more than a chat's state
/// or one step's kept entries come to.
pub(crate) const MAX_FILE: u64 = 64 << 20;

/// A home's chat folder, not yet locked.
pub(crate) struct ChatFolder {
    root: PathBuf,
}

/// The chat folder while this client holds its lock: everything read
/// and written goes through it. Dropping it lets go.
pub(crate) struct Locked {
    root: PathBuf,
    _lock: File,
    /// What its writes replaced of a later release's, in order, until the
    /// step that holds it takes them to tell: a step's own, as it locks the
    /// folder anew.
    replaced: Mutex<Vec<Replaced>>,
}

/// `home`'s chat folder.
pub(crate) fn folder(home: &Path) -> PathBuf {
    home.join(FOLDER)
}

impl ChatFolder {
    /// `home`'s chat folder, made private if it isn't there.
    /// Whether `home` has a chat folder: no client of it ever chatted when
    /// it hasn't.
    pub(crate) fn exists(home: &Path) -> bool {
        folder(home).is_dir()
    }

    pub(crate) fn open(home: &Path) -> Result<ChatFolder, Failure> {
        let root = folder(home);
        make_private(&root)?;
        let private = std::fs::Permissions::from_mode(PRIVATE_FOLDER);
        std::fs::set_permissions(&root, private).map_err(|e| failed("making private", &root, e))?;
        Ok(ChatFolder { root })
    }

    /// Waits until no other client works the folder, then holds it.
    pub(crate) fn lock(&self) -> Result<Locked, Failure> {
        let (path, lock) = self.lock_file()?;
        loop {
            // SAFETY: `lock` is an open file for the whole call.
            let held = unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&lock), libc::LOCK_EX) };
            if held == 0 {
                return Ok(Locked::held(self.root.clone(), lock));
            }
            let why = std::io::Error::last_os_error();
            if why.kind() != std::io::ErrorKind::Interrupted {
                return Err(failed("locking", &path, why));
            }
        }
    }

    /// Holds the folder if no other client works it now; never waits.
    pub(crate) fn lock_now(&self) -> Result<Option<Locked>, Failure> {
        let (path, lock) = self.lock_file()?;
        match try_lock(&lock) {
            Ok(true) => Ok(Some(Locked::held(self.root.clone(), lock))),
            Ok(false) => Ok(None),
            Err(why) => Err(failed("locking", &path, why)),
        }
    }

    /// The file whose lock is the folder's, and where it is.
    fn lock_file(&self) -> Result<(PathBuf, File), Failure> {
        let path = self.root.join(LOCK_FILE);
        let opened =
            std::fs::OpenOptions::new().write(true).create(true).truncate(false).mode(PRIVATE_FILE).open(&path);
        let lock = opened.map_err(|e| failed("opening", &path, e))?;
        Ok((path, lock))
    }
}

impl Locked {
    fn held(root: PathBuf, lock: File) -> Locked {
        Locked { root, _lock: lock, replaced: Mutex::new(Vec::new()) }
    }

    /// A write replaced `items`, a later release's, in a file of the kind
    /// `file`: told once the step is done.
    pub(crate) fn note_replaced(&self, file: ChatFileKind, items: Vec<NotUnderstood>) {
        self.replaced.lock().unwrap_or_else(PoisonError::into_inner).push(Replaced::Items { file, items });
    }

    /// What writes replaced since the folder was locked, or last taken.
    pub(crate) fn take_replaced(&self) -> Vec<Replaced> {
        std::mem::take(&mut *self.replaced.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// What the file `name` (a path inside the folder) holds, if it is there.
    pub(crate) fn read(&self, name: &Path) -> Result<Option<Vec<u8>>, Failure> {
        let path = self.root.join(name);
        match yori_net::fs::read_capped(&path, MAX_FILE) {
            yori_net::fs::Read::Bytes(bytes) => Ok(Some(bytes)),
            yori_net::fs::Read::Missing => Ok(None),
            yori_net::fs::Read::Unreadable(why) => Err(Failure::Folder(format!("{}: {why}", path.display()))),
        }
    }

    /// Replaces the file `name` with `bytes`, whole or not at all.
    pub(crate) fn write(&self, name: &Path, bytes: &[u8]) -> Result<(), Failure> {
        let path = self.root.join(name);
        if let Some(folder) = path.parent() {
            make_private(folder)?;
        }
        yori_net::fs::write_private(&path, bytes).map_err(|e| Failure::Folder(format!("{e:#}")))
    }

    /// Moves the file `name`, which can't be read, out of the way, so
    /// nothing written later replaces what it held, and writes `why`
    /// beside it (`<name>.corrupt-<seconds>.why`).
    pub(crate) fn set_aside(&self, name: &Path, why: &str) -> Result<(), Failure> {
        let aside = yori_net::fs::set_aside(&self.root.join(name)).map_err(|e| Failure::Folder(format!("{e:#}")))?;
        let mut note = aside.into_os_string();
        note.push(".why");
        yori_net::fs::write_private(Path::new(&note), why.as_bytes()).map_err(|e| Failure::Folder(format!("{e:#}")))
    }

    /// Deletes every copy of the file `name` moved aside
    /// ([`Locked::set_aside`]), and why.
    pub(crate) fn remove_set_aside(&self, name: &Path) -> Result<(), Failure> {
        let (Some(folder), Some(of)) = (name.parent(), name.file_name().and_then(|of| of.to_str())) else {
            return Ok(());
        };
        for found in self.names(folder)?.iter().filter(|found| yori_net::fs::is_set_aside(found, of)) {
            self.remove(&folder.join(found))?;
        }
        Ok(())
    }

    /// Deletes the file or folder `name` and everything in it; one that
    /// isn't there is deleted already.
    pub(crate) fn remove(&self, name: &Path) -> Result<(), Failure> {
        let path = self.root.join(name);
        let removed = match std::fs::symlink_metadata(&path) {
            Ok(found) if found.is_dir() => std::fs::remove_dir_all(&path),
            Ok(_) => std::fs::remove_file(&path),
            Err(e) => Err(e),
        };
        match removed {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(failed("deleting", &path, e)),
            _ => Ok(()),
        }
    }

    /// Holds the file `name` (made if it isn't there) under a lock of its
    /// own for as long as the returned file lives: a mark that its holder
    /// runs, which the system lets go of however the holder ends.
    pub(crate) fn hold_mark(&self, name: &Path) -> Result<File, Failure> {
        let path = self.root.join(name);
        if let Some(folder) = path.parent() {
            make_private(folder)?;
        }
        let opened =
            std::fs::OpenOptions::new().write(true).create(true).truncate(false).mode(PRIVATE_FILE).open(&path);
        let file = opened.map_err(|e| failed("opening", &path, e))?;
        match try_lock(&file) {
            Ok(true) => Ok(file),
            Ok(false) => Err(Failure::Folder(format!("{} is held by another client", path.display()))),
            Err(why) => Err(failed("locking", &path, why)),
        }
    }

    /// Whether a running client holds the mark `name` ([`Locked::hold_mark`]).
    /// One nobody holds (its client ended) is left as it is: deleting it is
    /// the caller's to decide.
    pub(crate) fn mark_held(&self, name: &Path) -> Result<bool, Failure> {
        let path = self.root.join(name);
        let file = match std::fs::OpenOptions::new().write(true).open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(failed("opening", &path, e)),
        };
        match try_lock(&file) {
            Ok(true) => Ok(false),
            Ok(false) => Ok(true),
            Err(why) => Err(failed("locking", &path, why)),
        }
    }

    /// The names this crate wrote in the folder `name`, sorted; none when
    /// it isn't there. A write's temp file (`.<name>.<pid>.tmp`, left by a
    /// client that died while writing) is never one of them.
    pub(crate) fn names(&self, name: &Path) -> Result<Vec<String>, Failure> {
        let mut names: Vec<String> = self.entries(name)?.into_iter().filter(|entry| !entry.starts_with('.')).collect();
        names.sort();
        Ok(names)
    }

    /// Deletes every write's temp file under the folder `name`: under the
    /// lock nobody is writing, so each one is a client's that died while
    /// writing.
    pub(crate) fn remove_temps(&self, name: &Path) -> Result<(), Failure> {
        for entry in self.entries(name)? {
            let path = name.join(&entry);
            if entry.starts_with('.') && entry.ends_with(".tmp") {
                self.remove(&path)?;
            } else if self.root.join(&path).is_dir() {
                self.remove_temps(&path)?;
            }
        }
        Ok(())
    }

    fn entries(&self, name: &Path) -> Result<Vec<String>, Failure> {
        let path = self.root.join(name);
        let entries = match std::fs::read_dir(&path) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(failed("listing", &path, e)),
        };
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| failed("listing", &path, e))?;
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
        Ok(names)
    }
}

/// `bytes` as a file name: lower-case hex, so no key, chat id or session
/// id ever names a path outside its folder.
/// Whether `name` is one [`hex`] wrote, of some bytes.
pub(crate) fn is_hex(name: &str) -> bool {
    unhex(name).is_some_and(|bytes| !bytes.is_empty())
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The bytes a name [`hex`] made stands for.
pub(crate) fn unhex(name: &str) -> Option<Vec<u8>> {
    let digits = name.as_bytes();
    if !digits.len().is_multiple_of(2) {
        return None;
    }
    let digit = |d: u8| match d {
        b'0'..=b'9' => Some(d - b'0'),
        b'a'..=b'f' => Some(d - b'a' + 10),
        _ => None,
    };
    digits.chunks(2).map(|pair| Some((digit(pair[0])? << 4) | digit(pair[1])?)).collect()
}

/// Takes `file`'s exclusive lock if nobody holds it: whether it did.
fn try_lock(file: &File) -> std::io::Result<bool> {
    // SAFETY: `file` is an open file for the whole call.
    if unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(file), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(true);
    }
    let why = std::io::Error::last_os_error();
    match why.kind() {
        std::io::ErrorKind::WouldBlock => Ok(false),
        _ => Err(why),
    }
}

fn make_private(folder: &Path) -> Result<(), Failure> {
    let made = std::fs::DirBuilder::new().recursive(true).mode(PRIVATE_FOLDER).create(folder);
    made.map_err(|e| failed("making", folder, e))
}

fn failed(doing: &str, path: &Path, why: std::io::Error) -> Failure {
    Failure::Folder(format!("{doing} {}: {why}", path.display()))
}

// It reads the kernel's list of locks, Linux's alone.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::ChatFolder;
    use crate::session_chat::scratch::ScratchHome;
    use std::os::unix::fs::MetadataExt as _;
    use std::time::{Duration, Instant};

    #[test]
    fn a_second_client_waits_for_the_folder_until_the_first_lets_go() {
        let home = ScratchHome::new();
        let first = ChatFolder::open(&home.0).unwrap().lock().unwrap();
        let (got, getting) = std::sync::mpsc::channel();
        let second_home = home.0.clone();
        let second = std::thread::spawn(move || {
            let locked = ChatFolder::open(&second_home).unwrap().lock().unwrap();
            got.send(()).unwrap();
            drop(locked);
        });
        let inode = std::fs::metadata(home.0.join("chat/lock")).unwrap().ino();
        let deadline = Instant::now() + Duration::from_secs(30);
        while !waits_for(inode) {
            assert!(Instant::now() < deadline, "the second client never asked for the lock");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(getting.try_recv().is_err(), "the second client got the folder while the first held it");
        drop(first);
        getting.recv_timeout(Duration::from_secs(30)).expect("the second gets it once the first lets go");
        second.join().unwrap();
        let mode = |path: &str| std::fs::metadata(home.0.join(path)).unwrap().mode() & 0o777;
        assert_eq!((mode("chat"), mode("chat/lock")), (0o700, 0o600));
    }

    /// Whether someone waits for a lock on the file with inode `inode`,
    /// as the kernel lists it.
    fn waits_for(inode: u64) -> bool {
        let locks = std::fs::read_to_string("/proc/locks").unwrap();
        locks.lines().any(|line| line.contains("->") && line.contains(&format!(":{inode} ")))
    }
}
