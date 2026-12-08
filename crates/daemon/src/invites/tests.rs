//! The invites' tests: how addresses are counted, the wait of an address
//! that stalled or gave a wrong code, and the wrong codes a minute.

use super::limits::{Tries, address_group};
use super::*;
use std::net::IpAddr;
use std::time::{Duration, Instant};
use yori_net::quic::Source;

#[test]
fn an_ipv6_address_counts_as_its_64_and_a_mapped_ipv4_as_itself() {
    let a: IpAddr = "2001:db8:1:2:aaaa:bbbb:cccc:dddd".parse().unwrap();
    let b: IpAddr = "2001:db8:1:2::9".parse().unwrap();
    let c: IpAddr = "2001:db8:1:3::9".parse().unwrap();
    let g = address_group;
    assert_eq!(g(a), g(b));
    assert_ne!(g(a), g(c));
    let mapped: IpAddr = "::ffff:10.0.0.9".parse().unwrap();
    assert_eq!(g(mapped), "10.0.0.9".parse::<IpAddr>().unwrap());
}

#[test]
fn an_address_that_stalled_waits_and_one_reading_holds_its_place() {
    let invites = Invites::default();
    let now = Instant::now();
    let here = Source::Direct("10.0.0.9".parse().unwrap());
    let reading = invites.start_reading(here, now).ok().unwrap();
    let (why, due) = invites.start_reading(here, now).err().unwrap();
    assert!(why.contains("another connection from your address"), "{why}");
    assert!(due, "the first turned away is told of");
    // Dropped without a `Hello`: the address waits.
    drop(reading);
    let (why, due) = invites.start_reading(here, Instant::now()).err().unwrap();
    assert!(why.contains("try again in 10 s"), "{why}");
    assert!(!due, "one telling at a time");
    assert_eq!(invites.take_turned_away().len(), 1);
    assert!(invites.start_reading(here, Instant::now() + stall_wait()).is_ok());
    // One that said `Hello` leaves no wait behind.
    let there = Source::Direct("10.0.0.10".parse().unwrap());
    let mut r = invites.start_reading(there, now).ok().unwrap();
    r.heard();
    drop(r);
    assert!(invites.start_reading(there, Instant::now()).is_ok());
}

#[test]
fn a_wrong_code_makes_its_address_wait_and_ten_a_minute_make_everyone_wait() {
    let mut t = Tries::default();
    let start = Instant::now();
    let (a, b) = (Source::Direct("10.0.0.1".parse().unwrap()), Source::Relayed("10.0.0.1".parse().ok()));
    t.reserve(a, start).unwrap();
    // One try at a time from one address: a second at once is refused.
    let e = t.reserve(a, start).unwrap_err();
    assert!(e.contains("being checked"), "{e}");
    t.settle(a, true, start);
    let e = t.reserve(a, start + Duration::from_secs(1)).unwrap_err();
    assert!(e.contains("try again in 9 s"), "{e}");
    t.reserve(b, start).unwrap();
    t.settle(b, false, start);
    t.reserve(a, start + address_wait()).unwrap();
    t.settle(a, false, start + address_wait());
    // Ten wrong codes in a minute, from anywhere: everyone waits.
    for n in 0..WRONG_PER_MINUTE as u8 - 1 {
        let from = Source::Direct(IpAddr::from([10, 1, 0, n]));
        t.reserve(from, start + Duration::from_secs(1)).unwrap();
        t.settle(from, true, start + Duration::from_secs(1));
    }
    let e = t.reserve(b, start + Duration::from_secs(2)).unwrap_err();
    assert!(e.contains("too many wrong key codes"), "{e}");
    // A minute after them, it may again.
    assert!(t.reserve(b, start + Duration::from_secs(62)).is_ok());
}

#[test]
fn tries_being_checked_count_against_the_minute_until_settled() {
    let mut t = Tries::default();
    let now = Instant::now();
    for n in 0..WRONG_PER_MINUTE as u8 {
        t.reserve(Source::Direct(IpAddr::from([10, 2, 0, n])), now).unwrap();
    }
    assert!(t.reserve(Source::Relayed(None), now).unwrap_err().contains("too many"));
    t.settle(Source::Direct(IpAddr::from([10, 2, 0, 0])), false, now);
    assert!(t.reserve(Source::Relayed(None), now).is_ok(), "a right one gives its place back");
}
