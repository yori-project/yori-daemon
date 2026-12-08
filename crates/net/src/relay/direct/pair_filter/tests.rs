//! A socket's pair filter: what goes,
//! what is discarded and queued, what is kept and forgotten, as looks
//! leave it; and, with the process's looks, a pair evaluated at the look
//! a transmit on it asked for.

use super::looking::evaluate_asked;
use super::*;
use crate::relay::direct::system_networks::hearing::Said;
use crate::relay::direct::system_networks::reading::{Address, AddressState, Link, LinkKind, Reading};
use crate::relay::direct::system_networks::routes::GivenRoutes;
use crate::relay::direct::system_networks::snapshot::Snapshot;

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

fn to(text: &str) -> SocketAddr {
    SocketAddr::new(ip(text), 4000)
}

const WIFI: &str = "192.0.2.7";
const PEER: &str = "198.51.100.1";
const OTHER_PEER: &str = "198.51.100.2";

fn no_log() -> crate::relay::Log {
    Arc::new(|_| {})
}

/// A listener's filter on networks nothing reads.
fn listener() -> Arc<PairFilter> {
    let networks = SystemNetworks::listed("/nonexistent/yori-filter".into(), no_log());
    PairFilter::new(Scope::Listener { bound: None }, move || networks.clone())
}

/// What a look on Wi-Fi alone (index 1), whose routes are `routes`, finds
/// for `filter` at `now`.
fn looks_at(filter: &PairFilter, routes: &GivenRoutes, now: Instant) {
    let snapshot = Snapshot::holding_each(&[(ip(WIFI), 1)]);
    filter.found(evaluate_asked(filter.asked(), &snapshot, routes), now);
}

/// Routes that send everything to [`PEER`] and [`OTHER_PEER`] from
/// Wi-Fi.
fn by_wifi() -> GivenRoutes {
    let routes = GivenRoutes::default();
    routes.sends(ip(PEER), ip(WIFI));
    routes.sends(ip(OTHER_PEER), ip(WIFI));
    routes
}

#[tokio::test(start_paused = true)]
async fn a_failing_pair_is_discarded_whatever_flow_it_carries_and_cleared_only_when_the_rule_holds_again() {
    let filter = listener();
    let (routes, pair) = (by_wifi(), Pair::new(ip(WIFI), ip(PEER)));
    filter.as_looked(&[(pair, true), (Pair::new(ip(WIFI), ip(OTHER_PEER)), true)]);
    let sends = |to_peer: &str| filter.admit(Some(ip(WIFI)), to(to_peer));
    assert_eq!(sends(PEER), Admitted::Send { src_ip: Some(ip(WIFI)) });
    // A tunnel takes the route to the peer.
    routes.sends(ip(PEER), ip("10.8.0.2"));
    looks_at(&filter, &routes, Instant::now());
    assert_eq!(sends(PEER), Admitted::Discard);
    assert!(filter.fails(pair) && !filter.holds(pair));
    assert_eq!(sends(OTHER_PEER), Admitted::Send { src_ip: Some(ip(WIFI)) }, "another pair goes on");
    // Between looks the answer stands; at the look that finds the route
    // back, the pair is cleared.
    routes.sends(ip(PEER), ip(WIFI));
    assert_eq!(sends(PEER), Admitted::Discard);
    looks_at(&filter, &routes, Instant::now());
    assert_eq!(sends(PEER), Admitted::Send { src_ip: Some(ip(WIFI)) });
}

#[tokio::test(start_paused = true)]
async fn a_failing_pair_something_sends_on_is_never_forgotten_and_a_quiet_one_is_after_the_idle_time() {
    let filter = listener();
    let routes = GivenRoutes::default();
    let (busy, quiet) = (Pair::new(ip(WIFI), ip(PEER)), Pair::new(ip(WIFI), ip(OTHER_PEER)));
    filter.as_looked(&[(busy, false), (quiet, false)]);
    let idle = yori_proto::timers::get().idle_timeout;
    for _ in 0..4 {
        tokio::time::advance(idle / 2).await;
        assert_eq!(filter.admit(Some(ip(WIFI)), to(PEER)), Admitted::Discard);
        looks_at(&filter, &routes, Instant::now());
    }
    assert!(filter.fails(busy), "a connection still sends on it");
    assert!(!filter.fails(quiet) && !filter.holds(quiet), "nothing sent on it for the idle time");
    // Forgotten, it is not held: what goes on it is discarded until a look.
    assert_eq!(filter.admit(Some(ip(WIFI)), to(OTHER_PEER)), Admitted::Discard);
}

#[tokio::test(start_paused = true)]
async fn a_pong_s_pair_is_kept_for_the_handshake_time_after_it() {
    let filter = listener();
    let routes = by_wifi();
    let pair = Pair::new(ip(WIFI), ip(PEER));
    filter.as_looked(&[(pair, true)]);
    filter.pong_on(pair);
    let idle = yori_proto::timers::get().idle_timeout;
    let kept = crate::quic::handshake_time();
    assert!(kept < idle, "else the idle time alone keeps it");
    tokio::time::advance(idle).await;
    looks_at(&filter, &routes, Instant::now());
    assert!(!filter.holds(pair), "kept past the handshake time");
    filter.as_looked(&[(pair, true)]);
    tokio::time::advance(idle - kept / 2).await;
    filter.pong_on(pair);
    tokio::time::advance(kept / 2).await;
    looks_at(&filter, &routes, Instant::now());
    assert!(filter.holds(pair), "a pong's pair forgotten within the handshake time");
}

#[tokio::test(start_paused = true)]
async fn a_filter_holds_at_most_so_many_pairs_and_a_new_one_waits_for_room() {
    let filter = listener();
    let routes = GivenRoutes::default();
    let peer = |n: usize| IpAddr::from([198, 51, (n / 256) as u8, (n % 256) as u8]);
    let full: Vec<(Pair, bool)> = (0..MOST).map(|n| (Pair::new(ip(WIFI), peer(n)), false)).collect();
    filter.as_looked(&full);
    let new = Pair::new(ip(WIFI), peer(MOST));
    assert_eq!(filter.admit(Some(ip(WIFI)), SocketAddr::new(new.to, 4000)), Admitted::Discard);
    looks_at(&filter, &routes, Instant::now());
    assert!(!filter.fails(new) && !filter.holds(new), "held past the bound");
    assert!(full.iter().all(|(pair, _)| filter.fails(*pair)), "a failing pair in use forgotten for another");
    assert_eq!(filter.table.lock().unwrap().pairs.len(), MOST);
}

#[tokio::test(start_paused = true)]
async fn a_starter_s_pair_and_the_relay_s_are_held_past_the_bound_the_idlest_failing_pair_forgotten_for_them() {
    let filter = listener();
    let routes = by_wifi();
    let peer = |n: usize| IpAddr::from([198, 51, (n / 256) as u8, (n % 256) as u8]);
    // Failing pairs, the first sent on longest ago, then holding ones sent
    // on since: the filter is full.
    let failing: Vec<Pair> = (0..MOST / 2).map(|n| Pair::new(ip(WIFI), peer(n))).collect();
    for pair in &failing {
        filter.as_looked(&[(*pair, false)]);
        tokio::time::advance(Duration::from_millis(1)).await;
    }
    let holding: Vec<(Pair, bool)> = (MOST / 2..MOST).map(|n| (Pair::new(ip(WIFI), peer(n)), true)).collect();
    filter.as_looked(&holding);
    // The look finds each as it was, and the new two holding.
    (0..MOST / 2).for_each(|n| routes.sends(peer(n), ip("10.8.0.2")));
    (MOST / 2..MOST + 2).for_each(|n| routes.sends(peer(n), ip(WIFI)));
    let relay = Pair::new(ip(WIFI), peer(MOST));
    filter.relay_on(relay, None);
    filter.queue_toward_starting(&[peer(MOST + 1)]);
    looks_at(&filter, &routes, Instant::now());
    let starter = Pair::new(ip(WIFI), peer(MOST + 1));
    assert!(filter.holds(relay), "the relay connection's pair waits for room");
    assert!(filter.holds(starter), "a starter's pair waits for room");
    assert!(!filter.fails(failing[0]) && !filter.fails(failing[1]), "the idlest failing pairs weren't forgotten");
    assert!(failing[2..].iter().all(|pair| filter.fails(*pair)), "a failing pair used since forgotten first");
    assert!(holding.iter().all(|(pair, _)| filter.holds(*pair)), "a holding pair forgotten for a failing one");
    assert_eq!(filter.table.lock().unwrap().pairs.len(), MOST);
}

#[tokio::test(start_paused = true)]
async fn the_relay_connection_over_tcp_is_cut_inside_the_look_that_finds_its_pair_failing() {
    let filter = listener();
    let routes = by_wifi();
    let pair = Pair::new(ip(WIFI), ip(PEER));
    let cuts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counting = cuts.clone();
    let cut: Cut = Arc::new(move || {
        counting.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    filter.as_looked(&[(pair, true)]);
    filter.relay_on(pair, Some(cut.clone()));
    looks_at(&filter, &routes, Instant::now());
    assert_eq!(cuts.load(std::sync::atomic::Ordering::SeqCst), 0, "cut while the rule holds");
    // A tunnel takes the route to the relay: the look that finds it cuts
    // the connection before it returns, before anything acts on the look.
    routes.sends(ip(PEER), ip("10.8.0.2"));
    looks_at(&filter, &routes, Instant::now());
    assert_eq!(cuts.load(std::sync::atomic::Ordering::SeqCst), 1, "not cut at the look");
    // A connection over TCP said to go on a pair already failing is cut
    // at once.
    filter.relay_on(pair, Some(cut));
    assert_eq!(cuts.load(std::sync::atomic::Ordering::SeqCst), 2, "not cut on a pair failing already");
}

#[tokio::test(start_paused = true)]
async fn a_listener_s_send_naming_no_source_goes_from_where_the_system_sends_there_and_its_own_connections_go_as_they_are()
 {
    let filter = listener();
    let routes = by_wifi();
    // The filter has asked nothing yet: an ordinary connection to the
    // listener's port goes as it is.
    assert_eq!(filter.admit_if_held(None, to(PEER)), Admitted::Send { src_ip: None });
    filter.as_looked(&[(Pair::new(ip(WIFI), ip(PEER)), true)]);
    filter.table.lock().unwrap().queued.push(Queued::Toward(ip(PEER)));
    looks_at(&filter, &routes, Instant::now());
    assert_eq!(filter.admit(None, to(PEER)), Admitted::Send { src_ip: Some(ip(WIFI)) }, "set through pktinfo");
    // A flow of going direct's to the peer: the listener's own endpoint's
    // transmits there go by the filter too.
    assert_eq!(filter.admit_if_held(Some(ip(WIFI)), to(PEER)), Admitted::Send { src_ip: Some(ip(WIFI)) });
    assert_eq!(filter.admit_if_held(None, to(OTHER_PEER)), Admitted::Send { src_ip: None });
}

#[tokio::test(start_paused = true)]
async fn a_socket_s_pairs_all_go_from_its_address_and_fail_in_another_epoch() {
    let on = On { index: 1, epoch: 1 };
    let networks = SystemNetworks::listed("/nonexistent/yori-filter".into(), no_log());
    let filter = PairFilter::new(Scope::Socket { local: ip(WIFI), on }, move || networks.clone());
    let routes = by_wifi();
    filter.as_looked(&[(Pair::new(ip(WIFI), ip(PEER)), true)]);
    looks_at(&filter, &routes, Instant::now());
    assert_eq!(filter.admit(None, to(PEER)), Admitted::Send { src_ip: None }, "as the socket sends it");
    let mut snapshot = Snapshot::holding_each(&[(ip(WIFI), 1)]);
    snapshot.interfaces[0].epoch = 2;
    filter.found(evaluate_asked(filter.asked(), &snapshot, &routes), Instant::now());
    assert_eq!(filter.admit(None, to(PEER)), Admitted::Discard, "another epoch");
}

/// One interface, index 1, holding [`WIFI`] and carrying a default route,
/// and networks reading it whose routes are `routes`.
fn on_wifi(routes: Arc<GivenRoutes>) -> (SystemNetworks, Arc<Looks>) {
    on_links(&[("wlan0", WIFI)], routes)
}

/// Networks on each of `links` (a name and its one address, indexed from
/// 1 in order, each with a default route), whose routes are `routes`.
fn on_links(links: &[(&str, &str)], routes: Arc<GivenRoutes>) -> (SystemNetworks, Arc<Looks>) {
    let mut reading = Reading::default();
    for (index, (name, at)) in (1..).zip(links) {
        let name = (*name).into();
        reading.links.push(Link { index, name, carrier: 1, kind: LinkKind::Physical, master: None, lower: None });
        reading.addresses.push(Address { index, ip: ip(at), prefix: 24, state: AddressState::Preferred, port: None });
        let default = crate::relay::direct::system_networks::reading::DefaultRoute { index, gateway: None, metric: 0 };
        reading.defaults.push(default);
    }
    let (_words, heard) = tokio::sync::watch::channel(Said::default());
    SystemNetworks::given(move || Ok(reading.clone()), routes, heard, no_log())
}

#[tokio::test(start_paused = true)]
async fn a_transmit_on_a_pair_not_held_yet_is_dropped_and_asks_for_a_look_which_evaluates_it() {
    let routes = Arc::new(by_wifi());
    let (networks, looks) = on_wifi(routes);
    looks.snapshot().wait_for(Option::is_some).await.unwrap();
    let filter = PairFilter::new(Scope::Listener { bound: None }, move || networks.clone());
    let mut done = looks.done();
    let before = *done.borrow_and_update();
    assert_eq!(filter.admit(Some(ip(WIFI)), to(PEER)), Admitted::Discard, "not sent before it is evaluated");
    done.wait_for(|done| *done > before).await.unwrap();
    assert_eq!(filter.admit(Some(ip(WIFI)), to(PEER)), Admitted::Send { src_ip: Some(ip(WIFI)) });
}

#[tokio::test(start_paused = true)]
async fn a_starter_s_pairs_are_evaluated_before_it_returns() {
    let routes = Arc::new(by_wifi());
    let (networks, looks) = on_wifi(routes.clone());
    looks.snapshot().wait_for(Option::is_some).await.unwrap();
    let filter = PairFilter::new(Scope::Listener { bound: None }, move || networks.clone());
    filter.evaluate(&[ip(PEER)]).await;
    assert_eq!(filter.admit(None, to(PEER)), Admitted::Send { src_ip: Some(ip(WIFI)) });
    // Elsewhere, at the next look the starter asks for.
    routes.sends(ip(OTHER_PEER), ip("10.8.0.2"));
    filter.evaluate(&[ip(OTHER_PEER)]).await;
    assert_eq!(filter.admit(None, to(OTHER_PEER)), Admitted::Discard, "no source of its interface's");
}

#[tokio::test(start_paused = true)]
async fn a_straight_dial_after_the_try_has_ended_is_answered_at_once_by_its_pong_s_pair_and_never_once_that_fails() {
    let filter = listener();
    let routes = by_wifi();
    let pair = Pair::new(ip(WIFI), ip(PEER));
    filter.as_looked(&[(pair, true)]);
    filter.pong_on(pair);
    // The try is over; the straight dial comes later, between looks: its
    // reply goes on the pong's pair without waiting for one.
    tokio::time::advance(yori_proto::timers::get().direct_quiet).await;
    assert_eq!(filter.admit_if_held(Some(ip(WIFI)), to(PEER)), Admitted::Send { src_ip: Some(ip(WIFI)) });
    // The route moved after the pong: a straight dial arriving now gets no
    // reply by the old route.
    routes.sends(ip(PEER), ip("10.8.0.2"));
    looks_at(&filter, &routes, Instant::now());
    assert_eq!(filter.admit_if_held(Some(ip(WIFI)), to(PEER)), Admitted::Discard);
}

#[tokio::test(start_paused = true)]
async fn a_pair_the_system_can_t_be_asked_about_keeps_its_last_answer_and_a_new_one_is_asked_again() {
    let filter = listener();
    let routes = by_wifi();
    let third = "198.51.100.3";
    routes.sends(ip(third), ip(WIFI));
    let (held, failing, new) =
        (Pair::new(ip(WIFI), ip(PEER)), Pair::new(ip(WIFI), ip(OTHER_PEER)), Pair::new(ip(WIFI), ip(third)));
    filter.as_looked(&[(held, true), (failing, false)]);
    // The system's route lookups fail (a timeout, a flood of others'
    // messages): what a look can't ask leaves each answer as it was, so a
    // lookup that fails never moves a flow.
    routes.unanswered(true);
    assert_eq!(filter.admit(Some(ip(WIFI)), to(third)), Admitted::Discard, "not sent before it is evaluated");
    looks_at(&filter, &routes, Instant::now());
    assert!(filter.holds(held), "a pair that held was failed by a lookup that failed");
    assert!(filter.fails(failing), "a failing pair was cleared by a lookup that failed");
    assert!(!filter.holds(new) && !filter.fails(new), "a new pair was answered by a lookup that failed");
    assert_eq!(filter.admit(Some(ip(WIFI)), to(third)), Admitted::Discard);
    // Once the system answers again, the new pair is evaluated at the next
    // look.
    routes.unanswered(false);
    looks_at(&filter, &routes, Instant::now());
    assert_eq!(filter.admit(Some(ip(WIFI)), to(third)), Admitted::Send { src_ip: Some(ip(WIFI)) });
}

#[tokio::test(start_paused = true)]
async fn while_the_networks_can_t_be_read_nothing_judged_goes_and_the_relay_goes_from_the_system_s_source() {
    let routes = Arc::new(by_wifi());
    let failing = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let fails = failing.clone();
    let link = Link { index: 1, name: "wlan0".into(), carrier: 1, kind: LinkKind::Physical, master: None, lower: None };
    let address = Address { index: 1, ip: ip(WIFI), prefix: 24, state: AddressState::Preferred, port: None };
    let reading = Reading { links: vec![link], addresses: vec![address], ..Reading::default() };
    let read = move || match fails.load(std::sync::atomic::Ordering::Relaxed) {
        true => Err(std::io::Error::other("no reading")),
        false => Ok(reading.clone()),
    };
    let (_words, heard) = tokio::sync::watch::channel(Said::default());
    let (networks, looks) = SystemNetworks::given(read, routes, heard, no_log());
    let filter = PairFilter::new(Scope::Listener { bound: None }, move || networks.clone());
    let pair = Pair::new(ip(WIFI), ip(PEER));
    assert!(filter.evaluate(&[ip(PEER)]).await, "the relay's way holds while they can be read");
    // They can't be read: every pair fails, nothing judged goes, and the
    // connection to the relay goes from where the system chooses.
    failing.store(true, std::sync::atomic::Ordering::Relaxed);
    looks.look_now_for(looks.done()).done().await;
    assert!(filter.fails(pair) && !filter.holds(pair));
    assert_eq!(filter.admit(Some(ip(WIFI)), to(PEER)), Admitted::Discard, "a ping, a pong or a direct path");
    assert_eq!(filter.admit_if_held(Some(ip(WIFI)), to(PEER)), Admitted::Discard, "a straight connection");
    assert_eq!(filter.admit_to_the_relay(Some(ip(WIFI)), to(PEER)), Admitted::Send { src_ip: None });
    assert!(filter.evaluate(&[ip(PEER)]).await, "a listener's connection to its relay starts");
    // Read again: the rule holds again from that look.
    failing.store(false, std::sync::atomic::Ordering::Relaxed);
    looks.look_now_for(looks.done()).done().await;
    assert!(filter.holds(pair));
    assert_eq!(filter.admit_to_the_relay(None, to(PEER)), Admitted::Send { src_ip: Some(ip(WIFI)) });
}

#[tokio::test(start_paused = true)]
async fn a_socket_bound_to_no_address_sends_everything_as_the_system_chooses_and_asks_no_look() {
    let networks = SystemNetworks::listed("/nonexistent/yori-filter".into(), no_log());
    let filter = PairFilter::new(Scope::Unbound, move || networks.clone());
    assert_eq!(filter.admit(Some(ip(WIFI)), to(PEER)), Admitted::Send { src_ip: None });
    assert!(filter.evaluate(&[ip(PEER)]).await);
    assert!(filter.looks.get().is_none(), "it asked for a look");
}

#[tokio::test(start_paused = true)]
async fn a_listener_bound_to_one_address_sends_from_it_alone_never_from_where_the_system_would() {
    // On Wi-Fi and a wire, the system sends to the peer from the wire.
    let wire = "203.0.113.5";
    let routes = Arc::new(GivenRoutes::default());
    routes.sends(ip(PEER), ip(wire));
    let (networks, looks) = on_links(&[("wlan0", WIFI), ("eth0", wire)], routes.clone());
    looks.snapshot().wait_for(Option::is_some).await.unwrap();
    let filter = PairFilter::new(Scope::Listener { bound: Some(ip(WIFI)) }, move || networks.clone());
    // Its pair there is from Wi-Fi, whose route leaves by the wire: the
    // rule fails, and nothing goes, nor is pinned to the wire's address.
    assert!(!filter.evaluate(&[ip(PEER)]).await, "a flow starts from an address the socket isn't bound to");
    assert_eq!(filter.source_toward(ip(PEER)), Some(ip(WIFI)));
    assert_eq!(filter.admit(None, to(PEER)), Admitted::Discard);
    assert_eq!(filter.admit(Some(ip(wire)), to(PEER)), Admitted::Discard);
    // The system sends there from Wi-Fi again: it goes, from Wi-Fi alone.
    routes.sends(ip(PEER), ip(WIFI));
    assert!(filter.evaluate(&[ip(PEER)]).await);
    assert_eq!(filter.admit(None, to(PEER)), Admitted::Send { src_ip: Some(ip(WIFI)) });
    assert_eq!(filter.admit(Some(ip(wire)), to(PEER)), Admitted::Send { src_ip: Some(ip(WIFI)) });
}
