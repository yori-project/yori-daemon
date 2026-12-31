//! The trust store, `YORI_HOME/trust.json`: who may
//! connect to this machine, which machines this home dials, and the invites
//! it issued, every entry by public key.
//!
//! - **`devices`**: keys that connect as **Owner of this machine** (the
//!   owner's own paired devices).
//! - **`members`**: keys with **a role in some sessions** (people who joined
//!   with a key code).
//! - **`machines`**: machines this home dials, and what each gives it there.
//! - **`invites`**: live invites this daemon issued.
//!
//! JSON, so a person can read who may get in, with `"format": 1` first and
//! `"required"`, the features a reader must know to read it, after it.
//! Only the daemon writes it (atomically, 0600), and reads it at start
//! only. A file of a newer format, or one requiring a feature this release
//! lacks, is left alone and nobody is let in by it (fail closed); one that
//! can't be read is moved aside. A later release's keys this one doesn't
//! know, at any depth, and its enum values this one can't read are kept
//! and written back ([`OtherKeys`], [`OrUnknown`]); an entry holding a
//! value this release can't read grants nothing. An entry's role is never
//! taken from anything a peer sends (D3): only pairing, the SSH bootstrap,
//! an invite's join and `yori trust` change it.

use crate::key::PublicKey;

pub mod letters;
use crate::secret::Secret;
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use yori_proto::keeping::{OrUnknown, OtherKeys};
use yori_proto::{LeftAlone, Role};

pub mod aside;
mod encoding;
mod file;
mod hex_id;
mod invites;
mod machines;
mod opt_hex_id;
mod people;
mod relay;
mod told;

pub use encoding::file_kind;
pub use file::{TrustLoad, load, save, trust_file};
pub use invites::{Forgotten, MAX_JOIN_FAILURES, UsedInvite};
pub use people::RolesIn;
pub use relay::{MachineRelay, NewInvite, NewMachine};

/// The trust store's file in a home.
pub const TRUST_FILE: &str = "trust.json";

/// The trust store's kind of file, as a release names one it left alone.
pub const KIND: &str = "trust";

/// The format this release reads and writes. A field added since is
/// optional and left out when there is nothing to say (a machine's
/// `refused`, `ssh` and `last_seen`), so the format stays 1: a store
/// written before it reads as having none, and a release from before it
/// reads a store that has it, keeping it when it writes the store again.
/// A change a release must not ignore is a required feature instead.
pub const FORMAT: u32 = 1;

/// The most of `trust.json` read; a store that would encode
/// to more is never written.
pub const MAX_TRUST_FILE: u64 = 4 << 20;

/// The most devices and members, together.
pub const MAX_TRUSTED: usize = 1024;

/// The most live invites.
pub const MAX_INVITES: usize = 256;

/// The most machines a home dials.
pub const MAX_MACHINES: usize = 1024;

/// Everything `trust.json` holds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trust {
    #[serde(default)]
    pub devices: Vec<Device>,
    #[serde(default)]
    pub members: Vec<Member>,
    #[serde(default)]
    pub machines: Vec<Machine>,
    #[serde(default)]
    pub invites: Vec<Invite>,
    /// What the salts this machine gives for tags no live invite's code has
    /// are made from (64 hex digits): kept, so each tag's is the same after
    /// a restart too, as a live invite's is. Made with the
    /// first invite.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decoys: Option<Secret<String>>,
    #[serde(flatten)]
    pub other: OtherKeys,
    /// Names no device or member may take here: this machine's own user's,
    /// which the local socket's members go by (set by the daemon, never
    /// written).
    #[serde(skip)]
    pub reserved: Vec<String>,
    /// What reading it changed, for the daemon to log: names that read as
    /// a fingerprint or a key, given another ([`Trust::decode`]).
    #[serde(skip)]
    pub notes: Vec<String>,
}

/// A key that connects here as Owner of this machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub key: PublicKey,
    /// Its name here: a label.
    pub name: String,
    /// How it was added: one this release can't read lets nobody in
    /// ([`Device::lets_in`]).
    pub added: OrUnknown<Added>,
    /// When, in seconds since 1970.
    pub since: u64,
    /// When it last connected, if it has.
    #[serde(default)]
    pub last_seen: Option<u64>,
    /// It reaches this machine through its home relay ([`relay`]).
    #[serde(default, skip_serializing_if = "relay::is_off")]
    pub through_relay: bool,
    #[serde(flatten)]
    pub other: OtherKeys,
}

impl Device {
    /// Whether its key is let in as an owner: not when how it was added
    /// is a later release's that this one can't read.
    pub fn lets_in(&self) -> bool {
        self.added.known().is_some()
    }
}

/// How a device was added.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Added {
    /// Paired, matching a code.
    Pair,
    /// Added on this machine, as the SSH bootstrap does (`yori trust add`).
    Ssh,
}

impl From<Added> for yori_proto::Added {
    fn from(a: Added) -> yori_proto::Added {
        match a {
            Added::Pair => yori_proto::Added::Pair,
            Added::Ssh => yori_proto::Added::Ssh,
        }
    }
}

/// A key with a role in some sessions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub key: PublicKey,
    pub name: String,
    pub since: u64,
    pub sessions: Vec<SessionRole>,
    /// It reaches this machine through its home relay ([`relay`]).
    #[serde(default, skip_serializing_if = "relay::is_off")]
    pub through_relay: bool,
    #[serde(flatten)]
    pub other: OtherKeys,
}

impl Member {
    /// Its role in each session, where this release can read it: a role
    /// a later release gave that this one can't read gives nothing.
    pub fn roles(&self) -> impl Iterator<Item = (u64, TrustRole)> + '_ {
        self.sessions.iter().filter_map(|given| given.role.known().map(|role| (given.session, *role)))
    }
}

/// A member's role in one session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRole {
    #[serde(with = "hex_id")]
    pub session: u64,
    pub role: OrUnknown<TrustRole>,
    /// The invite it came from.
    #[serde(default, with = "opt_hex_id")]
    pub invite: Option<u64>,
    pub since: u64,
    #[serde(flatten)]
    pub other: OtherKeys,
}

/// A role an entry gives in a session: what an invite grants.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrustRole {
    Viewer,
    Editor,
}

impl From<TrustRole> for Role {
    fn from(r: TrustRole) -> Role {
        match r {
            TrustRole::Viewer => Role::Viewer,
            TrustRole::Editor => Role::Editor,
        }
    }
}

/// A machine this home dials.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    pub key: PublicKey,
    /// Its name here, unique among the machines.
    pub name: String,
    /// The addresses to try: what the person typed, and what it reported.
    #[serde(default)]
    pub addresses: Vec<String>,
    /// What it gives this home there: one this release can't read is
    /// taken for nothing more than a role in some sessions.
    pub gives: OrUnknown<Gives>,
    pub since: u64,
    /// It refused this home's key, as a client of this home was told: it no
    /// longer trusts this home, so it isn't dialed again until something
    /// changes here (it is recorded again, by a pairing, a join or `yori
    /// machines add`, or a client gets in). Only what the machine said; nothing
    /// is guessed from silence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<Refused>,
    /// How this home reaches it over SSH to open its folders in an editor:
    /// `yori connect`'s destination, or one set by hand (`yori machines ssh`).
    /// Absent in a store written before it: none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<Ssh>,
    /// When a client of this home last reached it (said hello there), in
    /// seconds since 1970 by this daemon's clock as it was told: written at
    /// most once every [`yori_proto::MACHINE_SEEN_EVERY`] seconds
    /// ([`Trust::seen_machine`]). Absent until a client has (and in a store
    /// written before it): never.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<u64>,
    /// Who let this home in there, by session ([`letters`]).
    /// Absent in a store written before it, and while none is kept.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub let_in: Vec<letters::KeptLetter>,
    /// Its home relay, and whether it is dialed through it ([`relay`]):
    /// one this release can't read is kept, and never dialed through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<OrUnknown<MachineRelay>>,
    /// Why it has no home relay, as it told a client of this home: set only
    /// while `relay` is none, by [`Trust::machine_relay_is`] alone
    /// ([`Machine::told_relay`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_relay: Option<OrUnknown<yori_proto::relay::NoRelay>>,
    /// What it told a client of this home last, through its relay: dialed
    /// too ([`Machine::dialed_at`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub told: Vec<String>,
    /// True when this machine is a sandbox VM supervised by this daemon.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_sandbox: bool,
    #[serde(flatten)]
    pub other: OtherKeys,
}

impl Machine {
    /// Whether it gives this home Owner of it, as this release reads what
    /// it gives.
    pub fn gives_owner(&self) -> bool {
        self.gives.known() == Some(&Gives::Owner)
    }
}

/// A machine's SSH address ([`Machine::ssh`]): where ssh goes, as typed,
/// and the port only when one was given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ssh {
    pub address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(flatten)]
    pub other: OtherKeys,
}

impl Ssh {
    /// Why it can't be kept, if it can't ([`yori_proto::ssh_problem`]).
    pub fn problem(&self) -> Option<String> {
        yori_proto::ssh_problem(&yori_proto::SshAddress { address: self.address.clone(), port: self.port })
    }
}

/// What a machine said when it refused this home's key, and since when.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refused {
    /// Its words, as peer text ([`crate::name::peer_text`]: printable, and
    /// cut at 200 characters).
    pub why: String,
    /// When it first refused, in seconds since 1970.
    pub since: u64,
    #[serde(flatten)]
    pub other: OtherKeys,
}

/// What a machine gives the home that dials it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Gives {
    /// Owner of that machine.
    Owner,
    /// Roles in these sessions there.
    Sessions(Vec<GivenSession>),
}

/// A role a machine gives in one of its sessions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GivenSession {
    #[serde(with = "hex_id")]
    pub session: u64,
    pub name: String,
    pub role: OrUnknown<TrustRole>,
    #[serde(flatten)]
    pub other: OtherKeys,
}

/// A live invite: what a key code lets in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invite {
    #[serde(with = "hex_id")]
    pub id: u64,
    #[serde(with = "hex_id")]
    pub session: u64,
    /// What it grants: one this release can't read lets nobody in
    /// ([`Invite::lets_in`]).
    pub role: OrUnknown<TrustRole>,
    /// When it stops working, in seconds since 1970.
    pub expires: u64,
    pub uses: u32,
    /// Its key code's verifier, salted ([`crate::code::KeyCode::verifier`]):
    /// never the code itself, but as sensitive, since it is enough to make
    /// a proof. Gone with the invite (used, expired, revoked, removed).
    pub code: Secret<String>,
    /// The salt mixed into the verifier, 32 hex digits: not a secret.
    pub salt: String,
    /// Its key code's 16-bit tag ([`crate::code::KeyCode::tag`]), which a
    /// joiner names: no two live invites share one.
    pub tag: u16,
    /// Its joins taken so far, one under way among them
    /// ([`Trust::take_a_join`]): one let in takes the invite with it, so
    /// any other has failed.
    #[serde(default)]
    pub failures: u32,
    /// For someone outside this machine's networks ([`relay`]).
    #[serde(default, skip_serializing_if = "relay::is_off")]
    pub anywhere: bool,
    #[serde(flatten)]
    pub other: OtherKeys,
}

/// What [`Trust::untrust`] took away.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Untrust {
    /// Nothing is left of the key here.
    pub entirely: bool,
    /// The sessions it lost its role in.
    pub sessions: Vec<u64>,
}

/// What decoding found.
#[derive(Debug, PartialEq, Eq)]
pub enum Decoded {
    Trust(Trust),
    /// Not for this release, which leaves it alone: a newer format (its
    /// number as the file major), or features it lacks.
    LeftAlone(LeftAlone),
}

/// Refused unless `addresses` holds one to dial a machine at: what a
/// machine that isn't reached through a relay needs.
pub fn needs_an_address(addresses: &[String]) -> Result<()> {
    if addresses.is_empty() {
        bail!("a machine needs an address to be dialed at");
    }
    Ok(())
}

/// An id as people see it: `#` and 16 hex digits, as addresses show ids.
pub fn show_id(id: u64) -> String {
    format!("#{id:016x}")
}

#[cfg(test)]
mod tests;
