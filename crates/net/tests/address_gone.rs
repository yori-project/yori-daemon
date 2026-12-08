//! A dialer whose address disappears while its connection is direct
//! (the Linux check on the test network): what the old
//! connection sends from the address that is gone fails as the kernel's
//! sends do, and nothing arrives for it; the connection goes back through
//! the relay, its connection to the relay taken over from the new
//! address, and then direct again on a new connection from there, without
//! ending or losing a key typed. On the wire, nothing of the old
//! connection leaves the new address, and no probe leaves with an id the
//! old network saw, even before the machine has looked at its own
//! addresses again.

use crate::direct_pair::{Taking, Told};
use crate::host::{Host, HostSocket, address};
use crate::relay_support::TestRelayExt as _;
use crate::relay_support::{WAIT, until};
use crate::relayed::{accept, go_to, listener, through};
use crate::typing::Typing;
use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, Connection, Dialer, Timers, Via};
use yori_test_relay::TestRelay;

/// How many bytes the listener's connection ids are (quinn's own).
const LISTENER_ID: usize = 8;

/// A connection through a relay, let go direct, whose dialer's place at
/// the relay has its sockets on `host`'s addresses, each bound to one of
/// them as the test's file lists; its listener tells where it listens,
/// and hears where the dialer is from its pings.
struct Moving {
    _relay: TestRelay,
    host: Host,
    /// The dialer's own addresses.
    here: Told,
    /// What the listener tells.
    _listener_told: Told,
    /// The socket its place bound last.
    place: Arc<Mutex<Option<Arc<HostSocket>>>>,
    /// Where the listener listens.
    at: SocketAddr,
    dialed: Connection,
    arrived: Connection,
    typing: Typing,
    _taking: Taking,
}

impl Moving {
    async fn new() -> Moving {
        yori_proto::timers::use_short();
        let relay = TestRelay::start().await;
        let (mut listener, key, _) = listener(Timers::default());
        let at = listener.local_addr();
        let listener_told = Told::new();
        listener_told.are(&[at]);
        listener.relay().tells(listener_told.own());
        go_to(&listener, relay.at()).await;
        let (host, here) = (Host::with(address(1)), Told::new());
        here.are(&[SocketAddr::new(address(1), 1)]);
        let place: Arc<Mutex<Option<Arc<HostSocket>>>> = Arc::default();
        let sockets = (host.clone(), place.clone());
        let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default()).telling(here.own()).placing(
            Arc::new(move |ip| {
                let socket = sockets.0.socket_on(ip)?;
                *sockets.1.lock().unwrap() = Some(socket.clone());
                Ok(socket)
            }),
        );
        let dialed = dialer.dial_through("studio", &[], &through(relay.at(), &key), ALPN).await.unwrap();
        let (mut send, _) = dialed.open_stream().await.unwrap();
        send.write_all(b"hello").await.unwrap();
        let arrived = accept(&mut listener).await;
        let (_, mut recv) = arrived.accept_stream(WAIT).await.unwrap();
        recv.read_exact(&mut [0u8; 5]).await.unwrap();
        let (_taking, typing) = (Taking::moves_at(listener), Typing::start(send, recv));
        let _listener_told = listener_told;
        let moving = Moving { _relay: relay, host, here, _listener_told, place, at, dialed, arrived, typing, _taking };
        moving.arrived.go_direct();
        moving
    }

    /// Where the other machines reach the socket the dialer's place bound
    /// last.
    fn reached_at(&self) -> Vec<SocketAddr> {
        self.place.lock().unwrap().as_ref().unwrap().reached_at()
    }

    /// The dialer's address goes, and it has another: when. It tells
    /// them once it has looked at its own addresses again ([`Told`]).
    fn moves(&self) -> Instant {
        self.host.adds(address(2));
        self.host.removes(address(1));
        Instant::now()
    }
}

#[tokio::test]
async fn a_dialer_whose_address_disappears_goes_back_to_the_relay_then_direct_from_its_new_address() {
    let moving = Moving::new().await;
    let (dialed, arrived) = (&moving.dialed, &moving.arrived);
    until("the connection goes direct", || dialed.via() == Via::Direct && arrived.via() == Via::Direct).await;
    let (first, back) = (arrived.carried_by(), dialed.times_back_through_the_relay());
    moving.typing.reads_past(moving.typing.written()).await;

    let moved = moving.moves();
    until("the old connection tries to send", || moving.host.refused() > 0).await;
    // Before the dialer looks at its own addresses again, the path is
    // pinged as often as it is while direct, with the ids of before: none
    // of those pings may leave the new address. (The timing is what this
    // tests: two of those pings at least.)
    tokio::time::sleep(yori_proto::timers::get().direct_keepalive * 2).await;
    moving.here.are(&[SocketAddr::new(address(2), 1)]);
    // Counted, not sampled: a path from the new address proved while the
    // move back is under way takes the connection again within
    // milliseconds of it.
    until("the connection goes back through the relay", || dialed.times_back_through_the_relay() > back).await;
    // Both ends: the dialer's may go direct before the listener's does.
    let direct_again =
        || dialed.via() == Via::Direct && arrived.via() == Via::Direct && !arrived.carried_by().is(&first);
    until("the connection goes direct again", direct_again).await;
    // From the new address, and the socket the dialer's place took there.
    assert_eq!(arrived.carried_by().remote(), moving.reached_at()[0], "not from where the place is now");
    moving.typing.reads_past(moving.typing.written()).await;
    assert!(dialed.ended().is_none() && arrived.ended().is_none());

    nothing_of_the_old_connection_left_the_new_address(&moving.host, moving.at);
    no_probe_left_with_an_id_from_before(&moving.host, moved);
}

/// On the wire: no packet of the old connection to the listener at
/// `listener` left the new address.
fn nothing_of_the_old_connection_left_the_new_address(host: &Host, listener: SocketAddr) {
    let sent = host.sent();
    let ids_from = |from: IpAddr| -> HashSet<Vec<u8>> {
        let to_listener = sent.iter().filter(|sent| sent.to == listener && sent.from == from);
        to_listener.filter_map(|sent| sent.short_header_id(LISTENER_ID)).collect()
    };
    let (old, new) = (ids_from(address(1)), ids_from(address(2)));
    assert!(!old.is_empty() && !new.is_empty(), "{} ids from the old address, {} from the new", old.len(), new.len());
    assert!(old.is_disjoint(&new), "an id of the old connection left the new address");
}

/// On the wire: no probe that left `host` after it moved, at `moved`,
/// carried an id one before it did.
fn no_probe_left_with_an_id_from_before(host: &Host, moved: Instant) {
    let sent = host.sent();
    let before: HashSet<[u8; 8]> =
        sent.iter().filter(|sent| sent.at < moved).filter_map(|sent| sent.probe_id()).collect();
    let after: Vec<&crate::host::Sent> = sent.iter().filter(|sent| sent.at >= moved && sent.is_probe()).collect();
    assert!(!before.is_empty() && !after.is_empty(), "{} probes before the move, {} after", before.len(), after.len());
    let old = after.iter().filter(|sent| before.contains(&sent.probe_id().unwrap())).count();
    assert_eq!(old, 0, "{old} of {} probes after the move carried an id from before it", after.len());
}
