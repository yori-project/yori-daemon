//! macOS: a routing socket (`PF_ROUTE`, route(4)). Any local process can
//! have a message copied to every listener, and the system drops what
//! isn't read in time without a word: whatever comes only wakes a look.
//! Two kinds tell of no change and wake none ([`wakes`]): a route lookup's
//! answer (`RTM_GET` and its kin), which the system copies to every
//! routing socket, so the send rule's own lookups at one look would wake
//! the next, and another process's `route get` would wake one too; and a
//! route message this process's own request caused.

use crate::platform::route_lookup::macos::{GET, PID};

/// Where a message's type is: the same in every routing message's header.
const TYPE: usize = 3;

/// The other lookups' answers' types (`RTM_GET_SILENT`, `RTM_GET2`).
const GET_SILENT: u8 = 0x11;
const GET2: u8 = 0x14;

/// The types laid out as a route's message (`rt_msghdr`, `RTM_ADD` to
/// `RTM_RESOLVE`), whose header names the process whose request caused it;
/// an address's or an interface's message names none.
const ROUTE_TYPES: std::ops::RangeInclusive<u8> = 0x1..=0xb;

#[cfg(target_os = "macos")]
const _: () = {
    assert!(libc::RTM_GET2 as u8 == GET2);
    assert!(libc::RTM_ADD as u8 == *ROUTE_TYPES.start() && libc::RTM_RESOLVE as u8 == *ROUTE_TYPES.end());
};

/// Whether the routing message `message` wakes a look, heard by the
/// process `own`: anything but a lookup's answer or a route message of
/// `own`'s request. One too short to read wakes one: a look costs only
/// itself.
fn wakes(message: &[u8], own: i32) -> bool {
    let Some(&kind) = message.get(TYPE) else { return true };
    if matches!(kind, GET | GET_SILENT | GET2) {
        return false;
    }
    let pid = message.get(PID..PID + 4).map(|pid| i32::from_ne_bytes(pid.try_into().unwrap()));
    !(ROUTE_TYPES.contains(&kind) && pid == Some(own))
}

/// A non-blocking routing socket.
#[cfg(target_os = "macos")]
pub(super) fn socket() -> std::io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::FromRawFd as _;
    // SAFETY: `socket` takes no pointers; a negative result is an error.
    let raw = unsafe { libc::socket(libc::PF_ROUTE, libc::SOCK_RAW, libc::AF_UNSPEC) };
    if raw < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `raw` is a descriptor just opened, owned by nothing else.
    let socket = unsafe { std::os::fd::OwnedFd::from_raw_fd(raw) };
    super::not_blocking(&socket)?;
    Ok(socket)
}

/// Read one message from `socket` into `buf`: how many bytes, or `None`
/// for one that wakes no look ([`wakes`]).
#[cfg(target_os = "macos")]
pub(super) fn receive(socket: &std::os::fd::OwnedFd, buf: &mut [u8]) -> std::io::Result<Option<usize>> {
    use std::os::fd::AsRawFd as _;
    // SAFETY: `buf` is valid for `buf.len()` bytes, alive for the call.
    let n = unsafe { libc::read(socket.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
    if n < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `getpid` takes nothing and can't fail.
    let own = unsafe { libc::getpid() };
    let n = n as usize;
    Ok(wakes(&buf[..n], own).then_some(n))
}

/// What macOS's routing socket says of NAT64: nothing, the system making
/// the addresses itself.
#[cfg(target_os = "macos")]
pub(super) fn advertised(_: &[u8]) -> Vec<crate::relay::direct::system_networks::nat64::Advertised> {
    Vec::new()
}

#[cfg(test)]
mod tests;
