//! What a listener's socket, or a dialer's place, does as the process's
//! networks change (places and the
//! listener act on each snapshot): for every connection beneath it at
//! once, the sockets it has ([`Beneath::looked`]), the addresses it tells,
//! and when its connection to the relay is to be taken over from
//! elsewhere ([`Here`], which that connection follows:
//! `crate::relay::follow`): its socket closed, or the send rule failing
//! for its pair, which the look's pair filters have silenced
//! already. It acts on each look the process takes ([`SystemNetworks`]),
//! for as long as an upkeep or a follower holds it, and tells each look
//! acted on ([`OnNetworks::acted`]), at which an upkeep leaves a path
//! that can carry nothing now. An upkeep about to ping asks for a look
//! first ([`OnNetworks::look_now`]), so no ping goes from a new network
//! with the probe ids of the old one. While the networks can't be read it
//! tells nothing.

use super::beneath::{Beneath, RelayFlow};
use super::send_rule::Pair;
use super::system_networks::SystemNetworks;
use super::system_networks::looks::{LookAsked, Looks};
use super::system_networks::snapshot::Snapshot;
use std::sync::{Arc, Weak};
use tokio::sync::watch;

/// The addresses this end tells, by the socket that answers there: `None`
/// until the first look is done.
pub(crate) type Looked = Option<Vec<super::exchange::ToldSocket>>;

/// How often the connection to the relay was to be taken over from
/// elsewhere. `None` until the first look is done.
pub(crate) type Here = Option<Network>;

/// The local address the relay is reached from now, as the routes say:
/// `None` while there is no relay, or no route to it.
pub(crate) type Route = Option<std::net::IpAddr>;

/// Where the connection to the relay goes out from, by how many times the
/// looks found it gone from there: the socket it went out of closed, the
/// listener's relay source left its network, or the send rule failed for
/// its pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Network {
    pub moves: u64,
}

/// One socket acting on the process's looks.
pub(crate) struct OnNetworks {
    looks: Arc<Looks>,
    told: watch::Receiver<Looked>,
    here: watch::Receiver<Here>,
    route: watch::Receiver<Route>,
    /// The number of the last look asked for that this socket has acted
    /// on.
    done: watch::Receiver<u64>,
    acting: tokio::task::JoinHandle<()>,
}

impl Drop for OnNetworks {
    fn drop(&mut self) {
        self.acting.abort();
    }
}

/// What the acting tells.
struct Telling {
    told: watch::Sender<Looked>,
    here: watch::Sender<Here>,
    route: watch::Sender<Route>,
    done: watch::Sender<u64>,
}

impl OnNetworks {
    /// What the socket `beneath` does as the networks change: what its
    /// connections hold already, or begun now.
    pub(crate) fn of(beneath: &Arc<dyn Beneath>) -> Arc<OnNetworks> {
        let paths = beneath.paths();
        let mut kept = paths.on_networks.lock().unwrap();
        if let Some(on) = kept.upgrade() {
            return on;
        }
        let looks = paths.networks().looks();
        let ((told, told_rx), (here, here_rx)) = (watch::channel(None), watch::channel(None));
        let ((route, route_rx), (done, done_rx)) = (watch::channel(None), watch::channel(0));
        let telling = Telling { told, here, route, done };
        let acting = tokio::spawn(act(Arc::downgrade(beneath), looks.clone(), telling));
        let on = Arc::new(OnNetworks { looks, told: told_rx, here: here_rx, route: route_rx, done: done_rx, acting });
        *kept = Arc::downgrade(&on);
        on
    }

    /// What tells of each change of the addresses this end tells.
    pub(crate) fn told(&self) -> watch::Receiver<Looked> {
        self.told.clone()
    }

    /// What tells of each move to another network, which what a relay
    /// says of the machine never is.
    pub(crate) fn here(&self) -> watch::Receiver<Here> {
        self.here.clone()
    }

    /// What tells of each change of the address the relay is reached from,
    /// which a take-over under way gives way to.
    pub(crate) fn route(&self) -> watch::Receiver<Route> {
        self.route.clone()
    }

    /// Look again now, in a look begun after this is asked: what says
    /// when this socket has acted on it, whatever it found.
    pub(crate) fn look_now(&self) -> LookAsked {
        self.looks.look_now_for(self.done.clone())
    }

    /// What tells of each look this socket has acted on.
    pub(crate) fn acted(&self) -> watch::Receiver<u64> {
        self.done.clone()
    }

    /// The process's networks as the last look found them, once one has.
    pub(crate) fn snapshot(&self) -> Option<Arc<Snapshot>> {
        self.looks.snapshot().borrow().clone()
    }
}

/// Act on each look, for as long as the socket `beneath` is there. Held
/// weakly: what the socket holds may hold this.
async fn act(beneath: Weak<dyn Beneath>, looks: Arc<Looks>, telling: Telling) {
    let (mut done, snapshots) = (looks.done(), looks.snapshot());
    let mut following = Following::default();
    loop {
        let number = *done.borrow_and_update();
        let snapshot = snapshots.borrow().clone();
        if let Some(snapshot) = snapshot {
            let Some(beneath) = beneath.upgrade() else { return };
            look(&beneath, &mut following, &snapshot, &telling).await;
        }
        telling.done.send_replace(number);
        if done.changed().await.is_err() {
            return;
        }
    }
}

/// What a socket made of the looks so far.
#[derive(Default)]
struct Following {
    moves: u64,
    /// The relay connection's pair last found failing: found so again, it
    /// is no news, its take-over under way.
    relay_failing: Option<Pair>,
}

/// Act on one look's `snapshot`. Where the relay is reached from stays as
/// it was when it couldn't be asked.
async fn look(beneath: &Arc<dyn Beneath>, following: &mut Following, snapshot: &Arc<Snapshot>, telling: &Telling) {
    if let Some(route) = route_to_the_relay(beneath).await {
        telling.route.send_if_modified(|was| std::mem::replace(was, route) != route);
    }
    let moved = beneath.looked(snapshot);
    let relay_failing = relay_failing(beneath.as_ref());
    let relay_news = relay_failing.is_some() && following.relay_failing != relay_failing;
    following.relay_failing = relay_failing;
    if moved | relay_news {
        following.moves += 1;
    }
    telling.here.send_if_modified(|here| changes(here, Network { moves: following.moves }));
    telling.told.send_if_modified(|looked| changes(looked, told(beneath.as_ref(), snapshot)));
}

/// What the socket `beneath` tells after a look that published
/// `snapshot`: nothing while the networks can't be read, so the other end
/// pings nothing and no probe id is taken (the owner's answer of
/// 2026-11-24).
fn told(beneath: &dyn Beneath, snapshot: &Snapshot) -> Vec<super::exchange::ToldSocket> {
    if snapshot.unreadable {
        return Vec::new();
    }
    beneath.told(snapshot)
}

/// The connection to the relay's pair, if the send rule failed for it at
/// the last look. Its filter holds it, evaluating it at each look whatever
/// else it holds, and over TCP cuts it at the look that finds it failing
/// ([`super::pair_filter::PairFilter::relay_on`]).
fn relay_failing(beneath: &dyn Beneath) -> Option<Pair> {
    let RelayFlow { pair, filter, cut } = beneath.relay_flow()?;
    filter.relay_on(pair, cut);
    filter.fails(pair).then_some(pair)
}

/// Where the relay is reached from now, asked off the async threads (it
/// blocks): `None` if that couldn't be asked (it panicked).
async fn route_to_the_relay(beneath: &Arc<dyn Beneath>) -> Option<Route> {
    let beneath = beneath.clone();
    let asking = move || beneath.relay_at().and_then(|to| beneath.paths().own().source_toward(to));
    tokio::task::spawn_blocking(asking).await.ok()
}

/// Make `looked` `now`: whether that changed it.
fn changes<T: PartialEq>(looked: &mut Option<T>, now: T) -> bool {
    let changed = looked.as_ref() != Some(&now);
    *looked = Some(now);
    changed
}

/// The process's networks a socket acts on, given what its process gave
/// and where its own addresses come from: a test's listed addresses have
/// networks of their own, and a socket given none has its own view.
pub(crate) fn networks_for(
    own: &super::OwnAddresses,
    given: Option<&SystemNetworks>,
    say: crate::relay::Log,
) -> SystemNetworks {
    match (own, given) {
        (super::OwnAddresses::Listed(file), _) => SystemNetworks::listed(file.clone(), say),
        (super::OwnAddresses::Found, Some(given)) => given.clone(),
        (super::OwnAddresses::Found, None) => SystemNetworks::new(say),
    }
}

#[cfg(test)]
mod tests;
