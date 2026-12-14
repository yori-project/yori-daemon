//! Hearing the operating system say its networks changed: what it says
//! only wakes a look, which reads the networks
//! themselves (`crate::platform::network_state`) and compares them with what
//! the looks before found. A word the system sends, whoever made it, so
//! never decides anything, and a word lost costs only the wait
//! for the next look.
//!
//! - **Linux**: a routing netlink socket in the link, IPv4 and IPv6
//!   address and route, neighbour and ND user option groups, its receive
//!   buffer enlarged ([`linux`]). Only what the kernel sends counts. Words
//!   the system dropped because this end didn't read them in time
//!   (`ENOBUFS`) wake a look as any other. One thing is taken from what it
//!   says rather than only waking a look: a router advertisement's NAT64
//!   prefix (PREF64), which only the kernel sends and no dump gives.
//! - **macOS**: a routing socket (`PF_ROUTE`) ([`macos`]). It drops what
//!   isn't read in time without a word: the look every
//!   `direct_addresses_every` covers that. A route lookup's answer, which
//!   it copies to every routing socket, and a route message this process
//!   caused tell of no change, and wake no look.
//! - **Elsewhere**: none; the looks' own timer is all there is.
//!
//! Reading blocks ([`NetworkEvents::wait`]): it is done on a thread of its
//! own, which a [`Stopper`] wakes to end.

use crate::relay::direct::system_networks::nat64::Advertised;
use std::io;
use std::time::Duration;

#[cfg(target_os = "linux")]
mod linux;
// What it hears is read on every system in tests.
#[cfg(any(target_os = "macos", test))]
mod macos;

#[cfg(target_os = "linux")]
use linux as system;
#[cfg(target_os = "macos")]
use macos as system;

/// The most bytes read at once: more than the system sends in one go.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const READ: usize = 64 * 1024;

/// What the system says changed, from the moment it was opened.
pub(crate) struct NetworkEvents(Inner);

#[cfg(any(target_os = "linux", target_os = "macos"))]
struct Inner {
    socket: std::os::fd::OwnedFd,
    /// The end of a pipe a [`Stopper`] writes to.
    stopped: std::os::fd::OwnedFd,
    stopper: std::sync::Arc<std::os::fd::OwnedFd>,
    read: Box<[u8]>,
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
type Inner = std::convert::Infallible;

/// What a wait for the system came to.
#[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Waited {
    /// It said something: a look is to be woken, the NAT64 prefixes routers
    /// advertised among it taken.
    Said(Vec<Advertised>),
    /// Nothing of its own, in the time waited.
    Quiet,
    /// The [`Stopper`] said to stop.
    Stopped,
}

/// What ends a [`NetworkEvents::wait`], now or the next time it waits.
#[derive(Clone)]
pub(crate) struct Stopper(#[cfg(any(target_os = "linux", target_os = "macos"))] std::sync::Arc<std::os::fd::OwnedFd>);

impl NetworkEvents {
    /// Hear what the system says from now on, on a system that says.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn open() -> io::Result<NetworkEvents> {
        let socket = system::socket()?;
        let (stopped, stopper) = pipe()?;
        let (stopper, read) = (std::sync::Arc::new(stopper), vec![0; READ].into_boxed_slice());
        Ok(NetworkEvents(Inner { socket, stopped, stopper, read }))
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(crate) fn open() -> io::Result<NetworkEvents> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "this system says nothing of its networks' changes"))
    }

    /// What ends a wait.
    pub(crate) fn stopper(&self) -> Stopper {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        return Stopper(self.0.stopper.clone());
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        match self.0 {}
    }

    /// Wait up to `most` (`None`: for as long as it takes) for the system
    /// to say something, then read all it has said, until it would make
    /// this wait again. Blocks.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn wait(&mut self, most: Option<Duration>) -> io::Result<Waited> {
        use std::os::fd::AsRawFd as _;
        let Inner { socket, stopped, read, .. } = &mut self.0;
        let mut waiting =
            [socket.as_raw_fd(), stopped.as_raw_fd()].map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
        let most = most.map_or(-1, |most| i32::try_from(most.as_millis()).unwrap_or(i32::MAX));
        // SAFETY: `waiting` is valid for its two entries, alive for the call.
        let ready = unsafe { libc::poll(waiting.as_mut_ptr(), waiting.len() as libc::nfds_t, most) };
        match ready {
            ..0 if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => Ok(Waited::Quiet),
            ..0 => Err(io::Error::last_os_error()),
            0 => Ok(Waited::Quiet),
            _ if waiting[1].revents != 0 => Ok(Waited::Stopped),
            _ => drain(|buf| system::receive(socket, buf), read),
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(crate) fn wait(&mut self, _: Option<Duration>) -> io::Result<Waited> {
        match self.0 {}
    }
}

impl Stopper {
    /// End the wait under way, or the next.
    pub(crate) fn stop(&self) {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            use std::os::fd::AsRawFd as _;
            // SAFETY: one byte from a valid buffer, alive for the call. A
            // full pipe already holds what ends the wait.
            unsafe { libc::write(self.0.as_raw_fd(), [0u8].as_ptr().cast(), 1) };
        }
    }
}

/// Read every message `receive` has, into `read`, until it would block:
/// whether the system said anything, words it dropped (`ENOBUFS`)
/// counting as said, and the NAT64 prefixes advertised among it.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn drain(mut receive: impl FnMut(&mut [u8]) -> io::Result<Option<usize>>, read: &mut [u8]) -> io::Result<Waited> {
    let (mut said, mut advertised) = (false, Vec::new());
    loop {
        match receive(read) {
            Ok(Some(n)) => {
                said = true;
                advertised.extend(system::advertised(&read[..n]));
            }
            Ok(None) => {}
            Err(lost) if lost.raw_os_error() == Some(libc::ENOBUFS) => said = true,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                return Ok(if said { Waited::Said(advertised) } else { Waited::Quiet });
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(failed) => return Err(failed),
        }
    }
}

/// A pipe, both ends not blocking: the end read, and the end written.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn pipe() -> io::Result<(std::os::fd::OwnedFd, std::os::fd::OwnedFd)> {
    use std::os::fd::FromRawFd as _;
    let mut ends = [0; 2];
    // SAFETY: `ends` is valid for the two descriptors `pipe` writes.
    if unsafe { libc::pipe(ends.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both are descriptors just opened, owned by nothing else.
    let (read, write) =
        unsafe { (std::os::fd::OwnedFd::from_raw_fd(ends[0]), std::os::fd::OwnedFd::from_raw_fd(ends[1])) };
    not_blocking(&read)?;
    not_blocking(&write)?;
    Ok((read, write))
}

/// Make `fd` close on exec and not block.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn not_blocking(fd: &std::os::fd::OwnedFd) -> io::Result<()> {
    use std::os::fd::AsRawFd as _;
    let fd = fd.as_raw_fd();
    // SAFETY: `fcntl` on a descriptor this end owns takes no pointers.
    let set = unsafe {
        libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) >= 0
            && libc::fcntl(fd, libc::F_SETFL, libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK) >= 0
    };
    if set { Ok(()) } else { Err(io::Error::last_os_error()) }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
