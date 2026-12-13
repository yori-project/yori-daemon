//! The places a process has at relays: one
//! for each relay it dials through and key it proves there, shared by
//! every dialer the process makes with the same [`RelayPlaces`]. Dials of
//! one relay take their turn to find or make its place, so two at once
//! share one connection to it. A process that ends gives every place it
//! has up first, and waits for the relay to have read it
//! ([`RelayPlaces::leave_all`]).

use super::{MadeWith, Place, PlaceFailed, PlaceSockets};
use crate::key::{DeviceKey, PublicKey};
use crate::relay::direct::OwnAddresses;
use crate::relay::{Checked, Log, Relay, SystemNetworks};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

/// A process's places at relays: made once by whoever owns the process
/// (`yori`, the app, a daemon), and given to each dialer it makes
/// ([`crate::quic::Dialer::placed`]). Clones share the places.
#[derive(Clone, Default)]
pub struct RelayPlaces {
    places: Arc<Places>,
}

impl std::fmt::Debug for RelayPlaces {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayPlaces").finish_non_exhaustive()
    }
}

impl RelayPlaces {
    /// Places whose lines go to `log`, hearing what the system says of
    /// its networks through `networks`, the process's own.
    pub fn new(log: Option<Arc<dyn Fn(String) + Send + Sync>>, networks: Option<SystemNetworks>) -> RelayPlaces {
        let placing = Placing { log, networks, leaves: Leaves::default() };
        RelayPlaces { places: Arc::new(Places { by_relay: Mutex::default(), placing }) }
    }

    /// The process is ending: give every place it has at a relay up now,
    /// and wait for each relay to have read it, those whose last use went
    /// earlier too. Bounded by each leave's own bound (a take-over under
    /// way, then `relay_leave_wait`); no fresh connection is made after.
    pub async fn leave_all(&self) {
        let kept: Vec<Kept> = self.places.by_relay.lock().unwrap().values().cloned().collect();
        let mut live = Vec::new();
        for kept in kept {
            live.extend(kept.lock().await.upgrade());
        }
        futures_util::future::join_all(live.iter().map(|place| place.leave_now())).await;
        self.places.placing.leaves.all_done().await;
    }

    pub(crate) fn places(&self) -> &Arc<Places> {
        &self.places
    }

    /// Tests: the room left for packets waiting on this machine to go to
    /// its relays, all told ([`crate::relay::Link::datagram_room`]).
    #[cfg(feature = "test-hooks")]
    pub async fn datagram_room(&self) -> Option<usize> {
        self.places.datagram_room().await
    }
}

/// The places, one for each relay and key.
#[derive(Default)]
pub(crate) struct Places {
    /// A relay dialed once keeps its entry, empty while nothing uses its
    /// place.
    by_relay: Mutex<HashMap<Named, Kept>>,
    placing: Placing,
}

/// What each place is made with, of what its process gives.
#[derive(Clone, Default)]
pub(crate) struct Placing {
    /// Where a place says what its machine should know: that it has no
    /// socket on a network, and when it has one again.
    pub log: Option<Log>,
    /// What the system says of its networks.
    pub networks: Option<SystemNetworks>,
    pub leaves: Leaves,
}

/// The leaves of places whose last use is gone, while they run: each
/// place's keeper giving its place up ([`Place`]'s drop), for a process
/// that ends to wait for.
#[derive(Clone, Default)]
pub(crate) struct Leaves(Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>>);

impl Leaves {
    /// `leaving` gives a place up: kept until it is done.
    pub(crate) fn wait_for(&self, leaving: tokio::task::JoinHandle<()>) {
        let mut leaves = self.0.lock().unwrap();
        leaves.retain(|leave| !leave.is_finished());
        leaves.push(leaving);
    }

    /// Once every leave kept is done.
    async fn all_done(&self) {
        let leaves = std::mem::take(&mut *self.0.lock().unwrap());
        futures_util::future::join_all(leaves).await;
    }
}

/// What tells one place from another here: its relay's host and port, how
/// its certificate is checked, and the key proved there. A relay known by
/// its pin and the same name checked against web roots are never one
/// connection.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Named {
    host: String,
    port: u16,
    checked: Checked,
    key: PublicKey,
}

/// The place at one relay, while something uses it. Locked while it is
/// looked for or made, so dials of one relay take their turn.
type Kept = Arc<tokio::sync::Mutex<Weak<Place>>>;

impl Places {
    /// The place at `relay` for `key`: the one in use, whatever its
    /// connection is doing (it makes a fresh one when the last is over),
    /// or a new one, reached now from a socket `bind` makes, telling the
    /// machines dialed there `own` addresses. Two dials at once share the
    /// connection the first makes.
    pub(crate) async fn at(
        &self,
        relay: &Arc<dyn Relay>,
        key: &DeviceKey,
        bind: &PlaceSockets,
        own: &OwnAddresses,
    ) -> Result<Arc<Place>, PlaceFailed> {
        let named =
            Named { host: relay.host().to_string(), port: relay.port(), checked: relay.checked(), key: key.public() };
        let kept = self.by_relay.lock().unwrap().entry(named).or_default().clone();
        let mut kept = kept.lock().await;
        if let Some(place) = kept.upgrade() {
            return Ok(place);
        }
        let made_with = MadeWith { bind: bind.clone(), own: own.clone(), placing: self.placing.clone() };
        let place = Place::reach(relay.clone(), key, made_with).await?;
        *kept = Arc::downgrade(&place);
        Ok(place)
    }

    /// Tests: the room left for packets waiting on this machine to go to
    /// each relay ([`crate::relay::Link::datagram_room`]), all told, from
    /// the places connected now that can tell.
    #[cfg(feature = "test-hooks")]
    pub(crate) async fn datagram_room(&self) -> Option<usize> {
        let kept: Vec<Kept> = self.by_relay.lock().unwrap().values().cloned().collect();
        let mut room = None;
        for kept in kept {
            let Some(place) = kept.lock().await.upgrade() else { continue };
            if let Some(more) = place.link().and_then(|link| link.datagram_room()) {
                room = Some(room.unwrap_or(0) + more);
            }
        }
        room
    }

    /// Tests: how many dials are open at every place, all told: each
    /// place counted once it is free, never passed over while it is looked
    /// for or made.
    #[cfg(feature = "test-hooks")]
    pub(crate) async fn open_dials(&self) -> usize {
        let kept: Vec<Kept> = self.by_relay.lock().unwrap().values().cloned().collect();
        let mut open = 0;
        for kept in kept {
            if let Some(place) = kept.lock().await.upgrade() {
                open += place.dials.lock().unwrap().open.len();
            }
        }
        open
    }
}

#[cfg(all(test, feature = "test-hooks"))]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test(start_paused = true)]
    async fn the_open_dials_wait_for_a_place_looked_for_and_never_pass_it_over() {
        let places = Places::default();
        let key = DeviceKey::generate().unwrap().public();
        let named = Named { host: "relay.example".into(), port: 4710, checked: Checked::WebRoots, key };
        let kept = places.by_relay.lock().unwrap().entry(named).or_default().clone();
        let looked_for = kept.lock().await;
        let counting = places.open_dials();
        tokio::pin!(counting);
        let waited = tokio::time::timeout(Duration::from_secs(60), &mut counting).await;
        assert!(waited.is_err(), "counted while the place was looked for");
        drop(looked_for);
        assert_eq!(counting.await, 0);
    }
}
