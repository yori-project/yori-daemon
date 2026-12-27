//! What a history entry records, each way, as the session's machine
//! decided it. The cases fall in groups (people coming, going and their
//! roles; invites; terminals and control of them; what agents do; the
//! history's own bounds and end), each read and said by its own function.
//! A person, a role or how control moved or an invite ended that can't be
//! read refuses the message, as everywhere else.

use super::super::access::{invite_end_of, wire_invite_end};
use super::super::areas::{Taken, first_taker};
use super::super::checked::required;
use super::super::control::{control_move_of, wire_control_move};
use super::super::listing::{conversation_of, wire_conversation};
use super::super::people::{maybe_person_of, person_of, role_of, wire_person, wire_role};
use crate::utf8_bytes::maybe_text_of_bytes;
use crate::wire::yori::client::m1 as wire;
use crate::{Happened, Person, Role};
use anyhow::{Context, Result, bail};
use wire::happened::What;
use wire::happened::{
    Control, Dropped, HelperStarted, InviteEnded, InviteMade, InviteUsed, Joined, Left, MicUsed, RoleChanged,
    TakenPrivate, TerminalAt, TerminalEnded, TerminalKept, TerminalRemoved, TerminalStarted, TypedInto,
};

/// Each group's reader, tried in turn: each takes its own cases and gives
/// the rest back. Every case is one group's: the golden tests sample each,
/// each way.
const READERS: [fn(What) -> Taken<Happened, What>; 5] = [people_of, invites_of, terminals_of, agents_of, kept_of];

/// Each group's sayer: the one whose case it is says it.
const SAYERS: [fn(&Happened) -> Option<What>; 5] = [wire_people, wire_invites, wire_terminals, wire_agents, wire_kept];

/// Why an entry can't be read when it says nothing happened: a later
/// release's case arrives as none, so the two can't be told apart.
pub(super) const NO_HAPPENED: &str = "what happened, missing or of a kind this release doesn't know";

/// What an entry records: none said (a later release's case, sent only to
/// a client that lists its capability) refuses the message.
pub(super) fn happened_of(happened: wire::Happened) -> Result<Happened> {
    let what = happened.what.context(NO_HAPPENED)?;
    match first_taker(what, READERS, |read, what| read(what)) {
        Taken::Mine(read) => read,
        Taken::Not(what) => bail!("a history entry no group of this release reads: {what:?}"),
    }
}

/// What an entry records, said by the group whose case it is.
pub(super) fn wire_happened(happened: &Happened) -> wire::Happened {
    wire::Happened { what: SAYERS.iter().find_map(|say| say(happened)) }
}

/// Someone came into the session, left it, or had their role there
/// changed.
fn people_of(what: What) -> Taken<Happened, What> {
    let read = match what {
        What::Joined(j) => {
            who(j.who).and_then(|who| Ok(Happened::Joined { who, role: role_of(j.role)?, invite: j.invite }))
        }
        What::Left(l) => who(l.who).map(|who| Happened::Left { who }),
        What::Role(r) => role_changed_of(r),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn role_changed_of(r: RoleChanged) -> Result<Happened> {
    let role = |number: Option<i32>| number.map(role_of).transpose();
    Ok(Happened::Role { who: who(r.who)?, was: role(r.was)?, now: role(r.now)?, by: maybe_person_of(r.by)? })
}

fn wire_people(happened: &Happened) -> Option<What> {
    let role = |r: &Option<Role>| r.map(|r| wire_role(r).into());
    Some(match happened {
        Happened::Joined { who, role, invite } => {
            What::Joined(Joined { who: Some(wire_person(who)), role: wire_role(*role).into(), invite: *invite })
        }
        Happened::Left { who } => What::Left(Left { who: Some(wire_person(who)) }),
        Happened::Role { who, was, now, by } => What::Role(RoleChanged {
            who: Some(wire_person(who)),
            was: role(was),
            now: role(now),
            by: by.as_ref().map(wire_person),
        }),
        _ => return None,
    })
}

/// An invite made, used, or ended unused.
fn invites_of(what: What) -> Taken<Happened, What> {
    let read = match what {
        What::InviteMade(i) => by(i.by).and_then(|by| {
            Ok(Happened::InviteMade { invite: i.invite, by, role: role_of(i.role)?, seconds: i.seconds })
        }),
        What::InviteUsed(i) => {
            by(i.by).and_then(|by| Ok(Happened::InviteUsed { invite: i.invite, by, role: role_of(i.role)? }))
        }
        What::InviteEnded(i) => invite_end_of(i.how.and_then(|o| o.how))
            .and_then(|how| Ok(Happened::InviteEnded { invite: i.invite, how, by: maybe_person_of(i.by)? })),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn wire_invites(happened: &Happened) -> Option<What> {
    Some(match happened {
        Happened::InviteMade { invite, by, role, seconds } => What::InviteMade(InviteMade {
            invite: *invite,
            by: Some(wire_person(by)),
            role: wire_role(*role).into(),
            seconds: *seconds,
        }),
        Happened::InviteUsed { invite, by, role } => {
            What::InviteUsed(InviteUsed { invite: *invite, by: Some(wire_person(by)), role: wire_role(*role).into() })
        }
        Happened::InviteEnded { invite, how, by } => What::InviteEnded(InviteEnded {
            invite: *invite,
            how: Some(wire::InviteOver { how: Some(wire_invite_end(how)) }),
            by: by.as_ref().map(wire_person),
        }),
        _ => return None,
    })
}

/// A terminal started, ended, lost, removed or kept, or control of it
/// moved.
fn terminals_of(what: What) -> Taken<Happened, What> {
    let read = match what {
        What::TerminalStarted(s) => started_of(s),
        What::TerminalEnded(e) => maybe_person_of(e.by).map(|by| Happened::TerminalEnded {
            terminal: e.terminal,
            address: e.address,
            code: e.code,
            by,
        }),
        What::TerminalLost(l) => Ok(Happened::TerminalLost { terminal: l.terminal, address: l.address }),
        What::TerminalRemoved(r) => {
            maybe_person_of(r.by).map(|by| Happened::TerminalRemoved { terminal: r.terminal, address: r.address, by })
        }
        What::TerminalKept(k) => {
            by(k.by).map(|by| Happened::TerminalKept { terminal: k.terminal, address: k.address, keep: k.keep, by })
        }
        What::Control(c) => required("how control moved", c.moved)
            .and_then(control_move_of)
            .map(|moved| Happened::Control { terminal: c.terminal, address: c.address, moved }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn started_of(s: TerminalStarted) -> Result<Happened> {
    Ok(Happened::TerminalStarted {
        terminal: s.terminal,
        address: s.address,
        by: maybe_person_of(s.by)?,
        command: s.command,
        conversation: s.conversation.map(conversation_of),
        folder: maybe_text_of_bytes("the folder it started in", s.folder)?,
    })
}

fn wire_terminals(happened: &Happened) -> Option<What> {
    Some(match happened {
        Happened::TerminalStarted { terminal, address, by, command, conversation, folder } => {
            What::TerminalStarted(TerminalStarted {
                terminal: *terminal,
                address: address.clone(),
                by: by.as_ref().map(wire_person),
                command: command.clone(),
                conversation: conversation.as_ref().map(wire_conversation),
                folder: folder.clone().map(String::into_bytes),
            })
        }
        Happened::TerminalEnded { terminal, address, code, by } => What::TerminalEnded(TerminalEnded {
            terminal: *terminal,
            address: address.clone(),
            code: *code,
            by: by.as_ref().map(wire_person),
        }),
        Happened::TerminalLost { terminal, address } => {
            What::TerminalLost(TerminalAt { terminal: *terminal, address: address.clone() })
        }
        Happened::TerminalRemoved { terminal, address, by } => What::TerminalRemoved(TerminalRemoved {
            terminal: *terminal,
            address: address.clone(),
            by: by.as_ref().map(wire_person),
        }),
        Happened::TerminalKept { terminal, address, keep, by } => What::TerminalKept(TerminalKept {
            terminal: *terminal,
            address: address.clone(),
            keep: *keep,
            by: Some(wire_person(by)),
        }),
        Happened::Control { terminal, address, moved } => What::Control(Control {
            terminal: *terminal,
            address: address.clone(),
            moved: Some(wire_control_move(moved)),
        }),
        _ => return None,
    })
}

/// What agents and owners do with terminals: a helper started, typing as
/// an agent does, a terminal taken private.
fn agents_of(what: What) -> Taken<Happened, What> {
    let read = match what {
        What::HelperStarted(h) => by(h.by).map(|by| Happened::HelperStarted {
            terminal: h.terminal,
            address: h.address,
            parent: h.parent,
            parent_address: h.parent_address,
            by,
        }),
        What::TypedInto(t) => typed_into_of(t),
        What::TakenPrivate(t) => {
            by(t.by).map(|by| Happened::TakenPrivate { terminal: t.terminal, address: t.address, to: t.to, by })
        }
        What::MicUsed(m) => by(m.by).map(|by| Happened::MicUsed {
            terminal: m.terminal,
            address: m.address,
            by,
            times: m.times,
            last: m.last,
        }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn typed_into_of(t: TypedInto) -> Result<Happened> {
    Ok(Happened::TypedInto {
        terminal: t.terminal,
        address: t.address,
        by: by(t.by)?,
        from: t.from,
        from_address: t.from_address,
        times: t.times,
        last: t.last,
    })
}

fn wire_agents(happened: &Happened) -> Option<What> {
    Some(match happened {
        Happened::HelperStarted { terminal, address, parent, parent_address, by } => {
            What::HelperStarted(HelperStarted {
                terminal: *terminal,
                address: address.clone(),
                parent: *parent,
                parent_address: parent_address.clone(),
                by: Some(wire_person(by)),
            })
        }
        Happened::TypedInto { terminal, address, by, from, from_address, times, last } => What::TypedInto(TypedInto {
            terminal: *terminal,
            address: address.clone(),
            by: Some(wire_person(by)),
            from: *from,
            from_address: from_address.clone(),
            times: *times,
            last: *last,
        }),
        Happened::TakenPrivate { terminal, address, to, by } => What::TakenPrivate(TakenPrivate {
            terminal: *terminal,
            address: address.clone(),
            to: to.clone(),
            by: Some(wire_person(by)),
        }),
        Happened::MicUsed { terminal, address, by, times, last } => What::MicUsed(MicUsed {
            terminal: *terminal,
            address: address.clone(),
            by: Some(wire_person(by)),
            times: *times,
            last: *last,
        }),
        _ => return None,
    })
}

/// The history's own: entries dropped to keep its bounds, typing entries
/// dropped, and its session's end.
fn kept_of(what: What) -> Taken<Happened, What> {
    let read = match what {
        What::Dropped(d) => Happened::Dropped { entries: d.entries },
        What::TypingDropped(d) => Happened::TypingDropped { entries: d.entries },
        What::SessionEnded(_) => Happened::SessionEnded,
        other => return Taken::Not(other),
    };
    Taken::Mine(Ok(read))
}

fn wire_kept(happened: &Happened) -> Option<What> {
    Some(match happened {
        Happened::Dropped { entries } => What::Dropped(Dropped { entries: *entries }),
        Happened::TypingDropped { entries } => What::TypingDropped(Dropped { entries: *entries }),
        Happened::SessionEnded => What::SessionEnded(wire::Nothing {}),
        _ => return None,
    })
}

/// The person an entry is about, which it requires.
fn who(person: Option<wire::Person>) -> Result<Person> {
    person_of(required("who it was", person)?)
}

/// The person who did what an entry records, which it requires.
fn by(person: Option<wire::Person>) -> Result<Person> {
    person_of(required("who did it", person)?)
}
