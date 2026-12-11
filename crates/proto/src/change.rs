//! The changes to a snapshot's sessions that events carry.

use crate::{
    MemberInfo, PRIVATE_MOVE_SINCE, Person, Pins, Port, Role, SHARED_SINCE, SessionInfo, Structure, TELLS_SINCE,
    TerminalInfo,
};
use serde::{Deserialize, Serialize};

/// Where a client got to, to resume from on another connection: the
/// daemon's epoch and the `seq` of the last event it applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resume {
    pub epoch: u64,
    pub seq: u64,
}

/// One change to the sessions a `Snapshot` holds, in an `Event`. Each says
/// how a session, a member or a terminal is now, whole: a client replaces
/// what it had. Terminal bytes are never events.
// A terminal's listing is the big one (its agent fields grew it); boxing
// it would change every match on a change, in every crate, for a value
// that lives only while it is applied or sent.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Change {
    /// A session this connection may see is listed now (its first terminal
    /// started, or the connection was let see it), as it is. It goes after
    /// the sessions the client has.
    SessionAdded(SessionInfo),
    /// It has no terminals left: it is gone, with everything in it.
    SessionRemoved { session: u64 },
    /// A member joined the session, or what it watches or drives changed.
    Member { session: u64, member: MemberInfo },
    /// A member left (`Leave`, or hung up).
    MemberLeft { session: u64, member: u64 },
    /// A terminal started in the session, or one of its fields changed
    /// (its size, title, folder, state, approximate screen, process cap).
    /// Terminals are listed by number.
    Terminal { session: u64, terminal: TerminalInfo },
    /// The terminal left the list: it was removed once it had exited
    /// (`Remove`, or the oldest of more than [`MAX_EXITED`](crate::MAX_EXITED) exited ones in
    /// its session), or it was lost (its state said so first).
    TerminalRemoved { session: u64, terminal: u64 },
    /// The session's structure is this now, whole: an
    /// edit was applied, or a pane went with its terminal.
    Structure { session: u64, structure: Structure },
    /// The machine's pins and groups are these now, whole: only to a
    /// subscription that was sent them in its snapshot.
    Pins(Pins),
    /// The machines this home dials changed: one was added,
    /// removed or renamed, its addresses changed, or what it said when it
    /// refused this home was kept or cleared. Nothing of them comes with
    /// it: a client that shows them asks `Machines` again. Only to a
    /// subscription of an Owner of the machine (the grant `Machines`
    /// answers).
    Machines,
    /// The role this subscriber's grant gives it in `session` is `role`
    /// now: its listing's [`SessionInfo::role`]. Only to
    /// that subscriber, in 20 or later, and never kept in the daemon's
    /// numbered log: a member's subscription numbers its own events, so nobody
    /// else sees a gap for it, and an Owner of the machine (numbered by the
    /// daemon) is never sent one (its role is Owner everywhere).
    Role { session: u64, role: Role },
    /// Whether `session` is shared changed: [`SessionInfo::
    /// shared`] is `shared` now. Becoming shared, its structure has no tabs
    /// until an Owner's device gives it its first ([`Arrange::Begin`](crate::Arrange::Begin));
    /// going solo, its structure is dropped (a [`Change::Structure`] with
    /// no tabs follows), each device keeping its own copy. [`SHARED_SINCE`]:
    /// never sent to an older subscriber.
    Shared { session: u64, shared: bool },
    /// Terminal `terminal` left `session`: `by`, an Owner of it, took it
    /// into a private session of their own, in place of a
    /// [`Change::TerminalRemoved`]. `to` is that session's id for a
    /// subscriber who may see it (it is listed first, by a
    /// `SessionAdded`). Sent only to them: anyone else is told
    /// `TerminalRemoved`, nobody named (`None` is read from a daemon built
    /// before that).
    TakenPrivate { session: u64, terminal: u64, by: Person, to: Option<u64> },
    /// The TCP ports terminal `terminal`'s programs listen on are `ports`
    /// now, whole ([`TerminalInfo::ports`]): only to a subscription of an
    /// Owner of the machine, numbered by the daemon's own seq, as
    /// [`Change::Machines`] is. Major 1's alone: legacy can't say it.
    #[serde(skip_serializing)]
    Ports { session: u64, terminal: u64, ports: Vec<Port> },
}

impl Change {
    /// The session it is about: `None` for the machine's pins and the
    /// machines this home dials.
    pub fn session(&self) -> Option<u64> {
        match self {
            Change::SessionAdded(s) => Some(s.id),
            Change::SessionRemoved { session }
            | Change::Member { session, .. }
            | Change::MemberLeft { session, .. }
            | Change::Terminal { session, .. }
            | Change::TerminalRemoved { session, .. }
            | Change::Structure { session, .. }
            | Change::Role { session, .. }
            | Change::Shared { session, .. }
            | Change::TakenPrivate { session, .. }
            | Change::Ports { session, .. } => Some(*session),
            Change::Pins(_) | Change::Machines => None,
        }
    }

    /// The version that added it ([`ServerMsg::since`](crate::ServerMsg::since)).
    pub fn since(&self) -> u32 {
        match self {
            Change::Role { .. } => TELLS_SINCE,
            Change::Shared { .. } => SHARED_SINCE,
            Change::TakenPrivate { .. } => PRIVATE_MOVE_SINCE,
            _ => 0,
        }
    }

    /// Apply it to `pins` (a client's copy of a `Snapshot`'s): only
    /// [`Change::Pins`] changes them.
    pub fn apply_pins(&self, pins: &mut Option<Pins>) {
        if let Change::Pins(now) = self {
            *pins = Some(now.clone());
        }
    }

    /// Apply it to `sessions` (a client's copy of a `Snapshot`), as the
    /// daemon's own listing changed. Applying a change twice changes
    /// nothing more.
    pub fn apply(&self, sessions: &mut Vec<SessionInfo>) {
        let find = |sessions: &[SessionInfo], id: u64| sessions.iter().position(|s| s.id == id);
        match self {
            Change::SessionAdded(s) => match find(sessions, s.id) {
                Some(i) => sessions[i] = s.clone(),
                None => sessions.push(s.clone()),
            },
            Change::SessionRemoved { session } => sessions.retain(|s| s.id != *session),
            Change::Member { session, member } => {
                if let Some(i) = find(sessions, *session) {
                    put_member(&mut sessions[i].members, member);
                }
            }
            Change::MemberLeft { session, member } => {
                if let Some(i) = find(sessions, *session) {
                    sessions[i].members.retain(|m| m.id != *member);
                }
            }
            Change::Terminal { session, terminal } => {
                if let Some(i) = find(sessions, *session) {
                    put_terminal(&mut sessions[i].terminals, terminal);
                }
            }
            Change::TerminalRemoved { session, terminal } | Change::TakenPrivate { session, terminal, .. } => {
                if let Some(i) = find(sessions, *session) {
                    sessions[i].terminals.retain(|t| t.id != *terminal);
                }
            }
            Change::Structure { session, structure } => {
                if let Some(i) = find(sessions, *session) {
                    sessions[i].structure = structure.clone();
                }
            }
            Change::Role { session, role } => {
                if let Some(i) = find(sessions, *session) {
                    sessions[i].role = Some(*role);
                }
            }
            Change::Shared { session, shared } => {
                if let Some(i) = find(sessions, *session) {
                    sessions[i].shared = *shared;
                }
            }
            Change::Ports { session, terminal, ports } => {
                if let Some(t) = terminal_in(sessions, *session, *terminal) {
                    t.ports.clone_from(ports);
                }
            }
            // Not a session's: [`Change::apply_pins`]; the machines, and
            // who has access, are asked for again (`Machines`, `Trust`).
            Change::Pins(_) | Change::Machines => {}
        }
    }
}

/// Terminal `terminal` of session `session` in `sessions`, if it is listed.
fn terminal_in(sessions: &mut [SessionInfo], session: u64, terminal: u64) -> Option<&mut TerminalInfo> {
    let s = sessions.iter_mut().find(|s| s.id == session)?;
    s.terminals.iter_mut().find(|t| t.id == terminal)
}

/// `member` in place of the one with its id, or else among `members` in
/// the order of their ids.
fn put_member(members: &mut Vec<MemberInfo>, member: &MemberInfo) {
    match members.iter().position(|m| m.id == member.id) {
        Some(j) => members[j] = member.clone(),
        None => {
            let at = members.iter().position(|m| m.id > member.id).unwrap_or(members.len());
            members.insert(at, member.clone());
        }
    }
}

/// `terminal` in place of the one with its id, or else among `terminals`
/// in the order of their numbers.
fn put_terminal(terminals: &mut Vec<TerminalInfo>, terminal: &TerminalInfo) {
    match terminals.iter().position(|t| t.id == terminal.id) {
        Some(j) => terminals[j] = terminal.clone(),
        None => {
            let at = terminals.iter().position(|t| t.number > terminal.number).unwrap_or(terminals.len());
            terminals.insert(at, terminal.clone());
        }
    }
}
