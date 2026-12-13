//! Tests of the run's network: seeded numbers, loopback targets, its own
//! sockets, the seed variable, delays that overflow, and counts.

use super::link::within_delay;
use super::seed::{Rng, seed_from};
use super::*;

#[test]
fn a_seed_gives_the_same_numbers_and_another_seed_others() {
    let take = |seed, words: &[&str]| {
        let mut r = Rng::seeded(seed, words);
        (0..8).map(|_| r.next()).collect::<Vec<_>>()
    };
    assert_eq!(take(7, &["a", "b"]), take(7, &["a", "b"]));
    assert_ne!(take(7, &["a", "b"]), take(8, &["a", "b"]));
    assert_ne!(take(7, &["a", "b"]), take(7, &["b", "a"]));
    // Word boundaries count: "ab","c" isn't "a","bc".
    assert_ne!(take(7, &["ab", "c"]), take(7, &["a", "bc"]));
    let mut r = Rng::seeded(1, &[]);
    assert!((0..10_000).map(|_| r.unit()).all(|u| (0.0..1.0).contains(&u)));
}

#[test]
fn only_loopback_addresses_with_a_port_are_ever_a_target() {
    let e = Endpoint::default();
    for bad in ["0.0.0.0:4710", "192.168.1.4:4710", "100.64.0.2:4710", "[::]:4710", "127.0.0.1:0"] {
        assert!(e.set(Some(bad.parse().unwrap())).is_err(), "{bad} was taken");
    }
    assert_eq!(e.get(), None);
    e.set(Some("127.0.0.1:40000".parse().unwrap())).unwrap();
    e.set(Some("[::1]:40000".parse().unwrap())).unwrap();
    assert_eq!(e.get(), Some("[::1]:40000".parse().unwrap()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_comes_from_the_networks_own_sockets_or_goes_to_them_is_dropped() {
    let net = Net::new(1);
    let link = net.link("a", "b").unwrap();
    let other = net.link("c", "d").unwrap();
    let front = link.address_of("b").unwrap();
    // b is said (bypassing `listens_at`, as a machine's endpoint would
    // be) to listen at another link's front: unreachable, never sent.
    link.0.shared.targets[1].0.lock().unwrap().replace(other.address_of("d").unwrap());
    let a = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    a.send_to(b"round", front).await.unwrap();
    let wait = Duration::from_secs(10);
    link.until("a", wait, |c| c.unreachable == 1).await.unwrap();
    assert_eq!(other.counts("c").unwrap().arrived, 0, "nothing reached the other link");
    // A sender that is one of the network's own sockets is refused.
    net.0.own.add(a.local_addr().unwrap());
    a.send_to(b"from-inside", front).await.unwrap();
    let c = link.until("a", wait, |c| c.refused == 1).await.unwrap();
    assert_eq!((c.arrived, c.unreachable, c.refused, c.delivered), (2, 1, 1, 0), "{c}");
}

#[test]
fn a_seed_that_isnt_a_number_stops_the_run() {
    assert_eq!(seed_from(Some("42".into())).unwrap(), 42);
    assert_eq!(seed_from(Some(" 18446744073709551615\n".into())).unwrap(), u64::MAX);
    for bad in ["", "forty-two", "-1", "18446744073709551616", "4.2"] {
        let e = seed_from(Some(bad.into())).unwrap_err().to_string();
        assert!(e.contains("isn't a seed"), "{bad:?}: {e}");
    }
    assert!(seed_from(None).is_ok());
}

#[test]
fn latency_and_jitter_that_overflow_are_refused_not_a_panic() {
    assert!(within_delay(Duration::MAX, Duration::from_millis(1)).is_err());
    assert!(within_delay(Duration::from_millis(1), Duration::MAX).is_err());
    assert!(within_delay(MAX_DELAY, Duration::ZERO).is_ok());
}

#[test]
fn counts_add_up() {
    let c = Counts { arrived: 11, delivered: 4, lost: 1, cut: 2, overflowed: 2, unreachable: 1, refused: 1 };
    assert!(c.settled());
    assert_eq!(c.dropped(), 7);
    assert!(!Counts { arrived: 1, ..Counts::default() }.settled());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_with_a_rate_passes_datagrams_one_after_another_at_it() {
    let net = Net::new(1);
    let link = net.link("a", "b").unwrap();
    let b = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    link.listens_at("b", b.local_addr().unwrap()).unwrap();
    // 1 Mbit/s: ten datagrams of 972 bytes and their 28 of headers take
    // 80 ms to pass, one every 8 ms.
    link.rate(1_000_000).unwrap();
    assert_eq!(link.waits_at_the_bottleneck("a").unwrap(), Duration::ZERO, "nothing sent yet");
    let a = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let front = link.address_of("b").unwrap();
    let sent = Instant::now();
    for _ in 0..10 {
        a.send_to(&[0; 972], front).await.unwrap();
    }
    link.until("a", Duration::from_secs(10), |c| c.arrived == 10).await.unwrap();
    let waits = link.waits_at_the_bottleneck("a").unwrap();
    assert!(waits > Duration::from_millis(40) && waits <= Duration::from_millis(80), "{waits:?}");
    assert_eq!(link.waits_at_the_bottleneck("b").unwrap(), Duration::ZERO, "the other way");
    let mut buf = [0; 2048];
    for _ in 0..10 {
        b.recv_from(&mut buf).await.unwrap();
    }
    let took = sent.elapsed();
    assert!(took >= Duration::from_millis(79), "all ten passed in {took:?}");
}
