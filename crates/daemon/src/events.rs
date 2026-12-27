//! Events and snapshots: what a connection that
//! subscribes is told about the sessions it may see.
//!
//! The daemon's sessions and terminals tell the log what they are now
//! (each session's [`Shape`], each terminal's [`TerminalFacts`]), under the
//! lock that guards what they say, so for any one session or terminal they
//! arrive in the order it changed. The log turns them into the listing
//! clients see (a [`SessionInfo`] per session that has terminals), and each
//! difference that makes to it into one [`Change`] with the next `seq`. So
//! a snapshot (the listing now, and the `seq` it reflects) and the events
//! after it always agree: both are read and written under the log's lock,
//! which is taken last, after any session's or terminal's.
//!
//! The log keeps its last [`KEPT_EVENTS`] events, for a client resuming
//! from a `seq` on another connection, and queues at most as many for each
//! subscriber: one that falls further behind is sent `Missed` and a fresh
//! snapshot instead of a backlog.
//!
//! **Structure**: a session's structure is part of its
//! listing ([`Shape::structure`]), so it reaches only those who may see the
//! session, and a change to it is a [`Change::Structure`] like any other.
//! The machine's pins and groups ([`Events::pins`]) go only to an Owner of
//! the machine subscribed to every session: in its snapshot, then each
//! change as a [`Change::Pins`]. That the machines this home dials changed
//! ([`Events::machines`]) goes to every subscription of an
//! Owner of the machine, as a [`Change::Machines`] with nothing in it.
//!
//! **Numbering**: an Owner of the machine is told the
//! daemon's own `seq`, and resumes by it. A connection granted only some
//! sessions is told a numbering of its own subscription's (its snapshot at
//! 0, each event it is told one more), so it can't count changes in
//! sessions it can't see; it never resumes anyway.

mod changes;
mod event_log;
mod personal;
mod subscribe;
mod subscriber;

use crate::grant::Grant;
use crate::terminal::Person;
use event_log::Log;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
pub use subscribe::listed_first;
use yori_proto::{Change, Member, MemberInfo, Pins, SessionInfo, Structure, TerminalInfo};

/// How many queued events a subscriber's sender takes at once.
const BATCH: usize = 64;

/// The most that waits for one subscriber, weighed as [`weight`] does: a
/// session's structure is up to 64 KiB, so 1024 of them alone could hold 64 MiB
/// for one subscriber that stopped reading. Past it, it is sent `Missed` and a
/// fresh snapshot, as past [`KEPT_EVENTS`].
const QUEUED_BYTES: usize = 4 << 20;

/// The most the log keeps for resuming, weighed so: the oldest go first.
const KEPT_BYTES: usize = 8 << 20;

/// About what a change takes in memory: little for most, its tabs and
/// panes for a structure (one alone or in a session added), and its paths
/// for the pins.
fn weight(change: &Change) -> usize {
    fn structure(s: &Structure) -> usize {
        s.tabs.iter().map(|t| 16 + 24 * t.parts.len()).sum::<usize>()
    }
    64 + match change {
        Change::Structure { structure: s, .. } => structure(s),
        Change::SessionAdded(s) => structure(&s.structure) + 256 * (s.terminals.len() + s.members.len()),
        Change::Pins(p) => p.all().map(|pin| 24 + pin.path.len()).sum::<usize>() + 128 * p.pinned.len(),
        _ => 0,
    }
}

/// A session, as the daemon's sessions keep it: what its listing needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shape {
    pub id: u64,
    pub name: String,
    /// Where it comes in listings: in the order sessions were started.
    pub created: u64,
    /// Its members, by id.
    pub members: Vec<Member>,
    /// The person each member is (D26), by id: who is "you" to each
    /// subscriber.
    pub persons: BTreeMap<u64, Person>,
    /// Its terminals' ids, in start order.
    pub terminals: Vec<u64>,
    /// Its tabs and splits: none while it is solo.
    pub structure: Structure,
    /// A person other than this machine's owners has a role in it:
    /// [`SessionInfo::shared`].
    pub shared: bool,
}

/// A terminal as it is now: its listing, and who has it attached and
/// drives it, as the daemon tracks them today.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalFacts {
    pub info: TerminalInfo,
    /// The members attached to it.
    pub watching: Vec<u64>,
    /// The members driving it: every connection of the person who drives
    /// it (D26), in the order they connected.
    pub driving: Vec<u64>,
    /// The person who started it (D26), if the daemon knows: who is told
    /// they started it (`TerminalInfo::started_by`'s `you`).
    pub starter: Option<Person>,
    /// The highest of its agent's turns each person has seen: each subscriber
    /// is told only its own person's ([`personal_terminal`]), and a change to
    /// one person's is told only to that person's subscriptions
    /// ([`Events::terminal`]).
    pub seen: BTreeMap<Person, u64>,
    /// The TCP ports its processes listen on: told to the machine's
    /// Owners only, filled in as each is sent its listing
    /// ([`personal_terminal`]) and as [`Change::Ports`] when they change
    /// ([`Events::terminal`]); its `info` says none.
    pub ports: Vec<yori_proto::Port>,
}

/// What one member of a session watches and drives, from what its
/// terminals say: every terminal it has attached, and those it drives.
/// The one place the listing learns it (per-terminal control plugs in
/// here).
pub fn member_info(member: &Member, terminals: &[&TerminalFacts]) -> MemberInfo {
    let watching = terminals.iter().filter(|t| t.watching.contains(&member.id)).map(|t| t.info.id).collect();
    let driving = terminals.iter().filter(|t| t.driving.contains(&member.id)).map(|t| t.info.id).collect();
    MemberInfo {
        id: member.id,
        name: member.name.clone(),
        fingerprint: member.fingerprint,
        role: member.role,
        watching,
        driving,
        // Each subscriber's own (`Sub::personal`).
        you: false,
        counted_as: None,
        this_connection: false,
    }
}

/// The listing of a session: `None` while it has no terminals (it isn't
/// listed).
fn listing(shape: &Shape, facts: &BTreeMap<u64, TerminalFacts>) -> Option<SessionInfo> {
    let terminals: Vec<&TerminalFacts> = shape.terminals.iter().filter_map(|id| facts.get(id)).collect();
    if terminals.is_empty() {
        return None;
    }
    Some(SessionInfo {
        id: shape.id,
        name: shape.name.clone(),
        members: shape.members.iter().map(|m| member_info(m, &terminals)).collect(),
        terminals: terminals.iter().map(|t| t.info.clone()).collect(),
        structure: shape.structure.clone(),
        // Each subscriber's own (`Sub::personal`).
        role: None,
        shared: shape.shared,
    })
}

/// The changes that take a session's listing from `before` to `after`:
/// one per session, member or terminal that differs, then its structure if
/// that does (after the terminals, so a pane never names one not listed
/// yet). A session that goes has each of its terminals' removal told
/// first: a removal names who removed it.
fn diff(id: u64, before: Option<&SessionInfo>, after: Option<&SessionInfo>) -> Vec<Change> {
    let removed = |t: &TerminalInfo| Change::TerminalRemoved { session: id, terminal: t.id, by: None };
    let (before, after) = match (before, after) {
        (None, None) => return Vec::new(),
        (None, Some(a)) => return vec![Change::SessionAdded(a.clone())],
        (Some(b), None) => {
            return b.terminals.iter().map(removed).chain([Change::SessionRemoved { session: id }]).collect();
        }
        (Some(b), Some(a)) => (b, a),
    };
    let mut changes = Vec::new();
    for t in &before.terminals {
        if !after.terminals.iter().any(|a| a.id == t.id) {
            changes.push(removed(t));
        }
    }
    for t in &after.terminals {
        if before.terminals.iter().find(|b| b.id == t.id) != Some(t) {
            changes.push(Change::Terminal { session: id, terminal: t.clone() });
        }
    }
    for m in &before.members {
        if !after.members.iter().any(|a| a.id == m.id) {
            changes.push(Change::MemberLeft { session: id, member: m.id });
        }
    }
    for m in &after.members {
        if before.members.iter().find(|b| b.id == m.id) != Some(m) {
            changes.push(Change::Member { session: id, member: m.clone() });
        }
    }
    // Whether it is shared before its structure: going solo, a client keeps
    // the structure it had as its own before it is told it went.
    if before.shared != after.shared {
        changes.push(Change::Shared { session: id, shared: after.shared });
    }
    if before.structure != after.structure {
        changes.push(Change::Structure { session: id, structure: after.structure.clone() });
    }
    changes
}

/// The log of one daemon's events.
pub struct Events {
    log: Mutex<Log>,
}

/// Who subscribes: a connection, its grant, the person it is (D26), and
/// its device's key's fingerprint (none on this machine's own socket).
pub struct Subscriber {
    pub id: u64,
    pub grant: Grant,
    pub person: Person,
    pub device: Option<yori_proto::Fingerprint>,
    /// Its client reads a terminal's ports as they change
    /// ([`Change::Ports`]): its hello listed `ports`. An Owner's client
    /// that doesn't is told the terminal's listing in its place.
    pub reads_ports: bool,
    /// Its client reads microphone facts and `Happened::MicUsed` entries.
    pub reads_mic: bool,
}

/// How a subscription began.
#[derive(Debug, PartialEq, Eq)]
pub enum Begun {
    /// A snapshot, after `Missed` if it asked to resume and couldn't, with
    /// the machine's pins for an Owner of the machine.
    Snapshot { missed: bool, epoch: u64, seq: u64, sessions: Vec<SessionInfo>, pins: Option<Pins> },
    /// The events after the seq it asked for are queued: up to `seq`.
    Resumed { seq: u64 },
}

/// What a subscriber's sender sends next.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    Events(Vec<(u64, Change)>),
    /// `Missed`, then this snapshot.
    Missed {
        epoch: u64,
        seq: u64,
        sessions: Vec<SessionInfo>,
        pins: Option<Pins>,
    },
    /// `AccessChanged` (no seq): who has access changed.
    Access,
    /// `HistoryAdded` (no seq), each: session histories' new entries.
    History(Vec<(u64, yori_proto::HistoryEntry)>),
    /// Nothing yet: wait to be woken.
    Wait,
    /// The subscription was replaced or ended.
    Gone,
}

impl Default for Events {
    fn default() -> Events {
        Events {
            log: Mutex::new(Log {
                epoch: crate::session::random_id(),
                seq: 0,
                floor: 0,
                kept: VecDeque::new(),
                kept_bytes: 0,
                sealed: false,
                pending: 0,
                shapes: BTreeMap::new(),
                facts: BTreeMap::new(),
                shown: BTreeMap::new(),
                pins: Pins::default(),
                subs: BTreeMap::new(),
                machine: String::new(),
                removers: BTreeMap::new(),
            }),
        }
    }
}

impl Events {
    pub fn new() -> Arc<Events> {
        Arc::new(Events::default())
    }

    /// The log of the daemon of the machine called `machine`: a member is
    /// told its owners by that name.
    pub fn of_machine(machine: &str) -> Arc<Events> {
        let events = Events::default();
        events.log().machine = machine.to_string();
        Arc::new(events)
    }

    /// `by` (as the log keeps people: `you` for this machine's owners) is
    /// removing terminal `terminal`: its removal from its session's
    /// listing names them. Told by the session, as it lets the terminal go
    /// and before it lists it without: the removal's event takes it at
    /// once, so it is kept only between the two.
    pub fn removing(&self, terminal: u64, by: yori_proto::Person) {
        self.log().removers.insert(terminal, by);
    }

    /// How many removers are held for removals not yet listed.
    #[cfg(test)]
    pub(crate) fn removers_held(&self) -> usize {
        self.log().removers.len()
    }

    fn log(&self) -> std::sync::MutexGuard<'_, Log> {
        self.log.lock().unwrap()
    }

    /// A handover takes the epoch and the seq the next daemon carries on
    /// from: from now on no change gets a seq or reaches a subscriber (it
    /// would be one the next daemon numbers again), until [`Events::unseal`].
    pub fn seal(&self) -> (u64, u64) {
        let mut log = self.log();
        log.sealed = true;
        (log.epoch, log.seq)
    }

    /// The handover failed before its state was written: the changes
    /// since [`Events::seal`] are numbered but never sent; every subscriber
    /// is sent `Missed` and a fresh snapshot, and nobody resumes from
    /// before. The log carries on in its epoch.
    pub fn unseal(&self) {
        let mut log = self.log();
        log.sealed = false;
        log.skip_pending();
    }

    /// The handover failed after it may have written its epoch and seq for
    /// a next daemon (`restart.state` can't be trusted to be gone): the log
    /// carries on in a new epoch, so a daemon that starts from that file
    /// later (after a crash) never numbers this one's seqs again in the
    /// same epoch. What changed since the seal is never sent: every
    /// subscriber is sent `Missed` and a snapshot of the new epoch.
    pub fn unseal_in_new_epoch(&self) {
        let mut log = self.log();
        log.sealed = false;
        log.epoch = crate::session::random_id();
        log.skip_pending();
    }

    /// The epoch and the last event's seq.
    pub fn now(&self) -> (u64, u64) {
        let log = self.log();
        (log.epoch, log.seq)
    }

    /// This daemon carries on from one that handed over to it (a planned
    /// restart): its epoch, and seqs after `seq`. One more than that is
    /// taken at once, so nobody can resume from `seq` itself: what this
    /// daemon adopted may differ from what the last one listed then.
    pub fn carry_on(&self, epoch: u64, seq: u64) {
        let mut log = self.log();
        log.epoch = epoch;
        log.seq = log.seq.max(seq.saturating_add(1));
    }

    /// The daemon has started: clients resume only from here on, never
    /// from before it adopted what it has.
    pub fn settle(&self) {
        let mut log = self.log();
        log.kept.clear();
        log.kept_bytes = 0;
        log.floor = log.seq;
    }
}

#[cfg(test)]
mod tests;
