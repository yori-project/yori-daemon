//! A relay's limits as a machine's end tells them: a
//! connection a relay turns away, over UDP or TCP, is said as the case it
//! is (`Why`), in words a person reads. (That the relay turns it away, and
//! what it sends and counts, is the relay's to test.)

use crate::support::{at, at_over_tcp, machine};
use std::time::Duration;
use yori_net::DeviceKey;
use yori_net::relay::Why;
use yori_relay_client::by_hand::{Outward, open};
use yori_relay_client::connect;
use yori_test_relay::{Options, TestRelay, Timer};

/// A relay whose limits file holds `limits`, which it looks at often.
async fn relay_with(limits: &str) -> TestRelay {
    let options = Options {
        limits: Some(limits.to_string()),
        timers: vec![(Timer::RereadEvery, Duration::from_millis(50))],
        ..Options::default()
    };
    TestRelay::with(options).await
}

#[tokio::test]
async fn handshakes_from_one_address_past_its_unproved_are_turned_away_saying_the_relay_is_busy() {
    let relay = relay_with("[address]\nunproved = 2\n").await;
    let _unproved = [open(&at(&relay), Outward::Own).await.unwrap(), open(&at(&relay), Outward::Own).await.unwrap()];

    // A third, over UDP and over TCP, is told the relay is busy: never a
    // broken connection.
    let key = DeviceKey::generate().unwrap();
    for at in [at(&relay), at_over_tcp(&relay)] {
        let turned_away = connect(&at, &key).await.err().expect("a third unproved connection was let in");
        assert!(matches!(turned_away.why, Why::Busy), "{turned_away}");
        assert!(turned_away.to_string().contains("is taking no more connections now"), "{turned_away}");
    }
}

#[tokio::test]
async fn the_relay_takes_only_as_many_connections_as_it_may_whoever_they_are() {
    let relay = relay_with("[relay]\nconnections = 2\nnearly_full_percent = 100\n").await;
    let _listener = machine(&relay).await;
    let _unproved = open(&at(&relay), Outward::Own).await.unwrap();

    // A third, of another key, over UDP and over TCP, is told the relay is
    // busy.
    let key = DeviceKey::generate().unwrap();
    for at in [at(&relay), at_over_tcp(&relay)] {
        let turned_away = connect(&at, &key).await.err().expect("a third connection was let in");
        assert!(matches!(turned_away.why, Why::Busy), "{turned_away}");
    }
}

#[tokio::test]
async fn one_address_proves_only_so_many_connections_whatever_keys_it_makes() {
    let relay = relay_with("[address]\nproved = 2\n").await;
    let _held = [machine(&relay).await, machine(&relay).await];

    // A third, with a key of its own, over UDP and over TCP, is told its
    // address has as many as it may.
    for at in [at(&relay), at_over_tcp(&relay)] {
        let refused = connect(&at, &DeviceKey::generate().unwrap()).await.err().expect("a third proved");
        assert!(matches!(refused.why, Why::AddressAtLimit), "{refused}");
        assert!(
            refused
                .to_string()
                .contains("this network's address (or a range of addresses it is in) has as many connections there"),
            "{refused}"
        );
    }
}

#[tokio::test]
async fn new_connections_from_one_address_past_its_rate_are_turned_away_saying_so() {
    let every = Duration::from_millis(50);
    let relay = TestRelay::with(Options {
        limits: Some("[address]\nhandshakes_per_second = 1\nhandshake_burst = 3\n".to_string()),
        timers: vec![(Timer::RereadEvery, every), (Timer::CountEvery, every)],
        ..Options::default()
    })
    .await;
    // Three at once are taken; the next is told it comes too fast. (The
    // rate gives one back a second: a slow test machine only takes one or
    // two more first.)
    let mut connected = Vec::new();
    let refused = loop {
        assert!(connected.len() < 8, "never turned away");
        match connect(&at(&relay), &DeviceKey::generate().unwrap()).await {
            Ok(connection) => connected.push(connection),
            Err(refused) => break refused,
        }
    };
    assert!(matches!(refused.why, Why::TooFast), "{refused}");
    assert!(refused.to_string().contains("they come faster than it takes them"), "{refused}");
}
