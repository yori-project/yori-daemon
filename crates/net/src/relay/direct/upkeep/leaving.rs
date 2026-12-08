//! What an upkeep does when the way its session goes ends ([`super`]): a
//! direct path, or the first connection, gone dead (or, the first, its
//! dialer's networks changed beneath it); a move that failed;
//! the dial beneath it through the relay ended. The session goes back
//! through the relay, or resumes there.

use super::Upkeep;
use crate::quic::Via;
use crate::quic::going_direct::unacknowledged_for;
use crate::quic::moving::handover::Unmoved;
use crate::relay::dialed::DialHeard;
use crate::relay::direct::probe::End;
use std::net::SocketAddr;
use std::time::Instant;

impl Upkeep {
    /// The direct path is left for the relay at once when its socket
    /// closed or the send rule failed for its pair, at the look that found
    /// it, as when what the connection sent there has gone
    /// unacknowledged too long; the first connection, dialed straight, when
    /// what it sent has, or at the end that dialed
    /// when a look finds this end's networks changed beneath it.
    pub(super) fn leave_a_dead_path(&mut self, now: Instant) {
        let waited = unacknowledged_for(&self.session.conn(), now);
        let quiet = waited.filter(|waited| *waited >= self.quiet);
        if self.going.is_on_first() {
            let heard = now - waited.unwrap_or_default();
            let pings = match quiet {
                Some(_) => self.going.leave_first(heard, now),
                None => self.first_networks_looked(heard, now),
            };
            if !self.going.is_on_first() {
                self.act(&pings);
            }
            return;
        }
        let dead = self.going.path().is_some_and(|proof| self.beneath.path_dead(&proof));
        if self.going.direct().is_some() && (dead || quiet.is_some()) {
            let pings = self.going.unanswered(now);
            self.act(&pings);
        }
    }

    /// The first connection, last acknowledged at `heard`, meets this
    /// end's networks as the last look found them, at the end that dialed:
    /// the end that accepted moves nothing, its dialer moving the session.
    /// The addresses to ping.
    fn first_networks_looked(&mut self, heard: Instant, now: Instant) -> Vec<SocketAddr> {
        let Some(snapshot) = self.on_networks.snapshot().filter(|_| self.end == End::Dialer) else {
            return Vec::new();
        };
        self.going.networks_looked(&snapshot, heard, now)
    }

    /// A move this end began is over: one that failed leaves its path. A
    /// failed move back through the relay, the path it left dead, resumes
    /// the session from when that path was last heard, once for that
    /// path ([`Mover::resume`]).
    pub(super) fn moved(&mut self, failed: Option<Unmoved>, now: Instant) {
        let pings = if failed.is_some() { self.going.unanswered(now) } else { Vec::new() };
        let resumes = failed.is_some() && self.session.via() == Via::Direct;
        if let (true, Some(heard), Some(mover)) = (resumes, self.going.left_path_heard(), &mut self.mover) {
            mover.resume(tokio::time::Instant::from_std(heard));
        }
        self.act(&pings);
    }

    /// The dial beneath the underlying connection now, whose end the end
    /// that dialed watches for, to resume: none at the end that accepted,
    /// none while a move is under way, and none for the one a resume was
    /// begun for already.
    pub(super) fn dial_to_watch(&self) -> Option<DialHeard> {
        if self.mover.as_ref().is_none_or(|mover| mover.is_moving() || mover.resumed()) {
            return None;
        }
        self.session.dial()
    }

    /// The dial beneath the session's underlying connection ended: it
    /// resumes, from when that dial last brought anything.
    pub(super) fn dial_ended(&mut self, dial: Option<DialHeard>) {
        if let (Some(dial), Some(mover)) = (dial, &mut self.mover) {
            mover.resume(dial.last_heard());
        }
    }
}
