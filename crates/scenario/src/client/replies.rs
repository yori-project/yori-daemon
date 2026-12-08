//! What a client keeps of the daemon's answers: replies to its requests, an
//! invite's codes and who asks to join, and each transfer's bytes and how it
//! ended.

use yori_proto::{Entry, ExecEnd, FileInfo, ServerMsg, SessionInfo};

/// An answer from the daemon, kept with the id of the request it answers
/// (none for a notice).
#[derive(Debug, Clone)]
pub(crate) enum Reply {
    Created(String),
    /// A `Subscribe` was answered with a snapshot (after `Missed`, if it
    /// asked to resume and couldn't).
    Snapshot(Vec<SessionInfo>),
    /// A `Subscribe` resumed: the events it missed follow.
    Resumed,
    Attached(String),
    /// A channel closed (`Closed`): the terminal that was on it.
    Closed(String),
    Done,
    Error(String),
    Status(Box<yori_proto::DaemonStatus>),
    HandoverOk,
    Joined,
    /// An exec, a read, a write or a put began, on a channel of its own:
    /// what it says from then on is in [`View::transfers`], by this id.
    Opened,
    Edited(FileInfo),
    Listing(Vec<Entry>),
    /// An answer about this machine's key or who may connect (`Key`, `Net`,
    /// `Trust`, `Untrusted`, `Trusted`), whole.
    Answer(Box<ServerMsg>),
    /// An invite was made (or waited on again): what it says from then on
    /// is in [`View::invites`], by this channel.
    Inviting(u16),
}

/// An invite this connection waits on, as its channel told it.
#[derive(Debug, Clone, Default)]
pub(crate) struct InviteView {
    /// Its key code, as `Invite` gave it.
    pub code: Option<String>,
    /// Each join it was asked about, in order.
    pub asked: Vec<JoinAsked>,
    /// How each join ended.
    pub ended: Vec<(u64, yori_proto::JoinOutcome)>,
    /// It lets nobody in any more, and why.
    pub over: Option<String>,
}

/// A join an invite's connection was asked about.
#[derive(Debug, Clone)]
pub(crate) struct JoinAsked {
    pub join: u64,
    pub name: String,
    pub fingerprint: yori_proto::Fingerprint,
    pub code: String,
}

/// An exec, a read, a write or a put, as its channel told it.
#[derive(Debug, Clone, Default)]
pub(crate) struct Transfer {
    /// The channel it is on, until it closes.
    pub channel: Option<u16>,
    /// What a read said of its file.
    pub file: Option<FileInfo>,
    /// An exec's stdout, and a read's bytes.
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// The credit an upload has left: what it may still send.
    pub credit: i64,
    /// How it ended.
    pub end: Option<TransferEnd>,
}

/// How a transfer ended: the last message on its channel.
#[derive(Debug, Clone)]
pub(crate) enum TransferEnd {
    Exec(ExecEnd),
    Read { cut: bool },
    Written(FileInfo),
    Failed(String),
}
