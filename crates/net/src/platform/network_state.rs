//! Reading this machine's networks in one go, for one look: every interface the
//! system lists, every address with its state, every default route that carries
//! traffic, and the neighbour entries (where the routers' hardware addresses
//! are). What it comes to is decided elsewhere
//! (`crate::relay::direct::system_networks`), the same on every system.
//!
//! - **Linux**: four dumps of routing netlink (links, addresses, routes
//!   in every table, neighbours) ([`linux`]).
//! - **macOS**: the interfaces' list (`getifaddrs`, each link's time of
//!   its last change), each IPv6 address's flags, and dumps of the
//!   routing table (`sysctl`): its default routes, scoped and not, and
//!   its link-layer entries ([`macos`]).
//! - **Elsewhere**: nothing can be read.
//!
//! Reading blocks: it is done off the async threads.

use crate::relay::direct::system_networks::reading::Reading;
use std::io;

#[cfg(target_os = "linux")]
mod linux;
// Parsed on every system in tests: the bytes are the same everywhere.
#[cfg(any(target_os = "macos", test))]
mod macos;

/// The machine's networks as they are now. Blocks.
pub(crate) fn read() -> io::Result<Reading> {
    #[cfg(target_os = "linux")]
    return linux::read();
    #[cfg(target_os = "macos")]
    return macos::read();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    Err(io::Error::new(io::ErrorKind::Unsupported, "this system's networks can't be read"))
}
