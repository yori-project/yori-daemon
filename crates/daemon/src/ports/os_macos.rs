//! macOS: each process's descriptors from libproc (`PROC_PIDLISTFDS`), and
//! what each socket among them is (`PROC_PIDFDSOCKETINFO`); each process's
//! parent (`PROC_PIDTBSDINFO`), so its children; and a process's end
//! through a kqueue (`EVFILT_PROC`, `NOTE_EXIT`).

use super::exits::ExitQueue;
use super::listening::Held;
use super::socket_info;
use crate::holder::sweep;
use std::collections::BTreeSet;
use std::io;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};

/// How many more descriptors than a process has are made room for, in
/// case it opens more as they are read; and how many times that is tried.
const SLACK_FDS: usize = 64;
const FDS_TRIES: usize = 3;
/// `PROC_PIDFDSOCKETINFO`, which libc doesn't name.
const PROC_PIDFDSOCKETINFO: libc::c_int = 3;

/// The ports `pids` listen on, each with a process holding it: every
/// descriptor of each is looked at, as a port held past any budget would
/// go untold.
pub(super) fn held(pids: &[u32]) -> io::Result<Vec<Held>> {
    let mut held = Vec::new();
    for &pid in pids {
        let Ok(raw) = libc::c_int::try_from(pid) else { continue };
        for fd in socket_fds(raw)? {
            held.extend(listening_on(raw, fd).map(|port| Held { port, pid }));
        }
    }
    Ok(held)
}

/// What says each process's children: every process of this user, by its
/// parent, read once.
pub(super) fn children() -> io::Result<impl FnMut(u32) -> Vec<u32>> {
    let mut by_parent: std::collections::BTreeMap<u32, Vec<u32>> = std::collections::BTreeMap::new();
    for pid in sweep::of_this_user() {
        if let Some(parent) = sweep::parent_of(pid) {
            by_parent.entry(parent).or_default().push(pid);
        }
    }
    Ok(move |pid: u32| by_parent.get(&pid).cloned().unwrap_or_default())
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

/// The socket descriptors `pid` holds, every one. A process gone
/// meanwhile, or another user's, holds none that can be read; one that
/// keeps opening more than were made room for, each try, fails the
/// lookup rather than tell part.
fn socket_fds(pid: libc::c_int) -> io::Result<Vec<i32>> {
    let size = std::mem::size_of::<libc::proc_fdinfo>();
    // SAFETY: a null buffer asks how many bytes its descriptors take.
    let needed = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    let Ok(needed) = usize::try_from(needed) else { return Ok(Vec::new()) };
    let mut room = needed / size + SLACK_FDS;
    for _ in 0..FDS_TRIES {
        let mut fds = vec![libc::proc_fdinfo { proc_fd: 0, proc_fdtype: 0 }; room];
        let bytes = libc::c_int::try_from(fds.len() * size).map_err(io::Error::other)?;
        // SAFETY: the buffer is valid for `bytes` bytes.
        let got = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, fds.as_mut_ptr().cast(), bytes) };
        let Ok(got) = usize::try_from(got) else { return Ok(Vec::new()) };
        if got / size < room {
            fds.truncate(got / size);
            let sockets = fds.into_iter().filter(|f| f.proc_fdtype == libc::PROX_FDTYPE_SOCKET as u32);
            return Ok(sockets.map(|f| f.proc_fd).collect());
        }
        room *= 2;
    }
    Err(io::Error::other(format!("process {pid} kept opening descriptors as they were read")))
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
