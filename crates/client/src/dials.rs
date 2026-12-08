//! What the process gives its clients' dials of other machines: where they
//! say what they must, the process's one hearing of its networks, and its
//! one set of places at relays, which the process gives up as it ends.

use std::sync::Arc;

/// What the process gives a client's dials of other machines.
#[derive(Clone, Default)]
pub struct Dials {
    /// Where what their places at relays say goes: a socket that can't be
    /// had on a network, the networks that can't be heard changing.
    pub log: Option<Arc<dyn Fn(String) + Send + Sync>>,
    /// The process's one hearing of what the system says of its networks,
    /// made by whoever owns the process.
    pub networks: Option<yori_net::relay::SystemNetworks>,
    /// The process's places at relays, which every client's dials share:
    /// one for each relay and key.
    places: yori_net::relay::RelayPlaces,
}

impl std::fmt::Debug for Dials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dials").field("log", &self.log.is_some()).field("networks", &self.networks.is_some()).finish()
    }
}

impl Dials {
    /// What a process gives its dials: what they say to `log`, and the
    /// process's one hearing of its networks, made now, which says to
    /// `log` too where they can't be heard. Made once, by whoever owns the
    /// process (the app, `yori`), and cloned into each client's options.
    pub fn of_this_process(log: Arc<dyn Fn(String) + Send + Sync>) -> Dials {
        let networks = Some(yori_net::relay::SystemNetworks::new(log.clone()));
        let places = yori_net::relay::RelayPlaces::new(Some(log.clone()), networks.clone());
        Dials { networks, log: Some(log), places }
    }

    /// A dialer of other machines as the holder of `key`, on `timers`,
    /// through the process's places at relays.
    pub fn dialer(&self, key: yori_net::DeviceKey, timers: yori_net::quic::Timers) -> yori_net::quic::Dialer {
        yori_net::quic::Dialer::new(key, timers).placed(self.places.clone())
    }

    /// The process is ending: every place its dials have at a relay is
    /// given up, and the relay has read it (or the leave's bound passed),
    /// once this resolves. Whoever owns the process awaits it before the
    /// process ends, so the relay forgets those places at once rather
    /// than keep them for its grace.
    pub async fn leave_relays(&self) {
        self.places.leave_all().await
    }
}
