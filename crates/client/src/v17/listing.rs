//! The daemon's listing as this client has it ([`Listing`]): the last
//! snapshot and every event after it applied in order, with where that
//! leaves it to resume from.

use std::collections::HashMap;
use yori_proto::{self as proto, ServerMsg, SessionInfo};

/// The daemon's listing as this client has it: the last snapshot, every
/// event after it applied, and where that leaves it to resume from (the
/// seq of the last event applied, never more).
pub(super) struct Listing {
    pub(super) epoch: u64,
    pub(super) seq: u64,
    pub(super) sessions: Vec<SessionInfo>,
    /// The machine's pins, if it sent them (an Owner of the machine).
    pub(super) pins: Option<proto::Pins>,
    /// An event was missed: a fresh snapshot has been asked for, and
    /// events are ignored until it comes.
    pub(super) resyncing: bool,
    /// How long each listed terminal's agent state had held when this
    /// client heard it, and when that was.
    pub(super) began: HashMap<u64, Began>,
}

/// How long a terminal's agent state (of that turn) had held when this
/// client heard it, as its daemon said, and when, by this client's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Began {
    state: proto::AgentState,
    turn: u64,
    pub(super) held: std::time::Duration,
    pub(super) heard: std::time::Instant,
}

impl Listing {
    /// The terminals of `sessions` were just listed so, at `now`: how long
    /// each one's agent state had held. The same state of the same turn,
    /// said again (the daemon counts whole seconds), keeps what was heard
    /// first while the two agree within two seconds, so it never jumps.
    fn heard(&mut self, terminals: &[&proto::TerminalInfo], now: std::time::Instant) {
        for t in terminals {
            let Some(agent) = &t.agent else {
                self.began.remove(&t.id);
                continue;
            };
            let held = std::time::Duration::from_secs(agent.since);
            let kept = self.began.get(&t.id).filter(|b| {
                let then = b.held + now.saturating_duration_since(b.heard);
                let apart = then.abs_diff(held);
                b.state == agent.state && b.turn == agent.turn && apart < std::time::Duration::from_secs(2)
            });
            if kept.is_none() {
                self.began.insert(t.id, Began { state: agent.state, turn: agent.turn, held, heard: now });
            }
        }
    }

    /// Forget every terminal no longer listed.
    fn prune(&mut self) {
        let listed: std::collections::HashSet<u64> =
            self.sessions.iter().flat_map(|s| &s.terminals).map(|t| t.id).collect();
        self.began.retain(|id, _| listed.contains(id));
    }
}

/// What a message on channel 0 did to the listing.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Took {
    /// The listing changed.
    Changed,
    /// Nothing to show.
    Same,
    /// An event came after a gap: ask for a fresh snapshot.
    Gap,
}

/// Event `seq`, whose change this client can't read (a later release's,
/// or one its daemon's major doesn't carry yet), into `listing`: missed,
/// so it takes a fresh snapshot, whatever its connection sees. Its seq
/// moves on, so a connection that ends meanwhile resumes past it.
pub(super) fn skip_change(listing: &mut Option<Listing>, seq: u64) -> Took {
    let Some(listing) = listing.as_mut() else { return Took::Same };
    if listing.resyncing || seq <= listing.seq {
        return Took::Same;
    }
    listing.seq = seq;
    listing.resyncing = true;
    Took::Gap
}

/// Take `msg` into `listing`. A connection that sees every session
/// (`sees_all`: an Owner of the machine) is sent every seq, so an event
/// that isn't the one after the last applied is a gap; one that sees only
/// some sessions sees the gaps of the others' changes (protocol.md,
/// Events and snapshots).
pub(super) fn take(listing: &mut Option<Listing>, msg: &ServerMsg, sees_all: bool) -> Took {
    match msg {
        ServerMsg::Snapshot { epoch, seq, sessions, pins, .. } => {
            arrived(sessions);
            let began = listing.take().map(|l| l.began).unwrap_or_default();
            let mut fresh = Listing {
                epoch: *epoch,
                seq: *seq,
                sessions: sessions.clone(),
                pins: pins.clone(),
                resyncing: false,
                began,
            };
            let terminals: Vec<_> = sessions.iter().flat_map(|s| &s.terminals).collect();
            fresh.heard(&terminals, std::time::Instant::now());
            fresh.prune();
            *listing = Some(fresh);
            Took::Changed
        }
        // Where the daemon is now. The events since the client's seq come
        // after it, and each moves the seq on as it is applied: a
        // connection that ends before they have all come resumes from the
        // last one applied, never past one it didn't get.
        ServerMsg::Resumed { .. } => Took::Same,
        ServerMsg::Event { seq, change } => {
            let Some(listing) = listing.as_mut() else { return Took::Same };
            if listing.resyncing || *seq <= listing.seq {
                return Took::Same;
            }
            if sees_all && *seq != listing.seq + 1 {
                listing.resyncing = true;
                return Took::Gap;
            }
            change.apply(&mut listing.sessions);
            change.apply_pins(&mut listing.pins);
            listing.seq = *seq;
            let now = std::time::Instant::now();
            match change {
                proto::Change::Terminal { terminal, .. } => listing.heard(&[terminal], now),
                proto::Change::SessionAdded(s) => {
                    arrived(std::slice::from_ref(s));
                    listing.heard(&s.terminals.iter().collect::<Vec<_>>(), now);
                }
                proto::Change::TerminalRemoved { .. }
                | proto::Change::SessionRemoved { .. }
                | proto::Change::TakenPrivate { .. } => listing.prune(),
                _ => {}
            }
            Took::Changed
        }
        _ => Took::Same,
    }
}

/// `sessions` just arrived whole: each sent without this client's role in
/// it, which every daemon able to connect says, is logged now, once, and
/// left out of the app's sessions ([`super::sessions::sessions`]).
fn arrived(sessions: &[SessionInfo]) {
    for s in sessions.iter().filter(|s| s.role.is_none()) {
        tracing::warn!("the daemon sent session {:016x} without this client's role in it: left out", s.id);
    }
}
