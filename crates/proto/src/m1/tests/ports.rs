//! Ports in major 1: each goes each way with its address, IPv4 or IPv6;
//! a port of 0 or past 65535, an address of neither 4 nor 16 bytes, or
//! more ports than a message carries refuses that message alone.

use crate::m1::{Told, decode_told, encode_server};
use crate::wire::yori::client::m1 as wire;
use crate::{MAX_PORTS, Port, ServerMsg};
use prost::Message as _;
use wire::from_daemon::Message as FromDaemon;

fn port(port: u16, address: &str) -> Port {
    Port::at(port, address.parse().unwrap())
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
fn ports_go_each_way_with_their_addresses_and_program_names() {
    let ports = vec![
        port(3000, "0.0.0.0"),
        Port {
            port: 5173,
            address: "::1".parse().unwrap(),
            program: Some(crate::Program { name: "node".into(), script: Some("vite".into()) }),
        },
        Port {
            port: 8080,
            address: "127.0.0.1".parse().unwrap(),
            program: Some(crate::Program { name: "python3".into(), script: None }),
        },
    ];
    let msg = ServerMsg::PortList { id: 8, ports };
    let frame = encode_server(0, &msg).expect("major 1 carries it");
    assert!(matches!(decode_told(&frame).unwrap(), Told::Message { msg: read, .. } if read == msg));
}

#[test]
fn a_port_that_isnt_one_or_an_address_of_another_length_is_refused() {
    let v4 = vec![127, 0, 0, 1];
    assert!(
        unreadable(vec![wire::Port { port: 0, address: v4.clone(), program: None, script: None }]).contains("port 0")
    );
    assert!(unreadable(vec![wire::Port { port: 70_000, address: v4, program: None, script: None }]).contains("70000"));
    let why = unreadable(vec![wire::Port { port: 80, address: vec![1, 2, 3], program: None, script: None }]);
    assert!(why.contains("3 bytes"), "{why}");
}

#[test]
fn more_ports_than_a_message_carries_are_refused() {
    let one = wire::Port { port: 80, address: vec![127, 0, 0, 1], program: None, script: None };
    let why = unreadable(vec![one; MAX_PORTS + 1]);
    assert!(why.contains(&format!("{}", MAX_PORTS + 1)), "{why}");
}
