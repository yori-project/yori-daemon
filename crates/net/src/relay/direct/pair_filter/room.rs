//! The room a pair filter has ([`super`]): at most [`MOST`] pairs held,
//! destinations whose source the system picks, and things queued. What a
//! flow's starter or the relay connection asks for is always let in,
//! another forgotten for it: of the pairs, the one nothing has sent on
//! for longest, failing ones before those that hold, never the relay
//! connection's own nor a pong's still kept; so a take-over is never
//! starved of its pair by a filter full of other flows.

use super::{Claim, Entry, MOST, Queued, Table, Toward};
use crate::relay::direct::send_rule::Pair;
use std::net::IpAddr;
use tokio::time::Instant;

impl Table {
    /// Queue `queued` with `claim`: whether it was newly queued (one queued
    /// already only takes the better claim). A starter's claim takes the
    /// place of the oldest thing queued with none when the queue is full.
    pub(super) fn queue(&mut self, queued: Queued, claim: Claim) -> bool {
        let starting = claim == Claim::Starting;
        if self.queued.contains(&queued) {
            if starting {
                self.starting.insert(queued);
            }
            return false;
        }
        if self.queued.len() >= MOST && !(starting && self.unqueue_one_with_no_claim()) {
            return false;
        }
        self.queued.push(queued);
        if starting {
            self.starting.insert(queued);
        }
        true
    }

    /// Drop the oldest thing queued that no starter asked for: whether
    /// there was one.
    fn unqueue_one_with_no_claim(&mut self) -> bool {
        let Some(at) = self.queued.iter().position(|queued| !self.starting.contains(queued)) else { return false };
        self.queued.remove(at);
        true
    }

    /// Hold `pair` as `entry`, while there is room, or with a starter's
    /// claim by forgetting another first.
    pub(super) fn hold(&mut self, pair: Pair, entry: Entry, claim: Claim) {
        if self.pairs.len() >= MOST {
            let Some(forgotten) = self.idlest(entry.used).filter(|_| claim == Claim::Starting) else { return };
            self.pairs.remove(&forgotten);
        }
        self.pairs.insert(pair, entry);
    }

    /// The pair that may be forgotten for one with a claim at `now`: the
    /// failing pair nothing has sent on for longest, else the holding one;
    /// never the relay connection's, nor a pong's still kept.
    fn idlest(&self, now: Instant) -> Option<Pair> {
        let relay = self.relay.as_ref().map(|relay| relay.pair);
        let may_go =
            |pair: &Pair, entry: &Entry| Some(*pair) != relay && entry.kept_until.is_none_or(|until| until <= now);
        let candidates = self.pairs.iter().filter(|(pair, entry)| may_go(pair, entry));
        candidates.min_by_key(|(_, entry)| (entry.holds, entry.used)).map(|(pair, _)| *pair)
    }

    /// Hold where the system sends to `to` from, as for a pair.
    pub(super) fn hold_toward(&mut self, to: IpAddr, toward: Toward, claim: Claim) {
        if self.towards.len() >= MOST {
            let idlest = self.towards.iter().min_by_key(|(_, toward)| toward.used).map(|(to, _)| *to);
            let Some(forgotten) = idlest.filter(|_| claim == Claim::Starting) else { return };
            self.towards.remove(&forgotten);
        }
        self.towards.insert(to, toward);
    }
}
