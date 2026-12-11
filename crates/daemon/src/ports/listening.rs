//! The ports a terminal's processes hold, and what is told and watched of
//! them: pure, so it is tested without a system to read.

use std::collections::{BTreeMap, BTreeSet};
use yori_proto::{MAX_PORTS, Port};

/// A port, with a process that holds its socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Held {
    pub(crate) port: Port,
    pub(crate) pid: u32,
}

/// The ports `held` says, as they are told: by port then address, each
/// once however many processes hold it, at most [`MAX_PORTS`].
pub(crate) fn told(held: &[Held]) -> Vec<Port> {
    let ports: BTreeSet<Port> = held.iter().map(|h| h.port).collect();
    ports.into_iter().take(MAX_PORTS).collect()
}

/// The processes whose ending may close a port told: one for each port,
/// the lowest numbered of those holding it. A socket closes only once
/// every process holding it has let it go, so one of them ending is when
/// to look again; and then, if the port is still held, another is watched.
/// Only the ports told ([`told`]): at most [`MAX_PORTS`].
pub(crate) fn watched(held: &[Held]) -> BTreeSet<u32> {
    let mut first: BTreeMap<Port, u32> = BTreeMap::new();
    for h in held {
        first.entry(h.port).and_modify(|pid| *pid = (*pid).min(h.pid)).or_insert(h.pid);
    }
    first.into_values().take(MAX_PORTS).collect()
}

#[cfg(test)]
mod tests;
