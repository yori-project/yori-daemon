//! A socket acting on the process's looks ([`super`]): it goes on acting
//! on each look whatever one of them couldn't ask.

use super::*;
use crate::relay::direct::exchange::ToldSocket;
use crate::relay::direct::landed::Landed;
use crate::relay::direct::paths::sending::Pinging;
use crate::relay::direct::paths::{Making, Paths};
use crate::relay::direct::prober::Proof;
use crate::relay::direct::system_networks::hearing::Said;
use crate::relay::direct::system_networks::reading::{Address, AddressState, DefaultRoute, Link, LinkKind, Reading};
use crate::relay::direct::system_networks::routes::GivenRoutes;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(10);

/// One interface, carrying a default route, and networks reading it.
fn one_network() -> (SystemNetworks, Arc<Looks>) {
    let link = Link { index: 1, name: "wlan0".into(), carrier: 1, kind: LinkKind::Physical, master: None, lower: None };
    let address =
        Address { index: 1, ip: "192.0.2.7".parse().unwrap(), prefix: 24, state: AddressState::Preferred, port: None };
    let default = DefaultRoute { index: 1, gateway: None, metric: 0 };
    let reading = Reading { links: vec![link], addresses: vec![address], defaults: vec![default], neighbours: vec![] };
    let (_words, heard) = watch::channel(Said::default());
    let routes = Arc::new(GivenRoutes::default());
    SystemNetworks::given(move || Ok(reading.clone()), routes, heard, Arc::new(|_| {}))
}

/// A socket whose relay can't be asked where it is, the first time.
struct FirstAskPanics {
    paths: Arc<Paths>,
    asked: AtomicUsize,
}

impl Beneath for FirstAskPanics {
    fn paths(&self) -> &Arc<Paths> {
        &self.paths
    }

    fn pinging_toward(&self, _: SocketAddr) -> Option<Pinging> {
        None
    }

    fn pinging_from(&self, _: Landed) -> Option<Pinging> {
        None
    }

    fn public(&self) -> Option<SocketAddr> {
        None
    }

    fn relay_at(&self) -> Option<SocketAddr> {
        assert_ne!(self.asked.fetch_add(1, Ordering::SeqCst), 0, "the system couldn't be asked");
        None
    }

    fn relay_flow(&self) -> Option<RelayFlow> {
        None
    }

    fn looked(&self, _: &Snapshot) -> bool {
        false
    }

    fn told(&self, _: &Snapshot) -> Vec<ToldSocket> {
        Vec::new()
    }

    fn queue_pings(&self, _: &[SocketAddr]) {}

    fn path_dead(&self, _: &Proof) -> bool {
        false
    }
}

#[tokio::test]
async fn a_look_whose_route_to_the_relay_couldnt_be_asked_leaves_the_socket_acting_on_the_next() {
    let (networks, looks) = one_network();
    looks.snapshot().wait_for(Option::is_some).await.unwrap();
    let making = Making {
        own: crate::relay::OwnAddresses::Found,
        quiet: Duration::from_secs(3),
        local: "0.0.0.0:0".parse().unwrap(),
        log: None,
        networks: Some(networks),
    };
    let socket = Arc::new(FirstAskPanics { paths: Arc::new(Paths::new(making)), asked: AtomicUsize::new(0) });
    let beneath: Arc<dyn Beneath> = socket.clone();
    let on = OnNetworks::of(&beneath);
    for _ in 0..2 {
        let acted = tokio::time::timeout(WAIT, on.look_now().done()).await;
        acted.expect("the socket stopped acting on the looks");
    }
    assert!(socket.asked.load(Ordering::SeqCst) >= 2);
}
