//! A listing as one subscriber is told it:
//! which member is its own person and whom a checked end counts each as,
//! who ended or removed a terminal as it may be told them, and what that
//! person has seen of each terminal's agent.

use super::{Shape, TerminalFacts};
use crate::checked_end::{Asker, Connection, counted_as};
use crate::grant::Grant;
use crate::terminal::Person;
use std::collections::BTreeMap;
use yori_proto::{Fingerprint, MemberInfo, SessionInfo, TerminalInfo, TerminalState};

/// Member `id` of the session `shape` is is connection `conn`'s own person.
pub(super) fn is_you(shape: Option<&Shape>, id: u64, conn: u64, person: Person) -> bool {
    id == conn || shape.and_then(|s| s.persons.get(&id)) == Some(&person)
}

/// Who a listing is told to: a connection, the person it is (D26), and
/// its device's key's fingerprint (none on this machine's own socket).
#[derive(Clone, Copy)]
pub(super) struct Viewer {
    pub(super) conn: u64,
    pub(super) person: Person,
    pub(super) device: Option<Fingerprint>,
}

/// What a listing is personalised from as it is sent: the sessions' shapes,
/// the terminals' facts, this machine's name, and the time by this
/// machine's clock.
#[derive(Clone, Copy)]
pub(super) struct Told<'a> {
    pub(super) shapes: &'a BTreeMap<u64, Shape>,
    pub(super) facts: &'a BTreeMap<u64, TerminalFacts>,
    pub(super) machine: &'a str,
    /// Seconds since 1970.
    pub(super) now: u64,
}

/// Session `s`'s listing as `viewer` (with `grant`) is told it: each
/// member as [`personal_member`] has it, each terminal as
/// [`personal_terminal`] has it, and the role its grant gives it there now.
pub(super) fn personal_session(mut s: SessionInfo, log: Told<'_>, viewer: Viewer, grant: &Grant) -> SessionInfo {
    let shape = log.shapes.get(&s.id);
    for m in &mut s.members {
        personal_member(m, shape, log, viewer);
    }
    for t in &mut s.terminals {
        personal_terminal(t, log, viewer, grant);
    }
    s.role = grant.role_in(s.id);
    s
}

/// Member `m` of session `shape` as `viewer` is told it: marked `you`
/// where it is the viewer's own person and `this_connection` where it is
/// the viewer itself, and whom a checked end from the viewer counts it as.
pub(super) fn personal_member(m: &mut MemberInfo, shape: Option<&Shape>, log: Told<'_>, viewer: Viewer) {
    m.you = is_you(shape, m.id, viewer.conn, viewer.person);
    m.this_connection = m.id == viewer.conn;
    let person = shape.and_then(|s| s.persons.get(&m.id)).copied();
    let asker = Asker { conn: viewer.conn, person: viewer.person, machine: log.machine };
    m.counted_as = person
        .map(|person| counted_as(asker, &Connection { id: m.id, person, name: &m.name, fingerprint: m.fingerprint }));
}

/// `by`, as the log keeps someone who ended or removed a terminal (`you`:
/// they are this machine's owners), as `viewer` is told: marked `you`
/// and `this_device` where they are the viewer's own; to a member, this
/// machine's owners are this machine, with no device of theirs named.
pub(super) fn personal_person(by: &mut yori_proto::Person, viewer: Viewer, machine: &str) {
    let (owners, viewer_owns) = (by.you, viewer.person == Person::Owner);
    if owners && !viewer_owns {
        *by = yori_proto::Person { name: machine.to_string(), fingerprint: None, you: false, this_device: false };
        return;
    }
    by.this_device = by.fingerprint == viewer.device;
    by.you = if owners { viewer_owns } else { by.this_device };
}

/// Terminal `t`'s listing as `viewer` (with `grant`) is told it: who
/// started it marked `you` where that is their own person, who ended it
/// as [`personal_person`] has them, how long its agent's state has held
/// by the clock as it is sent, and, to an Owner of the machine only, the
/// ports its processes listen on. The log keeps when that state began in
/// `since` ([`crate::agent::Records::info`]); only what is sent says how
/// long.
pub(super) fn personal_terminal(t: &mut TerminalInfo, log: Told<'_>, viewer: Viewer, grant: &Grant) {
    let (facts, person) = (log.facts.get(&t.id), viewer.person);
    if grant.owns_machine()
        && let Some(f) = facts
    {
        t.ports.clone_from(&f.ports);
    }
    if let TerminalState::Exited { ended_by: Some(by), .. } = &mut t.state {
        personal_person(by, viewer, log.machine);
    }
    if let Some(by) = &mut t.started_by {
        by.you = facts.and_then(|f| f.starter) == Some(person);
    }
    if let Some(agent) = &mut t.agent {
        agent.since = crate::agent::held(agent.since, log.now);
        // Their own, never anyone else's.
        agent.seen = facts.and_then(|f| f.seen.get(&person)).copied().unwrap_or(0);
    }
}
