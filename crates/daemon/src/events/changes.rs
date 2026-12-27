//! What the daemon's sessions and terminals tell the log, under the lock
//! that guards what they say: sessions, terminals, pins, machines, history,
//! access and roles, each turned into the events it makes.

use super::event_log::Log;
use super::{Events, Shape, TerminalFacts, diff, listing};
use crate::terminal::Person;
use std::collections::{BTreeMap, BTreeSet};
use yori_proto::{Change, KEPT_EVENTS, Pins, Role};

impl Events {
    /// Session `shape.id` is as `shape` says now. Its terminals no longer
    /// in it are forgotten.
    pub fn session(&self, shape: Shape) {
        let mut log = self.log();
        let id = shape.id;
        let gone: Vec<u64> = match log.shapes.get(&id) {
            Some(old) => old.terminals.iter().filter(|t| !shape.terminals.contains(t)).copied().collect(),
            None => Vec::new(),
        };
        for t in gone {
            log.facts.remove(&t);
        }
        log.shapes.insert(id, shape);
        log.update(id);
    }

    /// The machine's pins and groups are `pins` now: an event if that
    /// changes them.
    pub fn pins(&self, pins: Pins) {
        let mut log = self.log();
        if log.pins != pins {
            log.pins = pins.clone();
            log.emit(Change::Pins(pins));
        }
    }

    /// The machines this home dials changed: an event,
    /// with nothing of them in it, for every subscription of an Owner of
    /// the machine, whose client asks `Machines` again.
    pub fn machines(&self) {
        self.log().emit(Change::Machines);
    }

    /// Session `session`'s history has a new entry: every subscription of an
    /// Owner of the machine, to every session or to that one, is sent it as
    /// `HistoryAdded`, so an open history needs no asking again; never a
    /// member's. No event: it takes no seq, so a member, never sent it, sees
    /// no gap; a client reads again on every snapshot and resume. Not while
    /// sealed (a handover), when nothing is recorded anyway. One that falls
    /// [`KEPT_EVENTS`] entries behind is sent `Missed` and a fresh snapshot,
    /// and reads again. An entry told again (a typing entry whose count
    /// grew) replaces it if not yet sent.
    pub fn history(&self, session: u64, entry: yori_proto::HistoryEntry) {
        let mut log = self.log();
        if log.sealed {
            return;
        }
        let is_mic = matches!(entry.what, yori_proto::Happened::MicUsed { .. });
        for sub in log.subs.values_mut() {
            if !sub_takes_history(sub, session, is_mic) {
                continue;
            }
            // One not sent yet that comes again (a typing entry's count
            // grown) goes once, as it is now.
            if let Some(queued) = sub.history.iter_mut().rev().find(|(s, e)| *s == session && e.number == entry.number)
            {
                queued.1 = entry.clone();
            } else if sub.history.len() >= KEPT_EVENTS {
                sub.missed = true;
                sub.clear_queue();
            } else {
                sub.history.push_back((session, entry.clone()));
            }
            sub.wake.notify_one();
        }
    }

    /// Who has access to this machine changed: every subscription of an Owner
    /// of the machine is sent `AccessChanged`, whose client asks `Trust` and
    /// `Invites` again. Never in the numbered log: it takes no seq, so a
    /// subscriber not sent it (a member) sees no gap, and a client asks again on every snapshot and resume, so
    /// one missed while it wasn't connected leaves nothing stale. Several
    /// changes before it is sent are told once.
    pub fn access(&self) {
        let mut log = self.log();
        for sub in log.subs.values_mut() {
            if sub.grant.owns_machine() {
                sub.access = true;
                sub.wake.notify_one();
            }
        }
    }

    /// Connection `conn`'s grant gives it `role` in session `id` now: if its
    /// subscription has been told of the session, it is
    /// told so (`Change::Role`), after what it was owed before. One
    /// subscriber's own, so never kept for resuming.
    pub fn role_changed(&self, conn: u64, id: u64, role: Role) {
        let mut log = self.log();
        let seq = log.seq;
        let Some(sub) = log.subs.get_mut(&conn) else { return };
        if sub.missed || !sub.known.contains(&id) {
            return;
        }
        sub.queue_up(seq, Change::Role { session: id, role });
    }

    /// Terminals `terminals` (one, and its helpers) left session `old.id`
    /// for the new session `new.id`, taken private by `by` (`by.you`: they are
    /// this machine's owners): the two sessions are as their shapes say now.
    /// One step under the log's lock: the new session first (listed with
    /// the terminal, to whoever may see it), then the old one's changes,
    /// each terminal's leaving told as [`Change::TakenPrivate`] in place of
    /// a removal. Their listings stay the log's: they are the same terminals.
    pub fn taken_private(&self, old: Shape, new: Shape, terminals: &[u64], by: yori_proto::Person) {
        let mut log = self.log();
        let (from, to) = (old.id, new.id);
        log.shapes.insert(to, new);
        log.update(to);
        log.shapes.insert(from, old);
        let after = log.shapes.get(&from).and_then(|s| listing(s, &log.facts));
        let before = match &after {
            Some(a) => log.shown.insert(from, a.clone()),
            None => log.shown.remove(&from),
        };
        for change in diff(from, before.as_ref(), after.as_ref()) {
            let change = match change {
                Change::TerminalRemoved { session, terminal, .. } if terminals.contains(&terminal) => {
                    Change::TakenPrivate { session, terminal, by: by.clone(), to: Some(to) }
                }
                other => other,
            };
            log.emit(change);
        }
    }

    /// Session `id` is gone, with its terminals.
    pub fn session_gone(&self, id: u64) {
        let mut log = self.log();
        if let Some(old) = log.shapes.remove(&id) {
            for t in old.terminals {
                log.facts.remove(&t);
            }
        }
        log.update(id);
    }

    /// A terminal of session `session` is as `facts` say now. Listed once
    /// its session's shape has it. Returns the seq its listing is at now:
    /// a subscriber that has been sent this far has been told of it. While
    /// sealed, that is the seq its change will take once unsealed, which
    /// no subscriber reaches before then.
    pub fn terminal(&self, session: u64, facts: TerminalFacts) -> u64 {
        let mut log = self.log();
        let id = facts.info.id;
        let before = log.facts.get(&id).cloned();
        if before.as_ref() != Some(&facts) {
            let listed =
                |log: &Log| log.shown.get(&session).and_then(|s| s.terminals.iter().find(|t| t.id == id)).cloned();
            let was = listed(&log);
            let (seen, ports) = (facts.seen.clone(), facts.ports.clone());
            log.facts.insert(id, facts);
            log.update(session);
            // What its listing doesn't say, told apart, of a terminal
            // listed before and still.
            if let Some(before) = before
                && was.is_some()
                && let Some(now) = listed(&log)
            {
                if Some(&now) == was.as_ref() {
                    told_seen_apart(&mut log, session, id, &before.seen, &seen);
                }
                if before.ports != ports {
                    log.emit(Change::Ports { session, terminal: id, ports });
                }
            }
        }
        log.listed_at()
    }
}

fn sub_takes_history(sub: &super::subscriber::Sub, session: u64, is_mic: bool) -> bool {
    sub.grant.owns_machine() && !sub.missed && !sub.only.is_some_and(|o| o != session) && (!is_mic || sub.reads_mic)
}

/// A change of someone's seen turn alone (its listing the same, so no
/// event told it): told to that person only.
fn told_seen_apart(log: &mut Log, session: u64, id: u64, before: &BTreeMap<Person, u64>, seen: &BTreeMap<Person, u64>) {
    let persons: BTreeSet<Person> = before.keys().chain(seen.keys()).copied().collect();
    for person in persons.into_iter().filter(|p| before.get(p) != seen.get(p)) {
        log.seen_changed(session, id, person);
    }
}
