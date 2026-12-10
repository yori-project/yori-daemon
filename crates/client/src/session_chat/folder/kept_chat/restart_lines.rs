//! A restart of a session's chat, as this home tells it: by its own record of
//! the session's chats, never the machine's times. Before the first entry of
//! each chat after the first, a line says the chat started over and who let
//! this home into the new one; at each rejoin of the same chat, a line says who
//! let it in again; and the chat's status says whether the chat it is in, or
//! waits for, isn't the first. Deciding only: the reader and the step read the
//! files.

use crate::session_chat::events::{Entry, Happened, Placed};
use crate::session_chat::folder::sessions::chats_record::{ChatsRecord, How};
use crate::session_chat::status::{LetInBy, Restart};

/// How far one chat's lines were told by a reader.
#[derive(Debug, Default)]
pub(super) struct LinesTold {
    /// Its restart line (or that it needs none).
    restart: bool,
    /// How many of its rejoins.
    rejoins: usize,
}

/// The lines due before what the chat `chat` kept at `order` (`None` for
/// what keeps no order of its own: a history, a message given up), placed
/// as its first entry, `placed`.
pub(super) fn due(
    record: &ChatsRecord,
    chat: &[u8],
    told: &mut LinesTold,
    (order, placed): (Option<u64>, Placed),
) -> Vec<Entry> {
    let Some(entry) = record.entry(chat) else { return Vec::new() };
    let mut lines = Vec::new();
    let restarted = record.entries().first().is_some_and(|first| first.id != chat);
    // How it first had it is unknown when a later release recorded it.
    if !std::mem::replace(&mut told.restart, true)
        && restarted
        && let Some(first) = entry.came_in.first().filter(|first| first.sequence == entry.sequence())
    {
        lines.push(Entry { placed, what: Happened::Restarted { let_in_by: let_in_by(first.how) } });
    }
    for rejoin in entry.came_in.iter().skip(1 + told.rejoins) {
        let How::Joined { order: at, .. } = rejoin.how else { break };
        if order.is_none_or(|order| order < at) {
            break;
        }
        lines.push(Entry { placed, what: Happened::LetInAgain { by: let_in_by(rejoin.how) } });
        told.rejoins += 1;
    }
    lines
}

/// Whether the session's chat this home is in or waits for (`chat`, the
/// one it holds or the machine names; `None` for none) isn't the first it
/// had. Who let it in last is unknown when a later release recorded that
/// time, kept whole: nothing is said then, rather than an earlier time's
/// device.
pub(crate) fn restart_of(record: &ChatsRecord, chat: Option<&[u8]>) -> Option<Restart> {
    let first = record.entries().first()?;
    if chat == Some(first.id.as_slice()) {
        return None;
    }
    match chat.and_then(|chat| record.entry(chat)) {
        Some(entry) => entry.last_how().map(|how| Restart::LetIn(let_in_by(how))),
        None => Some(Restart::Waiting),
    }
}

/// Who `how` says let this home in.
fn let_in_by(how: How) -> LetInBy {
    match how {
        How::Opened => LetInBy::ThisHome,
        How::Joined { machine_itself: true, .. } => LetInBy::TheMachine,
        How::Joined { by, .. } => LetInBy::Device(by),
    }
}

#[cfg(test)]
mod tests;
