use super::*;
use crate::relay::direct::landed::{Landed, SocketId};
use crate::relay::direct::system_networks::snapshot::Snapshot;
use std::sync::Arc;
use std::time::Duration;

const TIMING: Timing = Timing {
    probe_every: Duration::from_millis(250),
    keepalive: Duration::from_secs(1),
    quiet: Duration::from_secs(3),
    retry: Duration::from_secs(300),
    try_least: Duration::from_secs(30),
};

fn at(n: u8) -> SocketAddr {
    SocketAddr::from(([192, 0, 2, n], 4710))
}

/// Where every pong here lands.
const LANDED: Landed = Landed { socket: SocketId(1), on: None };

/// A pong from `from`, landed as every one here does.
fn ponged(from: SocketAddr) -> Heard {
    Heard::Ponged(Proof { from, landed: LANDED, theirs: 0 })
}

/// A connection told `addresses` at `start`, which tries them at once.
fn trying(addresses: &[SocketAddr], start: Instant) -> Going {
    let mut going = Going::new(TIMING, start);
    assert_eq!(going.told(addresses, start), addresses);
    going
}

/// Tick `going` from `from` until `until` (and at it), at each time it has something
/// to do: every address pinged meanwhile.
fn run(going: &mut Going, from: Instant, until: Instant) -> Vec<SocketAddr> {
    let (mut pinged, mut now) = (Vec::new(), from);
    while now <= until {
        pinged.extend(going.tick(now));
        now = going.next();
    }
    pinged
}

#[test]
fn nothing_is_tried_until_the_other_end_has_told_an_address() {
    let start = Instant::now();
    let mut going = Going::new(TIMING, start);
    assert!(run(&mut going, start, start + TIMING.retry * 2).is_empty());
    assert!(going.told(&[], start).is_empty());
}

#[test]
fn a_try_pings_every_address_a_few_times_and_the_first_pong_is_the_path() {
    let start = Instant::now();
    let mut going = trying(&[at(1), at(2)], start);
    assert!(going.tick(start + TIMING.probe_every / 2).is_empty());
    assert_eq!(going.next(), start + TIMING.probe_every);
    assert_eq!(going.tick(start + TIMING.probe_every), [at(1), at(2)]);
    assert_eq!(going.direct(), None);

    let answered = start + TIMING.probe_every + Duration::from_millis(10);
    assert!(going.heard(ponged(at(2)), answered).is_empty());
    assert_eq!(going.direct(), Some(at(2)));
    going.heard(ponged(at(1)), answered);
    assert_eq!(going.direct(), Some(at(2)), "another address answering too changes nothing");
    assert!(going.tick(start + TIMING.probe_every * 2).is_empty());
}

#[test]
fn a_try_is_bounded_and_what_never_answered_is_pinged_again_only_at_the_retry() {
    let start = Instant::now();
    let many: Vec<SocketAddr> = (1..=20).map(at).collect();
    let mut going = Going::new(TIMING, start);
    let mut sent = going.told(&many, start).len();
    sent += run(&mut going, start, start + TIMING.retry).len();
    assert_eq!(sent, MOST_TOLD * ROUNDS as usize, "one try, of every address taken, ROUNDS times");
    let retry = start + TIMING.quiet + TIMING.retry;
    assert_eq!(going.next(), retry);
    assert_eq!(going.tick(retry).len(), MOST_TOLD, "the retry tries every address again");
}

#[test]
fn the_other_end_can_ask_for_a_try_only_so_often_and_never_of_what_never_answered() {
    let start = Instant::now();
    let mut going = trying(&[at(1)], start);
    run(&mut going, start, start + TIMING.quiet);
    // The other end tells new addresses again and again, and pings from
    // new ones: the next try waits for `try_least`, and pings none of
    // the addresses that already stayed silent.
    let soon = start + TIMING.quiet + Duration::from_secs(1);
    assert!(going.told(&[at(1), at(2)], soon).is_empty());
    assert!(going.heard(Heard::Pinged(at(3)), soon).is_empty());
    assert_eq!(going.next(), start + TIMING.try_least);
    let pinged = run(&mut going, soon, start + TIMING.try_least * 2);
    assert!(!pinged.contains(&at(1)), "it never answered: {pinged:?}");
    assert_eq!(pinged.iter().filter(|a| **a == at(2)).count(), ROUNDS as usize);
    assert_eq!(pinged.iter().filter(|a| **a == at(3)).count(), ROUNDS as usize);
}

#[test]
fn a_ping_from_an_address_that_never_answered_lets_it_be_tried_again() {
    let start = Instant::now();
    let mut going = trying(&[at(1)], start);
    run(&mut going, start, start + TIMING.quiet);
    let later = start + TIMING.try_least;
    assert_eq!(going.heard(Heard::Pinged(at(1)), later), [at(1)]);
}

#[test]
fn direct_the_path_is_pinged_and_goes_back_to_the_relay_once_quiet() {
    let start = Instant::now();
    let mut going = trying(&[at(1)], start);
    going.heard(ponged(at(1)), start);
    let ping = start + TIMING.keepalive;
    assert_eq!(going.tick(ping), [at(1)]);
    going.heard(ponged(at(1)), ping);
    going.tick(start + TIMING.quiet);
    assert_eq!(going.direct(), Some(at(1)));
    let quiet = ping + TIMING.quiet;
    assert!(going.tick(quiet).is_empty());
    assert_eq!(going.direct(), None);
    assert_eq!(going.next(), quiet + TIMING.retry);
}

#[test]
fn a_direct_path_whose_packets_go_unanswered_goes_back_to_the_relay_until_the_retry() {
    let start = Instant::now();
    let mut going = trying(&[at(1)], start);
    going.heard(ponged(at(1)), start);
    let unanswered = start + TIMING.quiet;
    assert!(going.unanswered(unanswered).is_empty());
    assert_eq!(going.direct(), None);
    // Its probes still pass, but no try takes it before the retry.
    assert!(going.own_changed(unanswered + TIMING.try_least).contains(&at(1)), "unless this end moved");
}

#[test]
fn a_change_of_addresses_tries_at_once_and_one_while_direct_tries_once_it_is_quiet() {
    let start = Instant::now();
    let mut going = trying(&[at(1)], start);
    run(&mut going, start, start + TIMING.quiet);
    let later = start + TIMING.try_least;
    assert_eq!(going.told(&[at(1), at(2)], later), [at(2)], "at(1) never answered");
    going.heard(ponged(at(2)), later);
    assert_eq!(going.direct(), Some(at(2)));

    assert!(going.own_changed(later).is_empty());
    let quiet = later + TIMING.quiet.max(TIMING.try_least);
    let pinged = going.tick(quiet);
    assert_eq!(going.direct(), None);
    assert_eq!(pinged, [at(1), at(2)], "this end moved: what never answered may now, and so may the lost path");
}

#[test]
fn a_path_lost_after_the_other_end_moved_waits_for_the_retry() {
    let start = Instant::now();
    let mut going = trying(&[at(1)], start);
    going.heard(ponged(at(1)), start);
    let later = start + TIMING.try_least;
    going.told(&[at(1), at(2)], later);
    let quiet = start + TIMING.quiet.max(TIMING.try_least);
    assert_eq!(going.tick(quiet), [at(2)], "the other end moved: the address it left waits");
}

#[test]
fn an_address_the_other_end_leaves_out_and_tells_again_is_tried_as_a_new_one_is() {
    // The path's link went at both ends, and came back: the other end
    // told its addresses without the path's, then with it again.
    let start = Instant::now();
    let mut going = trying(&[at(1)], start);
    going.heard(ponged(at(1)), start);
    going.tick(start + TIMING.quiet);
    assert_eq!(going.direct(), None, "lost");
    assert!(going.told(&[], start + TIMING.quiet).is_empty(), "nothing left to try");
    let back = start + TIMING.try_least;
    assert_eq!(going.told(&[at(1)], back), [at(1)], "not left for the retry");
}

#[test]
fn a_socket_the_other_end_newly_has_runs_the_try_again_at_once() {
    // A try toward an address on a link without a default route binds a
    // socket there, whose pings go only once the other end has it:
    // the try runs again then, every address anew, before that socket
    // could close unused (it lasts `relay_stable`, as long as
    // `direct_try_least`).
    let start = Instant::now();
    let mut going = trying(&[at(1), at(2)], start);
    let had = start + TIMING.probe_every / 2;
    assert_eq!(going.acknowledged(had), [at(1), at(2)], "during a try");
    run(&mut going, had, had + TIMING.quiet);
    let again = had + TIMING.quiet + Duration::from_millis(100);
    assert_eq!(going.acknowledged(again), [at(1), at(2)], "after it, what it found silent included");
}

#[test]
fn the_same_addresses_told_again_try_nothing() {
    let start = Instant::now();
    let mut going = trying(&[at(1)], start);
    going.tick(start + TIMING.quiet);
    assert!(going.told(&[at(1)], start + TIMING.try_least).is_empty());
}

#[test]
fn a_ping_from_an_address_not_known_is_learned_and_tried() {
    let start = Instant::now();
    let mut going = Going::new(TIMING, start);
    assert_eq!(going.heard(Heard::Pinged(at(9)), start), [at(9)]);
    assert!(going.heard(Heard::Pinged(at(9)), start).is_empty(), "known now");
    for n in 10..10 + MOST_LEARNED as u8 {
        going.heard(Heard::Pinged(at(n)), start);
    }
    let tried = going.tick(start + TIMING.probe_every);
    assert_eq!(tried.len(), MOST_LEARNED, "only so many are learned: the oldest makes way");
    assert!(!tried.contains(&at(9)));
}

#[test]
fn no_address_a_machine_can_t_have_is_ever_pinged() {
    let start = Instant::now();
    let mut going = Going::new(TIMING, start);
    let nowhere: Vec<SocketAddr> =
        ["240.0.0.7:1", "0.0.0.0:4710", "[::]:4710", "224.0.0.251:5353", "255.255.255.255:4710", "192.0.2.1:0"]
            .iter()
            .map(|a| a.parse().unwrap())
            .collect();
    going.told(&nowhere, start);
    going.heard(Heard::Pinged("240.0.0.9:1".parse().unwrap()), start);
    assert!(run(&mut going, start, start + TIMING.retry * 2).is_empty());
}

#[test]
fn an_address_only_this_host_or_link_reaches_is_probed_only_with_the_relay_there_too_or_once_reached() {
    let start = Instant::now();
    let loopback: SocketAddr = "127.0.0.1:4710".parse().unwrap();
    let link_local: SocketAddr = "[fe80::1]:4710".parse().unwrap();
    let told = [loopback, link_local, at(1)];
    // Through a relay elsewhere: only the address anyone could reach.
    let mut going = Going::through(TIMING, start, Some("203.0.113.1".parse().unwrap()));
    assert_eq!(going.told(&told, start), [at(1)]);
    assert!(going.heard(Heard::Pinged(loopback), start).is_empty(), "not learned either");
    // Through a relay on this host: the loopback one too, not the link's.
    let mut going = Going::through(TIMING, start, Some("127.0.0.1".parse().unwrap()));
    assert_eq!(going.told(&told, start), [loopback, at(1)]);
}

#[test]
fn a_pong_from_the_path_s_address_that_landed_elsewhere_at_this_end_keeps_nothing_of_the_path() {
    let start = Instant::now();
    let mut going = trying(&[at(1)], start);
    going.heard(ponged(at(1)), start);
    let elsewhere = Landed { socket: SocketId(2), on: None };
    let from_elsewhere = Heard::Ponged(Proof { from: at(1), landed: elsewhere, theirs: 0 });
    going.heard(from_elsewhere, start + TIMING.quiet / 2);
    assert_eq!(going.path().map(|proof| proof.landed), Some(LANDED), "the path is where it was found");
    run(&mut going, start, start + TIMING.quiet);
    assert_eq!(going.direct(), None, "gone quiet: what landed elsewhere never kept it");
}

#[test]
fn on_the_first_connection_nothing_is_tried_until_it_is_left_and_then_what_was_asked_for_is() {
    let start = Instant::now();
    let mut going = Going::on_first(TIMING, start, None);
    // Told addresses, and looked at for a long while: nothing pinged.
    assert!(going.told(&[at(1)], start).is_empty());
    assert!(run(&mut going, start, start + TIMING.retry * 2).is_empty());
    assert!(going.is_on_first() && going.direct().is_none());
    assert!(going.next() <= start + TIMING.retry * 2 + TIMING.keepalive, "it is looked at all along");

    // Left, last acknowledged a while ago: the try asked for runs at once.
    let left = start + TIMING.retry * 2 + TIMING.quiet;
    let heard = left - TIMING.quiet;
    assert_eq!(going.leave_first(heard, left), [at(1)]);
    assert!(!going.is_on_first());
    assert_eq!(going.left_path_heard(), Some(heard));
}

#[test]
fn another_connection_carrying_it_leaves_the_first() {
    let start = Instant::now();
    let mut going = Going::on_first(TIMING, start, None);
    assert!(going.first_left(start).is_empty());
    assert!(!going.is_on_first());
    // Once left, nothing makes it the first again.
    assert!(going.first_left(start).is_empty() && going.leave_first(start, start).is_empty());
}

/// The process's networks: one interface, numbered 1, in `epoch`, holding
/// `198.51.100.n` for each of `held`.
fn networks(epoch: u64, held: &[u8]) -> Arc<Snapshot> {
    let held: Vec<(std::net::IpAddr, u32)> =
        held.iter().map(|n| (std::net::IpAddr::from([198, 51, 100, *n]), 1)).collect();
    let mut snapshot = Snapshot::holding_each(&held);
    snapshot.interfaces[0].epoch = epoch;
    Arc::new(snapshot)
}

/// On the first connection, told `at(1)`, with `on` looked at first.
fn first_on(on: &Arc<Snapshot>, start: Instant) -> Going {
    let mut going = Going::on_first(TIMING, start, None);
    assert!(going.told(&[at(1)], start).is_empty());
    assert!(going.networks_looked(on, start, start).is_empty());
    going
}

#[test]
fn on_the_first_connection_the_networks_it_is_on_changing_leave_it_and_what_was_asked_for_runs() {
    let start = Instant::now();
    let mut going = first_on(&networks(1, &[10]), start);
    // As they were, or with an address more: it stays.
    assert!(going.networks_looked(&networks(1, &[10]), start, start).is_empty());
    assert!(going.networks_looked(&networks(1, &[10, 11]), start, start).is_empty());
    assert!(going.is_on_first());

    // Its interface on another network: left, the try asked for running
    // at once, a resume counting from when it was last acknowledged.
    let (heard, looked) = (start + TIMING.keepalive, start + TIMING.keepalive * 2);
    assert_eq!(going.networks_looked(&networks(2, &[10]), heard, looked), [at(1)]);
    assert!(!going.is_on_first());
    assert_eq!(going.left_path_heard(), Some(heard));
}

#[test]
fn on_the_first_connection_an_address_it_had_leaving_leaves_it() {
    let start = Instant::now();
    let mut going = first_on(&networks(1, &[10, 11]), start);
    assert_eq!(going.networks_looked(&networks(1, &[11]), start, start), [at(1)]);
    assert!(!going.is_on_first());

    // Its interface gone: left too.
    let mut going = first_on(&networks(1, &[10]), start);
    let gone = Arc::new(Snapshot { number: 2, interfaces: Vec::new(), unreadable: false });
    assert_eq!(going.networks_looked(&gone, start, start), [at(1)]);
}

#[test]
fn on_the_first_connection_another_interface_coming_leaves_it() {
    // Its packets may leave by the new one (a tunnel's, a cable's), which
    // its socket, bound to no address, would follow.
    let start = Instant::now();
    let mut going = first_on(&networks(1, &[10]), start);
    let held = [(std::net::IpAddr::from([198, 51, 100, 10]), 1), (std::net::IpAddr::from([203, 0, 113, 1]), 2)];
    let more = Arc::new(Snapshot::holding_each(&held));
    assert_eq!(going.networks_looked(&more, start, start), [at(1)]);
    assert!(!going.is_on_first());
}

#[test]
fn networks_that_cant_be_read_are_none_it_is_on_until_they_can_be_and_then_their_going_leaves_it() {
    let start = Instant::now();
    let mut going = first_on(&Arc::new(Snapshot::unreadable(1)), start);
    // The first networks that can be read are the ones it is on.
    assert!(going.networks_looked(&networks(1, &[10]), start, start).is_empty());
    assert!(going.networks_looked(&networks(1, &[10]), start, start).is_empty());
    assert!(going.is_on_first());
    // Unreadable again: nothing it was on is known to be there, so it is left.
    assert_eq!(going.networks_looked(&Arc::new(Snapshot::unreadable(3)), start, start), [at(1)]);
}

#[test]
fn off_the_first_connection_its_networks_changing_leave_nothing() {
    let start = Instant::now();
    let mut going = first_on(&networks(1, &[10]), start);
    assert_eq!(going.first_left(start), [at(1)]);
    let later = start + TIMING.try_least;
    assert!(going.networks_looked(&networks(2, &[10]), start, later).is_empty());
    assert!(going.left_path_heard().is_none(), "a change after it was left is no path left");
}
