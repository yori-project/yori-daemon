//! A history entry of format 1 as Yori's own: format 2's, whose terminal
//! start has a conversation and folder (none, from format 1), then as
//! format 2's become Yori's own.

use crate::legacy::Happened;
use crate::legacy::history_format_1::{Happened as Format1, HistoryEntry};

impl From<HistoryEntry> for crate::HistoryEntry {
    fn from(entry: HistoryEntry) -> crate::HistoryEntry {
        crate::HistoryEntry { number: entry.number, at: entry.at, what: format_2(entry.what).into() }
    }
}

fn format_2(what: Format1) -> Happened {
    match what {
        Format1::Joined { .. }
        | Format1::Left { .. }
        | Format1::Role { .. }
        | Format1::InviteMade { .. }
        | Format1::InviteUsed { .. }
        | Format1::InviteEnded { .. } => people(what),
        Format1::Control { .. }
        | Format1::TerminalStarted { .. }
        | Format1::TerminalEnded { .. }
        | Format1::TerminalLost { .. }
        | Format1::TerminalRemoved { .. }
        | Format1::TerminalKept { .. } => terminals(what),
        _ => others(what),
    }
}

/// People coming, going and changing role, and invites.
fn people(what: Format1) -> Happened {
    match what {
        Format1::Joined { who, role, invite } => Happened::Joined { who, role, invite },
        Format1::Left { who } => Happened::Left { who },
        Format1::Role { who, was, now, by } => Happened::Role { who, was, now, by },
        Format1::InviteMade { invite, by, role, seconds } => Happened::InviteMade { invite, by, role, seconds },
        Format1::InviteUsed { invite, by, role } => Happened::InviteUsed { invite, by, role },
        Format1::InviteEnded { invite, how, by } => Happened::InviteEnded { invite, how, by },
        _ => unreachable!("only people's and invites' entries come here"),
    }
}

/// What happened to terminals, a helper's start apart: a start without
/// the conversation and folder format 1 never had.
fn terminals(what: Format1) -> Happened {
    match what {
        Format1::Control { terminal, address, moved } => Happened::Control { terminal, address, moved },
        Format1::TerminalStarted { terminal, address, by, command } => {
            Happened::TerminalStarted { terminal, address, by, command, conversation: None, folder: None }
        }
        Format1::TerminalEnded { terminal, address, code } => Happened::TerminalEnded { terminal, address, code },
        Format1::TerminalLost { terminal, address } => Happened::TerminalLost { terminal, address },
        Format1::TerminalRemoved { terminal, address, by } => Happened::TerminalRemoved { terminal, address, by },
        Format1::TerminalKept { terminal, address, keep, by } => Happened::TerminalKept { terminal, address, keep, by },
        _ => unreachable!("only terminals' entries come here"),
    }
}

/// Notes of what went, a session's end, helpers, typing and private moves.
fn others(what: Format1) -> Happened {
    match what {
        Format1::Dropped { entries } => Happened::Dropped { entries },
        Format1::SessionEnded => Happened::SessionEnded,
        Format1::HelperStarted { terminal, address, parent, parent_address, by } => {
            Happened::HelperStarted { terminal, address, parent, parent_address, by }
        }
        Format1::TypedInto { terminal, address, by, from, from_address, times, last } => {
            Happened::TypedInto { terminal, address, by, from, from_address, times, last }
        }
        Format1::TypingDropped { entries } => Happened::TypingDropped { entries },
        Format1::TakenPrivate { terminal, address, to, by } => Happened::TakenPrivate { terminal, address, to, by },
        _ => unreachable!("people's, invites' and terminals' entries go elsewhere"),
    }
}
