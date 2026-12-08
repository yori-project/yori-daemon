//! The bounds in time and space: the oldest tenth dropped past a
//! session's or the machine's bound, removed sessions' histories deleted
//! once kept long enough, and the timer for whatever is due next.

use super::on_disk::{encode, typing_whole, whole_file};
use super::typing::drop_typing;
use super::writer::Op;
use super::{History, Inner, KEPT_FOR, MACHINE_BYTES, MAX_BYTES, MAX_ENTRIES, Pending, SessionLog, is_note};
use std::path::Path;
use std::time::Duration;
use yori_proto::{Happened, HistoryEntry};

/// The longest a timer waits before looking again: the wall clock may jump
/// (a machine that slept), and a removed session's 30 days are counted by it.
const MOST_WAIT: Duration = Duration::from_secs(60 * 60);

impl History {
    /// Record what is due, and delete what has been kept long enough: at
    /// the timer, and on demand (tests, with their own clock).
    pub fn tick(&self) {
        let now = (self.clock)();
        let mut inner = self.inner.lock().unwrap();
        inner.timer_at = None;
        if !inner.sealed && !inner.stopped {
            let (due, rest): (Vec<Pending>, Vec<Pending>) =
                std::mem::take(&mut inner.pending).into_iter().partition(|p| p.due <= now);
            inner.pending = rest;
            for p in due {
                self.release(&mut inner, p);
            }
        }
        self.expire(&mut inner, now);
        self.schedule(&mut inner);
    }

    /// Past [`MACHINE_BYTES`], the oldest tenth of the history that ended
    /// longest ago goes (then of live ones, the oldest first), until within.
    pub(super) fn over_machine_bound(&self, inner: &mut Inner) {
        while inner.total > MACHINE_BYTES {
            // Typing entries go first: those of the history that ended
            // longest ago, then of live ones, the oldest first.
            let typing = inner
                .sessions
                .iter()
                .filter(|(_, s)| s.typing_kept() > 0)
                .min_by_key(|(_, s)| (s.ended.is_none(), s.ended.unwrap_or(0), s.oldest_typing()))
                .map(|(id, _)| *id);
            if let Some(id) = typing
                && let Some(log) = inner.sessions.get_mut(&id)
            {
                let gone = drop_typing(log, (log.typing_kept() / 10).max(1));
                inner.total = inner.total.saturating_sub(gone);
                if self.dir.is_some() {
                    self.send(Op::Typing { id, bytes: typing_whole(log) });
                }
                continue;
            }
            // An ended history may go whole; a live one keeps its newest
            // entry (and its numbering and who is in it).
            let real = |s: &SessionLog| s.entries.iter().filter(|(e, _)| !is_note(e)).count();
            let pick = inner
                .sessions
                .iter()
                .filter(|(_, s)| if s.ended.is_some() { !s.entries.is_empty() } else { real(s) > 1 })
                .min_by_key(|(_, s)| (s.ended.is_none(), s.ended.unwrap_or(0), s.oldest()))
                .map(|(id, _)| *id);
            let Some(id) = pick else { return };
            let Some(log) = inner.sessions.get_mut(&id) else { return };
            // An ended one left with nothing but the note of what went goes whole.
            if log.ended.is_some() && real(log) <= 1 {
                let gone = log.all_bytes();
                inner.sessions.remove(&id);
                inner.total = inner.total.saturating_sub(gone);
                self.send(Op::Delete { id });
                continue;
            }
            let gone = drop_tenth(log);
            inner.total = inner.total.saturating_sub(gone);
            if self.dir.is_some() {
                let whole = whole_file(log);
                self.send(Op::Whole { id, bytes: whole });
            }
        }
    }

    /// Delete every history whose session ended [`KEPT_FOR`] ago.
    pub(super) fn expire(&self, inner: &mut Inner, now: u64) {
        let old: Vec<u64> = inner
            .sessions
            .iter()
            .filter(|(_, s)| s.ended.is_some_and(|e| now.saturating_sub(e) >= KEPT_FOR))
            .map(|(id, _)| *id)
            .collect();
        for id in old {
            if let Some(s) = inner.sessions.remove(&id) {
                inner.total = inner.total.saturating_sub(s.all_bytes());
                self.send(Op::Delete { id });
            }
        }
    }

    /// Set the timer for whatever is due next: a held entry, or a removed
    /// session's expiry (looked at again at least every [`MOST_WAIT`]).
    pub(super) fn schedule(&self, inner: &mut Inner) {
        let next_held = inner.pending.iter().map(|p| p.due).min();
        let next_expiry = inner.sessions.values().filter_map(|s| s.ended).min().map(|e| e.saturating_add(KEPT_FOR));
        let Some(at) = next_held.into_iter().chain(next_expiry).min() else {
            inner.timer = None;
            inner.timer_at = None;
            return;
        };
        if inner.timer_at.is_some_and(|t| t <= at) && inner.timer.as_ref().is_some_and(|t| !t.is_finished()) {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
        let wait = Duration::from_millis(at.saturating_sub((self.clock)())).min(MOST_WAIT);
        let me = self.me.clone();
        inner.timer_at = Some(at);
        inner.timer = Some(crate::TaskGuard::on(&runtime, async move {
            tokio::time::sleep(wait).await;
            // `tick` replaces this task's guard, which aborts it: harmless,
            // as nothing here awaits after it.
            if let Some(h) = me.upgrade() {
                h.tick();
            }
        }));
    }
}

/// Drop the oldest tenth of `log`'s entries (at least one), the first left
/// a note of how many went altogether: what that freed on disk.
pub(super) fn drop_tenth(log: &mut SessionLog) -> usize {
    /// What the note takes on disk, at most.
    const NOTE: usize = 32;
    let before = log.bytes;
    let mut dropped = 0u64;
    let mut last: Option<HistoryEntry> = None;
    let pop = |log: &mut SessionLog| -> Option<HistoryEntry> {
        let (e, len) = log.entries.pop_front()?;
        log.bytes = log.bytes.saturating_sub(len);
        Some(e)
    };
    // The note of an earlier drop goes too, its count carried on.
    if log.entries.front().is_some_and(|(e, _)| is_note(e))
        && let Some(note) = pop(log)
    {
        if let Happened::Dropped { entries } = note.what {
            dropped += entries;
        }
        last = Some(note);
    }
    loop {
        let n = (log.entries.len() / 10).max(1);
        for _ in 0..n {
            let Some(e) = pop(log) else { break };
            dropped += 1;
            last = Some(e);
        }
        // Within both bounds with the note added.
        if log.entries.is_empty() || (log.entries.len() < MAX_ENTRIES && log.bytes + NOTE <= MAX_BYTES) {
            break;
        }
    }
    if let Some(last) = last {
        let note = HistoryEntry { number: last.number, at: last.at, what: Happened::Dropped { entries: dropped } };
        let bytes = encode(&note).len();
        log.bytes += bytes;
        log.entries.push_front((note, bytes));
    }
    before.saturating_sub(log.bytes)
}

/// Files moved aside (`<id>.log.corrupt-<seconds>`) are kept as long as
/// a removed session's history, then deleted: so they never pile up.
pub(super) fn set_aside_expire(dir: &Path, now: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.filter_map(|e| e.ok()) {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.contains(".log.corrupt-") {
            continue;
        }
        let modified = e.metadata().and_then(|m| m.modified()).ok();
        let at = modified
            .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        if now.saturating_sub(at) >= KEPT_FOR {
            let _ = std::fs::remove_file(e.path());
        }
    }
}
