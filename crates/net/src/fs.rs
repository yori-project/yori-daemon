//! Reading and writing the identity files: private (0600 files in the 0700
//! home), atomic (a temp file in the same folder, fsync, rename, fsync the
//! folder), and never more than a file's limit read.

use anyhow::{Context as _, Result, bail};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

/// The temp file a write of `path` goes through: `.<name>.<pid>.tmp`
/// beside it, as the daemon's state files' temps are named.
fn temp_for(path: &Path) -> Result<PathBuf> {
    let dir = path.parent().context("a file needs a folder")?;
    let name = path.file_name().context("a file needs a name")?.to_string_lossy();
    Ok(dir.join(format!(".{name}.{}.tmp", std::process::id())))
}

/// Write `bytes` to a new private temp file beside `path`, flushed to disk.
fn write_temp(path: &Path, bytes: &[u8]) -> Result<PathBuf> {
    let dir = path.parent().context("a file needs a folder")?;
    if !dir.is_dir() {
        bail!("{} is gone, so {} isn't written", dir.display(), path.display());
    }
    let tmp = temp_for(path)?;
    let written = (|| -> std::io::Result<()> {
        // Made anew: a temp left by a write that died is replaced, never reused.
        let _ = std::fs::remove_file(&tmp);
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("writing {}", path.display()));
    }
    Ok(tmp)
}

fn sync_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    match path.parent() {
        Some(dir) => std::fs::File::open(dir)?.sync_all(),
        None => Ok(()),
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// Replace `path` with `bytes` atomically (0600): whoever reads it sees the
/// old file or the new one, never a part, and nothing is left behind if
/// it fails.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = write_temp(path, bytes)?;
    let done = std::fs::rename(&tmp, path).and_then(|()| sync_dir(path));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done.with_context(|| format!("writing {}", path.display()))
}

/// Make `path` with `bytes` (0600), atomically, only if there is no file
/// there: an existing one is never written over (`Ok(false)`).
pub fn write_new(path: &Path, bytes: &[u8]) -> Result<bool> {
    let tmp = write_temp(path, bytes)?;
    // A hard link fails if the name is taken, where a rename would replace it.
    let linked = std::fs::hard_link(&tmp, path);
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Ok(()) => {
            sync_dir(path).with_context(|| format!("writing {}", path.display()))?;
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e).with_context(|| format!("writing {}", path.display())),
    }
}

/// What reading a file found.
#[derive(Debug)]
pub enum Read {
    /// There is no such file.
    Missing,
    Bytes(Vec<u8>),
    /// There is one, but it can't be read, and why (it is left as it is).
    Unreadable(String),
}

/// Read `path`, at most `max` bytes: a longer file, or one that isn't a
/// regular file, can't be read. It is opened without following a symlink
/// (one is refused, a dangling one too), without waiting (a FIFO never
/// holds a daemon up) and without becoming anyone's controlling terminal,
/// then checked to be a regular file before anything is read.
pub fn read_capped(path: &Path, max: u64) -> Read {
    read_opened(path, max, false)
}

/// As [`read_capped`], but a symlink is followed, to a regular file of at
/// most `max` bytes: for a file that holds no secret and that dotfile
/// managers link (`config.toml`).
pub fn read_capped_following(path: &Path, max: u64) -> Read {
    read_opened(path, max, true)
}

#[cfg(unix)]
fn read_opened(path: &Path, max: u64, follow_links: bool) -> Read {
    use std::os::unix::fs::OpenOptionsExt as _;
    let follow = if follow_links { 0 } else { libc::O_NOFOLLOW };
    let opened =
        std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY | follow).open(path);
    let file = match opened {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Read::Missing,
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
            return Read::Unreadable("it is a symbolic link, which isn't followed".into());
        }
        Err(e) => return Read::Unreadable(format!("it can't be opened: {e}")),
    };
    read_regular_file(file, max)
}

#[cfg(windows)]
fn read_opened(path: &Path, max: u64, follow_links: bool) -> Read {
    use std::os::windows::fs::MetadataExt as _;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    if !follow_links {
        match std::fs::symlink_metadata(path) {
            Ok(meta)
                if meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 =>
            {
                return Read::Unreadable("it is a symbolic link, which isn't followed".into());
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Read::Missing,
            Err(e) => return Read::Unreadable(format!("it can't be opened: {e}")),
        }
    }
    let file = match std::fs::OpenOptions::new().read(true).open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Read::Missing,
        Err(e) => return Read::Unreadable(format!("it can't be opened: {e}")),
    };
    read_regular_file(file, max)
}

fn read_regular_file(file: std::fs::File, max: u64) -> Read {
    match file.metadata() {
        Ok(m) if !m.is_file() => return Read::Unreadable("it isn't a regular file".into()),
        Ok(m) if m.len() > max => {
            return Read::Unreadable(format!("it is {} bytes, more than the {max} read", m.len()));
        }
        Ok(_) => {}
        Err(e) => return Read::Unreadable(format!("it can't be read: {e}")),
    }
    let mut bytes = Vec::new();
    // At most one byte past the limit, in case it grew since.
    match file.take(max + 1).read_to_end(&mut bytes) {
        Ok(_) if bytes.len() as u64 > max => Read::Unreadable(format!("it is more than the {max} bytes read")),
        Ok(_) => Read::Bytes(bytes),
        Err(e) => Read::Unreadable(format!("it can't be read: {e}")),
    }
}

/// What follows a file's name in the name of one moved aside.
pub const SET_ASIDE: &str = ".corrupt-";

/// Move a file that can't be read out of the way, beside it as
/// `<name>.corrupt-<seconds since 1970>`, so nothing written later replaces
/// what it held. Returns where it went.
pub fn set_aside(path: &Path) -> Result<PathBuf> {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let name = path.file_name().context("a file needs a name")?.to_string_lossy();
    let mut aside = path.with_file_name(format!("{name}{SET_ASIDE}{secs}"));
    let mut n = 1;
    while aside.exists() {
        aside = path.with_file_name(format!("{name}{SET_ASIDE}{secs}-{n}"));
        n += 1;
    }
    std::fs::rename(path, &aside).with_context(|| format!("moving {} aside", path.display()))?;
    Ok(aside)
}

/// Whether the file named `name` is the file `of` moved aside by
/// [`set_aside`], or something kept beside it (`<moved aside>.why`).
pub fn is_set_aside(name: &str, of: &str) -> bool {
    name.strip_prefix(of).is_some_and(|rest| rest.starts_with(SET_ASIDE))
}

/// Remove the temp files that writes of `names` (in `dir`) left behind
/// when their process died. A temp is named for the process writing it
/// ([`temp_for`]), so one whose process still runs (this one, or another
/// making the same file at the same moment) is left alone.
pub fn clean_temps(dir: &Path, names: &[&str]) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.filter_map(|e| e.ok()) {
        let file = e.file_name().to_string_lossy().into_owned();
        let Some(writer) = names.iter().find_map(|name| writer_of(&file, name)) else { continue };
        if !runs(writer) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// The pid of the process that writes `name` through the temp file `file`,
/// if `file` is one of its temps.
fn writer_of(file: &str, name: &str) -> Option<u32> {
    file.strip_prefix(&format!(".{name}."))?.strip_suffix(".tmp")?.parse().ok()
}

/// Whether process `pid` exists (another user's included).
#[cfg(unix)]
fn runs(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    // SAFETY: signal 0 is never sent; kill only says whether `pid` exists.
    let asked = unsafe { libc::kill(pid, 0) };
    asked == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Whether process `pid` exists on Windows.
#[cfg(windows)]
fn runs(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, GetLastError, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: Win32 OpenProcess with query-only access; handle is closed if non-null.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        // Access denied means another user's or elevated process exists with this PID.
        return unsafe { GetLastError() } == ERROR_ACCESS_DENIED;
    }
    let mut exit_code: u32 = 0;
    // SAFETY: `handle` is valid and `exit_code` points to a valid u32.
    let ok = unsafe { GetExitCodeProcess(handle, &mut exit_code) };
    // SAFETY: closing the handle we just opened.
    unsafe { CloseHandle(handle) };
    ok != 0 && exit_code == STILL_ACTIVE as u32
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    /// A fresh scratch folder (0700), removed when dropped.
    pub struct Scratch(pub PathBuf);

    impl Scratch {
        pub fn new(what: &str) -> Scratch {
            use std::os::unix::fs::DirBuilderExt as _;
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("yori-net-{what}-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
            Scratch(dir)
        }

        /// Every name in it, sorted.
        pub fn names(&self) -> Vec<String> {
            let mut names: Vec<String> =
                std::fs::read_dir(&self.0).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into()).collect();
            names.sort();
            names
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn a_private_write_is_0600_atomic_and_leaves_nothing_behind() {
        let dir = Scratch::new("write");
        let path = dir.0.join("trust.json");
        write_private(&path, b"one").unwrap();
        write_private(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        assert_eq!(mode(&path), 0o600);
        assert_eq!(dir.names(), ["trust.json"], "no temp file left");
        // A folder that's gone: nothing written, nothing made.
        assert!(write_private(&dir.0.join("gone/trust.json"), b"x").is_err());
        assert_eq!(dir.names(), ["trust.json"]);
    }

    #[test]
    fn a_new_file_never_writes_over_one_that_is_there() {
        let dir = Scratch::new("new");
        let path = dir.0.join("device.key");
        assert!(write_new(&path, b"first").unwrap());
        assert!(!write_new(&path, b"second").unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        assert_eq!(mode(&path), 0o600);
        assert_eq!(dir.names(), ["device.key"]);
    }

    #[test]
    fn reading_is_capped_and_only_of_a_regular_file() {
        let dir = Scratch::new("read");
        let path = dir.0.join("f");
        assert!(matches!(read_capped(&path, 4), Read::Missing));
        std::fs::write(&path, b"1234").unwrap();
        assert!(matches!(read_capped(&path, 4), Read::Bytes(b) if b == b"1234"));
        assert!(matches!(read_capped(&path, 3), Read::Unreadable(why) if why.contains("more than the 3")));
        assert!(matches!(read_capped(&dir.0, 4), Read::Unreadable(why) if why.contains("regular file")));
    }

    /// A FIFO there (opening one to read waits for a writer), a symlink to
    /// a file, and a dangling one: each refused at once, never waited on.
    pub fn odd_files(dir: &Path, name: &str) -> Vec<(&'static str, PathBuf)> {
        let mut made = Vec::new();
        let fifo = dir.join(format!("fifo-{name}"));
        let c = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a NUL-terminated path that outlives the call.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "mkfifo");
        made.push(("fifo", fifo));
        let target = dir.join(format!("target-{name}"));
        std::fs::write(&target, b"x").unwrap();
        let link = dir.join(format!("link-{name}"));
        std::os::unix::fs::symlink(&target, &link).unwrap();
        made.push(("symlink", link));
        let dangling = dir.join(format!("dangling-{name}"));
        std::os::unix::fs::symlink(dir.join("nowhere"), &dangling).unwrap();
        made.push(("dangling symlink", dangling));
        made
    }

    #[test]
    fn a_fifo_or_a_symlink_is_refused_at_once() {
        let dir = Scratch::new("odd");
        for (what, path) in odd_files(&dir.0, "f") {
            let started = std::time::Instant::now();
            assert!(matches!(read_capped(&path, 64), Read::Unreadable(_)), "{what}");
            // Followed, a symlink to a regular file reads; nothing else does.
            match (what, read_capped_following(&path, 64)) {
                ("symlink", Read::Bytes(b)) => assert_eq!(b, b"x"),
                ("dangling symlink", Read::Missing) | ("fifo", Read::Unreadable(_)) => {}
                (what, other) => panic!("{what} followed: {other:?}"),
            }
            assert!(started.elapsed() < std::time::Duration::from_secs(1), "{what} was waited on");
        }
        // A symlink to a FIFO, followed, is refused at once too.
        let fifo = odd_files(&dir.0, "g").remove(0).1;
        let link = dir.0.join("to-fifo");
        std::os::unix::fs::symlink(&fifo, &link).unwrap();
        assert!(matches!(read_capped_following(&link, 64), Read::Unreadable(why) if why.contains("regular file")));
    }

    #[test]
    fn a_damaged_file_is_moved_aside_and_stale_temps_are_cleaned() {
        let dir = Scratch::new("aside");
        let path = dir.0.join("trust.json");
        std::fs::write(&path, b"{").unwrap();
        let aside = set_aside(&path).unwrap();
        assert!(!path.exists() && aside.file_name().unwrap().to_string_lossy().starts_with("trust.json.corrupt-"));
        let ended = ended_pid();
        let stale = format!(".trust.json.{ended}.tmp");
        std::fs::write(dir.0.join(&stale), b"").unwrap();
        std::fs::write(dir.0.join(format!(".other.{ended}.tmp")), b"").unwrap();
        let mine = format!(".device.key.{}.tmp", std::process::id());
        std::fs::write(dir.0.join(&mine), b"").unwrap();
        let mut other = std::process::Command::new("/bin/cat").stdin(std::process::Stdio::piped()).spawn().unwrap();
        let others = format!(".trust.json.{}.tmp", other.id());
        std::fs::write(dir.0.join(&others), b"").unwrap();
        clean_temps(&dir.0, &["trust.json", "device.key"]);
        let names = dir.names();
        other.kill().unwrap();
        other.wait().unwrap();
        assert!(!names.contains(&stale), "{names:?}");
        assert!(names.contains(&format!(".other.{ended}.tmp")), "not ours: left alone");
        assert!(names.contains(&mine), "this process's own: left alone");
        assert!(names.contains(&others), "another process's, writing still: left alone");
    }

    /// The pid of a process that has ended and been waited for.
    fn ended_pid() -> u32 {
        let mut ended = std::process::Command::new("/bin/true").spawn().unwrap();
        ended.wait().unwrap();
        ended.id()
    }
}
