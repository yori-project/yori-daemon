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
    more_replaced: u64,
    given_up: Vec<DeviceKey>,
    up_to_date: bool,
    away: bool,
    ending: Ending,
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

    /// One by one up to a few, then counted.
    fn replaced(&mut self, replaced: Replaced) {
        match (replaced, self.replaced.len() < MOST_REPLACED) {
            (Replaced::More { count }, _) => self.more_replaced += count,
            (items, true) => self.replaced.push_back(items),
            (Replaced::Items { .. }, false) => self.more_replaced += 1,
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
            && self.more_replaced == 0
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
        if self.more_replaced > 0 {
            return Some(ChatEvent::Replaced(Replaced::More { count: std::mem::take(&mut self.more_replaced) }));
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
mod tests {
    use super::{MOST_REFUSALS, MOST_REPLACED, Untold};
    use crate::chat::End;
    use crate::session_chat::events::{
        ChatEvent, ChatFileKind, Entry, Failure, Happened, MessageNumber, Placed, Refused, Replaced,
    };
    use crate::session_chat::status::{ChatStatus, Standing};
    use yori_proto::keeping::{ItemKey, NotUnderstood};

    fn status(waiting: u8) -> ChatStatus {
        ChatStatus {
            standing: Standing::Inside,
            devices: vec![[1; 32]],
            waiting: vec![[waiting; 32]],
            held_back: vec![],
            restarted: None,
            roles: vec![],
            unread: 0,
            adding: vec![],
        }
    }

    fn entry(order: u64) -> Entry {
        let number = MessageNumber { chat: vec![1], sender: [2; 32], counter: order };
        let what = Happened::Message { number, sent_at: order, text: format!("{order}"), terminal: None };
        Entry { placed: Placed::Ordered { order, at: order }, what }
    }

    /// How many events `untold` holds, an entry each.
    fn held(untold: &Untold) -> usize {
        let one = |held: bool| usize::from(held);
        untold.entries.len()
            + one(untold.status.is_some())
            + untold.refused.len()
            + one(untold.more_refused > 0)
            + untold.replaced.len()
            + one(untold.more_replaced > 0)
            + untold.given_up.len()
            + one(untold.up_to_date)
            + one(untold.away)
            + one(!untold.ending.is_told())
    }

    /// A write's replacement of the later release's item at `key`.
    fn replaced(key: u64) -> Replaced {
        let items = vec![NotUnderstood { list: "chat.items".into(), key: ItemKey::Unsigned(key), inside: vec![] }];
        Replaced::Items { file: ChatFileKind::Chats, items }
    }

    fn told(untold: &mut Untold) -> Vec<ChatEvent> {
        std::iter::from_fn(|| untold.next()).collect()
    }

    #[test]
    fn a_caller_that_never_reads_makes_it_hold_a_few_events_however_much_happens() {
        let mut untold = Untold::default();
        for n in 0..100_000u64 {
            untold.tell(ChatEvent::Status(status(u8::try_from(n % 200).unwrap())));
            untold.tell(ChatEvent::Refused(Refused::Item { order: n, why: "not signed".into() }));
            untold.tell(ChatEvent::Replaced(replaced(n)));
            untold.tell(ChatEvent::AddGivenUp { device: [7; 32] });
            untold.tell(ChatEvent::UpToDate);
            untold.tell(ChatEvent::Away);
            untold.back();
            untold.kept();
        }
        // One of each kind, the refusals and replacements told one by one
        // up to a few.
        assert!(held(&untold) <= MOST_REFUSALS + MOST_REPLACED + 6, "it holds {}", held(&untold));
        let told = told(&mut untold);
        assert_eq!(told.first(), Some(&ChatEvent::Status(status(199))), "the latest status");
        let refused = told.iter().filter(|event| matches!(event, ChatEvent::Refused(Refused::Item { .. }))).count();
        assert_eq!(refused, MOST_REFUSALS);
        let more = u64::try_from(100_000 - MOST_REFUSALS).unwrap();
        assert!(told.contains(&ChatEvent::Refused(Refused::More { count: more })), "{told:?}");
        let replaced = told.iter().filter(|event| matches!(event, ChatEvent::Replaced(Replaced::Items { .. })));
        assert_eq!(replaced.count(), MOST_REPLACED);
        let more = u64::try_from(100_000 - MOST_REPLACED).unwrap();
        assert!(told.contains(&ChatEvent::Replaced(Replaced::More { count: more })), "{told:?}");
        assert!(!told.contains(&ChatEvent::Away), "the machine is back: an away nobody read is over");
    }

    #[test]
    fn what_was_kept_is_told_first_and_up_to_date_only_once_the_kept_chat_was_read() {
        let mut untold = Untold::default();
        untold.tell(ChatEvent::UpToDate);
        untold.tell(ChatEvent::Status(status(1)));
        untold.kept();
        assert!(untold.wants_entries());
        untold.read(vec![entry(1), entry(2)], true);
        assert_eq!(untold.next(), Some(ChatEvent::Kept(entry(1))));
        assert_eq!(untold.next(), Some(ChatEvent::Kept(entry(2))));
        assert!(untold.wants_entries(), "the kept chat may hold more: read before anything else is told");
        untold.read(vec![entry(3)], false);
        let rest = told(&mut untold);
        assert_eq!(rest, [ChatEvent::Kept(entry(3)), ChatEvent::Status(status(1)), ChatEvent::UpToDate]);
        assert!(untold.is_empty());
    }

    #[test]
    fn the_end_is_told_last_and_the_machine_away_while_it_is() {
        let mut untold = Untold::default();
        untold.tell(ChatEvent::Away);
        untold.tell(ChatEvent::Ended(End::SessionEnded));
        untold.tell(ChatEvent::AddGivenUp { device: [3; 32] });
        untold.tell(ChatEvent::AddGivenUp { device: [3; 32] });
        let told = told(&mut untold);
        assert_eq!(
            told,
            [ChatEvent::AddGivenUp { device: [3; 32] }, ChatEvent::Away, ChatEvent::Ended(End::SessionEnded)]
        );
    }

    #[test]
    fn a_failure_after_the_end_is_told_after_it_and_never_in_its_place() {
        let mut untold = Untold::default();
        untold.tell(ChatEvent::Ended(End::SessionEnded));
        // Reading the kept chat to tell the rest failed.
        untold.tell(ChatEvent::Failed(Failure::Folder("the disk is gone".into())));
        untold.tell(ChatEvent::Failed(Failure::Folder("and again".into())));
        let told = told(&mut untold);
        assert_eq!(
            told,
            [ChatEvent::Ended(End::SessionEnded), ChatEvent::Failed(Failure::Folder("the disk is gone".into()))]
        );
    }

    #[test]
    fn nothing_follows_a_failure_nor_a_second_end_even_once_the_first_was_told() {
        let disk = |why: &str| ChatEvent::Failed(Failure::Folder(why.into()));
        let mut untold = Untold::default();
        untold.tell(disk("the disk is gone"));
        untold.tell(disk("and again"));
        assert_eq!(told(&mut untold), [disk("the disk is gone")]);
        untold.tell(disk("once more"));
        untold.tell(ChatEvent::Ended(End::SessionEnded));
        assert_eq!(told(&mut untold), []);

        let mut untold = Untold::default();
        untold.tell(ChatEvent::Ended(End::SessionEnded));
        assert_eq!(told(&mut untold), [ChatEvent::Ended(End::SessionEnded)]);
        untold.tell(ChatEvent::Ended(End::SessionEnded));
        untold.tell(disk("reading the rest"));
        assert_eq!(told(&mut untold), [disk("reading the rest")], "a failure after the end, once");
        untold.tell(disk("and again"));
        assert_eq!(told(&mut untold), []);
    }
}
