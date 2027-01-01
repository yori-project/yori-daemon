//! The areas of major 1's messages, each in modules of its own, and the
//! one list that registers them: a frame's case of its envelope's `oneof`
//! is offered to each area in turn, and so is each of Yori's own messages
//! to be said, until one takes it. So are an event's change, and the
//! parts of a listed session and of a snapshot that an area carries in
//! messages another area owns (a session's tabs, a machine's pins).
//!
//! **Adding an area**: its messages' schemas in `proto/yori/client/m1/`
//! (its cases in the envelope's `oneof`, in its block of numbers, and its
//! changes in `Change`'s), a module of its conversions with an [`Area`]
//! (starting from [`Area::BARE`] for the hooks it has no use for), and one
//! line in [`AREAS`].

use super::{access, answers, channel, control, handover, sessions, status, terminals};
use crate::wire::yori::client::m1 as wire;
use crate::{Change, ClientMsg, Pins, ServerMsg, SessionInfo};
use anyhow::{Result, bail};
use wire::change::Change as ChangeCase;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

/// Every area of major 1, one a line: an area added is a line of its own,
/// which no other area's change touches.
#[rustfmt::skip]
const AREAS: &[Area] = &[
    super::agent_handover::AREA,
    answers::AREA,
    sessions::AREA,
    terminals::AREA,
    channel::AREA,
    control::AREA,
    status::AREA,
    super::chat::AREA,
    super::structure::AREA,
    access::AREA,
    handover::AREA,
    super::history::AREA,
    super::orchestration::AREA,
    super::worktrees::AREA,
    super::files::AREA,
    super::updates::AREA,
    super::leaving::AREA,
    super::forwards::AREA,
    super::ports::AREA,
    super::agent_tools::AREA,
    super::app_bridge::AREA,
    super::browser::AREA,
    super::mic::AREA,
    super::setup::AREA,
    super::sandbox::AREA,
];

/// One area's messages each way, as Yori's own types and back. Each
/// function takes what is its area's and gives anything else back.
pub(super) struct Area {
    /// The answer to a request of the area's that it refuses before
    /// reading it, with the envelope's id: one past a bound its type sets
    /// (more items than may be given), refused as the area's own value.
    pub(super) answered: fn(u64, &ToDaemon) -> Option<ServerMsg>,
    /// A request (or a terminal channel's message) of the area's, read with
    /// the envelope's id, and checked.
    pub(super) asked: fn(u64, ToDaemon) -> Taken<ClientMsg, ToDaemon>,
    /// A client's message of the area's as its case.
    pub(super) ask: fn(&ClientMsg) -> Option<ToDaemon>,
    /// A daemon's message of the area's, read with the envelope's id, and
    /// checked.
    pub(super) told: fn(u64, FromDaemon) -> Taken<ServerMsg, FromDaemon>,
    /// A daemon's message of the area's as its case.
    pub(super) tell: fn(&ServerMsg) -> Option<FromDaemon>,
    /// A change of the area's, read from an event, and checked.
    pub(super) change: fn(ChangeCase) -> Taken<Change, ChangeCase>,
    /// A change of the area's as its case.
    pub(super) wire_change: fn(&Change) -> Option<ChangeCase>,
    /// What the area carries of a listed session, read into it.
    pub(super) session_parts: fn(&wire::SessionInfo, &mut SessionInfo) -> Result<()>,
    /// What the area carries of a listed session, said.
    pub(super) wire_session_parts: fn(&SessionInfo, &mut wire::SessionInfo),
    /// What the area carries of a snapshot beside its sessions, read.
    pub(super) snapshot_parts: fn(&wire::Snapshot, &mut Option<Pins>) -> Result<()>,
    /// What the area carries of a snapshot beside its sessions, said.
    pub(super) wire_snapshot_parts: fn(&Option<Pins>, &mut wire::Snapshot),
    /// The names of Yori's own messages the area carries, for the tests
    /// that sample every one.
    #[cfg(test)]
    pub(super) carries: Carries,
}

impl Area {
    /// An area of no messages, changes or parts: each area's own starts
    /// from it, for the hooks it has no use for.
    pub(super) const BARE: Area = Area {
        answered: |_, _| None,
        asked: |_, case| Taken::Not(case),
        ask: |_| None,
        told: |_, case| Taken::Not(case),
        tell: |_| None,
        change: Taken::Not,
        wire_change: |_| None,
        session_parts: |_, _| Ok(()),
        wire_session_parts: |_, _| {},
        snapshot_parts: |_, _| Ok(()),
        wire_snapshot_parts: |_, _| {},
        #[cfg(test)]
        carries: Carries { requests: &[], to_clients: &[] },
    };
}

/// The names of the variants of `ClientMsg` and of `ServerMsg` an area
/// carries.
#[cfg(test)]
pub(super) struct Carries {
    pub(super) requests: &'static [&'static str],
    pub(super) to_clients: &'static [&'static str],
}

/// What an area made of a case: its own message (or why the case is
/// refused), or the case given back, not its.
pub(super) enum Taken<Own, Case> {
    Mine(Result<Own>),
    Not(Case),
}

/// The answer an area gives the request `case`, with the envelope's `id`,
/// before reading it, if it refuses it so.
pub(super) fn answered(id: u64, case: &ToDaemon) -> Option<ServerMsg> {
    AREAS.iter().find_map(|area| (area.answered)(id, case))
}

/// The client message `case`, with the envelope's `id`, as the area that
/// takes it reads it.
pub(super) fn asked(id: u64, case: ToDaemon) -> Result<ClientMsg> {
    by_areas(case, |area, case| (area.asked)(id, case))
}

/// `msg` as its case, if an area of major 1 carries it.
pub(super) fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    AREAS.iter().find_map(|area| (area.ask)(msg))
}

/// The daemon message `case`, with the envelope's `id`, as the area that
/// takes it reads it.
pub(super) fn told(id: u64, case: FromDaemon) -> Result<ServerMsg> {
    by_areas(case, |area, case| (area.told)(id, case))
}

/// `msg` as its case, if an area of major 1 carries it.
pub(super) fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    AREAS.iter().find_map(|area| (area.tell)(msg))
}

/// An event's change `case`, as the area that takes it reads it.
pub(super) fn change(case: ChangeCase) -> Result<Change> {
    by_areas(case, |area, case| (area.change)(case))
}

/// `change` as its case, if an area of major 1 carries it.
pub(super) fn wire_change(change: &Change) -> Option<ChangeCase> {
    AREAS.iter().find_map(|area| (area.wire_change)(change))
}

/// Each area's parts of the listed session `wire`, read into `session`.
pub(super) fn session_parts(wire: &wire::SessionInfo, session: &mut SessionInfo) -> Result<()> {
    AREAS.iter().try_for_each(|area| (area.session_parts)(wire, session))
}

/// Each area's parts of `session`, said in `wire`.
pub(super) fn wire_session_parts(session: &SessionInfo, wire: &mut wire::SessionInfo) {
    AREAS.iter().for_each(|area| (area.wire_session_parts)(session, wire));
}

/// Each area's parts of the snapshot `wire` beside its sessions.
pub(super) fn snapshot_parts(wire: &wire::Snapshot, pins: &mut Option<Pins>) -> Result<()> {
    AREAS.iter().try_for_each(|area| (area.snapshot_parts)(wire, pins))
}

/// Each area's parts of a snapshot beside its sessions, said in `wire`.
pub(super) fn wire_snapshot_parts(pins: &Option<Pins>, wire: &mut wire::Snapshot) {
    AREAS.iter().for_each(|area| (area.wire_snapshot_parts)(pins, wire));
}

/// The names of every message major 1 carries: requests, then messages to
/// a client.
#[cfg(test)]
pub(super) fn carried() -> (Vec<&'static str>, Vec<&'static str>) {
    let all = |pick: fn(&Carries) -> &'static [&'static str]| AREAS.iter().flat_map(move |a| pick(&a.carries)).copied();
    (all(|c| c.requests).collect(), all(|c| c.to_clients).collect())
}

/// `case` as the first area that takes it reads it.
fn by_areas<Own, Case>(case: Case, take: impl Fn(&Area, Case) -> Taken<Own, Case>) -> Result<Own> {
    match first_taker(case, AREAS, take) {
        Taken::Mine(read) => read,
        Taken::Not(_) => bail!("no area of this release reads that message"),
    }
}

/// `case` as the first of `takers` that takes it reads it, or given back
/// when none does: the areas, or the parts of one.
pub(super) fn first_taker<Taker, Own, Case>(
    case: Case,
    takers: impl IntoIterator<Item = Taker>,
    take: impl Fn(Taker, Case) -> Taken<Own, Case>,
) -> Taken<Own, Case> {
    let mut case = case;
    for taker in takers {
        match take(taker, case) {
            Taken::Not(other) => case = other,
            mine => return mine,
        }
    }
    Taken::Not(case)
}
