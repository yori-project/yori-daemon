//! Linux: a process held by a pidfd, which is signalled through it (a pid
//! reused meanwhile is never hit) and becomes readable once it has exited.

use super::Signalled;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
use tokio::io::Interest;
use tokio::io::unix::AsyncFd;
use tokio::net::UnixStream;

/// `SO_PEERPIDFD` (Linux 6.5, `asm-generic/socket.h`), which the libc
/// crate doesn't name yet.
const SO_PEERPIDFD: libc::c_int = 77;

/// A process, by its pidfd.
pub struct Handle {
    pidfd: AsyncFd<OwnedFd>,
}

/// The pidfd of the process listening at the other end of `stream`; `None`
/// before Linux 6.5, which doesn't know the option, or once that process
/// has gone, which then is looked for again by pid.
pub fn of_listener(stream: &UnixStream) -> std::io::Result<Option<Handle>> {
    let mut fd: libc::c_int = -1;
    let mut len = libc::socklen_t::try_from(std::mem::size_of::<libc::c_int>()).unwrap_or(4);
    // SAFETY: a socket we own, an option whose value is an int, and an int
    // with its length for the kernel to fill.
    let got =
        unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, SO_PEERPIDFD, (&raw mut fd).cast(), &mut len) };
    if got != 0 {
        let e = std::io::Error::last_os_error();
        return match e.raw_os_error() {
            Some(libc::ENOPROTOOPT | libc::EINVAL | libc::ESRCH) => Ok(None),
            _ => Err(e),
        };
    }
    // SAFETY: a new descriptor the kernel just gave us, owned by nothing else.
    Handle::of(unsafe { OwnedFd::from_raw_fd(fd) }).map(Some)
}

/// The pidfd of process `pid`; `None` if it has exited.
pub fn of_pid(pid: u32) -> std::io::Result<Option<Handle>> {
    let pid = libc::pid_t::try_from(pid).map_err(std::io::Error::other)?;
    // SAFETY: pidfd_open takes a pid and flags and returns a new fd or -1.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd < 0 {
        let e = std::io::Error::last_os_error();
        return if e.raw_os_error() == Some(libc::ESRCH) { Ok(None) } else { Err(e) };
    }
    let fd = libc::c_int::try_from(fd).map_err(std::io::Error::other)?;
    // SAFETY: a new descriptor pidfd_open just gave us, owned by nothing else.
    Handle::of(unsafe { OwnedFd::from_raw_fd(fd) }).map(Some)
}

impl Handle {
    fn of(pidfd: OwnedFd) -> std::io::Result<Handle> {
        // SAFETY: the `AsyncFd` owns the descriptor it watches (an
        // `OwnedFd`), so it stays open, and the same pidfd, while it lives.
        let pidfd = unsafe { AsyncFd::register_with_interest(pidfd, Interest::READABLE) };
        Ok(Handle { pidfd: pidfd.map_err(std::io::Error::from)? })
    }

    /// Send it SIGINT, through its pidfd.
    pub fn signal(&self) -> Signalled {
        let none = std::ptr::null::<libc::siginfo_t>();
        // SAFETY: a pidfd we own, a signal number, no siginfo, no flags.
        let sent = unsafe { libc::syscall(libc::SYS_pidfd_send_signal, self.pidfd.as_raw_fd(), libc::SIGINT, none, 0) };
        Signalled::of(sent)
    }

    /// Once it has exited: its pidfd is readable from then on.
    pub async fn exited(&self) -> std::io::Result<()> {
        self.pidfd.readable().await.map(drop)
    }
}
