use super::*;
use crate::relay::direct::system_networks::reading::AddressState;
use crate::relay::direct::system_networks::routes::GivenRoutes;

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

/// Wi-Fi (index 1) with two addresses, and a tunnel (index 2).
fn machine() -> Snapshot {
    Snapshot::holding_each(&[(ip("192.0.2.7"), 1), (ip("192.0.2.8"), 1), (ip("10.8.0.2"), 2)])
}

const PEER: &str = "198.51.100.1";

fn listener() -> Kept {
    Kept::OnTheMachine
}

#[test]
fn a_pair_holds_while_new_traffic_and_its_own_packets_leave_by_its_address_s_interface() {
    let routes = GivenRoutes::default();
    routes.sends(ip(PEER), ip("192.0.2.7"));
    assert_eq!(holds(&machine(), Pair::new(ip("192.0.2.7"), ip(PEER)), listener(), &routes), Some(true));
    // The system preferring the interface's other address fails nothing.
    routes.sends(ip(PEER), ip("192.0.2.8"));
    assert_eq!(holds(&machine(), Pair::new(ip("192.0.2.7"), ip(PEER)), listener(), &routes), Some(true));
}

#[test]
fn a_deprecated_address_still_holds_for_the_flows_on_it() {
    let mut snapshot = machine();
    snapshot.interfaces[0].addresses[0].state = AddressState::Deprecated;
    let routes = GivenRoutes::default();
    routes.sends(ip(PEER), ip("192.0.2.8"));
    assert_eq!(holds(&snapshot, Pair::new(ip("192.0.2.7"), ip(PEER)), listener(), &routes), Some(true));
}

#[test]
fn a_tunnel_taking_new_traffic_fails_the_pair_and_so_does_no_route() {
    let routes = GivenRoutes::default();
    routes.sends(ip(PEER), ip("10.8.0.2"));
    assert_eq!(holds(&machine(), Pair::new(ip("192.0.2.7"), ip(PEER)), listener(), &routes), Some(false));
    let none = GivenRoutes::default();
    assert_eq!(holds(&machine(), Pair::new(ip("192.0.2.7"), ip(PEER)), listener(), &none), Some(false));
}

#[test]
fn a_policy_by_source_sending_the_address_s_packets_elsewhere_fails_only_that_pair() {
    let routes = GivenRoutes::default();
    routes.sends(ip(PEER), ip("192.0.2.7"));
    routes.sends(ip("203.0.113.1"), ip("192.0.2.7"));
    routes.elsewhere(ip("192.0.2.7"), ip(PEER));
    assert_eq!(holds(&machine(), Pair::new(ip("192.0.2.7"), ip(PEER)), listener(), &routes), Some(false));
    assert_eq!(holds(&machine(), Pair::new(ip("192.0.2.7"), ip("203.0.113.1")), listener(), &routes), Some(true));
}

#[test]
fn a_way_out_the_system_doesn_t_answer_decides_nothing_but_a_check_that_already_failed_does() {
    let routes = GivenRoutes::default();
    routes.sends(ip(PEER), ip("192.0.2.7"));
    routes.unanswered(true);
    assert_eq!(holds(&machine(), Pair::new(ip("192.0.2.7"), ip(PEER)), listener(), &routes), None);
    assert_eq!(holds(&machine(), Pair::new(ip("192.0.2.99"), ip(PEER)), listener(), &routes), Some(false), "gone");
}

#[test]
fn an_address_gone_fails_and_a_socket_s_address_fails_on_another_interface_or_in_another_epoch() {
    let routes = GivenRoutes::default();
    routes.sends(ip(PEER), ip("192.0.2.7"));
    let pair = Pair::new(ip("192.0.2.7"), ip(PEER));
    assert_eq!(holds(&machine(), Pair::new(ip("192.0.2.99"), ip(PEER)), listener(), &routes), Some(false), "gone");
    let kept = |epoch| Kept::Epoch(On { index: 1, epoch });
    // `holding_each` numbers an interface's epoch as its index.
    assert_eq!(holds(&machine(), pair, kept(1), &routes), Some(true));
    assert_eq!(holds(&machine(), pair, kept(2), &routes), Some(false), "another epoch");
    assert_eq!(
        holds(&machine(), pair, Kept::Epoch(On { index: 2, epoch: 1 }), &routes),
        Some(false),
        "another interface"
    );
}

#[test]
fn an_address_mapped_into_ipv6_is_the_ipv4_one() {
    let mapped = IpAddr::from(std::net::Ipv4Addr::new(192, 0, 2, 7).to_ipv6_mapped());
    assert_eq!(Pair::new(mapped, ip(PEER)).from, ip("192.0.2.7"));
}
