//! One of a dialer's place's sockets: a UDP socket bound to one local
//! address, within one epoch of that address's interface, or, while the
//! networks can't be read, to no address, for the relay alone
//! ([`On::UNBOUND`]), behind its gate ([`Gated`]); the endpoint that reads it
//! for everything made on it, and reaches the relay from it while it is the
//! relay's. It lives while the place keeps it (the current socket for its
//! address) or anything made on it uses it, and closes silently once its epoch
//! ends, its interface goes or its address leaves ([`Socket::close`]).

use super::PlaceSockets;
use super::ranking::Kind;
use crate::relay::Link;
use crate::relay::direct::landed::SocketId;
use crate::relay::direct::pair_filter::{PairFilter, Scope};
use crate::relay::direct::paths::Paths;
use crate::relay::gate::Gated;
use crate::relay::place_socket::PlaceSocket;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use tokio::time::Instant;

pub(crate) struct Socket {
    /// The UDP socket, behind its gate.
    pub udp: Arc<Gated>,
    /// What reaches the relay from it, and reads it for every dial and
    /// path made on it.
    pub endpoint: quinn::Endpoint,
    /// What the endpoint reads and sends through.
    pub carrier: Arc<PlaceSocket>,
    /// Where it is bound.
    pub local: SocketAddr,
    pub id: SocketId,
    /// The interface and epoch its address was bound in.
    pub on: On,
    pub kind: Kind,
    /// When a flow last went out of it.
    used: Mutex<Instant>,
}

/// An interface, and one of its epochs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct On {
    pub index: u32,
    pub epoch: u64,
}

impl On {
    /// Where a socket bound to no address is: on no interface (no system
    /// numbers one 0) and in no epoch (they count from 1).
    pub(crate) const UNBOUND: On = On { index: 0, epoch: 0 };
}

/// What a socket is bound for: its address, where that is, why, and its
/// number.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Binding {
    pub ip: IpAddr,
    pub on: On,
    pub kind: Kind,
    pub id: SocketId,
}

impl Socket {
    /// A socket bound as `binding` says, made by `bind`, whose paths are
    /// `paths`.
    pub(crate) fn bind(bind: &PlaceSockets, binding: Binding, paths: &Arc<Paths>) -> Result<Arc<Socket>, String> {
        let Binding { ip, on, kind, id } = binding;
        let no_socket = |e: std::io::Error| format!("no socket could be bound: {e}");
        let networks = paths.networks();
        let scope = if ip.is_unspecified() { Scope::Unbound } else { Scope::Socket { local: ip, on } };
        let filter = PairFilter::new(scope, move || networks.clone());
        let udp = Arc::new(Gated::new(bind(ip).map_err(no_socket)?, filter));
        let local = quinn::AsyncUdpSocket::local_addr(udp.as_ref()).map_err(no_socket)?;
        let runtime = quinn::default_runtime().ok_or("no async runtime")?;
        let carrier = Arc::new(PlaceSocket::new(udp.clone(), paths.clone(), id, local));
        let config = crate::relay::connection_ids::endpoint_config();
        let endpoint = quinn::Endpoint::new_with_abstract_socket(config, None, carrier.clone(), runtime);
        let endpoint = endpoint.map_err(no_socket)?;
        Ok(Arc::new(Socket { udp, endpoint, carrier, local, id, on, kind, used: Mutex::new(Instant::now()) }))
    }

    /// A flow goes out of it now.
    pub(crate) fn used(&self) {
        *self.used.lock().unwrap() = Instant::now();
    }

    /// When a flow last went out of it.
    pub(crate) fn last_used(&self) -> Instant {
        *self.used.lock().unwrap()
    }

    /// Close it silently: its gate first, so nothing leaves from
    /// then on; then the place's connection to the relay, if it goes out
    /// of it (over TCP at once, with one reset), and the
    /// endpoint with every connection on it.
    pub(crate) fn close(&self, link: Option<&Arc<dyn Link>>) {
        self.udp.close();
        if let Some(link) = link {
            link.cut_from(self.local);
        }
        self.endpoint.close(quinn::VarInt::from_u32(0), b"");
    }

    /// Whether it has been closed.
    pub(crate) fn is_closed(&self) -> bool {
        self.udp.is_closed()
    }
}
