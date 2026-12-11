//! What the caller of a session's chat hasn't been told yet. The runner never
//! waits on its caller (a caller may send without reading what the chat tells,
//! and would wait for the runner while it waited for them), and a caller that
//! reads slowly, or never, must not make what is held for it grow: so the
//! runner sends the next event only when the caller has room for it
//! ([`super::Runner::run`]), and holds the rest here, each kind as what a
//! caller still needs of it:
//!
//! - what was kept stays in the home's kept chat on disk, and is read
//!   from there a few files at a time as the caller has room;
//! - where this home stands: the latest only;
//! - refusals: the first [`MOST_REFUSALS`], then how many more;
//! - a later release's items replaced: the first [`MOST_REPLACED`]
//!   writes', then how many more;
//! - adds given up: each device once;
//! - up to date, and the machine away: whether it is so;
//! - the end: last, once everything before it was told; the first end
//!   is the chat's, and a failure telling the rest after it (the kept
//!   chat can't be read) is told after it, the first only.
//!
//! So however long the chat runs, this holds at most one read of the
//! kept chat and a few events; deciding only, no files.

use crate::chat::{DeviceKey, End};
use crate::session_chat::events::{ChatEvent, Entry, Failure, Refused, Replaced};
use crate::session_chat::status::ChatStatus;
use std::collections::VecDeque;

/// The most refusals held one by one for a caller that hasn't read them:
/// past it, they are counted ([`Refused::More`]).
pub(super) const MOST_REFUSALS: usize = 16;

/// The most writes' replacements held one by one for a caller that hasn't
/// read them: past it, they are counted ([`Replaced::More`]).
pub(super) const MOST_REPLACED: usize = 16;

/// What the caller hasn't been told, in the order it is told: what was
/// kept, where this home stands, refusals, replacements, adds given up, up
/// to date, the machine away, then the end.
#[derive(Default)]
pub(super) struct Untold {
    /// Entries read from the kept chat and not yet told.
    entries: VecDeque<Entry>,
    /// The kept chat may hold entries the runner hasn't read.
    kept_unread: bool,
    status: Option<ChatStatus>,
    refused: VecDeque<Refused>,
    /// Refusals past the first few, counted.
    more_refused: u64,
    replaced: VecDeque<Replaced>,
    /// Writes' replacements past the first few, counted.
    more_replaced: MoreReplaced,
    given_up: Vec<DeviceKey>,
    up_to_date: bool,
    away: bool,
    ending: Ending,
}

/// Writes' replacements counted rather than held: how many writes, and
/// the items they replaced together.
#[derive(Default)]
struct MoreReplaced {
    writes: u64,
    items: u64,
}

impl MoreReplaced {
    fn add(&mut self, writes: u64, items: u64) {
        self.writes += writes;
        self.items += items;
    }
}

/// How far the chat's end is told: what is still to tell of it, and what
/// may still follow. The first end is what ended the chat; after
/// [`ChatEvent::Ended`] one failure may follow (reading the kept chat to
/// tell the rest), after a failure nothing does.
#[derive(Default)]
enum Ending {
    /// It hasn't ended.
    #[default]
    Going,
    /// It ended, not told yet.
    Ended(End),
    /// Its end was told.
    EndTold,
    /// It ended and then failed, neither told yet.
    EndedThenFailed(End, Failure),
    /// It failed (first, or after its end was told), not told yet.
    Failed(Failure),
    /// Its end and any failure were told: nothing follows.
    Over,
}

impl Ending {
    /// `event`, an end, as it comes: what it changes.
    fn came(&mut self, event: ChatEvent) {
        *self = match (std::mem::take(self), event) {
            (Ending::Going, ChatEvent::Ended(end)) => Ending::Ended(end),
            (Ending::Going | Ending::EndTold, ChatEvent::Failed(failure)) => Ending::Failed(failure),
            (Ending::Ended(end), ChatEvent::Failed(failure)) => Ending::EndedThenFailed(end, failure),
            (unchanged, _) => unchanged,
        }
    }

    /// The next of it to tell.
    fn next(&mut self) -> Option<ChatEvent> {
        let (told, then) = match std::mem::take(self) {
            Ending::Ended(end) => (ChatEvent::Ended(end), Ending::EndTold),
            Ending::EndedThenFailed(end, failure) => (ChatEvent::Ended(end), Ending::Failed(failure)),
            Ending::Failed(failure) => (ChatEvent::Failed(failure), Ending::Over),
            quiet => {
                *self = quiet;
                return None;
            }
        };
        *self = then;
        Some(told)
    }

    /// Nothing of it is left to tell.
    fn is_told(&self) -> bool {
        matches!(self, Ending::Going | Ending::EndTold | Ending::Over)
    }
}

impl Untold {
    /// Holds `event` for the caller, as what it still needs of its kind.
    /// What was kept is told from the kept chat ([`Untold::kept`]), never
    /// handed in here.
    pub(super) fn tell(&mut self, event: ChatEvent) {
        match event {
            ChatEvent::Status(status) => self.status = Some(status),
            ChatEvent::Kept(entry) => self.entries.push_back(entry),
            ChatEvent::Refused(refused) => self.refused(refused),
            ChatEvent::Replaced(replaced) => self.replaced(replaced),
            ChatEvent::AddGivenUp { device } => self.given_up(device),
            ChatEvent::UpToDate => self.up_to_date = true,
            ChatEvent::Away => self.away = true,
            ChatEvent::Ended(_) | ChatEvent::Failed(_) => self.ending.came(event),
        }
    }

    /// One by one up to a few, then counted.
    fn refused(&mut self, refused: Refused) {
        match self.refused.len() < MOST_REFUSALS {
            true => self.refused.push_back(refused),
            false => self.more_refused += 1,
        }
    }

    /// One by one up to a few, then counted: the writes, and the items
    /// they replaced.
    fn replaced(&mut self, replaced: Replaced) {
        match (replaced, self.replaced.len() < MOST_REPLACED) {
            (Replaced::More { writes, items }, _) => self.more_replaced.add(writes, items),
            (one, true) => self.replaced.push_back(one),
            (Replaced::Items { items, .. }, false) => {
                self.more_replaced.add(1, u64::try_from(items.len()).unwrap_or(u64::MAX));
            }
        }
    }

    /// Each device once.
    fn given_up(&mut self, device: DeviceKey) {
        if !self.given_up.contains(&device) {
            self.given_up.push(device);
        }
    }

    /// The machine answers again: an away the caller wasn't told is over.
    pub(super) fn back(&mut self) {
        self.away = false;
    }

    /// Something was kept: the kept chat holds entries to tell.
    pub(super) fn kept(&mut self) {
        self.kept_unread = true;
    }

    /// Whether the kept chat must be read before anything more is told:
    /// what was kept is told before whatever followed it.
    pub(super) fn wants_entries(&self) -> bool {
        self.entries.is_empty() && self.kept_unread
    }

    /// `entries` were read from the kept chat; `more`: it may hold more.
    pub(super) fn read(&mut self, entries: Vec<Entry>, more: bool) {
        self.entries.extend(entries);
        self.kept_unread = more;
    }

    /// The kept chat can't be read any more (a step failed): what it holds
    /// beyond what was read is the next client's to tell.
    pub(super) fn unreadable(&mut self) {
        self.kept_unread = false;
    }

    /// Nothing is left to tell.
    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
            && !self.kept_unread
            && self.status.is_none()
            && self.refused.is_empty()
            && self.more_refused == 0
            && self.replaced.is_empty()
            && self.more_replaced.writes == 0
            && self.given_up.is_empty()
            && !self.up_to_date
            && !self.away
            && self.ending.is_told()
    }

    /// The next event to tell, once the kept chat was read as far as
    /// [`Untold::wants_entries`] asks.
    pub(super) fn next(&mut self) -> Option<ChatEvent> {
        if let Some(entry) = self.entries.pop_front() {
            return Some(ChatEvent::Kept(entry));
        }
        if let Some(status) = self.status.take() {
            return Some(ChatEvent::Status(status));
        }
        if let Some(refused) = self.refused.pop_front() {
            return Some(ChatEvent::Refused(refused));
        }
        if self.more_refused > 0 {
            return Some(ChatEvent::Refused(Refused::More { count: std::mem::take(&mut self.more_refused) }));
        }
        if let Some(replaced) = self.replaced.pop_front() {
            return Some(ChatEvent::Replaced(replaced));
        }
        if self.more_replaced.writes > 0 {
            let MoreReplaced { writes, items } = std::mem::take(&mut self.more_replaced);
            return Some(ChatEvent::Replaced(Replaced::More { writes, items }));
        }
        if !self.given_up.is_empty() {
            return Some(ChatEvent::AddGivenUp { device: self.given_up.remove(0) });
        }
        if std::mem::take(&mut self.up_to_date) {
            return Some(ChatEvent::UpToDate);
        }
        if std::mem::take(&mut self.away) {
            return Some(ChatEvent::Away);
        }
        self.ending.next()
    }
}

#[cfg(test)]
mod tests;
