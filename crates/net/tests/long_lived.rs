//! One long-lived place per relay for each process: a dialer's place
//! outlives its connection to the relay, making a fresh one when the relay
//! restarts, while what uses it goes on; a process that ends gives every place
//! it has up and waits for the relay to have read it; and a listener that goes
//! to another relay closes what came through the old one, saying it restarts,
//! before its leave goes.

use crate::direct_pair::Pair;
use crate::relay_support::TestRelayExt as _;
use crate::relay_support::{Meddled, Said, WAIT, until};
use crate::relayed::{accept, go_to, listener, through};
use std::sync::Arc;
use yori_net::DeviceKey;
use yori_net::quic::{ALPN, Dialer, Ended, Timers, Via};
use yori_net::relay::RelayPlaces;
use yori_test_relay::TestRelay;

#[tokio::test]
async fn a_dialers_place_outlives_its_relay_restarting_and_a_direct_session_moves_back_through_it() {
    let mut pair = Pair::admitted(|front| vec![front]).await;
    until("both ends go direct", || pair.both(Via::Direct)).await;
    pair.relay_restarts().await;
    // Nothing dials anew: the place itself comes back to the relay.
    let relay = || pair.relay.counts_blocking();
    until("the dialer's place is back at the relay", || relay().connections == 2).await;
    pair.carries(b"the relay restarted").await;
    assert!(pair.both(Via::Direct));
    // The path dies: the session moves back through the place's fresh
    // connection to the relay, and goes on.
    pair.network.cut();
    until("both ends go back through the relay", || pair.both(Via::Relayed)).await;
    pair.carries(b"through the place's fresh connection").await;
    assert!(pair.dialed.ended().is_none() && pair.arrived.ended().is_none());
}

#[tokio::test]
async fn a_process_that_ends_gives_its_places_up_and_waits_for_the_relay_to_have_read_it() {
    yori_proto::timers::use_short();
    let relay = TestRelay::start().await;
    let (mut listener, key, _) = listener(Timers::default());
    go_to(&listener, relay.at()).await;
    let places = RelayPlaces::new(None, None);
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default()).placed(places.clone());
    let dialed = dialer.dial_through("studio", &[], &through(relay.at(), &key), ALPN).await.unwrap();
    let _arrived = accept(&mut listener).await;
    assert_eq!(relay.counts().await.connections, 2);

    // Still in use as the process ends: given up at once, and no fresh
    // connection made after.
    places.leave_all().await;
    let counts = relay.counts().await;
    assert_eq!((counts.left, counts.quiet, counts.connections), (1, 0, 1), "{counts:?}");
    drop(dialed);

    // A place whose last use went just before: its leave, under way in
    // the background, is waited for too.
    let again = Dialer::new(DeviceKey::generate().unwrap(), Timers::default()).placed(places.clone());
    let dialed = again.dial_through("studio", &[], &through(relay.at(), &key), ALPN).await.unwrap();
    drop(dialed);
    places.leave_all().await;
    let counts = relay.counts().await;
    assert_eq!((counts.left, counts.quiet, counts.connections), (2, 0, 1), "{counts:?}");
}

#[tokio::test]
async fn a_listener_going_to_another_relay_closes_what_came_through_the_old_one_saying_it_restarts_before_leaving() {
    yori_proto::timers::use_short();
    let (old, new) = (TestRelay::start().await, TestRelay::start().await);
    let meddled = Meddled::new(old.at());
    let said = meddled.meddling.clone();
    let (mut listener, key, _) = listener(Timers::default());
    go_to(&listener, meddled).await;
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let dialed = dialer.dial_through("studio", &[], &through(old.at(), &key), ALPN).await.unwrap();
    let arrived = accept(&mut listener).await;
    assert_eq!(arrived.via(), Via::Relayed);

    let before = said.said.lock().unwrap().len();
    listener.relay().go_to(Arc::new(new.at()));
    until("the dialer hears the listener restart", || dialed.ended().is_some()).await;
    assert_eq!(dialed.ended(), Some(Ended::Restarting));
    until("the listener leaves the old relay", || said.said.lock().unwrap().contains(&Said::Leaving)).await;
    let said = said.said.lock().unwrap()[before..].to_vec();
    let leaving = said.iter().position(|said| *said == Said::Leaving).unwrap();
    assert!(
        said[..leaving].iter().any(|said| matches!(said, Said::Sent(_))),
        "it left before the close went: {said:?}"
    );
    tokio::time::timeout(WAIT, new_listening(&new)).await.expect("never at the new relay");
}

#[tokio::test]
async fn a_listener_whose_relay_is_turned_off_closes_what_came_through_it_saying_it_restarts_before_leaving() {
    yori_proto::timers::use_short();
    let relay = TestRelay::start().await;
    let meddled = Meddled::new(relay.at());
    let said = meddled.meddling.clone();
    let (mut listener, key, _) = listener(Timers::default());
    go_to(&listener, meddled).await;
    let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
    let dialed = dialer.dial_through("studio", &[], &through(relay.at(), &key), ALPN).await.unwrap();
    let arrived = accept(&mut listener).await;
    assert_eq!(arrived.via(), Via::Relayed);

    let before = said.said.lock().unwrap().len();
    listener.relay().leave().await;
    until("the dialer hears the listener restart", || dialed.ended().is_some()).await;
    assert_eq!(dialed.ended(), Some(Ended::Restarting));
    let said = said.said.lock().unwrap()[before..].to_vec();
    let leaving = said.iter().position(|said| *said == Said::Leaving).expect("it never left");
    assert!(
        said[..leaving].iter().any(|said| matches!(said, Said::Sent(_))),
        "it left before the close went: {said:?}"
    );
    assert_eq!(relay.listening(), 0);
}

async fn new_listening(relay: &TestRelay) {
    until("the listener is at the new relay", || relay.listening() == 1).await;
}
