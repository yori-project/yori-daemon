//! Yori's own history entry as its file holds it.

use crate::wire::yori::files::m1 as files;
use control_move::control_how::{self, How};
use files::history_entry;
use happened::control::{self, control_move};
use happened::invite_ended::{self, invite_end::How as Ended};
use happened::terminal_started;
use history_entry::happened::{self, What};
use yori_proto::{ControlHow, ControlMove, Conversation, Happened, HistoryEntry, InviteEnd, Person, Role};

pub(super) fn entry(entry: &HistoryEntry) -> files::HistoryEntry {
    let what = Some(history_entry::Happened { what: Some(what(&entry.what)) });
    files::HistoryEntry { number: entry.number, at: entry.at, what }
}

fn what(what: &Happened) -> What {
    match what {
        Happened::Joined { .. }
        | Happened::Left { .. }
        | Happened::Role { .. }
        | Happened::InviteMade { .. }
        | Happened::InviteUsed { .. }
        | Happened::InviteEnded { .. } => people(what),
        Happened::Control { .. }
        | Happened::TerminalStarted { .. }
        | Happened::TerminalEnded { .. }
        | Happened::TerminalLost { .. }
        | Happened::TerminalRemoved { .. }
        | Happened::TerminalKept { .. }
        | Happened::HelperStarted { .. }
        | Happened::TakenPrivate { .. }
        | Happened::MicUsed { .. } => terminals(what),
        Happened::Dropped { .. }
        | Happened::SessionEnded
        | Happened::TypedInto { .. }
        | Happened::TypingDropped { .. } => notes(what),
    }
}

/// People coming, going and changing role, and invites.
fn people(what: &Happened) -> What {
    match what {
        Happened::Joined { who, role, invite } => {
            What::Joined(happened::Joined { who: Some(person(who)), role: self::role(*role), invite: *invite })
        }
        Happened::Left { who } => What::Left(happened::Left { who: Some(person(who)) }),
        Happened::Role { who, was, now, by } => What::Role(happened::RoleChanged {
            who: Some(person(who)),
            was: was.map(role),
            now: now.map(role),
            by: by.as_ref().map(person),
        }),
        Happened::InviteMade { invite, by, role, seconds } => What::InviteMade(happened::InviteMade {
            invite: *invite,
            by: Some(person(by)),
            role: self::role(*role),
            seconds: *seconds,
        }),
        Happened::InviteUsed { invite, by, role } => {
            What::InviteUsed(happened::InviteUsed { invite: *invite, by: Some(person(by)), role: self::role(*role) })
        }
        Happened::InviteEnded { invite, how, by } => What::InviteEnded(happened::InviteEnded {
            invite: *invite,
            how: Some(invite_ended::InviteEnd { how: Some(invite_end(how)) }),
            by: by.as_ref().map(person),
        }),
        _ => unreachable!("only people's and invites' entries come here"),
    }
}

/// What happened to terminals.
fn terminals(what: &Happened) -> What {
    match what {
        Happened::Control { terminal, address, moved } => What::Control(happened::Control {
            terminal: *terminal,
            address: address.clone(),
            moved: Some(control(moved)),
        }),
        Happened::TerminalStarted { terminal, address, by, command, conversation, folder } => {
            What::TerminalStarted(happened::TerminalStarted {
                terminal: *terminal,
                address: address.clone(),
                by: by.as_ref().map(person),
                command: command.clone(),
                conversation: conversation.as_ref().map(self::conversation),
                folder: folder.clone().map(String::into_bytes),
            })
        }
        Happened::TerminalEnded { terminal, address, code, by } => What::TerminalEnded(happened::TerminalEnded {
            terminal: *terminal,
            address: address.clone(),
            code: *code,
            by: by.as_ref().map(person),
        }),
        Happened::TerminalLost { terminal, address } => {
            What::TerminalLost(happened::TerminalAt { terminal: *terminal, address: address.clone() })
        }
        Happened::TerminalRemoved { terminal, address, by } => What::TerminalRemoved(happened::TerminalRemoved {
            terminal: *terminal,
            address: address.clone(),
            by: by.as_ref().map(person),
        }),
        Happened::TerminalKept { terminal, address, keep, by } => What::TerminalKept(happened::TerminalKept {
            terminal: *terminal,
            address: address.clone(),
            keep: *keep,
            by: Some(person(by)),
        }),
        Happened::HelperStarted { .. } | Happened::TakenPrivate { .. } | Happened::MicUsed { .. } => helpers(what),
        _ => unreachable!("only terminals' entries come here"),
    }
}

/// A helper started, and a terminal taken private.
fn helpers(what: &Happened) -> What {
    match what {
        Happened::HelperStarted { terminal, address, parent, parent_address, by } => {
            What::HelperStarted(happened::HelperStarted {
                terminal: *terminal,
                address: address.clone(),
                parent: *parent,
                parent_address: parent_address.clone(),
                by: Some(person(by)),
            })
        }
        Happened::TakenPrivate { terminal, address, to, by } => What::TakenPrivate(happened::TakenPrivate {
            terminal: *terminal,
            address: address.clone(),
            to: to.clone(),
            by: Some(person(by)),
        }),
        Happened::MicUsed { terminal, address, by, times, last } => What::MicUsed(happened::MicUsed {
            terminal: *terminal,
            address: address.clone(),
            by: Some(person(by)),
            times: *times,
            last: *last,
        }),
        _ => unreachable!("only helpers', private moves', and mic entries come here"),
    }
}

/// Notes of what went, a session's end, and typing.
fn notes(what: &Happened) -> What {
    match what {
        Happened::Dropped { entries } => What::Dropped(happened::Dropped { entries: *entries }),
        Happened::SessionEnded => What::SessionEnded(history_entry::Plain {}),
        Happened::TypedInto { terminal, address, by, from, from_address, times, last } => {
            What::TypedInto(happened::TypedInto {
                terminal: *terminal,
                address: address.clone(),
                by: Some(person(by)),
                from: *from,
                from_address: from_address.clone(),
                times: *times,
                last: *last,
            })
        }
        Happened::TypingDropped { entries } => What::TypingDropped(happened::Dropped { entries: *entries }),
        _ => unreachable!("only notes and typing come here"),
    }
}

fn person(person: &Person) -> history_entry::Person {
    let fingerprint = person.fingerprint.map(|f| f.0.to_vec());
    history_entry::Person { name: person.name.clone(), fingerprint, you: person.you }
}

fn role(role: Role) -> i32 {
    let role = match role {
        Role::Viewer => history_entry::Role::Viewer,
        Role::Editor => history_entry::Role::Editor,
        Role::Owner => history_entry::Role::Owner,
    };
    role.into()
}

fn conversation(conversation: &Conversation) -> terminal_started::Conversation {
    terminal_started::Conversation { program: conversation.program.clone(), id: conversation.id.clone() }
}

fn invite_end(how: &InviteEnd) -> Ended {
    match how {
        InviteEnd::Used { by } => Ended::Used(by.clone()),
        InviteEnd::Expired => Ended::Expired(history_entry::Plain {}),
        InviteEnd::Revoked => Ended::Revoked(history_entry::Plain {}),
        InviteEnd::Failed => Ended::Failed(history_entry::Plain {}),
        InviteEnd::SessionEnded => Ended::SessionEnded(history_entry::Plain {}),
    }
}

fn control(moved: &ControlMove) -> control::ControlMove {
    control::ControlMove {
        from: moved.from.as_ref().map(person),
        to: moved.to.as_ref().map(person),
        how: Some(control_move::ControlHow { how: Some(how(&moved.how)) }),
    }
}

fn how(how: &ControlHow) -> How {
    match how {
        ControlHow::Handed { by } => How::Handed(control_how::MovedBy { by: Some(person(by)) }),
        ControlHow::Lowered { by, owner } => {
            How::Lowered(control_how::Lowered { by: by.as_ref().map(person), owner: *owner })
        }
        ControlHow::TakenPrivate { by } => How::TakenPrivate(control_how::MovedBy { by: Some(person(by)) }),
        plain => plain_how(plain),
    }
}

/// A move that says nothing more than which it is.
fn plain_how(how: &ControlHow) -> How {
    let plain = history_entry::Plain {};
    match how {
        ControlHow::Took => How::Took(plain),
        ControlHow::HandedBack => How::HandedBack(plain),
        ControlHow::FirstKey => How::FirstKey(plain),
        ControlHow::Attached => How::Attached(plain),
        ControlHow::Released => How::Released(plain),
        ControlHow::DriverLeft => How::DriverLeft(plain),
        ControlHow::Ended => How::Ended(plain),
        _ => unreachable!("only a move that says nothing more comes here"),
    }
}
