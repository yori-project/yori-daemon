//! Linux: the listening TCP sockets from the kernel's socket diagnostics
//! (netlink `sock_diag`, IPv4 and IPv6), matched to the socket inodes in
//! each process's `/proc/<pid>/fd`; a process's children from
//! `/proc/<pid>/task/<tid>/children`; and a process's end through a
//! pidfd, many watched at once through one epoll descriptor.

use super::exits::ExitQueue;
use super::inodes::{self, Listening};
use super::listening::Held;
use super::sock_diag;
use std::collections::BTreeSet;
use std::io;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};

/// The most listening sockets read from the kernel: past this, the
/// lookup fails rather than tell part of them.
const MAX_LISTENING: usize = 1 << 16;
/// The room for one datagram of the kernel's answer.
const DATAGRAM: usize = 64 << 10;

/// The ports `pids` listen on, each with a process holding it: every
/// descriptor of each is looked at, as a port held past any budget would
/// go untold. Nothing is read of a process while this user listens on
/// nothing.
pub(super) fn held(pids: &[u32]) -> io::Result<Vec<Held>> {
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let sockets = inodes::of_user(&listening_sockets()?, uid);
    if sockets.is_empty() {
        return Ok(Vec::new());
    }
    let holding = pids.iter().flat_map(|&pid| socket_inodes(pid).into_iter().map(move |i| (pid, i)));
    Ok(inodes::held(&sockets, holding.collect::<Vec<_>>()))
}

/// What says each process's children: its threads' `children` lists. A
/// process gone meanwhile has none. An error on a kernel that keeps no
/// such lists, rather than tell a program alone.
pub(super) fn children() -> io::Result<impl FnMut(u32) -> Vec<u32>> {
    if !std::path::Path::new("/proc/thread-self/children").exists() {
        return Err(io::Error::other("this kernel doesn't list a process's children (CONFIG_PROC_CHILDREN)"));
    }
    Ok(|pid| {
        let Ok(threads) = std::fs::read_dir(format!("/proc/{pid}/task")) else { return Vec::new() };
        let lists = threads.flatten().filter_map(|t| std::fs::read_to_string(t.path().join("children")).ok());
        lists.flat_map(|list| list.split_whitespace().filter_map(|c| c.parse().ok()).collect::<Vec<u32>>()).collect()
    })
}

/// A queue that is readable once one of `pids` has ended: an epoll
/// descriptor watching a pidfd of each.
pub(super) fn exit_queue(pids: &BTreeSet<u32>) -> io::Result<ExitQueue> {
    // SAFETY: epoll_create1 takes flags and returns a new descriptor or -1.
    let epoll = unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) };
    if epoll < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a descriptor just made, owned by nothing else.
    let queue = unsafe { OwnedFd::from_raw_fd(epoll) };
    let mut held = Vec::with_capacity(pids.len());
    for &pid in pids {
        let Some(pidfd) = pidfd(pid)? else { return Ok(ExitQueue::OneEnded) };
        let mut event = libc::epoll_event { events: libc::EPOLLIN as u32, u64: u64::from(pid) };
        // SAFETY: two descriptors we own, and an event to copy.
        if unsafe { libc::epoll_ctl(queue.as_raw_fd(), libc::EPOLL_CTL_ADD, pidfd.as_raw_fd(), &raw mut event) } < 0 {
            return Err(io::Error::last_os_error());
        }
        held.push(pidfd);
    }
    Ok(ExitQueue::Watching { queue, held })
}

/// A pidfd of `pid`, or `None` if it has ended already.
fn pidfd(pid: u32) -> io::Result<Option<OwnedFd>> {
    let raw = libc::pid_t::try_from(pid).map_err(io::Error::other)?;
    // SAFETY: pidfd_open takes a pid and flags and returns a new fd or -1.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, raw, 0) };
    if fd < 0 {
        let e = io::Error::last_os_error();
        return if e.raw_os_error() == Some(libc::ESRCH) { Ok(None) } else { Err(e) };
    }
    let fd = i32::try_from(fd).map_err(io::Error::other)?;
    // SAFETY: a descriptor just made, owned by nothing else.
    Ok(Some(unsafe { OwnedFd::from_raw_fd(fd) }))
}

/// Every listening TCP socket on the machine, IPv4 then IPv6.
fn listening_sockets() -> io::Result<Vec<Listening>> {
    // SAFETY: socket takes three integers and returns a new descriptor or -1.
    let raw = unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, libc::NETLINK_SOCK_DIAG) };
    if raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a descriptor just made, owned by nothing else.
    let netlink = unsafe { OwnedFd::from_raw_fd(raw) };
    let mut sockets = Vec::new();
    for (seq, family) in (1..).zip(sock_diag::FAMILIES) {
        let request = sock_diag::request(family, seq);
        // SAFETY: the request is valid for its length; to the kernel, as
        // an unconnected netlink socket sends.
        if unsafe { libc::send(netlink.as_raw_fd(), request.as_ptr().cast(), request.len(), 0) } < 0 {
            return Err(io::Error::last_os_error());
        }
        read_answer(&netlink, &mut sockets)?;
    }
    Ok(sockets)
}

/// The kernel's answer to one request, to its end.
fn read_answer(netlink: &OwnedFd, sockets: &mut Vec<Listening>) -> io::Result<()> {
    let mut datagram = vec![0u8; DATAGRAM];
    loop {
        // SAFETY: the buffer is valid for its length.
        let got = unsafe { libc::recv(netlink.as_raw_fd(), datagram.as_mut_ptr().cast(), datagram.len(), 0) };
        let got = usize::try_from(got).map_err(|_| io::Error::last_os_error())?;
        if got == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the kernel's socket diagnostics stopped"));
        }
        let answer = sock_diag::answer(&datagram[..got])?;
        sockets.extend(answer.sockets);
        if sockets.len() > MAX_LISTENING {
            return Err(io::Error::other(format!("more than {MAX_LISTENING} listening sockets")));
        }
        if answer.done {
            return Ok(());
        }
    }
}

/// The socket inodes `pid` holds open, every one. A process gone
/// meanwhile, or another user's, holds none that can be read.
fn socket_inodes(pid: u32) -> Vec<u64> {
    let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { return Vec::new() };
    let links = fds.flatten().filter_map(|fd| std::fs::read_link(fd.path()).ok());
    links.filter_map(|link| inodes::socket_inode(link.as_os_str().as_encoded_bytes())).collect()
}

#[cfg(test)]
#[path = "os_linux/tests.rs"]
mod tests;
