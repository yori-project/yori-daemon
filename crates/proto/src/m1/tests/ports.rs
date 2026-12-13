//! Ports in major 1: each goes each way with its address, IPv4 or IPv6;
//! a port of 0 or past 65535, an address of neither 4 nor 16 bytes, or
//! more ports than a message carries refuses that message alone.

use crate::m1::{Told, decode_told, encode_server};
use crate::wire::yori::client::m1 as wire;
use crate::{MAX_PORTS, Port, ServerMsg};
use prost::Message as _;
use wire::from_daemon::Message as FromDaemon;

fn port(port: u16, address: &str) -> Port {
    Port { port, address: address.parse().unwrap() }
}

/// Why a `PortList` of `ports`, answering request 8, can't be read.
fn unreadable(ports: Vec<wire::Port>) -> String {
    let message = FromDaemon::PortList(wire::PortList { ports });
    let frame = wire::FromDaemon { channel: 0, id: 8, message: Some(message) }.encode_to_vec();
    match decode_told(&frame).unwrap() {
        Told::Unreadable { channel: 0, id: 8, why, .. } => why,
        other => panic!("read as {other:?}"),
    }
}

#[test]
fn ports_go_each_way_with_their_addresses() {
    let ports = vec![port(3000, "0.0.0.0"), port(5173, "::1"), port(8080, "127.0.0.1")];
    let msg = ServerMsg::PortList { id: 8, ports };
    let frame = encode_server(0, &msg).expect("major 1 carries it");
    assert!(matches!(decode_told(&frame).unwrap(), Told::Message { msg: read, .. } if read == msg));
}

#[test]
fn a_port_that_isnt_one_or_an_address_of_another_length_is_refused() {
    let v4 = vec![127, 0, 0, 1];
    assert!(unreadable(vec![wire::Port { port: 0, address: v4.clone() }]).contains("port 0"));
    assert!(unreadable(vec![wire::Port { port: 70_000, address: v4 }]).contains("70000"));
    let why = unreadable(vec![wire::Port { port: 80, address: vec![1, 2, 3] }]);
    assert!(why.contains("3 bytes"), "{why}");
}

#[test]
fn more_ports_than_a_message_carries_are_refused() {
    let one = wire::Port { port: 80, address: vec![127, 0, 0, 1] };
    let why = unreadable(vec![one; MAX_PORTS + 1]);
    assert!(why.contains(&format!("{}", MAX_PORTS + 1)), "{why}");
}
