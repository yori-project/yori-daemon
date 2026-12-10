//! Restarting in place: a daemon its
//! service manager started replaces itself with the next build by `execve`
//! in its own process, so the manager (a systemd user unit, a launch agent)
//! keeps tracking the same pid.
//!
//! Exactly two descriptors cross the exec: this home's lock
//! (`daemon.lock`, so no other daemon can take the home meanwhile) and the
//! listening socket (`daemon.sock`, so a client that connects meanwhile
//! waits in its backlog instead of starting a daemon of its own). Their
//! numbers go in the new image's arguments ([`Carried`]), never in its
//! environment, which its holders and their programs would inherit. Every
//! other descriptor is marked close-on-exec first: the device key's file,
//! holder connections, clients' connections, the network's sockets (the
//! next image binds those again). The key itself is only ever in memory,
//! which the exec replaces. The environment passes through unchanged.
//!
//! The exec is the system call itself, not the standard library's
//! `Command::exec`, which resets the signal mask and `SIGPIPE` in this
//! process before it tries: if the exec fails, this image carries on
//! exactly as it was, with the two descriptors close-on-exec again.
//!
//! What is run is checked just before ([`open_checked`]): the build's
//! private copy is opened and hashed, and on Linux that very open file is
//! executed (`execveat` with `AT_EMPTY_PATH`), so the bytes run are the
//! bytes hashed. Elsewhere the path is executed right after the hash; the
//! copy is in this user's 0700 `builds/`, so only they could change it in
//! between.

use anyhow::{Context as _, Result, bail};
use std::ffi::{CString, OsString};
use std::os::fd::RawFd;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

/// What the image before handed the next one, in its arguments
/// (`yori daemon --in-place lock=3,socket=7,core=0`, and `,sigint=taken`
/// when it hands over a SIGINT).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Carried {
    /// The descriptor holding this home's `daemon.lock`.
    pub lock: RawFd,
    /// The descriptor of the listening `daemon.sock`.
    pub socket: RawFd,
    /// The soft core-file limit the first image had before it made itself
    /// dump no core ([`super::dumps`]), for its holders to get back
    /// (`None`: unlimited).
    pub core: Option<u64>,
    /// The image before took a SIGINT it hadn't acted on: the next one
    /// stops at once. A release that doesn't know it passes it over.
    pub sigint_taken: bool,
}

impl Carried {
    /// The argument that says it.
    pub fn arg(&self) -> String {
        let core = self.core.map_or_else(|| "unlimited".to_string(), |c| c.to_string());
        let sigint = if self.sigint_taken { ",sigint=taken" } else { "" };
        format!("lock={},socket={},core={core}{sigint}", self.lock, self.socket)
    }

    /// Read [`Carried::arg`]'s text. A key this image doesn't know is
    /// passed over: a later release may carry more, and must still be able
    /// to restart in place onto this one.
    pub fn parse(text: &str) -> Result<Carried> {
        let (mut lock, mut socket, mut core, mut sigint_taken) = (None, None, None, false);
        for part in text.split(',') {
            let (key, value) = part.split_once('=').with_context(|| format!("{part:?} isn't key=value"))?;
            match key {
                "lock" => lock = Some(fd(value)?),
                "socket" => socket = Some(fd(value)?),
                "core" if value == "unlimited" => core = Some(None),
                "core" => core = Some(Some(value.parse().with_context(|| format!("core={value:?}"))?)),
                "sigint" if value == "taken" => sigint_taken = true,
                "sigint" => bail!("sigint={value:?} isn't taken"),
                _ => {}
            }
        }
        match (lock, socket, core) {
            (Some(lock), Some(socket), Some(core)) if lock != socket => {
                Ok(Carried { lock, socket, core, sigint_taken })
            }
            _ => bail!("{text:?} doesn't name the lock, the socket and the core limit, two descriptors apart"),
        }
    }
}

/// A descriptor number past the standard three.
fn fd(text: &str) -> Result<RawFd> {
    match text.parse::<RawFd>() {
        Ok(fd) if fd > 2 => Ok(fd),
        _ => bail!("{text:?} isn't a descriptor past the standard three"),
    }
}

/// Mark `fd` close-on-exec, or not.
fn set_cloexec(fd: RawFd, on: bool) -> std::io::Result<()> {
    // SAFETY: F_GETFD/F_SETFD on a number; a closed one fails with EBADF.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFD);
        if flags < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let flags = if on { flags | libc::FD_CLOEXEC } else { flags & !libc::FD_CLOEXEC };
        if libc::fcntl(fd, libc::F_SETFD, flags) < 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Open `binary` and check it is `build` (hashing it all: call it off the
/// async threads), for [`exec`] to run that open file.
pub fn open_checked(binary: &Path, build: &str) -> Result<std::fs::File> {
    let mut file = std::fs::File::open(binary).with_context(|| format!("opening {}", binary.display()))?;
    let found = crate::version::build_of_file(&mut file, binary)?;
    if found.build != build {
        bail!("{} is build {} now, not {build}", binary.display(), found.build);
    }
    Ok(file)
}

/// Replace this process's image with `binary` (open as `file`, from
/// [`open_checked`]: on Linux that open file is what runs; where
/// `execveat` is missing or refused, the path, hashed again to be `build`),
/// run with
/// `args` (after its path as `argv[0]`) and this process's environment,
/// keeping open only the standard three descriptors and `keep`. Returns
/// only if the exec failed: then nothing about this process has changed
/// but that every descriptor is close-on-exec (as the standard library
/// opens them all). Holders are started with every descriptor past the
/// standard three close-on-exec, so one started meanwhile inherits
/// nothing of `keep` either.
pub fn exec(file: &std::fs::File, binary: &Path, build: &str, args: &[OsString], keep: &[RawFd]) -> std::io::Error {
    let c = |bytes: &[u8]| CString::new(bytes).map_err(|_| std::io::Error::other("a NUL in an argument"));
    let prepared = (|| -> std::io::Result<(CString, Vec<CString>, Vec<CString>)> {
        let path = c(binary.as_os_str().as_bytes())?;
        let mut argv = vec![path.clone()];
        for a in args {
            argv.push(c(a.as_bytes())?);
        }
        let mut envp = Vec::new();
        for (k, v) in std::env::vars_os() {
            envp.push(c(&[k.as_bytes(), b"=", v.as_bytes()].concat())?);
        }
        Ok((path, argv, envp))
    })();
    let (path, argv, envp) = match prepared {
        Ok(p) => p,
        Err(e) => return e,
    };
    let argv_ptrs: Vec<*const libc::c_char> =
        argv.iter().map(|a| a.as_ptr()).chain(std::iter::once(std::ptr::null())).collect();
    let envp_ptrs: Vec<*const libc::c_char> =
        envp.iter().map(|e| e.as_ptr()).chain(std::iter::once(std::ptr::null())).collect();
    super::fds::close_on_exec_from(3);
    for &fd in keep {
        if let Err(e) = set_cloexec(fd, false) {
            for &fd in keep {
                let _ = set_cloexec(fd, true);
            }
            return e;
        }
    }
    exec_now(file, &path, &argv_ptrs, &envp_ptrs);
    let mut failed = std::io::Error::last_os_error();
    // A kernel without `execveat`, or a sandbox that refuses it: the path
    // instead, hashed again first (it must still be `build`).
    if cfg!(target_os = "linux") && matches!(failed.raw_os_error(), Some(libc::ENOSYS | libc::EPERM)) {
        match open_checked(binary, build) {
            Ok(_) => {
                // SAFETY: as `exec_now`'s.
                unsafe { libc::execve(path.as_ptr(), argv_ptrs.as_ptr(), envp_ptrs.as_ptr()) };
                failed = std::io::Error::last_os_error();
            }
            Err(e) => failed = std::io::Error::other(format!("{e:#}")),
        }
    }
    for &fd in keep {
        let _ = set_cloexec(fd, true);
    }
    failed
}

/// Linux: run the open file itself, the bytes that were hashed.
#[cfg(target_os = "linux")]
fn exec_now(file: &std::fs::File, _path: &CString, argv: &[*const libc::c_char], envp: &[*const libc::c_char]) {
    use std::os::fd::AsRawFd as _;
    // SAFETY: an open descriptor, an empty NUL-terminated path and
    // NULL-terminated arrays of NUL-terminated strings, all alive until
    // the call returns (it returns only on failure).
    unsafe {
        libc::syscall(
            libc::SYS_execveat,
            file.as_raw_fd(),
            c"".as_ptr(),
            argv.as_ptr(),
            envp.as_ptr(),
            libc::AT_EMPTY_PATH,
        )
    };
}

/// Elsewhere: run the path just checked.
#[cfg(not(target_os = "linux"))]
fn exec_now(_file: &std::fs::File, path: &CString, argv: &[*const libc::c_char], envp: &[*const libc::c_char]) {
    // SAFETY: NUL-terminated strings and NULL-terminated arrays of them,
    // all alive until the call returns (it returns only on failure).
    unsafe { libc::execve(path.as_ptr(), argv.as_ptr(), envp.as_ptr()) };
}

/// The descriptors past the standard three this process has open, each
/// with what it is (its path, or the kind of thing). Call it first thing
/// in a new image, before anything opens one of its own: what it finds is
/// what the image before passed on.
pub fn open_descriptors() -> Vec<(RawFd, String)> {
    // SAFETY: getdtablesize has no preconditions.
    let top = unsafe { libc::getdtablesize() }.clamp(0, 1 << 16);
    (3..top)
        // SAFETY: F_GETFD on any number: one that isn't open fails with EBADF.
        .filter(|&fd| unsafe { libc::fcntl(fd, libc::F_GETFD) } >= 0)
        .map(|fd| (fd, describe(fd)))
        .collect()
}

/// What descriptor `fd` is: a Unix socket's path, else its path (on Linux
/// and the Mac), else what kind of file.
fn describe(fd: RawFd) -> String {
    if let Some(path) = unix_socket_path(fd) {
        return format!("the socket {path}");
    }
    if let Some(path) = descriptor_path(fd) {
        return path;
    }
    // SAFETY: fstat writes one stat into `st`; a closed fd fails with EBADF.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut st) } != 0 {
        return "unknown".into();
    }
    match st.st_mode & libc::S_IFMT {
        libc::S_IFSOCK => "a socket",
        libc::S_IFREG => "a file",
        libc::S_IFIFO => "a pipe",
        libc::S_IFDIR => "a folder",
        libc::S_IFCHR => "a device",
        _ => "something else",
    }
    .into()
}

/// The path descriptor `fd` was opened at, where the system says.
#[cfg(target_os = "linux")]
fn descriptor_path(fd: RawFd) -> Option<String> {
    std::fs::read_link(format!("/proc/self/fd/{fd}")).ok().map(|target| target.display().to_string())
}

/// The path descriptor `fd` was opened at, where the system says.
#[cfg(target_os = "macos")]
fn descriptor_path(fd: RawFd) -> Option<String> {
    let mut buf = [0 as libc::c_char; libc::PATH_MAX as usize];
    // SAFETY: F_GETPATH writes a NUL-terminated path of at most PATH_MAX
    // bytes into `buf`; a descriptor without a path fails.
    if unsafe { libc::fcntl(fd, libc::F_GETPATH, buf.as_mut_ptr()) } != 0 {
        return None;
    }
    // SAFETY: on success `buf` holds a NUL-terminated string.
    let path = unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) };
    (!path.is_empty()).then(|| path.to_string_lossy().into_owned())
}

/// The path a Unix socket descriptor is bound to, if it is one.
fn unix_socket_path(fd: RawFd) -> Option<String> {
    // SAFETY: getsockname writes at most `len` bytes into `addr`; a
    // descriptor that isn't a socket fails with ENOTSOCK.
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t;
    if unsafe { libc::getsockname(fd, (&raw mut addr).cast(), &mut len) } != 0
        || libc::c_int::from(addr.sun_family) != libc::AF_UNIX
    {
        return None;
    }
    let path: Vec<u8> = addr.sun_path.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    (!path.is_empty()).then(|| String::from_utf8_lossy(&path).into_owned())
}

/// What a new image does with a descriptor the image before left open by
/// mistake: on Linux it is closed; on macOS, where the system's own
/// libraries keep descriptors of their own (and guard some), it is only
/// marked close-on-exec, so it goes no further. True if it was closed.
pub fn put_away(fd: RawFd) -> bool {
    if cfg!(target_os = "linux") {
        // SAFETY: closing a descriptor nothing in this process uses yet.
        unsafe { libc::close(fd) };
        true
    } else {
        let _ = set_cloexec(fd, true);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_carried_reads_back() {
        for carried in [
            Carried { lock: 3, socket: 4, core: Some(0), sigint_taken: false },
            Carried { lock: 12, socket: 9, core: None, sigint_taken: true },
            Carried { lock: 5, socket: 6, core: Some(u64::MAX - 1), sigint_taken: false },
        ] {
            assert_eq!(Carried::parse(&carried.arg()).unwrap(), carried);
        }
        let plain = Carried { lock: 3, socket: 4, core: None, sigint_taken: false };
        assert_eq!(plain.arg(), "lock=3,socket=4,core=unlimited");
        assert_eq!(Carried { sigint_taken: true, ..plain }.arg(), "lock=3,socket=4,core=unlimited,sigint=taken");
        let bad = ["", "lock=3", "lock=3,socket=3,core=0", "lock=1,socket=4,core=0", "lock=3,socket=4,key=0", "lock"];
        for bad in bad.into_iter().chain(["lock=3,socket=4,core=0,sigint=maybe"]) {
            assert!(Carried::parse(bad).is_err(), "{bad}");
        }
        // What a later release carries besides is passed over.
        let later = Carried::parse("lock=3,later=x,socket=4,core=unlimited,more=1").unwrap();
        assert_eq!(later, plain);
    }

    #[test]
    fn a_failed_exec_changes_nothing_but_the_close_on_exec_marks() {
        let kept = std::fs::File::open("/dev/null").unwrap();
        let fd = std::os::fd::AsRawFd::as_raw_fd(&kept);
        let other = std::fs::File::open("/dev/null").unwrap();
        let other_fd = std::os::fd::AsRawFd::as_raw_fd(&other);
        set_cloexec(other_fd, false).unwrap();
        // SAFETY: reading the SIGPIPE disposition, changing nothing.
        let pipe_before = unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
        // A file that isn't a program: the exec fails, and this carries on.
        let file = std::fs::File::open("/dev/null").unwrap();
        let e = exec(&file, Path::new("/dev/null"), "000000000000", &["daemon".into()], &[fd]);
        assert!(matches!(e.raw_os_error(), Some(libc::EACCES | libc::ENOEXEC)), "{e}");
        // SAFETY: as above.
        let pipe_after = unsafe { libc::signal(libc::SIGPIPE, pipe_before) };
        assert_eq!(pipe_after, libc::SIG_IGN, "SIGPIPE is as it was");
        // SAFETY: F_GETFD on our own open descriptors.
        let flags = |fd| unsafe { libc::fcntl(fd, libc::F_GETFD) };
        assert_ne!(flags(fd) & libc::FD_CLOEXEC, 0, "the kept descriptor is close-on-exec again");
        assert_ne!(flags(other_fd) & libc::FD_CLOEXEC, 0, "every other descriptor is close-on-exec");
        assert!(open_descriptors().iter().any(|(d, what)| *d == fd && (what.contains("null") || what == "a device")));
    }
}
