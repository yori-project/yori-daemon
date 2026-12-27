//! One connection's subscription: which sessions and whether the machine's
//! pins it is told, its own numbering when it sees only some sessions, and
//! its queue, bounded, past which it is sent `Missed` and a fresh snapshot.

use super::personal::{Told, Viewer, personal_member, personal_person, personal_session, personal_terminal};
use super::{QUEUED_BYTES, weight};
use crate::grant::Grant;
use crate::terminal::Person;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use tokio::sync::{Notify, watch};
use yori_proto::{Change, Fingerprint, KEPT_EVENTS, Pins, SessionInfo};

/// One connection's subscription.
pub(super) struct Sub {
    pub(super) grant: Grant,
    /// Its connection, and the person it is (D26): who is "you" to it.
    pub(super) conn: u64,
    pub(super) person: Person,
    /// Its device's key's fingerprint: none on this machine's own socket.
    pub(super) device: Option<Fingerprint>,
    /// Its client reads [`Change::Ports`] (`Subscriber::reads_ports`).
    pub(super) reads_ports: bool,
    /// Its client reads microphone facts and `Happened::MicUsed` entries.
    pub(super) reads_mic: bool,
    /// Who has access changed since it was last told: it is
    /// sent `AccessChanged`, which takes no seq. Only for an Owner of the
    /// machine.
    pub(super) access: bool,
    /// Session histories' new entries it hasn't been sent yet, by session: each
    /// goes as `HistoryAdded`, which takes no seq. Only for an Owner of the
    /// machine.
    pub(super) history: VecDeque<(u64, yori_proto::HistoryEntry)>,
    /// Only this session, if it asked for one.
    pub(super) only: Option<u64>,
    /// The sessions it has been sent (in its snapshot, or added since).
    pub(super) known: BTreeSet<u64>,
    pub(super) queue: VecDeque<(u64, Change)>,
    /// What its queue weighs ([`weight`]): at most [`QUEUED_BYTES`].
    pub(super) queued: usize,
    /// Its queue overflowed: what it was owed is dropped, and it is sent
    /// `Missed` and a fresh snapshot next.
    pub(super) missed: bool,
    /// Wakes its sender; also tells this subscription from the next one
    /// on the same connection.
    pub(super) wake: Arc<Notify>,
    /// Its sender has handed the connection everything this subscriber is
    /// owed up to this seq; and what it was given last (a batch, or a
    /// snapshot), up to which seq, while it is being sent.
    pub(super) delivered: u64,
    pub(super) in_flight: Option<u64>,
    /// Bumped whenever its sender comes back for more, so a channel waiting
    /// for its listing to be sent looks again ([`Events::delivery`]).
    pub(super) progress: watch::Sender<u64>,
    /// A connection granted some sessions is told a numbering of its own:
    /// how many events it has been told. `None` for an Owner
    /// of the machine, told the daemon's `seq`.
    pub(super) told: Option<u64>,
}

impl Sub {
    /// It may be told about session `id`.
    pub(super) fn sees(&self, id: u64) -> bool {
        self.only.is_none_or(|o| o == id) && self.grant.sees(id)
    }

    /// It is told the machine's pins: an Owner of the machine, subscribed
    /// to every session.
    fn sees_pins(&self) -> bool {
        self.only.is_none() && self.grant.owns_machine()
    }

    /// The pins its snapshot carries.
    pub(super) fn pins_in_snapshot(&self, pins: &Pins) -> Option<Pins> {
        self.sees_pins().then(|| pins.clone())
    }

    /// The seq it is told for where the daemon's log is at `seq`.
    pub(super) fn told_seq(&self, seq: u64) -> u64 {
        self.told.unwrap_or(seq)
    }

    /// The seqs it is told for `batch` (the daemon's seqs): its own, one
    /// more each, if it numbers its own.
    pub(super) fn number(&mut self, batch: Vec<(u64, Change)>) -> Vec<(u64, Change)> {
        match &mut self.told {
            None => batch,
            Some(told) => batch
                .into_iter()
                .map(|(_, change)| {
                    *told += 1;
                    (*told, change)
                })
                .collect(),
        }
    }

    /// Everything up to this seq that it is owed has been handed to its
    /// connection: with nothing queued or being sent, all there is (`now`).
    pub(super) fn delivered(&self, now: u64) -> u64 {
        if self.in_flight.is_none() && self.queue.is_empty() && !self.missed { now } else { self.delivered }
    }

    /// Queue `change` (event `seq`) if it is about a session this
    /// subscriber may see. A session it may see but hasn't been sent (its
    /// grant gave it one since) is sent whole, as it is now, first.
    pub(super) fn offer(&mut self, seq: u64, change: &Change, shown: &BTreeMap<u64, SessionInfo>) {
        // Nothing that is one subscriber's own.
        if self.missed || matches!(change, Change::Role { .. }) {
            return;
        }
        let change = match change {
            Change::Ports { .. } => match self.ports_told(change, shown) {
                Some(told) => Cow::Owned(told),
                None => return,
            },
            _ => Cow::Borrowed(change),
        };
        let Some(id) = change.session() else {
            self.offer_machine_wide(seq, &change);
            return;
        };
        if let Some(change) = self.session_change(id, &change, shown) {
            self.queue_up(seq, change);
        }
    }

    /// Queue `change`, about no session, if its grant may be told it: the
    /// machines this home dials to an Owner of the machine (the grant
    /// `Machines` answers), the machine's pins to a subscription its
    /// snapshot sent them to.
    fn offer_machine_wide(&mut self, seq: u64, change: &Change) {
        let sees = match change {
            Change::Machines => self.grant.owns_machine(),
            _ => self.sees_pins(),
        };
        if sees {
            self.queue_up(seq, change.clone());
        }
    }

    /// `change`, about session `id`, as it is told to it: not at all if it
    /// may not see the session; as the session whole, first, if it may
    /// but hasn't been sent it.
    fn session_change(&mut self, id: u64, change: &Change, shown: &BTreeMap<u64, SessionInfo>) -> Option<Change> {
        if !self.sees(id) {
            return None;
        }
        if self.known.contains(&id) {
            if let Change::SessionRemoved { .. } = change {
                self.known.remove(&id);
            }
            return Some(change.clone());
        }
        let change = match change {
            Change::SessionRemoved { .. } => return None,
            Change::SessionAdded(_) => change.clone(),
            _ => Change::SessionAdded(shown.get(&id)?.clone()),
        };
        self.known.insert(id);
        Some(change)
    }

    /// How a terminal's ports changing (`change`, a [`Change::Ports`]) is
    /// told to it: as it is to an Owner of the machine whose client reads
    /// ports; as the terminal's listing now to another Owner's, whose
    /// client skips the ports in it and so is told every seq, with no gap
    /// to subscribe again for; to a member, not at all.
    fn ports_told(&self, change: &Change, shown: &BTreeMap<u64, SessionInfo>) -> Option<Change> {
        let Change::Ports { session, terminal, .. } = change else { return None };
        if !self.grant.owns_machine() {
            return None;
        }
        if self.reads_ports {
            return Some(change.clone());
        }
        let listed = shown.get(session)?.terminals.iter().find(|t| t.id == *terminal)?;
        Some(Change::Terminal { session: *session, terminal: listed.clone() })
    }

    /// Queue `change`, unless the queue is full: then what it was owed is
    /// dropped, and it is sent `Missed` and a fresh snapshot next.
    pub(super) fn queue_up(&mut self, seq: u64, change: Change) {
        let w = weight(&change);
        if self.queue.len() >= KEPT_EVENTS || self.queued + w > QUEUED_BYTES {
            self.missed = true;
            self.clear_queue();
            self.known.clear();
        } else {
            self.queue.push_back((seq, change));
            self.queued += w;
        }
        self.wake.notify_one();
    }

    pub(super) fn clear_queue(&mut self) {
        self.queue.clear();
        self.queued = 0;
        // A fresh snapshot follows, and its client reads the histories it
        // shows again: no entry from before is sent after it.
        self.history.clear();
    }

    /// `change` as this subscriber is told it: each member as
    /// [`personal_member`] has it, who ended or removed a terminal as
    /// [`personal_person`] has them, and a session's listing with the role
    /// its grant gives it there now.
    pub(super) fn personal(&self, change: Change, log: Told<'_>) -> Change {
        match change {
            Change::SessionAdded(s) => Change::SessionAdded(self.personal_session(s, log)),
            Change::Member { session, mut member } => {
                personal_member(&mut member, log.shapes.get(&session), log, self.viewer());
                Change::Member { session, member }
            }
            Change::Terminal { session, mut terminal } => {
                personal_terminal(&mut terminal, log, self.viewer(), &self.grant);
                Change::Terminal { session, terminal }
            }
            Change::TerminalRemoved { session, terminal, mut by } => {
                if let Some(by) = &mut by {
                    personal_person(by, self.viewer(), log.machine);
                }
                Change::TerminalRemoved { session, terminal, by }
            }
            // Where it went and who moved it ("you" to that person's own),
            // only to a subscriber who may see it there; to anyone else it
            // is a terminal removed, nobody named (silent).
            Change::TakenPrivate { session, terminal, mut by, to } => match to.filter(|to| self.sees(*to)) {
                Some(to) => {
                    by.you = by.you && self.person == Person::Owner;
                    Change::TakenPrivate { session, terminal, by, to: Some(to) }
                }
                None => Change::TerminalRemoved { session, terminal, by: None },
            },
            other => other,
        }
    }

    pub(super) fn personal_session(&self, s: SessionInfo, log: Told<'_>) -> SessionInfo {
        personal_session(s, log, self.viewer(), &self.grant)
    }

    fn viewer(&self) -> Viewer {
        Viewer { conn: self.conn, person: self.person, device: self.device }
    }
}
