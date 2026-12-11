//! The log itself: the listing it keeps, each change numbered and offered
//! to every subscriber, the events kept for resuming, and the changes
//! counted while a handover has it sealed.

use super::personal::Told;
use super::subscriber::Sub;
use super::{KEPT_BYTES, Shape, TerminalFacts, diff, listing, weight};
use crate::terminal::Person;
use std::collections::{BTreeMap, VecDeque};
use yori_proto::{Change, KEPT_EVENTS, Pins, SessionInfo};

pub(super) struct Log {
    /// Random for each daemon that didn't carry on from another's planned
    /// restart: a client that sees another epoch drops what it had.
    pub(super) epoch: u64,
    /// The last event's.
    pub(super) seq: u64,
    /// The lowest `seq` a client may resume from: every event after it is
    /// kept.
    pub(super) floor: u64,
    pub(super) kept: VecDeque<(u64, Change)>,
    /// What `kept` weighs ([`weight`]): at most [`KEPT_BYTES`].
    pub(super) kept_bytes: usize,
    /// A handover took the seq ([`Events::seal`]): changes since get no
    /// seq and reach nobody until the handover fails ([`Events::unseal`]).
    /// The next daemon numbers from that seq on.
    pub(super) sealed: bool,
    /// Changes since the seal, counted, never kept: the seq each takes
    /// once unsealed is `seq` plus its place among them.
    pub(super) pending: u64,
    pub(super) shapes: BTreeMap<u64, Shape>,
    pub(super) facts: BTreeMap<u64, TerminalFacts>,
    /// Each listed session's listing, as the last event left it.
    pub(super) shown: BTreeMap<u64, SessionInfo>,
    /// The machine's pins and groups, as the last event left them.
    pub(super) pins: Pins,
    /// By connection: one subscription each.
    pub(super) subs: BTreeMap<u64, Sub>,
    /// This machine's name: how a member is told of its owners.
    pub(super) machine: String,
    /// Who is removing each terminal about to leave its session's listing
    /// (by id), as the log keeps people: its removal names them
    /// ([`Events::removing`](super::Events::removing)).
    pub(super) removers: BTreeMap<u64, yori_proto::Person>,
}

impl Log {
    /// What a listing sent now is personalised from.
    pub(super) fn told(&self) -> Told<'_> {
        Told { shapes: &self.shapes, facts: &self.facts, machine: &self.machine, now: crate::identity::now() }
    }

    /// Session `id`'s listing may have changed: an event for each change
    /// (held, while sealed), a terminal's removal naming who removed it.
    pub(super) fn update(&mut self, id: u64) {
        let after = self.shapes.get(&id).and_then(|s| listing(s, &self.facts));
        let before = match &after {
            Some(a) => self.shown.insert(id, a.clone()),
            None => self.shown.remove(&id),
        };
        for change in diff(id, before.as_ref(), after.as_ref()) {
            let change = match change {
                Change::TerminalRemoved { session, terminal, .. } => {
                    Change::TerminalRemoved { session, terminal, by: self.removers.remove(&terminal) }
                }
                other => other,
            };
            self.emit(change);
        }
    }

    /// `change` is the next event, or, while sealed, counted for one.
    pub(super) fn emit(&mut self, change: Change) {
        if !self.sealed {
            self.record(change);
            return;
        }
        // Counted, not kept: a handover that never finishes keeps nothing
        // (anyone may attach and close in a loop meanwhile).
        self.pending += 1;
    }

    /// The seq the listing is at once every change so far has a seq: while
    /// sealed, what the pending ones will take when unsealed.
    pub(super) fn listed_at(&self) -> u64 {
        if self.sealed { self.seq + self.pending } else { self.seq }
    }

    /// The changes since the seal are numbered (each taking its seq) but
    /// none is sent: every subscriber is sent `Missed` and a fresh
    /// snapshot instead, and nobody resumes from before now.
    /// Every subscriber is woken, and anyone waiting for one to be sent
    /// further (`listed_first`) looks again.
    pub(super) fn skip_pending(&mut self) {
        self.seq += std::mem::take(&mut self.pending);
        self.floor = self.seq;
        self.kept.clear();
        self.kept_bytes = 0;
        for sub in self.subs.values_mut() {
            sub.missed = true;
            sub.clear_queue();
            sub.known.clear();
            sub.wake.notify_one();
            sub.progress.send_modify(|n| *n = n.wrapping_add(1));
        }
    }

    /// `change` is the next event: numbered, offered to every subscriber,
    /// and kept.
    fn record(&mut self, change: Change) {
        self.seq += 1;
        let seq = self.seq;
        for sub in self.subs.values_mut() {
            sub.offer(seq, &change, &self.shown);
        }
        self.keep(seq, change);
    }

    /// What person `person` has seen of terminal `id`'s agent changed, and
    /// nothing else of its listing did: its listing again,
    /// told only to that person's subscriptions, each filling in its own
    /// seen turn as it is sent ([`personal_terminal`]). Nobody else learns
    /// that anyone looked. The machine's owners resume by the daemon's seq,
    /// so for them it is an event like any other, numbered and kept, but
    /// offered only to their subscriptions (every subscription that resumes
    /// is theirs); a member is told a numbering of their own and never
    /// resumes, so theirs is queued for them alone. While sealed, nobody
    /// is told (as any change): the next daemon, or a fresh snapshot, says
    /// it.
    pub(super) fn seen_changed(&mut self, session: u64, id: u64, person: Person) {
        let shown = self.shown.get(&session).and_then(|s| s.terminals.iter().find(|t| t.id == id));
        // With no agent listed there is no seen turn to tell.
        let Some(terminal) = shown.filter(|t| t.agent.is_some()).cloned() else { return };
        let change = Change::Terminal { session, terminal };
        if self.sealed {
            if person == Person::Owner {
                self.pending += 1;
            }
            return;
        }
        if person == Person::Owner {
            self.seq += 1;
            let seq = self.seq;
            for sub in self.subs.values_mut().filter(|s| s.person == person) {
                sub.offer(seq, &change, &self.shown);
            }
            self.keep(seq, change);
            return;
        }
        let seq = self.seq;
        for sub in self.subs.values_mut() {
            let theirs = sub.person == person;
            if theirs && !sub.missed && sub.sees(session) && sub.known.contains(&session) {
                sub.queue_up(seq, change.clone());
            }
        }
    }

    /// Event `seq`, `change`, is kept for resuming, the oldest going past
    /// [`KEPT_EVENTS`] or [`KEPT_BYTES`].
    fn keep(&mut self, seq: u64, change: Change) {
        let w = weight(&change);
        while self.kept.len() >= KEPT_EVENTS || (!self.kept.is_empty() && self.kept_bytes + w > KEPT_BYTES) {
            let Some((dropped, old)) = self.kept.pop_front() else { break };
            self.kept_bytes = self.kept_bytes.saturating_sub(weight(&old));
            self.floor = dropped;
        }
        self.kept.push_back((seq, change));
        self.kept_bytes += w;
    }
}
