//! Reading a history: the name it knows its session by, a page of its
//! entries (only those a peer may read), and the sessions removed whose
//! history is kept.

use super::History;
use yori_proto::{EndedSession, HistoryEntry};

impl History {
    /// The name session `id`'s history knows it by, and whether it ended,
    /// if it has one.
    pub fn known(&self, id: u64) -> Option<(String, bool)> {
        let inner = self.inner.lock().unwrap();
        inner.sessions.get(&id).map(|s| (s.name.clone(), s.ended.is_some()))
    }

    /// Up to `limit` entries of session `id`'s history before entry
    /// `before` (or the newest), oldest first, and whether older ones are
    /// kept. `None`: it has no history here.
    pub fn page(&self, id: u64, before: Option<u64>, limit: usize) -> Option<(Vec<HistoryEntry>, bool)> {
        self.page_readable(id, before, limit, |_| true)
    }

    /// As [`History::page`], of only the entries `readable` takes (a peer's
    /// version): walking back past the others, so a page is
    /// as long as asked while older entries it can read are left.
    pub fn page_readable(
        &self,
        id: u64,
        before: Option<u64>,
        limit: usize,
        readable: impl Fn(&HistoryEntry) -> bool,
    ) -> Option<(Vec<HistoryEntry>, bool)> {
        let inner = self.inner.lock().unwrap();
        let log = inner.sessions.get(&id)?;
        // Its entries and its typing entries, one sequence by number.
        let before_it = |(e, _): &(HistoryEntry, usize)| before.is_none_or(|b| e.number < b);
        let (mut main, mut typing) = (log.entries.partition_point(before_it), log.typing.partition_point(before_it));
        let mut entries: Vec<HistoryEntry> = Vec::new();
        while entries.len() < limit {
            let last_main = main.checked_sub(1).map(|i| log.entries[i].0.number);
            let last_typing = typing.checked_sub(1).map(|i| log.typing[i].0.number);
            let e = match (last_main, last_typing) {
                (None, None) => break,
                (Some(m), Some(t)) if m > t => {
                    main -= 1;
                    &log.entries[main].0
                }
                (Some(_), None) => {
                    main -= 1;
                    &log.entries[main].0
                }
                _ => {
                    typing -= 1;
                    &log.typing[typing].0
                }
            };
            if readable(e) {
                entries.push(e.clone());
            }
        }
        entries.reverse();
        let more = log.entries.range(..main).chain(log.typing.range(..typing)).any(|(e, _)| readable(e));
        Some((entries, more))
    }

    /// The sessions removed whose history is kept, the one that ended last
    /// first.
    pub fn ended(&self) -> Vec<EndedSession> {
        let now = (self.clock)();
        let mut inner = self.inner.lock().unwrap();
        self.expire(&mut inner, now);
        let mut ended: Vec<EndedSession> = inner
            .sessions
            .iter()
            .filter_map(|(id, s)| {
                let entries = u64::try_from(s.entries.len() + s.typing.len()).unwrap_or(u64::MAX);
                s.ended.map(|ended| EndedSession { id: *id, name: s.name.clone(), ended, entries })
            })
            .collect();
        ended.sort_by_key(|s| std::cmp::Reverse(s.ended));
        ended
    }
}
