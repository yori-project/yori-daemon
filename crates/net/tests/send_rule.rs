//! The send rule at a listener:
//! a path whose route back leaves by another interface is silenced at the
//! listener, its pongs and its straight connection's packets alike, so
//! the dialer, hearing nothing, moves back to the relay; and the
//! listener's other pairs go on: its connection to the relay, and its
//! take-over from its one socket. The relay is on another loopback
//! address than the machines, so its pair is another than theirs.

use crate::direct_pair::{Taking, Told};
use crate::relay_support::TestRelayExt as _;
use crate::relay_support::{WAIT, until, until_within};
use crate::relayed::{accept, go_to, listener, through};
use crate::typing::Typing;
use std::net::IpAddr;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, Dialer, Timers, Via};
use yori_test_relay::TestRelay;

#[tokio::test]
#[cfg_attr(not(target_os = "linux"), ignore = "needs all of 127/8 on loopback, which only Linux answers on")]
async fn a_listener_path_whose_route_back_moves_is_silenced_there_and_its_relay_and_take_over_go_on() {
    yori_proto::timers::use_short();
    let listen = Some(std::net::SocketAddr::from(([127, 0, 0, 2], 0)));
    let relay = TestRelay::with(yori_test_relay::Options { listen, ..Default::default() }).await;
    let (mut listener, key, _) = listener(Timers::default());
    let at = listener.local_addr();
    let told = Told::new();
    told.are(&[at]);
    listener.relay().tells(told.own());
    go_to(&listener, relay.at()).await;
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let dialed = dialer.dial_through("studio", &[], &through(relay.at(), &key), ALPN).await.unwrap();
    let (mut send, back) = dialed.open_stream().await.unwrap();
    send.write_all(b"hello").await.unwrap();
    let arrived = accept(&mut listener).await;
    let (_back, mut recv) = arrived.accept_stream(WAIT).await.unwrap();
    recv.read_exact(&mut [0u8; 5]).await.unwrap();
    let (_taking, typing) = (Taking::moves_at(listener), Typing::start(send, recv));
    drop(back);
    arrived.go_direct();
    until("the connection goes direct", || dialed.via() == Via::Direct && arrived.via() == Via::Direct).await;

    // The listener's route back to the dialer, on loopback, leaves by
    // another interface; its route to the relay doesn't.
    let dialer_at = IpAddr::from([127, 0, 0, 1]);
    told.reach_elsewhere(&[at], 0, &[dialer_at]);
    let quiet = yori_proto::timers::get().direct_quiet;
    let looked = yori_proto::timers::get().direct_addresses_every;
    until_within("the dialer moves back to the relay", quiet + looked + WAIT, || dialed.via() == Via::Relayed).await;
    typing.reads_past(typing.written() + 20).await;

    // The listener moves to another network: its take-over from its one
    // socket goes on the relay's pair, which still holds.
    told.reach_elsewhere(&[at], 1, &[dialer_at]);
    until("the listener's relay connection is taken over", || relay.counts_blocking().taken_over == 1).await;
    typing.reads_past(typing.written() + 20).await;
    assert!(dialed.ended().is_none() && arrived.ended().is_none());
}
