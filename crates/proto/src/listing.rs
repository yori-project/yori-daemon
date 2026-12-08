//! Sessions, members and terminals as a snapshot lists them.

use crate::{AgentInfo, Conversation, Fingerprint, Person, Program, Role, Structure, shape};
use serde::{Deserialize, Serialize};

/// One session in a `Snapshot` (and `Joined`): its members, by id, and its
/// terminals in the order they started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    /// Opaque, unique on its machine, never changes (across restarts too).
    pub id: u64,
    /// Unique on its machine; set once, from its folder.
    pub name: String,
    /// The connections in it, each with the role its grant gives here and
    /// what it watches and drives.
    pub members: Vec<MemberInfo>,
    pub terminals: Vec<TerminalInfo>,
    /// Its tabs and splits, naming only its own
    /// terminals: from a daemon of [`SHARED_SINCE`](crate::SHARED_SINCE) or later only while it
    /// is [`SessionInfo::shared`] (a solo session's are each device's own,
    /// never sent), and no tabs then until an Owner's device
    /// gives it its first.
    pub structure: Structure,
    /// The role the subscriber's grant gives it here now, kept current by
    /// `Change::Role`. Version 20, in the other side's shape: `None` from an
    /// older daemon.
    #[serde(default, skip_serializing_if = "shape::before_20", deserialize_with = "shape::since_20")]
    pub role: Option<Role>,
    /// It is **shared**: a person other than this machine's
    /// owners has a role in it (the trust store gives a member's key one),
    /// as the daemon decides it (D27), never a client. This machine's own
    /// devices never make it shared; an invite made and not used yet
    /// doesn't either. Kept current by [`Change::Shared`](crate::Change::Shared).
    /// [`SHARED_SINCE`](crate::SHARED_SINCE),
    /// in the other side's shape: false from an older daemon, which keeps
    /// every session's structure.
    #[serde(default, skip_serializing_if = "shape::before_shared", deserialize_with = "shape::since_shared")]
    pub shared: bool,
}

impl SessionInfo {
    /// The member with connection id `id`, if it is in the session.
    pub fn member(&self, id: u64) -> Option<&MemberInfo> {
        self.members.iter().find(|m| m.id == id)
    }

    /// The member who drives terminal `terminal`, if anyone does.
    pub fn driver_of(&self, terminal: u64) -> Option<&MemberInfo> {
        self.members.iter().find(|m| m.driving.contains(&terminal))
    }

    /// The members watching terminal `terminal` (its driver among them).
    pub fn watching(&self, terminal: u64) -> impl Iterator<Item = &MemberInfo> {
        self.members.iter().filter(move |m| m.watching.contains(&terminal))
    }
}

/// A member of a session, in a `Snapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberInfo {
    /// Its connection's id (`Welcome`'s `client_id`): random, so it counts
    /// nothing.
    pub id: u64,
    pub name: String,
    /// The fingerprint of the device key its connection proved; none on this
    /// machine's own socket.
    pub fingerprint: Option<Fingerprint>,
    pub role: Role,
    /// The terminals it has attached (watches), by id, driving or not.
    pub watching: Vec<u64>,
    /// The terminals it drives, by id.
    pub driving: Vec<u64>,
    /// It is the receiving connection's own person (D26: this machine's
    /// owners to an Owner of the machine, else the same key), as the
    /// daemon decides it. Version 20, in the other side's
    /// shape: false from an older daemon.
    #[serde(default, skip_serializing_if = "shape::before_20", deserialize_with = "shape::since_20")]
    pub you: bool,
}

/// One terminal in a [`SessionInfo`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalInfo {
    /// Opaque, unique on its machine, never changes (across restarts too).
    pub id: u64,
    /// Its number in the session: 1 for the first, never reused.
    pub number: u32,
    /// Unique in the session, if it was given one when it started.
    pub name: Option<String>,
    pub command: String,
    /// The folder its program last reported (OSC 7), else the one it was
    /// started in, if the daemon knows it.
    pub folder: Option<String>,
    /// The title its program set (OSC 0 or 2), if any.
    pub title: Option<String>,
    pub cols: u16,
    pub rows: u16,
    pub state: TerminalState,
    /// Its screen was rebuilt from the output its holder kept, or output
    /// was missed (`ScreenApproximate`).
    pub approximate: bool,
    /// A process in it failed to start because of its process cap, at
    /// least once.
    pub cap_hit: bool,
    /// It is kept: if its program is gone without ending by
    /// itself, it comes back as a fresh login shell.
    pub keep: bool,
    /// What runs in its foreground now, as its holder last saw it: names only,
    /// never arguments. `None` while that isn't known, and once its program has
    /// ended (or was lost). Version 10.
    pub program: Option<Program>,
    /// Who started it: a person as D26 counts them, by the
    /// name the starting connection was known by here then and their
    /// key's fingerprint,
    /// `you` where they are the receiving connection's own person. `None`
    /// for a terminal of a build that didn't keep it (before M4).
    /// [`AGENT_LIST_SINCE`](crate::AGENT_LIST_SINCE), in the other side's shape: `None` from an
    /// older daemon.
    #[serde(default, skip_serializing_if = "shape::before_agent_list", deserialize_with = "shape::since_agent_list")]
    pub started_by: Option<Person>,
    /// Its program's own status record, as its listing
    /// says it (at most [`AGENT_LIST_EVERY`](crate::AGENT_LIST_EVERY) apart): `None` while it has
    /// none (it never reported, cleared it, ended, or the program that
    /// wrote it left the foreground). [`AGENT_LIST_SINCE`](crate::AGENT_LIST_SINCE), in the other
    /// side's shape.
    #[serde(default, skip_serializing_if = "shape::before_agent_list", deserialize_with = "shape::since_agent_list")]
    pub agent: Option<AgentInfo>,
    /// The terminal it is a **helper** of, by id: the one
    /// whose program started it with `yori run`, in the same session. It
    /// ends with that one's program unless it was started to outlive it.
    /// `None` for every other terminal. [`ORCHESTRATE_SINCE`](crate::ORCHESTRATE_SINCE), in the other
    /// side's shape.
    #[serde(default, skip_serializing_if = "shape::before_orchestrate", deserialize_with = "shape::since_orchestrate")]
    pub parent: Option<u64>,
    /// The agent's conversation its program runs, as
    /// it was started with one: `None` for any other terminal, and once
    /// its program has ended (or was lost). [`CONVERSATION_SINCE`](crate::CONVERSATION_SINCE), in the
    /// other side's shape.
    #[serde(
        default,
        skip_serializing_if = "shape::before_conversation",
        deserialize_with = "shape::since_conversation"
    )]
    pub conversation: Option<Conversation>,
}

impl TerminalInfo {
    /// How it is addressed in `session`: `pair/build`, or `pair/2` with no name.
    pub fn address(&self, session: &str) -> String {
        match &self.name {
            Some(name) => format!("{session}/{name}"),
            None => format!("{session}/{}", self.number),
        }
    }
}

/// What a listed terminal is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TerminalState {
    Running,
    /// Its program ended, with this exit code if it had one.
    Exited {
        code: Option<u32>,
    },
    /// Its holder still runs but isn't answering (sessions.md, Lifetime
    /// and recovery): nobody can drive or end it until it answers.
    Unreachable,
    /// Its holder stopped without saying how the program ended.
    Lost,
    /// Lost while the daemon ran, and kept: it comes back
    /// as a fresh login shell when the daemon next starts. Until then it is
    /// listed, read-only, with its last screen; removing it, or no longer
    /// keeping it, means it never comes back.
    LostKept,
}
