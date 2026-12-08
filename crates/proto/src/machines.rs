//! The machines this home dials, as the daemon lists them.

use crate::{Fingerprint, Gives, letter, relay, shape};
use anyhow::Result;
use serde::{Deserialize, Serialize};

/// What a client of this home tells of a machine it holds a connection to
/// (`ClientMsg::ReachedMachine`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReachKind {
    /// It got in now: said hello there and was let in.
    GotIn,
    /// A connection that got in earlier still answers (told about once a
    /// minute).
    Answering,
    /// A connection that got in earlier answered until it ended (closed
    /// by either side with nothing to say).
    Ended,
}

/// A machine this home dials (the reply to `Machines`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineInfo {
    /// Its name here: a label, unique among the machines.
    pub name: String,
    pub fingerprint: Fingerprint,
    pub key: [u8; 32],
    /// Where it is dialed, in order: what a person typed, and what it
    /// reported. Host names are resolved at each dial.
    pub addresses: Vec<String>,
    /// What it gives this home there.
    pub gives: Gives,
    /// When it was added, in seconds since 1970.
    pub since: u64,
    /// It refused this home's key, as a client of this home was told
    /// (`MachineReached`): it no longer
    /// trusts this home, and isn't dialed again until it is recorded again
    /// or lets a client of this home in. Version 13.
    pub refused: Option<MachineRefused>,
    /// How this home reaches it over SSH to open its folders in an editor:
    /// recorded by `yori connect`, or set with `MachineSsh`; `None` until then.
    /// Version 15.
    pub ssh: Option<SshAddress>,
    /// How many seconds ago a client of this home last reached it (said
    /// hello there: `MachineReached` with no refusal), by this daemon's
    /// clock as it answered (as [`InviteInfo::expires_in`](crate::InviteInfo::expires_in)): a client
    /// counts on from when it was told, never comparing clocks. `None` if
    /// none has since this daemon kept it. Kept in the trust store, so
    /// across restarts and crashes; written at most once every
    /// [`MACHINE_SEEN_EVERY`] seconds, so it may be up to that much older
    /// than the last time a client said so. [`MACHINE_SEEN_SINCE`](crate::MACHINE_SEEN_SINCE), in
    /// the other side's shape: `None` from an older daemon.
    #[serde(
        default,
        skip_serializing_if = "shape::before_machine_seen",
        deserialize_with = "shape::since_machine_seen"
    )]
    pub seen_ago: Option<u64>,
    /// Its home relay, and whether this home dials it through it, or why
    /// it has none, as it told; `None`
    /// while it has told nothing. [`RELAY_SINCE`](crate::RELAY_SINCE), in the other side's
    /// shape.
    #[serde(default, skip_serializing_if = "shape::before_relay", deserialize_with = "shape::since_relay")]
    pub relay: Option<Result<relay::MachineRelay, relay::NoRelay>>,
    /// Who let this home in there ([`letter`]), as the daemon keeps it:
    /// what the continuity rule reads. Chat's version ([`CHAT_SINCE`](crate::CHAT_SINCE)), in
    /// the other side's shape.
    #[serde(default, skip_serializing_if = "shape::before_chat", deserialize_with = "shape::since_chat")]
    pub let_in: Vec<letter::Letter>,
}

impl MachineInfo {
    /// Its home relay, when it told one.
    pub fn relay_at(&self) -> Option<&relay::MachineRelay> {
        self.relay.as_ref().and_then(|relay| relay.as_ref().ok())
    }
}

/// The least time, in seconds, between two writes of when a machine was
/// last reached ([`MachineInfo::seen_ago`]): a client that keeps a machine says
/// it about once a minute, and a daemon writes it at most this often however
/// many clients say it.
pub const MACHINE_SEEN_EVERY: u64 = 30;

/// An SSH address: where ssh goes, as a person typed it
/// (`alice@build`, or a `Host` name of the ssh config), and the port, only
/// when one was given (ssh's config decides it otherwise).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SshAddress {
    pub address: String,
    pub port: Option<u16>,
}

/// The longest SSH address kept, in bytes.
pub const MAX_SSH_ADDRESS: usize = 255;

/// Why `address` can't be an SSH address, if it can't:
/// empty, longer than [`MAX_SSH_ADDRESS`] bytes, anything but printable
/// ASCII (no whitespace, control characters, or invisible Unicode such as
/// bidi overrides, zero-width characters and the byte-order mark, which
/// would show a person one address and give ssh another), starting with
/// `-`, so it can never be read as an ssh option, or only hex digits, 8 or
/// more of them in pairs: an editor's remote authority (`ssh-remote+…`)
/// may read such a host as hex-encoded settings, which could carry a
/// leading `-` past the rule above.
pub fn ssh_address_problem(address: &str) -> Option<String> {
    if address.is_empty() {
        return Some("an SSH address can't be empty: give user@host, or a host from your ssh config".into());
    }
    if address.len() > MAX_SSH_ADDRESS {
        return Some(format!("an SSH address is at most {MAX_SSH_ADDRESS} bytes"));
    }
    if !address.bytes().all(|b| b.is_ascii_graphic()) {
        return Some(
            "an SSH address has no spaces, control characters or characters outside printable ASCII (user@host)".into(),
        );
    }
    if address.starts_with('-') {
        return Some("an SSH address can't start with a dash: ssh would read it as an option".into());
    }
    if address.len() >= 8 && address.len().is_multiple_of(2) && address.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some("an SSH address can't be only hex digits: an editor could read it as encoded settings".into());
    }
    None
}

/// Why `ssh` can't be kept, if it can't: its address
/// ([`ssh_address_problem`]), or a port of 0.
pub fn ssh_problem(ssh: &SshAddress) -> Option<String> {
    if let Some(why) = ssh_address_problem(&ssh.address) {
        return Some(why);
    }
    if ssh.port == Some(0) {
        return Some("a port is 1 to 65535".into());
    }
    None
}

/// What a machine said when it refused this home's key ([`MachineInfo`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineRefused {
    /// Its words, as peer text.
    pub why: String,
    /// When it first refused, in seconds since 1970.
    pub since: u64,
}
