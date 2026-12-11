//! A history entry of format 2, 0.1.1's, as Yori's own: what the daemon's
//! reader of legacy history files turns each entry into.

use crate::legacy::{Happened, HistoryEntry};

impl From<HistoryEntry> for crate::HistoryEntry {
    fn from(entry: HistoryEntry) -> crate::HistoryEntry {
        crate::HistoryEntry { number: entry.number, at: entry.at, what: entry.what.into() }
    }
}

impl From<Happened> for crate::Happened {
    fn from(what: Happened) -> crate::Happened {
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
            | Happened::TerminalKept { .. } => terminals(what),
            _ => others(what),
        }
    }
}

/// People coming, going and changing role, and invites.
fn people(what: Happened) -> crate::Happened {
    match what {
        Happened::Joined { who, role, invite } => {
            crate::Happened::Joined { who: who.into(), role: role.into(), invite }
        }
        Happened::Left { who } => crate::Happened::Left { who: who.into() },
        Happened::Role { who, was, now, by } => crate::Happened::Role {
            who: who.into(),
            was: was.map(Into::into),
            now: now.map(Into::into),
            by: by.map(Into::into),
        },
        Happened::InviteMade { invite, by, role, seconds } => {
            crate::Happened::InviteMade { invite, by: by.into(), role: role.into(), seconds }
        }
        Happened::InviteUsed { invite, by, role } => {
            crate::Happened::InviteUsed { invite, by: by.into(), role: role.into() }
        }
        Happened::InviteEnded { invite, how, by } => {
            crate::Happened::InviteEnded { invite, how: how.into(), by: by.map(Into::into) }
        }
        _ => unreachable!("only people's and invites' entries come here"),
    }
}

/// What happened to terminals, a helper's start apart.
fn terminals(what: Happened) -> crate::Happened {
    match what {
        Happened::Control { terminal, address, moved } => {
            crate::Happened::Control { terminal, address, moved: moved.into() }
        }
        Happened::TerminalStarted { terminal, address, by, command, conversation, folder } => {
            crate::Happened::TerminalStarted {
                terminal,
                address,
                by: by.map(Into::into),
                command,
                conversation: conversation.map(Into::into),
                folder,
            }
        }
        Happened::TerminalEnded { terminal, address, code } => {
            crate::Happened::TerminalEnded { terminal, address, code, by: None }
        }
        Happened::TerminalLost { terminal, address } => crate::Happened::TerminalLost { terminal, address },
        Happened::TerminalRemoved { terminal, address, by } => {
            crate::Happened::TerminalRemoved { terminal, address, by: by.map(Into::into) }
        }
        Happened::TerminalKept { terminal, address, keep, by } => {
            crate::Happened::TerminalKept { terminal, address, keep, by: by.into() }
        }
        _ => unreachable!("only terminals' entries come here"),
    }
}

/// Notes of what went, a session's end, helpers, typing and private moves.
fn others(what: Happened) -> crate::Happened {
    match what {
        Happened::Dropped { entries } => crate::Happened::Dropped { entries },
        Happened::SessionEnded => crate::Happened::SessionEnded,
        Happened::HelperStarted { terminal, address, parent, parent_address, by } => {
            crate::Happened::HelperStarted { terminal, address, parent, parent_address, by: by.into() }
        }
        Happened::TypedInto { terminal, address, by, from, from_address, times, last } => {
            crate::Happened::TypedInto { terminal, address, by: by.into(), from, from_address, times, last }
        }
        Happened::TypingDropped { entries } => crate::Happened::TypingDropped { entries },
        Happened::TakenPrivate { terminal, address, to, by } => {
            crate::Happened::TakenPrivate { terminal, address, to, by: by.into() }
        }
        _ => unreachable!("people's, invites' and terminals' entries go elsewhere"),
    }
}
