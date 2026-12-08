//! How another machine is reached now, as this client's own connection
//! has it: its transport's fact, never the
//! daemon's. Straight to an address (on one of this machine's local
//! networks or not), through the machine's relay, or through it while a
//! move to a direct path is under way, which only this end, the one that
//! dialed, begins. Told with the round trip as the machine's state.

use super::{Core, Way};
use std::net::SocketAddr;
use std::time::Duration;

/// What was last said of a connection's path and round trip, and
/// whether its direct address is on a LAN, read once for each address.
pub(super) struct PathSaid {
    rtt: Duration,
    path: Option<crate::Path>,
    lan: Option<(SocketAddr, bool)>,
}

impl PathSaid {
    /// Nothing said yet.
    pub(super) fn new() -> PathSaid {
        PathSaid { rtt: Duration::ZERO, path: None, lan: None }
    }

    /// What to say of `path`, heard on `core`'s connection now: the
    /// machine online, unless it said so already (`online`) with this path
    /// and a round trip within a tenth of this one.
    pub(super) async fn heard(
        &mut self,
        core: &Core,
        path: &yori_net::quic::Path,
        online: bool,
    ) -> Option<crate::MachineState> {
        let rtt = path.rtt();
        let now = self.path_of(core, path).await;
        let moved = rtt.abs_diff(self.rtt) * 10 >= self.rtt.max(Duration::from_micros(100));
        if online && !moved && self.path.as_ref() == Some(&now) {
            return None;
        }
        self.rtt = rtt;
        self.path = Some(now.clone());
        Some(crate::MachineState::Online { rtt, path: now })
    }

    /// How `path` reaches its machine now.
    async fn path_of(&mut self, core: &Core, path: &yori_net::quic::Path) -> crate::Path {
        if let Some(at) = path.direct_at() {
            let lan = self.on_a_lan(core, at).await;
            return crate::Path::Direct { at, lan };
        }
        let relay = relay_shown(core);
        match path.moving_to_direct() {
            true => crate::Path::MovingToDirect { relay },
            false => crate::Path::Relayed { relay },
        }
    }

    /// Whether `at` is on one of this machine's local networks, as its
    /// process reads them: read again only for another address.
    async fn on_a_lan(&mut self, core: &Core, at: SocketAddr) -> bool {
        if let Some((known, lan)) = self.lan
            && known == at
        {
            return lan;
        }
        let lan = match &core.dials_with.networks {
            Some(networks) => networks.on_a_lan(at.ip()).await,
            None => false,
        };
        self.lan = Some((at, lan));
        lan
    }
}

/// The relay `core`'s machine is dialed through, as a person reads it
/// (`relay.example.org`): what this home lists for it.
fn relay_shown(core: &Core) -> String {
    let Way::Remote(remote) = &core.way else { return ITS_RELAY.into() };
    let listed = remote.listed.lock().unwrap();
    listed.reach.relay.as_ref().map_or_else(|| ITS_RELAY.into(), yori_net::relay::RelayAddress::shown)
}

/// What a relay is called when this home no longer lists the one its
/// connection came through (it was turned off since).
const ITS_RELAY: &str = "its relay";
