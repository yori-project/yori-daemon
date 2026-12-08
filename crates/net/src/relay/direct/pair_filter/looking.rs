//! What a look does with a socket's pair filter ([`super`]): what it is
//! to evaluate (every pair held or queued, and the destinations whose
//! source the system picks), the send rule evaluated for each off the
//! async threads, and what the filter takes back.

use super::{Claim, Entry, PairFilter, Queued, Scope, Table, Toward};
use crate::relay::direct::send_rule::{self, Kept, Pair};
use crate::relay::direct::system_networks::routes::Routes;
use crate::relay::direct::system_networks::snapshot::Snapshot;
use std::collections::HashSet;
use std::net::IpAddr;
use std::time::Duration;
use tokio::time::Instant;

/// What a look evaluates of one filter.
pub(crate) struct Asked {
    /// Every pair held or queued.
    pub pairs: Vec<Pair>,
    /// The destinations whose source the system picks is asked.
    pub towards: Vec<IpAddr>,
    /// Where the pairs' address must still be.
    pub kept: Kept,
}

/// What a look found for one filter: whether the rule holds for each
/// pair, and where the system sends to each destination from.
#[derive(Default)]
pub(crate) struct Found {
    pub pairs: Vec<(Pair, bool)>,
    pub towards: Vec<(IpAddr, Option<IpAddr>)>,
}

impl PairFilter {
    /// What a look is to evaluate.
    pub(crate) fn asked(&self) -> Asked {
        let kept = match self.scope {
            Scope::Socket { on, .. } => Kept::Epoch(on),
            Scope::Listener { .. } | Scope::Unbound => Kept::OnTheMachine,
        };
        let table = self.table.lock().unwrap();
        let mut pairs: Vec<Pair> = table.pairs.keys().copied().collect();
        let mut towards: Vec<IpAddr> = table.towards.keys().copied().collect();
        for queued in &table.queued {
            match *queued {
                Queued::Pair(pair) if !table.pairs.contains_key(&pair) => pairs.push(pair),
                Queued::Toward(to) if !table.towards.contains_key(&to) => towards.push(to),
                Queued::Pair(_) | Queued::Toward(_) => {}
            }
        }
        Asked { pairs, towards, kept }
    }

    /// Take what a look `found` at `now`, which read the networks: the
    /// filter is relay-only no more, the answers replace those before, what is no longer used is forgotten, and what was queued is
    /// held while there is room ([`super::MOST`]; past it, it is asked again at
    /// its next transmit), or whatever the room when a flow's starter or
    /// the relay connection asked for it. Then, if the rule fails for the
    /// relay connection's pair, that connection is cut at once.
    pub(crate) fn found(&self, found: Found, now: Instant) {
        let cut = {
            let mut table = self.table.lock().unwrap();
            table.relay_only = false;
            table.take(found, now, self.timing.forget_after);
            table.relay_cut()
        };
        if let Some(cut) = cut {
            cut();
        }
    }
}

impl PairFilter {
    /// Where a listener's socket sends to `to` from: the address it is
    /// bound to, or, bound to every address, where the system sends there
    /// as the last look found (`None` before a look found it). What its
    /// probes there are pinned to, so each pong is matched to where its
    /// ping left from. `None` for a dialer's socket.
    pub(crate) fn source_toward(&self, to: IpAddr) -> Option<IpAddr> {
        if !matches!(self.scope, Scope::Listener { .. }) {
            return None;
        }
        self.source(&mut self.table.lock().unwrap(), None, to.to_canonical())
    }
}

impl Table {
    /// Take what a look `found` at `now` ([`PairFilter::found`]).
    fn take(&mut self, found: Found, now: Instant, forget_after: Duration) {
        let (starting_pairs, starting_towards) = self.starting_of(&found);
        let evaluated: HashSet<Queued> = (found.pairs.iter().map(|(pair, _)| Queued::Pair(*pair)))
            .chain(found.towards.iter().map(|(to, _)| Queued::Toward(*to)))
            .collect();
        self.queued.retain(|queued| !evaluated.contains(queued));
        self.starting.retain(|queued| !evaluated.contains(queued));
        let fresh: Vec<(Pair, bool)> =
            found.pairs.into_iter().filter(|(pair, holds)| !self.answered(*pair, *holds)).collect();
        let fresh_towards: Vec<(IpAddr, Option<IpAddr>)> = found
            .towards
            .into_iter()
            .filter(|(to, from)| self.towards.get_mut(to).map(|toward| toward.from = *from).is_none())
            .collect();
        self.forget(now, forget_after);
        let claim = |starting: bool| if starting { Claim::Starting } else { Claim::IfRoom };
        for (pair, holds) in fresh {
            let entry = Entry { holds, used: now, kept_until: None };
            self.hold(pair, entry, claim(starting_pairs.contains(&pair)));
        }
        for (to, from) in fresh_towards {
            self.hold_toward(to, Toward { from, used: now }, claim(starting_towards.contains(&to)));
        }
    }

    /// The rule's answer for `pair` is `holds` now: whether it was held,
    /// and took it.
    fn answered(&mut self, pair: Pair, holds: bool) -> bool {
        self.pairs.get_mut(&pair).map(|entry| entry.holds = holds).is_some()
    }

    /// Of what a look `found`, the pairs and destinations a flow's starter
    /// or the relay connection asked for: those queued so, the pairs of
    /// the sources found toward destinations queued so, and the relay
    /// connection's.
    fn starting_of(&self, found: &Found) -> (HashSet<Pair>, HashSet<IpAddr>) {
        let towards: HashSet<IpAddr> =
            found.towards.iter().map(|(to, _)| *to).filter(|to| self.starting.contains(&Queued::Toward(*to))).collect();
        let from_towards = found.towards.iter().filter(|(to, _)| towards.contains(to));
        let pairs = (found.pairs.iter().map(|(pair, _)| *pair))
            .filter(|pair| self.starting.contains(&Queued::Pair(*pair)))
            .chain(from_towards.filter_map(|(to, from)| from.map(|from| Pair::new(from, *to))))
            .chain(self.relay.as_ref().map(|relay| relay.pair))
            .collect();
        (pairs, towards)
    }
}

/// What a look finds for `asked`, on a machine whose networks `snapshot`
/// has and whose routes `routes` answers. A pair whose route lookup went
/// unanswered isn't found: a held one keeps its last answer, and a queued
/// one stays queued for the next look. Blocks (it asks the routes).
pub(crate) fn evaluate_asked(asked: Asked, snapshot: &Snapshot, routes: &dyn Routes) -> Found {
    let Asked { mut pairs, towards, kept } = asked;
    let towards: Vec<(IpAddr, Option<IpAddr>)> = towards.into_iter().map(|to| (to, routes.toward(to))).collect();
    for (to, from) in &towards {
        let Some(from) = from else { continue };
        let pair = Pair::new(*from, *to);
        if !pairs.contains(&pair) {
            pairs.push(pair);
        }
    }
    let pairs =
        pairs.into_iter().filter_map(|pair| Some((pair, send_rule::holds(snapshot, pair, kept, routes)?))).collect();
    Found { pairs, towards }
}
