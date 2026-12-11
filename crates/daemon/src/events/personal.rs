//! A listing as one subscriber is told it:
//! which member is its own person, and what that person has seen of each
//! terminal's agent.

use super::{Shape, TerminalFacts};
use crate::grant::Grant;
use crate::terminal::Person;
use std::collections::BTreeMap;
use yori_proto::{SessionInfo, TerminalInfo};

/// Member `id` of the session `shape` is is connection `conn`'s own person.
pub(super) fn is_you(shape: Option<&Shape>, id: u64, conn: u64, person: Person) -> bool {
    id == conn || shape.and_then(|s| s.persons.get(&id)) == Some(&person)
}

/// What a listing is personalised from as it is sent: the sessions' shapes,
/// the terminals' facts, and the time by this machine's clock.
#[derive(Clone, Copy)]
pub(super) struct Told<'a> {
    pub(super) shapes: &'a BTreeMap<u64, Shape>,
    pub(super) facts: &'a BTreeMap<u64, TerminalFacts>,
    /// Seconds since 1970.
    pub(super) now: u64,
}

/// Session `s`'s listing as connection `conn` (person `person`, with
/// `grant`) is told it: each member of its own person
/// marked `you`, and the role its grant gives it there now; each terminal
/// as [`personal_terminal`] has it.
pub(super) fn personal_session(
    mut s: SessionInfo,
    log: Told<'_>,
    conn: u64,
    person: Person,
    grant: &Grant,
) -> SessionInfo {
    let shape = log.shapes.get(&s.id);
    for m in &mut s.members {
        m.you = is_you(shape, m.id, conn, person);
    }
    for t in &mut s.terminals {
        personal_terminal(t, log, person, grant);
    }
    s.role = grant.role_in(s.id);
    s
}

/// Terminal `t`'s listing as person `person` (with `grant`) is told it:
/// who started it marked `you` where that is their own person, how long its
/// agent's state has held, by the clock as it is sent, and, to an Owner of
/// the machine only, the ports its processes listen on. The log keeps when
/// that state began in `since` ([`crate::agent::Records::info`]); only
/// what is sent says how long.
pub(super) fn personal_terminal(t: &mut TerminalInfo, log: Told<'_>, person: Person, grant: &Grant) {
    let facts = log.facts.get(&t.id);
    if grant.owns_machine()
        && let Some(f) = facts
    {
        t.ports.clone_from(&f.ports);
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
