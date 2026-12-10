//! What takes a connection direct, in major 1: each way, the golden bytes
//! this release writes (`golden/0.1.2/direct-m1/`), which every later
//! release of the major must read alike, and what is passed over.

use super::*;
use yori_golden::GoldenFolder;

fn golden() -> GoldenFolder {
    GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.2/direct-m1"))
}

fn every_datagram() -> [(&'static str, Said); 2] {
    let at = |text: &str| text.parse::<SocketAddr>().unwrap();
    let sockets = vec![
        ToldSocket { socket: 1, addresses: vec![at("192.0.2.7:4710"), at("[2001:db8::7]:4710")] },
        ToldSocket { socket: 70_000, addresses: vec![] },
    ];
    [("addresses.bin", Said::Addresses { generation: 300, sockets }), ("have.bin", Said::Have { generation: 300 })]
}

#[test]
fn every_datagram_goes_each_way_and_holds_its_golden_bytes() {
    let golden = golden();
    for (file, said) in every_datagram() {
        golden.check(file, &encode(&said));
        assert_eq!(decode(&golden.read(file)), Some(said), "{file}");
    }
    assert_eq!(golden.names("").len(), every_datagram().len(), "a golden file no datagram writes");
}

#[test]
fn a_datagram_this_build_doesnt_know_is_passed_over() {
    // A case of the `oneof` this build lacks: field 40, two bytes.
    assert_eq!(decode(&[0xc2, 0x02, 2, 8, 1]), None);
    assert_eq!(decode(&wire::Said::default().encode_to_vec()), None, "nothing said");
}

#[test]
fn an_address_that_isnt_one_is_passed_over_alone() {
    let address = |ip: Vec<u8>, port| wire::SocketAddress { ip, port };
    let good = address(vec![192, 0, 2, 7], 4710);
    for bad in [address(vec![192, 0, 2], 4710), address(vec![192, 0, 2, 7], 70_000)] {
        let told = wire::ToldSocket { socket: 1, addresses: vec![bad, good.clone()] };
        let said = wire::Said { said: Some(Case::Addresses(wire::Addresses { generation: 1, sockets: vec![told] })) };
        let read = decode(&said.encode_to_vec());
        let kept = ToldSocket { socket: 1, addresses: vec!["192.0.2.7:4710".parse().unwrap()] };
        assert_eq!(read, Some(Said::Addresses { generation: 1, sockets: vec![kept] }));
    }
}
