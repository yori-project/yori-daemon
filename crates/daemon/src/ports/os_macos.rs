//! macOS: each process's descriptors from libproc (`PROC_PIDLISTFDS`), and
//! what each socket among them is (`PROC_PIDFDSOCKETINFO`); and a
//! process's end through a kqueue (`EVFILT_PROC`, `NOTE_EXIT`).

use super::exits::ExitQueue;
use super::listening::Held;
use super::socket_info;
use std::collections::BTreeSet;
use std::io;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};

/// The most of a process's descriptors looked at.
const MAX_FDS: usize = 4096;
/// `PROC_PIDFDSOCKETINFO`, which libc doesn't name.
const PROC_PIDFDSOCKETINFO: libc::c_int = 3;

/// The ports `pids` listen on, each with a process holding it.
pub(super) fn held(pids: &[u32]) -> io::Result<Vec<Held>> {
    let mut held = Vec::new();
    for &pid in pids {
        let Ok(raw) = libc::c_int::try_from(pid) else { continue };
        for fd in socket_fds(raw) {
            held.extend(listening_on(raw, fd).map(|port| Held { port, pid }));
        }
    }
    Ok(held)
}

/// A queue that is readable once one of `pids` has ended: a kqueue told
/// of each one's exit.
pub(super) fn exit_queue(pids: &BTreeSet<u32>) -> io::Result<ExitQueue> {
    // SAFETY: kqueue takes nothing and returns a new descriptor or -1.
    let raw = unsafe { libc::kqueue() };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a descriptor just made, owned by nothing else.
    let queue = unsafe { OwnedFd::from_raw_fd(raw) };
    for &pid in pids {
        // SAFETY: a zeroed plain-data struct, filled in below.
        let mut change: libc::kevent = unsafe { std::mem::zeroed() };
        change.ident = pid as libc::uintptr_t;
        change.filter = libc::EVFILT_PROC;
        change.flags = libc::EV_ADD | libc::EV_ONESHOT;
        change.fflags = libc::NOTE_EXIT;
        // SAFETY: one change to copy, nothing to receive, no wait.
        let set =
            unsafe { libc::kevent(queue.as_raw_fd(), &raw const change, 1, std::ptr::null_mut(), 0, std::ptr::null()) };
        if set < 0 {
            let e = io::Error::last_os_error();
            return if e.raw_os_error() == Some(libc::ESRCH) { Ok(ExitQueue::OneEnded) } else { Err(e) };
        }
    }
    Ok(ExitQueue::Watching { queue, held: Vec::new() })
}

/// The socket descriptors `pid` holds, at most [`MAX_FDS`] looked at. A
/// process gone meanwhile holds none.
fn socket_fds(pid: libc::c_int) -> Vec<i32> {
    let size = std::mem::size_of::<libc::proc_fdinfo>();
    let mut fds = vec![libc::proc_fdinfo { proc_fd: 0, proc_fdtype: 0 }; MAX_FDS];
    let bytes = libc::c_int::try_from(fds.len() * size).unwrap_or(libc::c_int::MAX);
    // SAFETY: the buffer is valid for `bytes` bytes.
    let got = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, fds.as_mut_ptr().cast(), bytes) };
    let Ok(got) = usize::try_from(got) else { return Vec::new() };
    fds.truncate((got / size).min(MAX_FDS));
    fds.into_iter().filter(|f| f.proc_fdtype == libc::PROX_FDTYPE_SOCKET as u32).map(|f| f.proc_fd).collect()
}

/// The port the socket `fd` of `pid` listens on, if it is a listening TCP
/// socket.
fn listening_on(pid: libc::c_int, fd: i32) -> Option<yori_proto::Port> {
    let mut info = [0u8; socket_info::SIZE];
    let size = libc::c_int::try_from(socket_info::SIZE).ok()?;
    // SAFETY: the buffer is valid for `size` bytes.
    let got = unsafe { libc::proc_pidfdinfo(pid, fd, PROC_PIDFDSOCKETINFO, info.as_mut_ptr().cast(), size) };
    (got == size).then(|| socket_info::listening(&info)).flatten()
}
