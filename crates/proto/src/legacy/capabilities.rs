//! What 0.1.1's daemon says it can do in its welcome, and the protocol
//! version a client takes that list to mean: together they decide which
//! encoding a client of a later release speaks to 0.1.1's daemon.
//!
//! Frozen as 0.1.1 has them (`yori_proto::CAPABILITIES` and
//! `yori_proto::daemon_version` there).

/// The capabilities 0.1.1's daemon lists in every welcome, in its order.
pub const CAPABILITIES: &[&str] = &[
    "sessions",
    "events",
    "keep",
    "exec",
    "files",
    "put",
    "trust",
    "machines",
    "pairing",
    "invites",
    "in-place",
    "structure",
    "program",
    "leave-for-good",
    "history",
    "update",
    "asks",
    "roles",
    "control-news",
    "access-news",
    "agent-status",
    "session-history",
    "agent-list",
    "seen",
    "orchestrate",
    "shared",
    "private-move",
    "machine-seen",
    "reach-kind",
    "nearby-pushed",
    "restarting",
    "release",
    "worktrees",
    "worktree-sizes",
    "conversation",
    "relay",
    "chat",
];

/// Each capability a daemon may lack, in the order they came, with the
/// version a daemon speaks that lacks it but has every one before it.
const SPOKEN_WITHOUT: [(&str, u32); 20] = [
    ("asks", 17),
    ("roles", 18),
    ("control-news", 19),
    ("agent-status", 20),
    ("session-history", 21),
    ("agent-list", 22),
    ("seen", 23),
    ("orchestrate", 24),
    ("shared", 25),
    ("private-move", 26),
    ("machine-seen", 27),
    ("reach-kind", 28),
    ("nearby-pushed", 29),
    ("restarting", 30),
    ("release", 31),
    ("worktrees", 33),
    ("worktree-sizes", 34),
    ("conversation", 35),
    ("relay", 37),
    ("chat", 38),
];

/// The version a client that said hello in `hello` speaks to a daemon
/// whose welcome listed `capabilities`: the version that daemon speaks,
/// told by the first capability it lacks, and never past `hello`.
pub fn daemon_version(hello: u32, capabilities: &[String]) -> u32 {
    let lacks = |(capability, _): &&(&str, u32)| !capabilities.iter().any(|have| have == capability);
    let speaks = SPOKEN_WITHOUT.iter().find(lacks).map_or(hello, |(_, version)| *version);
    speaks.min(hello)
}
