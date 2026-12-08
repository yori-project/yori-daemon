//! Asking the system which way a packet from one of this machine's
//! addresses to a destination leaves (the send
//! rule's third check): by the interface that holds that address, or by
//! another.
//!
//! - **Linux**: a routing netlink request for the route (`RTM_GETROUTE`)
//!   with the source (`RTA_SRC`) and the destination (`RTA_DST`), as the
//!   kernel would route such a packet: policy rules by source included
//!   ([`linux`]).
//! - **macOS**: a routing socket's lookup (`RTM_GET`) scoped to the
//!   address's interface (`RTF_IFSCOPE`), which is how macOS sends from a
//!   bound address: a route there that rejects or drops is none
//!   ([`macos`]).
//!
//! A destination the system delivers on this machine itself (one of its
//! own addresses: Linux `RTN_LOCAL`, macOS `RTF_LOCAL`) never leaves it,
//! whatever interface the answer names, and so leaves by no other.
//! - **Elsewhere**: nothing can be asked, and no packet is taken to leave
//!   by its address's interface.
//!
//! A lookup the system doesn't answer (it can't be made, it times out, or
//! macOS's answer is lost among others' messages) answers nothing: what
//! takes the answers keeps the last one it had.
//!
//! Asking blocks: it is done off the async threads, at a look.

use std::net::IpAddr;

#[cfg(target_os = "linux")]
mod linux;
// Its messages are written and read on every system in tests; the
// hearing reads their header too.
#[cfg(any(target_os = "macos", test))]
pub(in crate::platform) mod macos;

/// Whether a packet from `from`, an address of the interface numbered
/// `index`, to `to` leaves by that interface, or never leaves this
/// machine, as the system routes it now: `None` when the system didn't
/// answer. Blocks.
pub(crate) fn leaves_by(from: IpAddr, index: u32, to: IpAddr) -> Option<bool> {
    let (from, to) = (from.to_canonical(), to.to_canonical());
    if from.is_ipv4() != to.is_ipv4() {
        return Some(false);
    }
    #[cfg(target_os = "linux")]
    return linux::route(from, to).ok().map(|route| route.is_some_and(|route| route.leaves_by(index)));
    #[cfg(target_os = "macos")]
    return macos::leaves_by(index, to);
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = index;
        Some(false)
    }
}
