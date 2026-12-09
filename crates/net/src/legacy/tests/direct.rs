//! What takes a relayed connection direct: every datagram, and addresses
//! of both kinds told together.

use super::golden;
use crate::legacy::relay::direct::{Said, ToldSocket};
use std::net::SocketAddr;
use yori_golden::{
    debug, decode_in_a_row, legacy_holds, legacy_holds_every_variant, release_agrees_on_every_variant, release_reads,
    samples_of_variant, variant_names,
};

/// Two sockets, one told at an IPv4 address and an IPv6 one.
const BOTH_KINDS_FILE: &str = "direct/addresses-v4-and-v6.bin";

#[test]
fn legacy_holds_every_datagram() {
    legacy_holds_every_variant::<Said>(&golden(), "direct/Said");
}

#[test]
fn legacy_holds_addresses_of_both_kinds() {
    legacy_holds(&golden(), BOTH_KINDS_FILE, &[both_kinds()]);
}

/// A datagram is its encoding alone: each sample, said and heard on its
/// own, is what the golden file holds of it.
#[test]
fn legacy_says_a_datagram_as_its_encoding() {
    let golden = golden();
    for (number, name) in variant_names::<Said>().iter().enumerate() {
        let samples: Vec<Said> = samples_of_variant(number);
        let kept = golden.read(&format!("direct/Said/{name}.bin"));
        let said: Vec<u8> = samples.iter().flat_map(Said::encode).collect();
        assert_eq!(said, kept, "{name}: legacy says otherwise");
        let heard: Vec<Option<Said>> = samples.iter().map(|sample| Said::decode(&sample.encode())).collect();
        assert_eq!(heard, decode_in_a_row::<Said>(&kept).expect(name).into_iter().map(Some).collect::<Vec<_>>());
    }
}

#[test]
fn release_agrees_on_every_datagram() {
    release_agrees_on_every_variant::<Said, crate::relay::direct::exchange::Said>(&golden(), "direct/Said", debug);
}

#[test]
fn release_agrees_on_addresses_of_both_kinds() {
    let both = both_kinds();
    release_reads::<_, crate::relay::direct::exchange::Said>(
        &golden(),
        BOTH_KINDS_FILE,
        std::slice::from_ref(&both),
        debug,
    );
    let heard = crate::relay::direct::exchange::Said::decode(&both.encode()).expect("0.1.1 hears it");
    assert_eq!(heard.encode(), both.encode(), "0.1.1 says otherwise");
}

fn both_kinds() -> Said {
    let at = |text: &str| text.parse::<SocketAddr>().expect("an address");
    Said::Addresses {
        generation: 300,
        sockets: vec![
            ToldSocket { socket: 1, addresses: vec![at("192.0.2.7:4710"), at("[2001:db8::7]:4710")] },
            ToldSocket { socket: 70_000, addresses: vec![] },
        ],
    }
}
