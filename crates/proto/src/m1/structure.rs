//! The structure documents, each way: a shared session's tabs in its
//! listing and the machine's pins in an Owner's snapshot, their changes,
//! the edits that ask to change them, and moving a terminal to a private
//! session, with the change that tells it.

mod documents;
mod edits;

use super::areas::{Area, Taken};
use super::checked::required;
use super::people::{person_of, wire_person};
use crate::wire::yori::client::m1 as wire;
use crate::{Change, ClientMsg, Pins, ServerMsg, SessionInfo};
use anyhow::Result;
use documents::{pins_of, structure_of, wire_pins, wire_structure};
use edits::{arrange_of, pin_edit_of, wire_arrange, wire_pin_edit};
use wire::change::Change as Case;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

// Every hook this release has is used here; `..Area::BARE` still ends it,
// as each area's does, so a hook added later needs no edit to this one.
#[allow(clippy::needless_update)]
pub(super) const AREA: Area = Area {
    asked,
    ask,
    told,
    tell,
    change,
    wire_change,
    session_parts,
    wire_session_parts,
    snapshot_parts,
    wire_snapshot_parts,
    #[cfg(test)]
    carries: super::areas::Carries { requests: &["Arrange", "EditPins", "MovePrivate"], to_clients: &["MovedPrivate"] },
    ..Area::BARE
};

fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    let read = match case {
        ToDaemon::Arrange(a) => arrange_of(a.edit).map(|edit| ClientMsg::Arrange { id, session: a.session, edit }),
        ToDaemon::EditPins(e) => pin_edit_of(e.edit).map(|edit| ClientMsg::EditPins { id, edit }),
        ToDaemon::MovePrivate(m) => Ok(ClientMsg::MovePrivate { id, terminal: m.terminal }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    Some(match msg {
        ClientMsg::Arrange { session, edit, .. } => {
            ToDaemon::Arrange(wire::Arrange { session: session.clone(), edit: Some(wire_arrange(edit)) })
        }
        ClientMsg::EditPins { edit, .. } => ToDaemon::EditPins(wire::EditPins { edit: Some(wire_pin_edit(edit)) }),
        ClientMsg::MovePrivate { terminal, .. } => {
            ToDaemon::MovePrivate(wire::MovePrivate { terminal: terminal.clone() })
        }
        _ => return None,
    })
}

fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    match case {
        FromDaemon::MovedPrivate(m) => {
            Taken::Mine(Ok(ServerMsg::MovedPrivate { id, session: m.session, terminal: m.terminal }))
        }
        other => Taken::Not(other),
    }
}

fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    match msg {
        ServerMsg::MovedPrivate { session, terminal, .. } => {
            Some(FromDaemon::MovedPrivate(wire::MovedPrivate { session: *session, terminal: terminal.clone() }))
        }
        _ => None,
    }
}

fn change(change: Case) -> Taken<Change, Case> {
    let read = match change {
        Case::Structure(s) => required("the session's structure", s.structure)
            .and_then(structure_of)
            .map(|structure| Change::Structure { session: s.session, structure }),
        Case::Pins(p) => pins_of(p).map(Change::Pins),
        Case::TakenPrivate(t) => required("who took the terminal", t.by)
            .and_then(person_of)
            .map(|by| Change::TakenPrivate { session: t.session, terminal: t.terminal, by, to: t.to }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn wire_change(change: &Change) -> Option<Case> {
    Some(match change {
        Change::Structure { session, structure } => {
            Case::Structure(wire::SessionStructure { session: *session, structure: Some(wire_structure(structure)) })
        }
        Change::Pins(pins) => Case::Pins(wire_pins(pins)),
        Change::TakenPrivate { session, terminal, by, to } => Case::TakenPrivate(wire::TakenPrivate {
            session: *session,
            terminal: *terminal,
            by: Some(wire_person(by)),
            to: *to,
        }),
        _ => return None,
    })
}

/// A listed session's tabs, which every daemon of major 1 says.
fn session_parts(wire: &wire::SessionInfo, session: &mut SessionInfo) -> Result<()> {
    session.structure = structure_of(required("the session's structure", wire.structure.clone())?)?;
    Ok(())
}

fn wire_session_parts(session: &SessionInfo, wire: &mut wire::SessionInfo) {
    wire.structure = Some(wire_structure(&session.structure));
}

/// The machine's pins beside a snapshot's sessions: none but for an Owner
/// of the machine subscribed to every session.
fn snapshot_parts(wire: &wire::Snapshot, pins: &mut Option<Pins>) -> Result<()> {
    *pins = wire.pins.clone().map(pins_of).transpose()?;
    Ok(())
}

fn wire_snapshot_parts(pins: &Option<Pins>, wire: &mut wire::Snapshot) {
    wire.pins = pins.as_ref().map(wire_pins);
}
