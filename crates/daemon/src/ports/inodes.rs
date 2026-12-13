//! Linux's matching of listening sockets to the processes holding them,
//! by the socket's inode: pure, so it is tested without a system to read.

use super::listening::Held;
use std::collections::BTreeMap;
use yori_proto::Port;

/// A listening TCP socket, as the system lists it: by the inode a process
/// holds it by, with the user who made it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Listening {
    pub(super) inode: u64,
    pub(super) uid: u32,
    pub(super) port: Port,
}

/// The listening sockets of user `uid`, by inode: only those can be a
/// process of theirs' (another user's process can't be one of a terminal).
pub(super) fn of_user(listening: &[Listening], uid: u32) -> BTreeMap<u64, Port> {
    listening.iter().filter(|l| l.uid == uid).map(|l| (l.inode, l.port.clone())).collect()
}

/// The ports `sockets` (by inode) name, each with the process `(pid,
/// inode)` says holds it: a socket held by no process given isn't one of
/// theirs.
pub(super) fn held(sockets: &BTreeMap<u64, Port>, holding: impl IntoIterator<Item = (u32, u64)>) -> Vec<Held> {
    holding
        .into_iter()
        .filter_map(|(pid, inode)| sockets.get(&inode).map(|port| Held { port: port.clone(), pid }))
        .collect()
}

/// The socket inode a link in `/proc/<pid>/fd/` names (`socket:[1234]`),
/// if it names one.
pub(super) fn socket_inode(link: &[u8]) -> Option<u64> {
    let inode = link.strip_prefix(b"socket:[")?.strip_suffix(b"]")?;
    std::str::from_utf8(inode).ok()?.parse().ok()
}

#[cfg(test)]
mod tests;
