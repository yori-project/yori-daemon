//! A history entry as its file holds it, turned into Yori's own and checked
//! there: a field the entry needs that is missing, a role unset or a
//! fingerprint of the wrong length refuses it, saying which.

use crate::wire::yori::files::m1 as files;
use control_move::control_how::How;
use files::history_entry;
use happened::control::{self, control_move};
use happened::invite_ended::invite_end::How as Ended;
use history_entry::happened::{self, What};
use yori_proto::{ControlHow, ControlMove, Conversation, Fingerprint, Happened, HistoryEntry, InviteEnd, Person, Role};

/// Why an entry isn't one Yori can hold, in words.
type Refused = String;

pub(super) fn entry(entry: files::HistoryEntry) -> Result<HistoryEntry, Refused> {
    let what = entry.what.and_then(|happened| happened.what).ok_or("an entry says nothing happened")?;
    Ok(HistoryEntry { number: entry.number, at: entry.at, what: happened(what)? })
}

fn happened(what: What) -> Result<Happened, Refused> {
    match what {
        what @ (What::Joined(_)
        | What::Left(_)
        | What::Role(_)
        | What::InviteMade(_)
        | What::InviteUsed(_)
        | What::InviteEnded(_)) => people(what),
        what @ (What::Control(_)
        | What::TerminalStarted(_)
        | What::TerminalEnded(_)
        | What::TerminalLost(_)
        | What::TerminalRemoved(_)
        | What::TerminalKept(_)
        | What::HelperStarted(_)
        | What::TakenPrivate(_)
        | What::MicUsed(_)) => terminals(what),
        what @ (What::Dropped(_) | What::SessionEnded(_) | What::TypedInto(_) | What::TypingDropped(_)) => notes(what),
    }
}

/// People coming, going and changing role, and invites.
fn people(what: What) -> Result<Happened, Refused> {
    match what {
        What::Joined(joined) => self::joined(joined),
        What::Left(left) => Ok(Happened::Left { who: who(left.who)? }),
        What::Role(changed) => role_changed(changed),
        What::InviteMade(made) => invite_made(made),
        What::InviteUsed(used) => invite_used(used),
        What::InviteEnded(ended) => invite_ended(ended),
        _ => unreachable!("only people's and invites' entries come here"),
    }
}

fn joined(joined: happened::Joined) -> Result<Happened, Refused> {
    Ok(Happened::Joined { who: who(joined.who)?, role: role(joined.role)?, invite: joined.invite })
}

fn role_changed(changed: happened::RoleChanged) -> Result<Happened, Refused> {
    Ok(Happened::Role {
        who: who(changed.who)?,
        was: changed.was.map(role).transpose()?,
        now: changed.now.map(role).transpose()?,
        by: anyone(changed.by)?,
    })
}

fn invite_made(made: happened::InviteMade) -> Result<Happened, Refused> {
    Ok(Happened::InviteMade { invite: made.invite, by: who(made.by)?, role: role(made.role)?, seconds: made.seconds })
}

fn invite_used(used: happened::InviteUsed) -> Result<Happened, Refused> {
    Ok(Happened::InviteUsed { invite: used.invite, by: who(used.by)?, role: role(used.role)? })
}

fn invite_ended(ended: happened::InviteEnded) -> Result<Happened, Refused> {
    let how = ended.how.and_then(|how| how.how).ok_or("an invite's end says nothing of how")?;
    Ok(Happened::InviteEnded { invite: ended.invite, how: invite_end(how), by: anyone(ended.by)? })
}

/// What happened to terminals.
fn terminals(what: What) -> Result<Happened, Refused> {
    match what {
        What::Control(control) => self::control(control),
        What::TerminalStarted(started) => terminal_started(started),
        What::TerminalEnded(ended) => Ok(Happened::TerminalEnded {
            terminal: ended.terminal,
            address: ended.address,
            code: ended.code,
            by: anyone(ended.by)?,
        }),
        What::TerminalLost(lost) => Ok(Happened::TerminalLost { terminal: lost.terminal, address: lost.address }),
        What::TerminalRemoved(removed) => terminal_removed(removed),
        What::TerminalKept(kept) => terminal_kept(kept),
        what @ (What::HelperStarted(_) | What::TakenPrivate(_) | What::MicUsed(_)) => helpers(what),
        _ => unreachable!("only terminals' entries come here"),
    }
}

fn control(control: happened::Control) -> Result<Happened, Refused> {
    let moved = control.moved.ok_or("a control move says nothing of the move")?;
    Ok(Happened::Control { terminal: control.terminal, address: control.address, moved: control_move(moved)? })
}

fn terminal_started(started: happened::TerminalStarted) -> Result<Happened, Refused> {
    Ok(Happened::TerminalStarted {
        terminal: started.terminal,
        address: started.address,
        by: anyone(started.by)?,
        command: started.command,
        conversation: started.conversation.map(|c| Conversation { program: c.program, id: c.id }),
        folder: started
            .folder
            .map(|folder| super::SCHEMAS.entry.utf8_of::<happened::TerminalStarted>("folder", folder)),
    })
}

fn terminal_removed(removed: happened::TerminalRemoved) -> Result<Happened, Refused> {
    Ok(Happened::TerminalRemoved { terminal: removed.terminal, address: removed.address, by: anyone(removed.by)? })
}

fn terminal_kept(kept: happened::TerminalKept) -> Result<Happened, Refused> {
    Ok(Happened::TerminalKept { terminal: kept.terminal, address: kept.address, keep: kept.keep, by: who(kept.by)? })
}

/// A helper started, and a terminal taken private.
fn helpers(what: What) -> Result<Happened, Refused> {
    match what {
        What::HelperStarted(helper) => Ok(Happened::HelperStarted {
            terminal: helper.terminal,
            address: helper.address,
            parent: helper.parent,
            parent_address: helper.parent_address,
            by: who(helper.by)?,
        }),
        What::TakenPrivate(taken) => Ok(Happened::TakenPrivate {
            terminal: taken.terminal,
            address: taken.address,
            to: taken.to,
            by: who(taken.by)?,
        }),
        What::MicUsed(mic) => Ok(Happened::MicUsed {
            terminal: mic.terminal,
            address: mic.address,
            by: who(mic.by)?,
            times: mic.times,
            last: mic.last,
        }),
        _ => unreachable!("only helpers', private moves', and mic entries come here"),
    }
}

/// Notes of what went, a session's end, and typing.
fn notes(what: What) -> Result<Happened, Refused> {
    match what {
        What::Dropped(dropped) => Ok(Happened::Dropped { entries: dropped.entries }),
        What::SessionEnded(_) => Ok(Happened::SessionEnded),
        What::TypedInto(typed) => Ok(Happened::TypedInto {
            terminal: typed.terminal,
            address: typed.address,
            by: who(typed.by)?,
            from: typed.from,
            from_address: typed.from_address,
            times: typed.times,
            last: typed.last,
        }),
        What::TypingDropped(dropped) => Ok(Happened::TypingDropped { entries: dropped.entries }),
        _ => unreachable!("only notes and typing come here"),
    }
}

/// A person the entry names: refused when missing.
fn who(person: Option<history_entry::Person>) -> Result<Person, Refused> {
    self::person(person.ok_or("an entry names nobody where it names someone")?)
}

/// A person the entry may name: none when it doesn't.
fn anyone(person: Option<history_entry::Person>) -> Result<Option<Person>, Refused> {
    person.map(self::person).transpose()
}

fn person(person: history_entry::Person) -> Result<Person, Refused> {
    let fingerprint = person.fingerprint.map(|bytes| bytes.try_into().map(Fingerprint)).transpose();
    let fingerprint = fingerprint.map_err(|bytes: Vec<u8>| format!("a fingerprint of {} bytes", bytes.len()))?;
    Ok(Person { name: person.name, fingerprint, you: person.you, this_device: false })
}

fn role(number: i32) -> Result<Role, Refused> {
    match history_entry::Role::try_from(number) {
        Ok(history_entry::Role::Viewer) => Ok(Role::Viewer),
        Ok(history_entry::Role::Editor) => Ok(Role::Editor),
        Ok(history_entry::Role::Owner) => Ok(Role::Owner),
        Ok(history_entry::Role::Unspecified) | Err(_) => Err(format!("a role numbered {number}")),
    }
}

fn invite_end(how: Ended) -> InviteEnd {
    match how {
        Ended::Used(by) => InviteEnd::Used { by },
        Ended::Expired(_) => InviteEnd::Expired,
        Ended::Revoked(_) => InviteEnd::Revoked,
        Ended::Failed(_) => InviteEnd::Failed,
        Ended::SessionEnded(_) => InviteEnd::SessionEnded,
    }
}

fn control_move(moved: control::ControlMove) -> Result<ControlMove, Refused> {
    let how = moved.how.and_then(|how| how.how).ok_or("a control move says nothing of how")?;
    Ok(ControlMove { from: anyone(moved.from)?, to: anyone(moved.to)?, how: control_how(how)? })
}

fn control_how(how: How) -> Result<ControlHow, Refused> {
    match how {
        How::Handed(moved) => Ok(ControlHow::Handed { by: who(moved.by)? }),
        How::Lowered(lowered) => Ok(ControlHow::Lowered { by: anyone(lowered.by)?, owner: lowered.owner }),
        How::TakenPrivate(moved) => Ok(ControlHow::TakenPrivate { by: who(moved.by)? }),
        plain => Ok(plain_how(plain)),
    }
}

/// A move that says nothing more than which it is.
fn plain_how(how: How) -> ControlHow {
    match how {
        How::Took(_) => ControlHow::Took,
        How::HandedBack(_) => ControlHow::HandedBack,
        How::FirstKey(_) => ControlHow::FirstKey,
        How::Attached(_) => ControlHow::Attached,
        How::Released(_) => ControlHow::Released,
        How::DriverLeft(_) => ControlHow::DriverLeft,
        How::Ended(_) => ControlHow::Ended,
        _ => unreachable!("only a move that says nothing more comes here"),
    }
}
