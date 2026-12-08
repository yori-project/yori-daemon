//! Typing: one entry per caller, terminal
//! and minute counting the typing within it, bounded on their own.

use super::on_disk::{encode, typing_whole};
use super::writer::Op;
use super::{History, Inner, MAX_TYPING, SessionLog, TYPING_MINUTE, is_note};
use yori_proto::{Happened, HistoryEntry};

impl History {
    /// A `TypedInto` in session `id`, at `now`: counted on the entry its
    /// caller has open into that terminal, if its minute is still open;
    /// else a new entry, numbered, told, within the typing bound, and the
    /// typing file written whole (the entry it follows finished in it).
    pub(super) fn typed(&self, inner: &mut Inner, id: u64, what: Happened, now: u64) {
        let Happened::TypedInto { terminal, from, by, address, from_address, .. } = what else { return };
        let Some(log) = inner.sessions.get_mut(&id) else { return };
        let key = (from, by.fingerprint, terminal);
        if let Some(number) = log.open.get(&key).copied() {
            let at = log.typing.partition_point(|(e, _)| e.number < number);
            if let Some((e, len)) = log.typing.get_mut(at).filter(|(e, _)| e.number == number)
                && now.saturating_sub(e.at) < TYPING_MINUTE
                && let Happened::TypedInto { times, last, .. } = &mut e.what
            {
                *times = times.saturating_add(1);
                *last = (*last).max(now);
                let was = *len;
                *len = encode(e).len();
                let entry = e.clone();
                let grown = *len;
                log.typing_bytes = (log.typing_bytes + grown).saturating_sub(was);
                log.typing_dirty = true;
                inner.total = (inner.total + grown).saturating_sub(was);
                self.events.history(id, entry);
                self.over_machine_bound(inner);
                return;
            }
        }
        let what = Happened::TypedInto { terminal, address, by, from, from_address, times: 1, last: now };
        let entry = HistoryEntry { number: log.next, at: now, what };
        log.next += 1;
        log.open.insert(key, entry.number);
        let bytes = encode(&entry).len();
        log.typing_bytes += bytes;
        log.typing.push_back((entry.clone(), bytes));
        let over = log.typing_kept().saturating_sub(MAX_TYPING);
        let gone = if over > 0 { drop_typing(log, over) } else { 0 };
        inner.total = (inner.total + bytes).saturating_sub(gone);
        if let Some(log) = inner.sessions.get_mut(&id) {
            log.typing_dirty = false;
            if self.dir.is_some() {
                self.send(Op::Typing { id, bytes: typing_whole(log) });
            }
        }
        self.events.history(id, entry);
        self.over_machine_bound(inner);
    }

    /// Session `id`'s open typing entries are finished: their counts
    /// written, if any grew since its typing file was.
    pub(super) fn finish_typing(&self, id: u64, log: &mut SessionLog) {
        log.open.clear();
        if std::mem::take(&mut log.typing_dirty) && self.dir.is_some() {
            self.send(Op::Typing { id, bytes: typing_whole(log) });
        }
    }
}

/// Drop the oldest `n` of `log`'s typing entries, the first left of them a
/// note of how many went altogether, where the newest that went was: what
/// that freed on disk. Entries that went are open no longer.
pub(super) fn drop_typing(log: &mut SessionLog, n: usize) -> usize {
    let before = log.typing_bytes;
    let mut dropped = 0u64;
    let mut last: Option<HistoryEntry> = None;
    let pop = |log: &mut SessionLog| -> Option<HistoryEntry> {
        let (e, len) = log.typing.pop_front()?;
        log.typing_bytes = log.typing_bytes.saturating_sub(len);
        Some(e)
    };
    // The note of an earlier drop goes too, its count carried on.
    if log.typing.front().is_some_and(|(e, _)| is_note(e))
        && let Some(note) = pop(log)
    {
        if let Happened::TypingDropped { entries } = note.what {
            dropped += entries;
        }
        last = Some(note);
    }
    for _ in 0..n {
        let Some(e) = pop(log) else { break };
        dropped += 1;
        last = Some(e);
    }
    if let Some(last) = last {
        let note =
            HistoryEntry { number: last.number, at: last.at, what: Happened::TypingDropped { entries: dropped } };
        let bytes = encode(&note).len();
        log.typing_bytes += bytes;
        log.typing.push_front((note, bytes));
    }
    let first = match log.typing.front() {
        Some((e, _)) if is_note(e) => e.number + 1,
        Some((e, _)) => e.number,
        None => u64::MAX,
    };
    log.open.retain(|_, n| *n >= first);
    before.saturating_sub(log.typing_bytes)
}
