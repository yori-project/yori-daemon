//! **Legacy**: the protocol major before major 1, 0.1.1's, frozen.
//!
//! A copy of 0.1.1's protocol types, encoded as 0.1.1 encodes them
//! (postcard, which is positional, so a field added to one of Yori's own
//! types would change its bytes: legacy can't use them). It holds what
//! legacy needs and nothing more: the client protocol at version 39's
//! shape (every field, as 0.1.1 says it to a peer of its own version), the
//! holder protocol at revision 9 (older revisions only lack the variants
//! after theirs, [`holder`]), and history format 1's older shape of an
//! entry ([`history_format_1`]). Nothing of a version before 39 is here.
//!
//! **Frozen:** nothing here ever changes, since it must keep encoding
//! exactly what 0.1.1 does; the golden bytes captured from 0.1.1
//! (`golden/0.1.1/`) hold it to that. It is public, all of it, because
//! other crates use it: the daemon's older state readers now (0.1.1's
//! build info and agent states) and its legacy speakers of both protocols
//! and its history reader by design, the client crate's legacy speaker by
//! design, and `yori_net::legacy` (a fingerprint). It is deleted with
//! legacy, in the release after the next protocol major.
//!
//! Its paths mirror 0.1.1's: `yori_proto::X` there is
//! `yori_proto::legacy::X` here.

pub mod chat;
pub mod chat_id;
pub mod conversation;
pub mod history_format_1;
pub mod holder;
pub mod letter;
pub mod relay;
pub mod structure;
pub mod worktrees;

mod agent;
mod capabilities;
mod change;
mod client_msg;
mod control;
mod credit;
mod daemon_status;
mod exec;
mod files;
mod framing;
mod handshake;
mod into_own;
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

pub use agent::{AgentInfo, AgentNeeds, AgentState, AgentStatus};
pub use capabilities::{CAPABILITIES, daemon_version};
pub use change::{Change, Resume};
pub use client_msg::ClientMsg;
pub use control::{AskOutcome, ControlHow, ControlMove, Person};
pub use credit::{CHANNEL_CREDIT, MESSAGE_CREDIT, credit_for};
pub use daemon_status::{
    BuildInfo, DaemonStatus, EndedTerminal, HolderInfo, HolderLimits, LimitsStatus, MemoryGuard, TerminalLimit,
    TerminalStatus,
};
pub use exec::{ExecEnd, Stream};
pub use files::{Entry, EntryKind, FileInfo, Modified, Replace, Stamp};
pub use framing::{LENGTH_BYTES, MAX_CHANNELS, MAX_FRAME, PROTOCOL_VERSION, decode_on, encode_on, frame, unframe};
pub use handshake::{Greeting, Hello, Welcome, decode_greeting, decode_hello, encode_greeting, encode_hello};
pub use invites::{Gives, InviteEnd, InviteInfo, JoinOutcome};
pub use listing::{MemberInfo, SessionInfo, TerminalInfo, TerminalState};
pub use machines::{MachineInfo, MachineRefused, ReachKind, SshAddress};
pub use net_status::{DirectPaths, NetConnection, NetStatus};
pub use notice::Notice;
pub use orchestrate::{KeyPress, NamedKey, Placed, ScreenText};
pub use pairing::{Code, NearbyMachine, PairCode, PairEnd, PairPeer, PairingInfo};
pub use presence::{Member, Presence, Present};
pub use program::Program;
pub use refusal::Refusal;
pub use server_msg::ServerMsg;
pub use session_history::{EndedSession, Happened, HistoryEntry};
pub use trust::{Added, Fingerprint, KeyInfo, MemberSession, TrustInfo, TrustedDevice, TrustedMember, Untrusted};
pub use update::{UpdateEnd, UpdateReport};

use serde::{Deserialize, Serialize};

/// What a member may do in a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Role {
    Viewer,
    Editor,
    Owner,
}

#[cfg(test)]
mod tests;
