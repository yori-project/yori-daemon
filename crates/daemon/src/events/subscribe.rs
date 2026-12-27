//! Subscribing: a connection's snapshot and the epoch and numbering it is
//! told, resuming from a `seq`, what its sender sends next, and its
//! subscription narrowed or ended.

use super::event_log::Log;
use super::personal::{Told, Viewer, personal_session};
use super::subscriber::Sub;
use super::{BATCH, Begun, Events, Next, Shape, Subscriber, weight};
#[cfg(test)]
use crate::{grant::Grant, terminal::Person};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use tokio::sync::{Notify, watch};
use yori_proto::{Change, Resume, SessionInfo};

/// The epoch a subscription is told: the daemon's, for one of every
/// session it may see; for one of a single session (`only`), one derived
/// from the daemon's and that session's id. A seq is only ever resumed by
/// the kind of subscription it was given to, on any connection.
pub fn epoch_for(epoch: u64, only: Option<u64>) -> u64 {
    // A 64-bit mix (splitmix64's finaliser): different inputs scatter.
    fn mix(mut x: u64) -> u64 {
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        x ^ (x >> 31)
    }
    match only {
        None => epoch,
        Some(session) => mix(epoch ^ mix(session.wrapping_add(0x9e37_79b9_7f4a_7c15))),
    }
}

/// The listed sessions in `shown` that `sub` may see, in the order they
/// started.
fn snapshot(log: Told<'_>, shown: &BTreeMap<u64, SessionInfo>, sub: &Sub) -> Vec<SessionInfo> {
    let mut listed: Vec<&Shape> = log.shapes.values().filter(|s| sub.sees(s.id)).collect();
    listed.sort_by_key(|s| s.created);
    listed.into_iter().filter_map(|s| shown.get(&s.id)).map(|s| sub.personal_session(s.clone(), log)).collect()
}

impl Events {
    /// Session `id`'s listing, if it is listed, as `who` is told it
    /// ([`personal_session`]).
    pub fn listing_for(&self, id: u64, who: &Subscriber) -> Option<SessionInfo> {
        let log = self.log();
        let viewer = Viewer { conn: who.id, person: who.person, device: who.device };
        log.shown.get(&id).map(|s| personal_session(s.clone(), log.told(), viewer, &who.grant))
    }

    /// Connection `conn` subscribes (replacing any subscription it had):
    /// to the sessions `grant` lets it see, or only `only`; resuming after
    /// `after` if the events since are kept. Returns what wakes its sender
    /// and how it begins; the events after that are queued for
    /// [`Events::next`].
    ///
    /// Only an Owner of the machine resumes: a connection granted some
    /// sessions may have been granted another since `after`, which it was
    /// never sent, so it is sent `Missed` and a snapshot.
    #[cfg(test)]
    pub fn subscribe(&self, conn: u64, grant: Grant, only: Option<u64>, after: Option<Resume>) -> (Arc<Notify>, Begun) {
        let person = if grant.owns_machine() { Person::Owner } else { Person::Connection(conn) };
        self.subscribe_as(
            Subscriber { id: conn, grant, person, device: None, reads_ports: true, reads_mic: true },
            only,
            after,
        )
    }

    /// As `subscribe`, for `who`, the person it is told as.
    pub fn subscribe_as(&self, who: Subscriber, only: Option<u64>, after: Option<Resume>) -> (Arc<Notify>, Begun) {
        let Subscriber { id: conn, grant, person, device, reads_ports, reads_mic } = who;
        let mut log = self.log();
        let wake = Arc::new(Notify::new());
        let (epoch, seq, floor) = (log.epoch, log.seq, log.floor);
        let mut sub = Sub {
            grant,
            conn,
            person,
            device,
            reads_ports,
            reads_mic,
            access: false,
            history: VecDeque::new(),
            only,
            known: BTreeSet::new(),
            queue: VecDeque::new(),
            queued: 0,
            missed: false,
            wake: wake.clone(),
            delivered: 0,
            // Its answer is being sent: nothing after it is told before.
            in_flight: Some(seq),
            progress: watch::channel(0).0,
            told: None,
        };
        if !sub.grant.owns_machine() {
            sub.told = Some(0);
        }
        // A subscription of one session has an epoch of its own, so a seq
        // it was given never resumes another kind (or another session's).
        let told = epoch_for(epoch, only);
        // While sealed the listing is already past `seq` (it has what
        // changed since, unnumbered): nobody resumes onto it.
        let resumes = sub.grant.owns_machine() && !log.sealed;
        let begun = match after {
            Some(r) if resumes && r.epoch == told && (floor..=seq).contains(&r.seq) => {
                // It had every session it may see as of `r.seq`, and all of
                // them are sessions it may see now.
                let since: Vec<(u64, Change)> = log.kept.iter().filter(|(s, _)| *s > r.seq).cloned().collect();
                let ids: BTreeSet<u64> =
                    log.shown.keys().copied().chain(since.iter().filter_map(|(_, c)| c.session())).collect();
                sub.known = ids.into_iter().filter(|id| sub.sees(*id)).collect();
                for (s, change) in &since {
                    sub.offer(*s, change, &log.shown);
                }
                // Its answer is on its way; what it is owed after `r.seq`
                // is only queued.
                sub.delivered = r.seq;
                sub.in_flight = Some(r.seq);
                Begun::Resumed { seq }
            }
            _ => {
                let sessions = snapshot(log.told(), &log.shown, &sub);
                sub.known = sessions.iter().map(|s| s.id).collect();
                let pins = sub.pins_in_snapshot(&log.pins);
                Begun::Snapshot { missed: after.is_some(), epoch: told, seq: sub.told_seq(seq), sessions, pins }
            }
        };
        log.subs.insert(conn, sub);
        (wake, begun)
    }

    /// What subscription `wake` of connection `conn` sends next. Calling
    /// it again says the last was sent.
    pub fn next(&self, conn: u64, wake: &Arc<Notify>) -> Next {
        let mut log = self.log();
        let Log { subs, shapes, facts, shown, pins, epoch, seq, machine, .. } = &mut *log;
        let told = Told { shapes, facts, machine, now: crate::identity::now() };
        let Some(sub) = subs.get_mut(&conn).filter(|s| Arc::ptr_eq(&s.wake, wake)) else { return Next::Gone };
        if let Some(sent) = sub.in_flight.take() {
            sub.delivered = sub.delivered.max(sent);
        }
        sub.progress.send_modify(|n| *n = n.wrapping_add(1));
        if sub.missed {
            sub.missed = false;
            let sessions = snapshot(told, shown, sub);
            sub.known = sessions.iter().map(|s| s.id).collect();
            sub.in_flight = Some(*seq);
            let pins = sub.pins_in_snapshot(pins);
            return Next::Missed { epoch: epoch_for(*epoch, sub.only), seq: sub.told_seq(*seq), sessions, pins };
        }
        if sub.queue.is_empty() {
            if std::mem::take(&mut sub.access) {
                return Next::Access;
            }
            if !sub.history.is_empty() {
                let n = sub.history.len().min(BATCH);
                return Next::History(sub.history.drain(..n).collect());
            }
            return Next::Wait;
        }
        let n = sub.queue.len().min(BATCH);
        let batch: Vec<(u64, Change)> = sub.queue.drain(..n).collect();
        sub.queued = sub.queued.saturating_sub(batch.iter().map(|(_, c)| weight(c)).sum());
        sub.in_flight = batch.last().map(|(s, _)| *s);
        let batch = batch.into_iter().map(|(seq, c)| (seq, sub.personal(c, told))).collect();
        Next::Events(sub.number(batch))
    }

    /// Connection `conn`'s grant no longer gives session `id`: nothing queued
    /// about it is sent, and, if it had been told of the session, it is told
    /// the session is gone from what it may see.
    pub fn revoked(&self, conn: u64, id: u64) {
        let mut log = self.log();
        let seq = log.seq;
        let Some(sub) = log.subs.get_mut(&conn) else { return };
        sub.queue.retain(|(_, c)| c.session() != Some(id));
        sub.queued = sub.queue.iter().map(|(_, c)| weight(c)).sum();
        if sub.known.remove(&id) && !sub.missed {
            let gone = Change::SessionRemoved { session: id };
            sub.queued += weight(&gone);
            sub.queue.push_back((seq, gone));
            sub.wake.notify_one();
        }
    }

    /// How far connection `conn`'s subscription has been sent (everything
    /// it is owed up to that seq is on its way), and what changes when it
    /// gets further; `None` if it hasn't subscribed.
    pub fn delivery(&self, conn: u64) -> Option<(u64, watch::Receiver<u64>)> {
        let log = self.log();
        let sub = log.subs.get(&conn)?;
        Some((sub.delivered(log.seq), sub.progress.subscribe()))
    }

    /// Connection `conn` hung up: its subscription ends.
    pub fn unsubscribe(&self, conn: u64) {
        self.log().subs.remove(&conn);
    }
}

/// Wait until connection `conn`'s subscription (if it has one) has been
/// sent the listing as of `seq`: so a terminal channel's `Exited` never
/// overtakes the event that says the terminal exited.
pub async fn listed_first(events: &Events, conn: u64, seq: u64) {
    loop {
        let Some((delivered, mut progress)) = events.delivery(conn) else { return };
        if delivered >= seq {
            return;
        }
        // Its sender came back for more (or the subscription changed): look again.
        let _ = progress.changed().await;
    }
}
