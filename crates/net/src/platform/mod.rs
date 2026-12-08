//! What differs by operating system, one module for each concern.

pub(crate) mod icmp;
#[cfg(target_os = "linux")]
pub(crate) mod netlink;
pub(crate) mod network_events;
pub(crate) mod network_state;
pub(crate) mod route_lookup;
