//! What takes a relayed connection direct: every datagram, and addresses
//! of both kinds told together.

use super::golden;
use crate::legacy::relay::direct::{Said, ToldSocket};
use std::net::SocketAddr;
use yori_golden::{decode_in_a_row, legacy_holds, legacy_holds_every_variant, samples_of_variant, variant_names};
use yori_proto::major::Major;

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

/// This build says what takes a connection direct in legacy through
/// legacy's own encoding: every datagram legacy holds converts to this
/// build's and back unchanged, and this build says them in the golden
/// file's bytes and hears those as them. Read-only: nothing here writes a
/// golden file.
#[test]
fn this_build_says_every_datagram_in_legacys_bytes() {
    let golden = golden();
    let files = variant_names::<Said>().iter().map(|name| format!("direct/Said/{name}.bin"));
    for file in files.chain([BOTH_KINDS_FILE.into()]) {
        let kept = golden.read(&file);
        let mut said_in_a_row = Vec::new();
        for legacy in decode_in_a_row::<Said>(&kept).expect(&file) {
            let own = Own::from(legacy.clone());
            assert_eq!(Said::from(own.clone()), legacy, "{file}: converts otherwise");
            let said = own.encode(Major::Legacy);
            assert_eq!(Own::decode(Major::Legacy, &said), Some(own), "{file}: hears it otherwise");
            said_in_a_row.extend_from_slice(&said);
        }
        assert_eq!(said_in_a_row, kept, "{file}: this build says it otherwise");
    }
}

type Own = crate::relay::direct::exchange::Said;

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
