//! The process's networks by state, from recorded readings.

use super::*;
use crate::relay::direct::system_networks::reading::{AddressState, DefaultRoute, Hardware, Link, LinkKind, Neighbour};
use std::time::Duration;

const WAITS: Waits = Waits { quiet: Duration::from_millis(500), settle: Duration::from_secs(2) };

/// Wi-Fi's index.
const WIFI: u32 = 2;

const ROUTER: [u8; 4] = [192, 0, 2, 1];
const ROUTER_V6: [u16; 8] = [0xfe80, 0, 0, 0, 0, 0, 0, 1];
const OTHER_ROUTER: [u8; 4] = [198, 51, 100, 1];

/// A machine's networks as one look reads them, changed step by step.
#[derive(Clone)]
struct Machine(Reading);

impl Machine {
    /// Loopback, and Wi-Fi with an address and its router, the router's
    /// hardware address confirmed.
    fn on_wifi() -> Machine {
        let mut machine = Machine(Reading::default());
        machine.link(1, "lo", LinkKind::Other, None);
        machine.address(1, [127, 0, 0, 1], AddressState::Preferred);
        machine.link(WIFI, "wlan0", LinkKind::Physical, None);
        machine.address(WIFI, [192, 0, 2, 7], AddressState::Preferred);
        machine.gateway(WIFI, IpAddr::from(ROUTER));
        machine.neighbour(WIFI, IpAddr::from(ROUTER), 0xa, true);
        machine
    }

    fn link(&mut self, index: u32, name: &str, kind: LinkKind, master: Option<u32>) -> &mut Machine {
        self.0.links.push(Link { index, name: name.into(), carrier: 1, kind, master, lower: None });
        self
    }

    fn unlink(&mut self, index: u32) {
        self.0.links.retain(|link| link.index != index);
        self.0.addresses.retain(|address| address.index != index);
        self.0.defaults.retain(|route| route.index != index);
    }

    fn address(&mut self, index: u32, ip: impl Into<IpAddr>, state: AddressState) {
        let ip = ip.into();
        self.0.addresses.retain(|address| address.index != index || address.ip != ip);
        self.0.addresses.push(Address { index, ip, prefix: 24, state, port: None });
    }

    fn carrier_drops(&mut self, index: u32) {
        self.0.links.iter_mut().filter(|link| link.index == index).for_each(|link| link.carrier += 2);
    }

    fn gateway(&mut self, index: u32, gateway: IpAddr) {
        self.0.defaults.push(DefaultRoute { index, gateway: Some(gateway), metric: 600 });
    }

    fn no_gateway(&mut self, gateway: IpAddr) {
        self.0.defaults.retain(|route| route.gateway != Some(gateway));
    }

    fn neighbour(&mut self, index: u32, ip: IpAddr, hardware: u8, confirmed: bool) {
        self.0.neighbours.retain(|neighbour| neighbour.ip != ip);
        let hardware = Hardware::of(&[0x02, 0, 0, 0, 0, hardware]).unwrap();
        self.0.neighbours.push(Neighbour { index, ip, hardware, confirmed });
    }

    fn forget_neighbours(&mut self) {
        self.0.neighbours.clear();
    }
}

/// Looks taken at the times given, from a start.
struct Looks {
    networks: Networks,
    start: Instant,
    said: Vec<String>,
}

impl Looks {
    /// The first look, at the start, of `machine`.
    fn of(machine: &Machine) -> Looks {
        let (mut networks, start) = (Networks::new(WAITS), Instant::now());
        let looked = networks.look(&machine.0, start);
        Looks { networks, start, said: looked.said }
    }

    fn at(&mut self, ms: u64, machine: &Machine) -> Looked {
        let looked = self.networks.look(&machine.0, self.start + Duration::from_millis(ms));
        self.said.extend(looked.said.iter().cloned());
        looked
    }

    fn epoch(&self, index: u32) -> Option<u64> {
        self.tracked(index).map(|tracked| tracked.epoch)
    }

    fn settled(&self, index: u32) -> bool {
        self.tracked(index).is_some_and(|tracked| tracked.settled)
    }

    fn tracked(&self, index: u32) -> Option<Tracked> {
        self.networks.tracked().into_iter().find(|tracked| tracked.index == index)
    }
}

#[test]
fn the_first_look_finds_every_interface_settled_each_with_an_epoch_of_its_own() {
    let looks = Looks::of(&Machine::on_wifi());
    assert_eq!((looks.epoch(1), looks.epoch(WIFI)), (Some(1), Some(2)));
    assert!(looks.settled(1) && looks.settled(WIFI));
    assert!(looks.said.is_empty());
}

#[test]
fn an_interface_gone_from_the_link_dump_then_back_with_the_same_index_and_addresses_has_a_new_epoch() {
    let machine = Machine::on_wifi();
    let mut looks = Looks::of(&machine);
    let mut gone = machine.clone();
    gone.unlink(WIFI);
    looks.at(250, &gone);
    assert_eq!(looks.epoch(WIFI), None, "forgotten at once");
    looks.at(500, &machine);
    assert_eq!(looks.epoch(WIFI), Some(3));
    assert!(!looks.settled(WIFI), "new, so unsettled");
}

#[test]
fn a_carrier_blip_is_one_new_epoch_said_once_in_the_log() {
    let mut machine = Machine::on_wifi();
    let mut looks = Looks::of(&machine);
    machine.carrier_drops(WIFI);
    looks.at(250, &machine);
    looks.at(500, &machine);
    assert_eq!(looks.epoch(WIFI), Some(3));
    assert_eq!(looks.said, ["yori: the network on wlan0 changed (carrier)"]);
}

#[test]
fn a_router_advertisement_at_a_third_of_a_second_and_dhcpv4_at_two_give_one_epoch() {
    let mut machine = Machine::on_wifi();
    let mut looks = Looks::of(&machine);
    // The carrier drops, onto a network whose gateways come later.
    machine.carrier_drops(WIFI);
    machine.no_gateway(IpAddr::from(ROUTER));
    machine.forget_neighbours();
    looks.at(0, &machine);
    machine.gateway(WIFI, IpAddr::from(ROUTER_V6));
    looks.at(300, &machine);
    machine.gateway(WIFI, IpAddr::from(OTHER_ROUTER));
    looks.at(2000, &machine);
    assert_eq!(looks.epoch(WIFI), Some(3), "one epoch for the carrier, none for its gateways");
    assert!(looks.settled(WIFI));
}

#[test]
fn a_route_deleted_and_added_back_half_a_second_or_ten_seconds_apart_changes_nothing() {
    for apart in [500, 10_000] {
        let machine = Machine::on_wifi();
        let mut looks = Looks::of(&machine);
        let mut renewing = machine.clone();
        renewing.no_gateway(IpAddr::from(ROUTER));
        looks.at(250, &renewing);
        looks.at(250 + apart, &machine);
        assert_eq!(looks.epoch(WIFI), Some(2), "{apart} ms apart");
    }
}

#[test]
fn a_gateway_replaced_in_its_family_s_set_ends_the_epoch_and_a_second_router_added_doesnt() {
    let machine = Machine::on_wifi();
    let mut looks = Looks::of(&machine);
    let mut second = machine.clone();
    second.gateway(WIFI, IpAddr::from([192, 0, 2, 2]));
    looks.at(250, &second);
    assert_eq!(looks.epoch(WIFI), Some(2), "a second router joins");
    let mut replaced = machine.clone();
    replaced.no_gateway(IpAddr::from(ROUTER));
    replaced.gateway(WIFI, IpAddr::from(OTHER_ROUTER));
    looks.at(500, &replaced);
    assert_eq!(looks.epoch(WIFI), Some(3), "one gone, another present");
    assert_eq!(looks.said, ["yori: the network on wlan0 changed (gateway)"]);
}

#[test]
fn a_remembered_router_s_hardware_address_changing_ends_the_epoch_and_one_unknown_is_never_compared() {
    let machine = Machine::on_wifi();
    let mut looks = Looks::of(&machine);
    let mut expired = machine.clone();
    expired.forget_neighbours();
    looks.at(250, &expired);
    assert_eq!(looks.epoch(WIFI), Some(2), "an entry expiring is unknown, not another");
    let mut other = machine.clone();
    other.neighbour(WIFI, IpAddr::from(ROUTER), 0xb, false);
    looks.at(500, &other);
    assert_eq!(looks.epoch(WIFI), Some(3));
    assert_eq!(looks.said, ["yori: the network on wlan0 changed (router)"]);
}

#[test]
fn onto_another_network_with_the_old_routes_still_usable_at_the_first_look_costs_one_epoch_at_most_per_family() {
    let mut machine = Machine::on_wifi();
    machine.gateway(WIFI, IpAddr::from(ROUTER_V6));
    let mut looks = Looks::of(&machine);
    // The carrier drops onto another network: the old gateways and a
    // stale entry for the old router are still there at the first look.
    machine.carrier_drops(WIFI);
    machine.neighbour(WIFI, IpAddr::from(ROUTER), 0xa, false);
    looks.at(250, &machine);
    assert_eq!(looks.epoch(WIFI), Some(3));
    // The new network's IPv6 gateway replaces the old one before DHCPv4
    // gives the IPv4 one, the old router's entry going stale meanwhile:
    // it was never remembered, so the new router's own is no change.
    machine.no_gateway(IpAddr::from(ROUTER_V6));
    machine.gateway(WIFI, IpAddr::from([0xfe80, 0, 0, 0, 0, 0, 0, 2]));
    looks.at(500, &machine);
    assert_eq!(looks.epoch(WIFI), Some(4), "one extra for IPv6");
    machine.no_gateway(IpAddr::from(ROUTER));
    machine.gateway(WIFI, IpAddr::from(OTHER_ROUTER));
    machine.neighbour(WIFI, IpAddr::from(OTHER_ROUTER), 0xc, false);
    looks.at(2000, &machine);
    assert_eq!(looks.epoch(WIFI), Some(5), "one extra for IPv4");
    looks.at(2250, &machine);
    assert_eq!(looks.epoch(WIFI), Some(5));
}

#[test]
fn onto_another_network_whose_old_gateway_is_gone_its_gateways_join_one_epoch() {
    let mut machine = Machine::on_wifi();
    let mut looks = Looks::of(&machine);
    machine.carrier_drops(WIFI);
    machine.no_gateway(IpAddr::from(ROUTER));
    machine.neighbour(WIFI, IpAddr::from(ROUTER), 0xa, false);
    looks.at(250, &machine);
    machine.gateway(WIFI, IpAddr::from([0xfe80, 0, 0, 0, 0, 0, 0, 2]));
    looks.at(500, &machine);
    machine.gateway(WIFI, IpAddr::from(OTHER_ROUTER));
    machine.neighbour(WIFI, IpAddr::from(OTHER_ROUTER), 0xc, true);
    looks.at(2000, &machine);
    assert_eq!(looks.epoch(WIFI), Some(3));
}

#[test]
fn an_interface_settles_once_quiet_with_a_gateway_and_the_next_look_is_due_then() {
    let mut machine = Machine::on_wifi();
    let mut looks = Looks::of(&machine);
    machine.carrier_drops(WIFI);
    let looked = looks.at(250, &machine);
    assert!(!looks.settled(WIFI));
    assert_eq!(looked.due, Some(looks.start + Duration::from_millis(750)));
    looks.at(750, &machine);
    assert!(looks.settled(WIFI));
}

#[test]
fn a_veth_with_no_default_route_coming_and_going_never_touches_another_interface() {
    let machine = Machine::on_wifi();
    let mut looks = Looks::of(&machine);
    let mut with_veth = machine.clone();
    with_veth.link(30, "veth0", LinkKind::Other, None);
    with_veth.address(30, [10, 0, 0, 1], AddressState::Preferred);
    for ms in (250..5000).step_by(500) {
        looks.at(ms, &with_veth);
        looks.at(ms + 250, &machine);
    }
    assert_eq!(looks.epoch(WIFI), Some(2));
    assert!(looks.settled(WIFI));
}

#[test]
fn past_sixty_four_interfaces_with_addresses_or_sixteen_addresses_an_interface_holds_none() {
    let mut machine = Machine(Reading::default());
    for index in 1..=70u32 {
        machine.link(index, &format!("veth{index}"), LinkKind::Other, None);
        if index != 3 {
            machine.address(index, [10, 0, (index >> 8) as u8, index as u8], AddressState::Preferred);
        }
    }
    for last in 1..=17 {
        machine.address(70, [198, 51, 100, last], AddressState::Preferred);
    }
    let looks = Looks::of(&machine);
    let holding = |index| looks.tracked(index).is_some_and(|tracked| !tracked.addresses.is_empty());
    assert!(holding(65), "one without addresses doesn't count");
    assert!(!holding(66) && !holding(70));
    assert!(looks.tracked(70).is_some(), "still an epoch of its own");
}

#[test]
fn interfaces_with_only_link_local_addresses_never_take_a_routable_ones_place_among_those_tracked() {
    // #240: a Docker host's veths, each with only its fe80:: address, were
    // counted against the cap in index order, so a VPN made after them
    // held no address and no socket was bound on it.
    let mut machine = Machine::on_wifi();
    let veths = INTERFACES as u32;
    for index in 10..10 + veths {
        machine.link(index, &format!("veth{index}"), LinkKind::Other, None);
        machine.address(index, [0xfe80, 0, 0, 0, 0, 0, 0, index as u16], AddressState::Preferred);
    }
    let vpn = 10 + veths;
    machine.link(vpn, "wg0", LinkKind::Other, None);
    machine.address(vpn, [10, 8, 0, 2], AddressState::Preferred);
    let looks = Looks::of(&machine);
    let held = |index| looks.tracked(index).map_or(0, |tracked| tracked.addresses.len());
    assert_eq!((held(vpn), held(WIFI), held(1)), (1, 1, 1), "an interface with a routable address held nothing");
    let tracked = looks.networks.tracked();
    let holding = tracked.iter().filter(|tracked| !tracked.addresses.is_empty()).count();
    assert_eq!(holding, INTERFACES, "more held than the cap");
}
