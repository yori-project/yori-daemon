//! The wire protocol between yori clients and the yori daemon: version 11.
//!
//! One connection carries length-prefixed postcard frames. It doesn't care
//! what the bytes travel over (a Unix socket on this machine, a QUIC stream
//! to another), so the daemon serves every transport with the same code.
//!
//! **Handshake.** The client's first frame is a [`Hello`], encoded exactly as
//! every version before this one encoded it, so any build can read another's
//! version. The daemon answers with a [`Greeting`]: [`Welcome`], or a refusal
//! that an older build reads as its own `Error` (the two framings meet only
//! here).
//!
//! **Channels** (D19). After the greeting, every frame is a channel number
//! and a message ([`send_on`], [`recv_on`]). Channel 0 carries requests
//! (each with an `id`), their answers (echoing it) and events (no id):
//! [`ClientMsg::Subscribe`] answers with a [`ServerMsg::Snapshot`] of the
//! sessions the connection may see and the `seq` it reflects, then sends
//! every change after it as a [`ServerMsg::Event`].
//! [`ClientMsg::Attach`] opens a channel for one terminal: its redraw,
//! output and notices come on it, and its input, sizes and control requests
//! go on it. Closing the channel ([`ClientMsg::Close`]) detaches. A
//! connection has at most [`MAX_CHANNELS`] terminal channels open.
//!
//! **Credit.** Each terminal channel starts with [`CHANNEL_CREDIT`] bytes of
//! credit, which the client grants back ([`ClientMsg::Credit`]) as it feeds
//! the bytes to its screen. A channel out of credit is sent nothing more of
//! its output: once credit returns, it is sent the latest redraw, who is
//! there, then live output, never what it missed.
//!
//! What a connection may do is decided by the transport when it is accepted
//! (its grant: Owner of the machine, or a [`Role`] in some sessions; D18),
//! never by anything the client says about itself. No message carries a
//! role the daemon acts on.
//!
//! A **session** is a named set of terminals on one machine, with its
//! members; a **terminal** is one program in a PTY. Each has an opaque id,
//! unique on its machine, that never changes; names are set once (a
//! session's from its folder, a terminal's when it starts) and never change
//! either. A terminal is addressed as `<session>/<terminal>`, the terminal
//! by name or by its number in the session (`pair/2`), as just `<session>`
//! when the session has one, or by id: `#<16 hex digits>` (a session's id in
//! place of its name, or a terminal's alone).
//!
//! [`holder`] is the separate, smaller protocol between the daemon and its
//! holders (the processes that keep programs running across daemon
//! restarts). [`bridge`] is the little of version 2 that `yori restart`
//! still speaks, to ask a daemon of an older build to hand over.
//! [`structure`] is the structure documents: each
//! session's tabs and splits, and each machine's pins and groups.

pub mod bridge;
pub mod chat;
pub mod chat_id;
pub mod conversation;
pub mod holder;
pub mod legacy;
pub mod letter;
pub mod relay;
pub mod release;
pub mod shape;
pub mod structure;
pub mod test_started;
pub mod timers;
pub mod worktrees;

mod agent;
mod change;
mod client_msg;
mod control;
mod daemon_status;
mod exec;
mod files;
mod framing;
mod handshake;
mod invites;
mod listing;
mod machines;
mod net_status;
mod notice;
mod orchestrate;
mod pairing;
mod presence;
mod program;
mod refusal;
mod server_msg;
mod session_history;
mod trust;
mod update;
mod versions;

pub use agent::{
    AGENT_LIST_EVERY, AGENT_TEXT_CUT, AgentInfo, AgentNeeds, AgentState, AgentStatus, MAX_AGENT_MSG, MAX_AGENT_TITLE,
    agent_text,
};
pub use change::{Change, Resume};
pub use chat::{
    Again, CannotFollow, ChatDevice, ChatEnd, ChatInfo, ChatItem, ChatNow, ChatPassed, ChatPost, ChatRefusal,
    ChatStanding, ChatStatus, HeldBack, WhyWaits,
};
pub use client_msg::ClientMsg;
pub use control::{AskOutcome, ControlHow, ControlMove, LOOKING_PER_SECOND, MAX_ASKS, Person};
pub use conversation::{Conversation, MAX_CONVERSATION_ID, MAX_CONVERSATION_PROGRAM};
pub use daemon_status::{
    BuildInfo, DaemonStatus, EndedTerminal, HolderInfo, HolderLimits, LimitsStatus, MemoryGuard, TerminalLimit,
    TerminalStatus,
};
pub use exec::{EXEC_TIMEOUT, ExecEnd, MAX_EXEC_ARGS, MAX_EXEC_INPUT, MAX_EXEC_OUTPUT, MAX_EXEC_TIMEOUT, Stream};
pub use files::{
    Entry, EntryKind, FileInfo, MAX_LISTED, MAX_NAME, MAX_PATH, MAX_PUT, MAX_READ, MAX_WRITE, Modified, Replace, Stamp,
};
pub use framing::{
    Reader, Writer, decode_client_on, decode_on, decode_server_on, encode_client_on, encode_on, encode_server_on,
    reader, recv, recv_frame, recv_on, send, send_client_on, send_frame, send_on, send_server_on, writer,
};
pub use handshake::{
    Greeting, Hello, Welcome, decode_greeting, encode_greeting, recv_greeting, recv_hello, send_greeting, send_hello,
};
pub use holder::ProcessCap;
pub use invites::{Gives, INVITE_SECONDS, InviteEnd, InviteInfo, JoinOutcome, MAX_INVITE_SECONDS};
pub use listing::{MemberInfo, SessionInfo, TerminalInfo, TerminalState};
pub use machines::{
    MACHINE_SEEN_EVERY, MAX_SSH_ADDRESS, MachineInfo, MachineRefused, ReachKind, SshAddress, ssh_address_problem,
    ssh_problem,
};
pub use net_status::{DirectPaths, NetConnection, NetStatus};
pub use notice::{INPUT_TAKEN_AGAIN, Notice, input_refused_once, input_stopped, input_taken_again};
pub use orchestrate::{
    KeyPress, MAX_HELPERS, MAX_KEYS, MAX_SEND, MAX_SESSION_HELPERS, NamedKey, Placed, QUIET, ScreenText,
};
pub use pairing::{Code, NearbyMachine, PairCode, PairEnd, PairPeer, PairingInfo};
pub use presence::{Member, Presence, Present, same_person};
pub use program::{MAX_PROGRAM_NAME, Program, program_text};
pub use refusal::Refusal;
pub use server_msg::ServerMsg;
pub use session_history::{EndedSession, Happened, HistoryEntry, MAX_HISTORY_PAGE};
pub use structure::{Arrange, Axis, Part, Pin, PinEdit, Pinned, Pins, Structure, Tab};
pub use trust::{Added, Fingerprint, KeyInfo, MemberSession, TrustInfo, TrustedDevice, TrustedMember, Untrusted};
pub use update::{UpdateEnd, UpdateReport};
pub use versions::{
    AGENT_LIST_SINCE, AGENT_STATUS_SINCE, ASKING_SINCE, CHAT_SINCE, CONVERSATION_SINCE, HISTORY_SINCE, LOOKING_SINCE,
    MACHINE_SEEN_SINCE, NEARBY_PUSHED_SINCE, NO_VERSIONS, OLDEST_RESTARTABLE, ORCHESTRATE_SINCE, PRIVATE_MOVE_SINCE,
    PROTOCOL_VERSION, REACH_KIND_SINCE, RELAY_SINCE, RELEASE_SINCE, RESTARTING_SINCE, SEEN_SINCE, SHARED_SINCE,
    TELLS_SINCE, WORKTREE_SIZES_SINCE, WORKTREES_SINCE, daemon_version, restartable, speaks,
};
pub use worktrees::{
    AgainstDefault, BranchOutcome, ComparedWith, Head, Repository, Worktree, WorktreeFacts, WorktreeState,
};

use serde::{Deserialize, Serialize};

/// The largest frame either side accepts.
pub const MAX_FRAME: usize = 16 << 20;

/// The most terminal channels a connection may have open at once,
/// numbered 1 to this; channel 0 is always there besides them.
pub const MAX_CHANNELS: u16 = 256;

/// The bytes of credit each terminal channel starts with, and the most it
/// ever has.
pub const CHANNEL_CREDIT: u32 = 1 << 20;

/// What each credited message costs besides its bytes, so a channel out of
/// credit can't have a client queue a million one-byte messages.
pub const MESSAGE_CREDIT: usize = 64;

/// The credit a redraw or output of `bytes` takes: [`MESSAGE_CREDIT`] plus
/// its length.
pub fn credit_for(bytes: usize) -> usize {
    MESSAGE_CREDIT.saturating_add(bytes)
}

/// A new client's instance, for [`ClientMsg::Instance`]: random, so no two
/// clients of one key have the same.
/// Made once per client and kept for its life, every connection it makes
/// included. Without random numbers from the OS, a randomly keyed hash of
/// the time and the process: only telling a key's clients apart rests on
/// it, never a permission.
pub fn new_instance() -> u128 {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_ok() {
        return u128::from_ne_bytes(bytes);
    }
    use std::hash::{BuildHasher as _, Hasher as _};
    let half = || {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
        h.write_u32(std::process::id());
        h.finish()
    };
    (u128::from(half()) << 64) | u128::from(half())
}

/// The most lines of history `AttachWithHistory` may ask for: as many as a
/// screen keeps by default. More is held at this.
pub const MAX_HISTORY_LINES: u32 = 10_000;

/// The most bytes of history sent for one attach: fewer
/// lines, the oldest left out, when they don't fit.
pub const MAX_HISTORY_BYTES: usize = 4 << 20;

/// History goes in pieces of at most this many bytes, each within the
/// channel's credit, so a slow link takes it at its own pace.
pub const HISTORY_PIECE: usize = 64 << 10;

/// What a daemon of this build can do, listed in [`Welcome`]: a client checks
/// for a capability rather than comparing version numbers.
/// In order, with what each brings: `"keep"`; `"exec"`, `"files"` and `"put"`;
/// `"trust"` (`Key`, `Net`, `Trust`, `Untrust`, `TrustName`, `TrustAdd`, and
/// members' fingerprints); `"machines"` (`Machines`, `MachineAdd`,
/// `MachineRemove`, `MachineName`); `"pairing"` (`PairOpen`, `PairDial`,
/// `Nearby`); `"invites"` (`Invite`, `InviteWait`, `Invites`,
/// `InviteRemove`, and joining on `yori-pair`); `"in-place"`
/// (`HandoverInPlace`); `"structure"` (each session's structure, a
/// machine's pins, `Arrange` and `EditPins`); `"program"` (each terminal's
/// foreground program, [`TerminalInfo::program`]); `"leave-for-good"`
/// (`LeaveForGood`); `"history"` (`AttachWithHistory` and `History`);
/// `"update"` (`Update`, `LastUpdate`); `"asks"` (`TurnDown`, `CancelAsk`,
/// `AskControl`, `AskEnded`, `AskWithdrawn` and [`Present::asking`]);
/// `"roles"` (`MemberRole`); `"control-news"` (`ControlMoved`, `HandBack`
/// and the keys-go-nowhere notice) and `"access-news"` (`AccessChanged`);
/// `"agent-status"` (`AgentStatus` on terminals' channels);
/// `"session-history"` (`SessionHistory`, `SessionsEnded` and
/// `HistoryAdded`); `"agent-list"` ([`TerminalInfo::agent`] and
/// [`TerminalInfo::started_by`] in the listing); `"seen"`
/// (`ClientMsg::Seen` and [`AgentInfo::seen`]); `"orchestrate"` (`Run`,
/// `Send`, `Keys`, `Read`, `Caller`, [`TerminalInfo::parent`] and
/// [`AgentInfo::asked_at`]); `"shared"` ([`SessionInfo::shared`],
/// [`Change::Shared`], and a structure only for a shared session);
/// `"private-move"` (`MovePrivate`, `MovedPrivate`, `TakenPrivate` and
/// their change and history entry); `"machine-seen"`
/// ([`MachineInfo::seen_ago`], kept from `MachineReached`); `"reach-kind"`
/// (`ReachedMachine`); `"nearby-pushed"` (`WatchNearby`, `WatchingNearby`,
/// `NearbyFound`, `NearbyGone`, `NearbyEnded`); `"restarting"` (a
/// connection from another machine closed with the transport's
/// "restarting" code on a handover or a restart in place); `"release"`
/// (`Release`); `"worktrees"` (`Worktrees`, `RemoveWorktree`,
/// `WorktreeList`, `WorktreeRemoved`); `"worktree-sizes"` (a
/// `WorktreeList` of linked worktrees only, each with its
/// [`Worktree::size`], sent again once measured); `"conversation"`
/// (`Create`'s and `Start`'s `conversation`, [`TerminalInfo::conversation`],
/// and `TerminalStarted`'s conversation and folder); `"relay"` (what relays
/// need, [`relay`]: [`RELAY_SINCE`]); `"chat"` (the chat requests, their
/// answers and a chat's watch: [`chat`]).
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

/// The most exited terminals a session keeps listed: when
/// another exits, the one that exited first leaves the list.
pub const MAX_EXITED: usize = 32;

/// The most bytes one [`ServerMsg::Data`] or [`ServerMsg::ExecOutput`]
/// carries.
pub const DATA_CHUNK: usize = 64 << 10;

/// How many events the daemon keeps for clients resuming with
/// [`ClientMsg::Subscribe`]'s `after`, and how many may wait for one
/// subscriber before it is sent [`ServerMsg::Missed`] instead.
pub const KEPT_EVENTS: usize = 1024;

/// Titles and folders change a terminal's listing at most this often: a
/// program that sets its title in a loop sends one event per terminal per
/// this long, the latest.
pub const TITLE_EVERY: std::time::Duration = std::time::Duration::from_millis(100);

/// What a member may do in a session (product.md). It comes from the
/// connection's grant, never from a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Role {
    /// Watch its terminals; never type into them, start or end them.
    Viewer,
    /// Watch, and drive when given control (or when nobody drives); start
    /// terminals in the session, and end the ones they started.
    Editor,
    /// Everything: start and end any terminal, take control from anyone.
    Owner,
}

impl Role {
    pub fn can_drive(self) -> bool {
        self >= Role::Editor
    }

    pub fn is_owner(self) -> bool {
        self == Role::Owner
    }
}

/// How an id is written in an address: `#` and 16 hex digits, which no
/// name can be (names never start with `#`).
pub fn id_address(id: u64) -> String {
    format!("#{id:016x}")
}

/// The id an address part names, if it is one (`#9e3779b97f4a7c15`).
pub fn parse_id(part: &str) -> Option<u64> {
    let hex = part.strip_prefix('#')?;
    if hex.is_empty() || hex.len() > 16 {
        return None;
    }
    u64::from_str_radix(hex, 16).ok()
}

#[cfg(test)]
mod tests;
