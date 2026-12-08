//! Networks that can't be read: a machine whose networks can't be read goes
//! through its relays alone, from sockets whose source the system
//! chooses, telling no address, pinging none and taking no direct path,
//! and goes direct again once they can be read.

use crate::direct_pair::{Pair, Takes};
use crate::relay_support::until;
use yori_net::quic::Via;

#[tokio::test]
async fn a_dialer_whose_networks_can_t_be_read_reaches_the_listener_through_the_relay_and_pings_nothing() {
    let mut pair = Pair::dialer_unreadable(|front| vec![front]).await;
    pair.arrived.go_direct();
    // The listener tells where it is; the dialer hears it, and pings none
    // of it.
    until("the dialer hears the listener's addresses", || pair.dialed.path().stats().frame_rx.datagram > 0).await;
    pair.carries(b"through the relay").await;
    pair.carries(b"and still through it").await;
    assert_eq!(pair.network.passed(), 0, "a probe went");
    assert!(pair.both(Via::Relayed));
}

#[tokio::test]
async fn a_listener_whose_networks_can_t_be_read_any_more_goes_back_through_the_relay_and_direct_again_once_they_can_be()
 {
    let mut pair = Pair::admitted(|front| vec![front]).await;
    until("both ends go direct", || pair.both(Via::Direct)).await;
    pair.told.unreadable();
    until("both ends go back through the relay", || pair.both(Via::Relayed)).await;
    pair.carries(b"through the relay").await;
    pair.told.are(&[pair.network.front]);
    until("both ends go direct again", || pair.both(Via::Direct)).await;
    pair.carries(b"direct again").await;
    assert!(pair.dialed.ended().is_none() && pair.arrived.ended().is_none());
}

#[tokio::test]
async fn a_dialer_whose_networks_can_t_be_read_any_more_goes_back_through_the_relay_and_direct_again_once_they_can_be()
{
    let mut pair = Pair::dialer_telling(|front| vec![front], Takes::AtOnce).await;
    pair.arrived.go_direct();
    until("both ends go direct", || pair.both(Via::Direct)).await;
    let dialer_told = pair.dialer_told.take().unwrap();
    dialer_told.unreadable();
    until("both ends go back through the relay", || pair.both(Via::Relayed)).await;
    pair.carries(b"through the relay").await;
    dialer_told.are(&[]);
    until("both ends go direct again", || pair.both(Via::Direct)).await;
    pair.carries(b"direct again").await;
    assert!(pair.dialed.ended().is_none() && pair.arrived.ended().is_none());
}
