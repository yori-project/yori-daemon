//! One daemon per home: `YORI_HOME/daemon.lock`, held (an exclusive
//! `flock`) for the daemon's whole life and taken before it binds its
//! socket or adopts a holder. A second daemon for the same home refuses to
//! start. The file also says which process holds it (its pid), so tools
//! can find the daemon without asking it.
//!
//! On a handover the old daemon's lock goes with its process, as the last
//! thing it lets go of; the new daemon (started by `yori restart`) waits
//! for it, for a bounded time.

use anyhow::{Context as _, Result};
use std::fs::File;
use std::io::{Read as _, Seek as _, Write as _};
use std::os::fd::AsRawFd as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The lock file of `home`.
pub fn path(home: &Path) -> PathBuf {
    home.join("daemon.lock")
}

/// The daemon lock of one home, held until dropped (or the process exits).
#[derive(Debug)]
pub struct DaemonLock {
    file: File,
}

fn open(home: &Path) -> Result<File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    // Opened close-on-exec (std's default), so holders and programs the
    // daemon starts never hold it.
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path(home))
        .with_context(|| format!("opening {}", path(home).display()))
}

/// `flock` the file: `wait` blocks until it is free.
fn flock(file: &File, wait: bool) -> std::io::Result<bool> {
    let how = if wait { libc::LOCK_EX } else { libc::LOCK_EX | libc::LOCK_NB };
    loop {
        // SAFETY: flock on a file descriptor we own; no memory is touched.
        if unsafe { libc::flock(file.as_raw_fd(), how) } == 0 {
            return Ok(true);
        }
        let e = std::io::Error::last_os_error();
        match e.raw_os_error() {
            Some(libc::EINTR) => continue,
            Some(libc::EWOULDBLOCK) => return Ok(false),
            _ => return Err(e),
        }
    }
}

impl DaemonLock {
    /// Take the lock of `home` now; `None` if another daemon holds it.
    pub fn try_take(home: &Path) -> Result<Option<DaemonLock>> {
        let file = open(home)?;
        if !flock(&file, false).context("locking the daemon lock")? {
            return Ok(None);
        }
        Ok(Some(taken(file, home)?))
    }

    /// Take the lock of `home`, waiting up to `within` for the daemon that
    /// holds it to exit (it is handing over), and calling `waiting` once it
    /// waits, the lock file open. `None` if it didn't let go. Blocks the
    /// calling thread: call it before an async runtime runs, or off it.
    pub fn take_within(home: &Path, within: Duration, waiting: impl FnOnce()) -> Result<Option<DaemonLock>> {
        let file = open(home)?;
        if flock(&file, false).context("locking the daemon lock")? {
            return Ok(Some(taken(file, home)?));
        }
        waiting();
        // A blocking flock on its own thread: woken by the kernel when the
        // lock is free, no polling. If the deadline passes first the
        // thread stays blocked, and the caller exits (it refuses to start).
        let (took, lock) = std::sync::mpsc::channel();
        let blocking = file.try_clone().context("waiting for the daemon lock")?;
        std::thread::Builder::new().name("yori daemon lock".into()).spawn(move || {
            let _ = took.send(flock(&blocking, true).map(|_| blocking));
        })?;
        match lock.recv_timeout(within) {
            Ok(Ok(file)) => Ok(Some(taken(file, home)?)),
            Ok(Err(e)) => Err(e).context("waiting for the daemon lock"),
            Err(_) => Ok(None),
        }
    }

    /// A daemon restarted in place: the lock of `home` the image before
    /// held on descriptor `fd`, which crossed the exec. Checked to be `home`'s
    /// lock file and held by this process's description of it (taking it again
    /// succeeds at once only for its holder), and close-on-exec again.
    pub fn inherited(home: &Path, fd: std::os::fd::RawFd) -> Result<DaemonLock> {
        use std::os::fd::FromRawFd as _;
        // SAFETY: the image before passed this descriptor for the lock, and
        // nothing else in this process owns it.
        let file = unsafe { File::from_raw_fd(fd) };
        if !is_the_lock_of(&file, home)? {
            anyhow::bail!("descriptor {fd} isn't {}", path(home).display());
        }
        if !flock(&file, false).context("locking the daemon lock")? {
            anyhow::bail!("descriptor {fd} doesn't hold {}", path(home).display());
        }
        // SAFETY: F_GETFD/F_SETFD on the descriptor `file` owns.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
        }
        DaemonLock { file }.with_pid()
    }

    /// The descriptor that holds it, to carry across a restart in place.
    pub fn as_raw_fd(&self) -> std::os::fd::RawFd {
        self.file.as_raw_fd()
    }

    /// Write this process's pid into the file, for tools that look.
    fn with_pid(mut self) -> Result<DaemonLock> {
        self.file.set_len(0)?;
        self.file.rewind()?;
        writeln!(self.file, "{}", std::process::id())?;
        self.file.flush()?;
        Ok(self)
    }
}

/// The lock of `home` held on `file`, its pid written, once `file` is
/// checked to be the file at `home`'s lock path still: a home removed, or
/// removed and made again, while its next daemon waited has another (with
/// a daemon of its own, perhaps) or none, so holding this one keeps no
/// other daemon out, and its pid is written nowhere anyone looks.
fn taken(file: File, home: &Path) -> Result<DaemonLock> {
    if !is_the_lock_of(&file, home)? {
        anyhow::bail!(
            "the home {} was removed, or removed and made again, while this daemon waited for it: not starting",
            home.display()
        );
    }
    DaemonLock { file }.with_pid()
}

/// Whether `file` is the file at `home`'s lock path now (the same device
/// and inode); none there is another.
fn is_the_lock_of(file: &File, home: &Path) -> Result<bool> {
    use std::os::unix::fs::MetadataExt as _;
    let ours = file.metadata().context("reading the daemon lock")?;
    let theirs = match std::fs::metadata(path(home)) {
        Ok(theirs) => theirs,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path(home).display())),
    };
    Ok((ours.dev(), ours.ino()) == (theirs.dev(), theirs.ino()))
}

/// The pid of the daemon holding `home`'s lock, if one does (the pid it
/// wrote, checked to still hold the lock).
pub fn holder(home: &Path) -> Option<u32> {
    let mut file = std::fs::File::open(path(home)).ok()?;
    // If we can take it, nobody holds it. (Released at once on drop.)
    if flock(&file, false).ok()? {
        return None;
    }
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    text.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("yori-lock-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn one_daemon_per_home() {
        let home = scratch();
        let first = DaemonLock::try_take(&home).unwrap().expect("free at first");
        assert!(DaemonLock::try_take(&home).unwrap().is_none(), "a second one is refused");
        assert_eq!(holder(&home), Some(std::process::id()));
        drop(first);
        // A process another test is starting holds a copy of every open
        // file until it execs, the lock's too: free within moments (on a
        // loaded machine, seconds).
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while holder(&home).is_some() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(holder(&home), None);
        assert!(DaemonLock::try_take(&home).unwrap().is_some(), "free again once the first let go");
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn the_next_daemon_waits_for_the_lock_to_be_let_go() {
        let home = scratch();
        let old = DaemonLock::try_take(&home).unwrap().unwrap();
        assert!(DaemonLock::take_within(&home, Duration::from_millis(50), || {}).unwrap().is_none(), "not while held");
        let (go, released) = std::sync::mpsc::channel::<()>();
        let releasing = std::thread::spawn(move || {
            released.recv().unwrap();
            drop(old);
        });
        let waiter = {
            let home = home.clone();
            std::thread::spawn(move || DaemonLock::take_within(&home, Duration::from_secs(10), || {}).unwrap())
        };
        go.send(()).unwrap();
        releasing.join().unwrap();
        assert!(waiter.join().unwrap().is_some(), "taken once the old one let go");
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_lock_let_go_after_its_home_was_made_again_is_refused_and_the_new_homes_kept() {
        let home = scratch();
        let old = DaemonLock::try_take(&home).unwrap().unwrap();
        let (waits, waiting) = std::sync::mpsc::channel();
        let waiter = {
            let home = home.clone();
            std::thread::spawn(move || {
                DaemonLock::take_within(&home, Duration::from_secs(10), || waits.send(()).unwrap())
            })
        };
        waiting.recv().unwrap();
        std::fs::remove_dir_all(&home).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let new = DaemonLock::try_take(&home).unwrap().expect("the new home's lock is free");
        drop(old);
        let refused = waiter.join().unwrap().expect_err("the old home's lock was taken");
        assert!(
            format!("{refused:#}").contains("was removed, or removed and made again, while this daemon waited for it"),
            "{refused:#}"
        );
        assert_eq!(holder(&home), Some(std::process::id()), "the new home's lock is still held");
        assert_eq!(std::fs::read_to_string(path(&home)).unwrap(), format!("{}\n", std::process::id()));
        drop(new);
        std::fs::remove_dir_all(&home).unwrap();
    }
}
