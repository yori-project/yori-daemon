//! Watching the machines nearby, across connections.

use super::*;

/// A daemon that tells the machines
/// nearby is asked to watch once, and each one it tells is passed on as it
/// comes, with nothing asked again; dropping the watch closes its
/// channel. A daemon before it is never asked to watch.
#[tokio::test]
async fn the_machines_nearby_are_told_as_the_daemon_finds_them_and_a_daemon_before_that_is_never_asked() {
    use crate::{Feature, Fingerprint, Nearby, NearbyEvent};
    let wait = Duration::from_secs(10);
    let all: Vec<String> = proto::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let (core, mut d) = connected_saying(all.clone()).await;
    assert!(core.can(Feature::NearbyPushed));
    let (told, mut events) = tokio::sync::mpsc::channel(8);
    let watching = tokio::spawn(crate::v17::nearby::run(core.clone(), told));
    let (0, ClientMsg::WatchNearby { id }) = d.next().await else { panic!("no watch asked for") };
    const WATCH: u16 = 7;
    d.send(WATCH, &ServerMsg::WatchingNearby { id }).await;
    let next = async |events: &mut tokio::sync::mpsc::Receiver<NearbyEvent>| {
        tokio::time::timeout(wait, events.recv()).await.expect("nothing told")
    };
    assert_eq!(next(&mut events).await, Some(NearbyEvent::Watching));
    let studio = proto::NearbyMachine {
        name: "studio".into(),
        fingerprint: proto::Fingerprint([4; 8]),
        addresses: vec!["10.0.0.4:4710".into()],
        tag: None,
    };
    d.send(WATCH, &ServerMsg::NearbyFound(studio.clone())).await;
    let found = Nearby { name: "studio".into(), fingerprint: Fingerprint([4; 8]), addresses: studio.addresses.clone() };
    assert_eq!(next(&mut events).await, Some(NearbyEvent::Found(found)));
    // One it was never told of going is nothing to say; studio's is.
    d.send(WATCH, &ServerMsg::NearbyGone { fingerprint: proto::Fingerprint([9; 8]) }).await;
    d.send(WATCH, &ServerMsg::NearbyGone { fingerprint: studio.fingerprint }).await;
    assert_eq!(next(&mut events).await, Some(NearbyEvent::Gone(Fingerprint([4; 8]))));
    // Nothing was asked meanwhile: the daemon told, the client never asked again.
    assert!(d.next_within(Duration::from_millis(100)).await.is_none());
    // Dropped: its channel is closed, so the daemon stops looking.
    drop(events);
    assert!(matches!(d.next().await, (WATCH, ClientMsg::Close)));
    tokio::time::timeout(wait, watching).await.unwrap().unwrap();

    // A daemon of the version before: refused here, in words, and never asked.
    let older: Vec<String> = all.into_iter().filter(|c| c != "nearby-pushed").collect();
    let (core, mut d) = connected_saying(older).await;
    assert_eq!(d.speaks, proto::NEARBY_PUSHED_SINCE - 1);
    assert!(!core.can(Feature::NearbyPushed));
    let (told, mut events) = tokio::sync::mpsc::channel(8);
    tokio::time::timeout(wait, crate::v17::nearby::run(core.clone(), told)).await.unwrap();
    assert_eq!(events.recv().await, Some(NearbyEvent::Ended(crate::v17::nearby::NOT_TOLD.into())));
    assert_eq!(events.recv().await, None);
    assert!(d.next_within(Duration::from_millis(100)).await.is_none());
}

/// The connection to the daemon ends while it watches: said (`Away`: it
/// looks no longer, and what it found isn't known), never left to read
/// as "nothing nearby"; the watch is asked for again on the next
/// connection, and says so (`Watching`).
#[tokio::test]
async fn a_watch_says_the_daemon_is_away_when_its_connection_ends_and_watches_again_on_the_next() {
    use crate::{Fingerprint, Nearby, NearbyEvent};
    let wait = Duration::from_secs(10);
    let all: Vec<String> = proto::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    for found_first in [false, true] {
        let (core, mut d) = connected_saying(all.clone()).await;
        let (told, mut events) = tokio::sync::mpsc::channel(8);
        tokio::spawn(crate::v17::nearby::run(core.clone(), told));
        let (0, ClientMsg::WatchNearby { id }) = d.next().await else { panic!("no watch asked for") };
        d.send(7, &ServerMsg::WatchingNearby { id }).await;
        let next = async |events: &mut tokio::sync::mpsc::Receiver<NearbyEvent>| {
            tokio::time::timeout(wait, events.recv()).await.expect("nothing told")
        };
        assert_eq!(next(&mut events).await, Some(NearbyEvent::Watching));
        if found_first {
            let studio = proto::NearbyMachine {
                name: "studio".into(),
                fingerprint: proto::Fingerprint([4; 8]),
                addresses: vec!["10.0.0.4:4710".into()],
                tag: None,
            };
            d.send(7, &ServerMsg::NearbyFound(studio)).await;
            let found = Nearby {
                name: "studio".into(),
                fingerprint: Fingerprint([4; 8]),
                addresses: vec!["10.0.0.4:4710".into()],
            };
            assert_eq!(next(&mut events).await, Some(NearbyEvent::Found(found)));
        }
        // The daemon goes: said once, whether it had found any or none.
        drop(d);
        assert_eq!(next(&mut events).await, Some(NearbyEvent::Away), "found first: {found_first}");
        // It answers again: asked to watch again, with nothing else said between.
        let (established, mut d) = dial(&core, Some(all.clone())).await;
        established.unwrap();
        let (0, ClientMsg::WatchNearby { id }) = d.next().await else { panic!("no watch asked for again") };
        d.send(8, &ServerMsg::WatchingNearby { id }).await;
        assert_eq!(next(&mut events).await, Some(NearbyEvent::Watching));
    }
}

/// The daemon's looking ended by itself: the watch says so, with the
/// daemon's reason, closes its channel, and nothing follows.
#[tokio::test]
async fn a_watch_the_daemon_ends_says_why_and_closes_its_channel() {
    use crate::NearbyEvent;
    let wait = Duration::from_secs(10);
    let all: Vec<String> = proto::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let (core, mut d) = connected_saying(all).await;
    let (told, mut events) = tokio::sync::mpsc::channel(8);
    tokio::spawn(crate::v17::nearby::run(core.clone(), told));
    let (0, ClientMsg::WatchNearby { id }) = d.next().await else { panic!("no watch asked for") };
    d.send(7, &ServerMsg::WatchingNearby { id }).await;
    d.send(7, &ServerMsg::NearbyEnded { why: "this machine stopped looking".into() }).await;
    let next = async |events: &mut tokio::sync::mpsc::Receiver<NearbyEvent>| {
        tokio::time::timeout(wait, events.recv()).await.expect("nothing told")
    };
    assert_eq!(next(&mut events).await, Some(NearbyEvent::Watching));
    assert_eq!(next(&mut events).await, Some(NearbyEvent::Ended("this machine stopped looking".into())));
    assert_eq!(next(&mut events).await, None);
    assert!(matches!(d.next().await, (7, ClientMsg::Close)));
}

/// A watch's first ask is lost with its connection after the next
/// connection is already there: it is asked again on that one, not on
/// the one after it.
#[tokio::test]
async fn a_watch_whose_first_ask_was_lost_with_its_connection_asks_on_the_connection_that_replaced_it() {
    let all: Vec<String> = proto::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let (core, mut first) = connected_saying(all.clone()).await;
    let (told, mut events) = tokio::sync::mpsc::channel(8);
    tokio::spawn(crate::v17::nearby::run(core.clone(), told));
    let (0, ClientMsg::WatchNearby { .. }) = first.next().await else { panic!("no watch asked for") };
    // Never answered: the next connection is made, and then this one ends.
    let (established, mut second) = dial(&core, Some(all)).await;
    established.unwrap();
    drop(first);
    let asked = second.next_within(Duration::from_secs(5)).await;
    let Some((0, ClientMsg::WatchNearby { id })) = asked else { panic!("not asked on the live connection: {asked:?}") };
    second.send(7, &ServerMsg::WatchingNearby { id }).await;
    let told = tokio::time::timeout(Duration::from_secs(10), events.recv()).await.expect("nothing told");
    assert_eq!(told, Some(crate::NearbyEvent::Watching));
}
