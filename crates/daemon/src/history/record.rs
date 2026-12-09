//! Recording: people joining and leaving (a reconnect within a minute
//! recorded as neither), control moves, everything else that happens, and a
//! session's end, each entry numbered and kept within its session's bounds.

use super::body;
use super::bounds::drop_tenth;
use super::stored::Stored;
use super::writer::Op;
use super::{
    Held, History, Inner, Key, MAX_BYTES, MAX_COMMAND, MAX_ENTRIES, MAX_FOLDER, Pending, RECONNECT, SessionLog, cut,
    same_driver, terminal_of,
};
use std::collections::BTreeMap;
use yori_proto::keeping::WrittenRecord;
use yori_proto::{ControlHow, ControlMove, Happened, HistoryEntry, Person, Role};

impl History {
    /// The people in session `id` (called `name`) now, with the role each
    /// has there: those new to it join (unless they left within
    /// [`RECONNECT`]), and those gone leave once that has passed without
    /// them back.
    pub fn people(&self, id: u64, name: &str, now_in: Vec<(Person, Role)>) {
        let now = (self.clock)();
        let mut inner = self.inner.lock().unwrap();
        if inner.stopped {
            return;
        }
        let sealed = inner.sealed;
        let log = inner.sessions.entry(id).or_insert_with(|| SessionLog::new(name));
        // While a handover is under way nothing is recorded, but who is in
        // stays current, should it fail and recording go on.
        if sealed {
            log.present = now_in.into_iter().map(|(p, _)| (p.fingerprint, p)).collect();
            return;
        }
        // A session that comes back (a kept terminal of one that ended).
        log.ended = None;
        let here: BTreeMap<Key, (Person, Role)> = now_in.into_iter().map(|(p, r)| (p.fingerprint, (p, r))).collect();
        let gone: Vec<Person> =
            log.present.iter().filter(|(k, _)| !here.contains_key(k)).map(|(_, p)| p.clone()).collect();
        let new: Vec<(Person, Role)> =
            here.iter().filter(|(k, _)| !log.present.contains_key(k)).map(|(_, v)| v.clone()).collect();
        log.present = here.iter().map(|(k, (p, _))| (*k, p.clone())).collect();
        for who in gone {
            let due = now.saturating_add(RECONNECT);
            inner.pending.push(Pending { session: id, held: Held::Left { who, at: now }, due });
        }
        for (who, role) in new {
            let back = inner.pending.iter().position(|p| {
                p.session == id && matches!(&p.held, Held::Left { who: w, .. } if w.fingerprint == who.fingerprint)
            });
            if let Some(i) = back {
                // A reconnect: neither.
                drop(inner.pending.remove(i));
                continue;
            }
            // Come with the key code they were let in with: one entry.
            let invited = inner.pending.iter().position(|p| {
                p.session == id && matches!(&p.held, Held::Invited { by, .. } if by.fingerprint == who.fingerprint)
            });
            let invite = invited.and_then(|i| match inner.pending.remove(i).held {
                Held::Invited { invite, .. } => Some(invite),
                _ => None,
            });
            self.push(&mut inner, id, Happened::Joined { who, role, invite }, now);
        }
        self.schedule(&mut inner);
    }

    /// Control of `terminal` (at `address`, in session `id` called `name`)
    /// moved, as its watchers were told. Nobody driving because the
    /// driver's last window went waits [`RECONNECT`]: their driving it
    /// again within it records neither.
    pub fn control(&self, id: u64, name: &str, terminal: u64, address: &str, moved: ControlMove) {
        let now = (self.clock)();
        let mut inner = self.inner.lock().unwrap();
        if inner.sealed || inner.stopped {
            return;
        }
        inner.sessions.entry(id).or_insert_with(|| SessionLog::new(name));
        let held = inner
            .pending
            .iter()
            .position(|p| p.session == id && matches!(&p.held, Held::DriverLeft { terminal: t, .. } if *t == terminal));
        if let Some(i) = held {
            let back = match (&inner.pending[i].held, &moved.from, &moved.to) {
                (Held::DriverLeft { moved: left, .. }, None, Some(to)) => left.from.as_ref().is_some_and(|f| {
                    same_driver(f, to) && matches!(moved.how, ControlHow::Attached | ControlHow::FirstKey)
                }),
                _ => false,
            };
            let p = inner.pending.remove(i);
            if back {
                // Driving came back to the same person: neither.
                self.schedule(&mut inner);
                return;
            }
            self.release(&mut inner, p);
        }
        if moved.how == ControlHow::DriverLeft {
            let held = Held::DriverLeft { terminal, address: address.to_string(), moved, at: now };
            inner.pending.push(Pending { session: id, held, due: now.saturating_add(RECONNECT) });
            self.schedule(&mut inner);
            return;
        }
        let what = Happened::Control { terminal, address: address.to_string(), moved };
        self.push(&mut inner, id, what, now);
        self.schedule(&mut inner);
    }

    /// Something else happened in session `id` (called `name`), recorded
    /// now: an entry about a terminal comes after anything held about it.
    pub fn record(&self, id: u64, name: &str, what: Happened) {
        let now = (self.clock)();
        let mut inner = self.inner.lock().unwrap();
        if inner.sealed || inner.stopped {
            return;
        }
        if let Some(terminal) = terminal_of(&what) {
            let held: Vec<usize> = (0..inner.pending.len())
                .filter(|i| {
                    let p = &inner.pending[*i];
                    p.session == id && matches!(&p.held, Held::DriverLeft { terminal: t, .. } if *t == terminal)
                })
                .collect();
            for i in held.into_iter().rev() {
                let p = inner.pending.remove(i);
                self.release(&mut inner, p);
            }
        }
        let log = inner.sessions.entry(id).or_insert_with(|| SessionLog::new(name));
        if log.ended.is_some() {
            return;
        }
        if let Happened::TypedInto { .. } = what {
            self.typed(&mut inner, id, what, now);
            self.schedule(&mut inner);
            return;
        }
        if let Happened::InviteUsed { invite, by, role } = what {
            let held = Held::Invited { invite, by, role, at: now };
            inner.pending.push(Pending { session: id, held, due: now.saturating_add(RECONNECT) });
            self.schedule(&mut inner);
            return;
        }
        self.push(&mut inner, id, what, now);
        self.schedule(&mut inner);
    }

    /// Session `id` ended (its last terminal went): whatever is held of it
    /// is recorded, everyone in it left, and it ends. Its history is kept
    /// [`KEPT_FOR`] from now.
    pub fn session_ended(&self, id: u64) {
        let now = (self.clock)();
        let mut inner = self.inner.lock().unwrap();
        if inner.sealed || inner.stopped {
            return;
        }
        let Some(log) = inner.sessions.get_mut(&id) else { return };
        if log.ended.is_some() {
            return;
        }
        let still: Vec<Person> = std::mem::take(&mut log.present).into_values().collect();
        self.finish_typing(id, log);
        let held: Vec<Pending> = {
            let (mine, rest) = std::mem::take(&mut inner.pending).into_iter().partition(|p| p.session == id);
            inner.pending = rest;
            mine
        };
        for p in held {
            self.release(&mut inner, p);
        }
        for who in still {
            self.push(&mut inner, id, Happened::Left { who }, now);
        }
        self.push(&mut inner, id, Happened::SessionEnded, now);
        if let Some(log) = inner.sessions.get_mut(&id) {
            log.ended = Some(now);
        }
        self.schedule(&mut inner);
    }

    /// Record held entry `p` now, at the time it happened.
    pub(super) fn release(&self, inner: &mut Inner, p: Pending) {
        let (what, at) = match p.held {
            Held::Left { who, at } => (Happened::Left { who }, at),
            Held::DriverLeft { terminal, address, moved, at } => (Happened::Control { terminal, address, moved }, at),
            Held::Invited { invite, by, role, at } => (Happened::InviteUsed { invite, by, role }, at),
        };
        self.push(inner, p.session, what, at);
    }

    /// Append `what`, at `at`, to session `id`'s history: numbered, kept,
    /// written and told, within the bounds.
    fn push(&self, inner: &mut Inner, id: u64, what: Happened, at: u64) {
        let Some(log) = inner.sessions.get_mut(&id) else { return };
        let what = match what {
            Happened::TerminalStarted { terminal, address, by, command, conversation, folder } => {
                let command = cut(command, MAX_COMMAND);
                let folder = folder.filter(|f| f.len() <= MAX_FOLDER);
                Happened::TerminalStarted { terminal, address, by, command, conversation, folder }
            }
            other => other,
        };
        let entry = HistoryEntry { number: log.next, at, what };
        log.next += 1;
        let written = body::write_entry(&entry);
        self.keep(inner, id, entry, written);
    }

    /// Keep `entry`, session `id`'s newest, numbered already and
    /// `written`: kept, written to its file and told, within the bounds.
    /// The file's header comes before its entries, so an entry needing a
    /// feature the header lacks is written with the whole file again.
    pub(super) fn keep(&self, inner: &mut Inner, id: u64, entry: HistoryEntry, written: WrittenRecord) {
        let Some(log) = inner.sessions.get_mut(&id) else { return };
        let stored = Stored::written(entry.clone(), written);
        let bytes = stored.framed();
        let header_holds = stored.required.is_subset(&log.required);
        log.bytes += stored.size();
        inner.total += stored.size();
        log.entries.push_back(stored);
        let over = log.entries.len() > MAX_ENTRIES || log.bytes > MAX_BYTES;
        if over {
            let gone = drop_tenth(log);
            inner.total = inner.total.saturating_sub(gone);
        }
        if self.dir.is_some() {
            if log.whole || over || !header_holds || self.unwritten.holds(id) {
                log.whole = false;
                self.send_whole(id, log);
            } else {
                self.send(Op::Append { id, bytes });
            }
        }
        self.events.history(id, entry);
        self.over_machine_bound(inner);
    }
}
