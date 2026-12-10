//! Pairing's messages in major 1: each way, the golden bytes this release
//! writes (`golden/0.1.2/pair-m1/`), which every later release of the
//! major must read alike, and what is refused where it arrives.

use super::*;
use crate::pair::{MAX_CAPABILITIES, MAX_CAPABILITY};
use crate::relay::RelayAddress;
use yori_golden::GoldenFolder;

fn golden() -> GoldenFolder {
    GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.2/pair-m1"))
}

/// Every message, each in a file of its own: both purposes of `Hello`, and
/// a home relay with and without a pin, and none.
fn every_message() -> Vec<(&'static str, Msg)> {
    let pinned = format!("203.0.113.7:8443#sha256:{}", "ab".repeat(32));
    vec![
        ("hello-pair.bin", Msg::Hello(hello(Purpose::Pair { both: true }))),
        ("hello-join.bin", Msg::Hello(hello(Purpose::Join { tag: 0xbeef }))),
        ("welcome.bin", Msg::Welcome(welcome())),
        ("commit.bin", Msg::Commit([7; 32])),
        ("nonce.bin", Msg::Nonce(Secret::new([8; 32]))),
        ("reveal.bin", Msg::Reveal(Secret::new([9; 32]))),
        ("confirm.bin", Msg::Confirm(true)),
        ("paired.bin", Msg::Paired { let_in_by: [3; 32] }),
        ("refused.bin", Msg::Refused("the person at studio said no".into())),
        ("salt.bin", Msg::Salt([4; 16])),
        ("proof.bin", Msg::Proof([5; 32])),
        (
            "joined.bin",
            Msg::Joined { session: u64::MAX, session_name: "pair".into(), role: TrustRole::Viewer, let_in_by: [2; 32] },
        ),
        ("home-relay.bin", Msg::HomeRelay(Some(RelayAddress::parse("relay.example.org:8443").unwrap()))),
        ("home-relay-pinned.bin", Msg::HomeRelay(Some(RelayAddress::parse(&pinned).unwrap()))),
        ("home-relay-none.bin", Msg::HomeRelay(None)),
        ("let-in-by.bin", Msg::LetInBy([6; 32])),
    ]
}

fn hello(purpose: Purpose) -> Hello {
    Hello {
        purpose,
        name: "laptop".into(),
        user: "matt".into(),
        addresses: vec!["10.0.0.4:4710".into(), "[2001:db8::4]:4710".into()],
        capabilities: vec!["later-pairing".into(), "c".repeat(MAX_CAPABILITY)],
    }
}

fn welcome() -> Welcome {
    Welcome {
        name: "studio".into(),
        user: "matt".into(),
        addresses: vec![],
        capabilities: vec!["later-pairing".into()],
    }
}

#[test]
fn every_message_goes_each_way_and_holds_its_golden_bytes() {
    let golden = golden();
    for (file, msg) in every_message() {
        golden.check(file, &encode(&msg));
        assert_eq!(decode(&golden.read(file)).expect(file), msg, "{file}");
    }
    assert_eq!(golden.names("").len(), every_message().len(), "a golden file no message writes");
}

#[test]
fn a_message_of_a_later_release_is_refused() {
    // A case of the `oneof` this build lacks: field 40, two bytes.
    let why = decode(&[0xc2, 0x02, 2, 8, 1]).unwrap_err();
    assert!(format!("{why:#}").contains("doesn't know"), "{why:#}");
    assert!(decode(&[]).is_err(), "an envelope with nothing in it");
    assert!(decode(&[0xff, 0xff]).is_err(), "bytes that aren't an envelope");
}

#[test]
fn a_field_of_the_wrong_size_or_a_value_this_build_lacks_is_refused() {
    let refused = |case: Case, words: &str| {
        let why = format!("{:#}", decode(&wire::PairMessage { message: Some(case) }.encode_to_vec()).unwrap_err());
        assert!(why.contains(words), "{why}");
    };
    refused(Case::Commit(wire::Commit { commitment: vec![7; 31] }), "Commit's commitment of 31 bytes, not 32");
    refused(Case::Salt(wire::Salt { salt: vec![4; 17] }), "Salt's salt of 17 bytes, not 16");
    refused(Case::Paired(wire::Paired { let_in_by: vec![] }), "Paired's device of 0 bytes, not 32");
    let joined = wire::Joined { session: 1, session_name: "pair".into(), role: 0, let_in_by: vec![2; 32] };
    refused(Case::Joined(joined), "without a role");
    let join = wire::purpose::Purpose::Join(wire::purpose::Join { tag: 0x1_0000 });
    let hello = |purpose| wire::Hello { purpose, ..Default::default() };
    refused(Case::Hello(hello(Some(wire::Purpose { purpose: Some(join) }))), "a key code's tag of 65536");
    refused(Case::Hello(hello(Some(wire::Purpose { purpose: None }))), "a purpose this machine doesn't know");
    refused(Case::Hello(hello(None)), "without a purpose");
    let relay = Case::HomeRelay(wire::HomeRelay { relay: Some("not an address".into()) });
    assert!(
        decode(&wire::PairMessage { message: Some(relay) }.encode_to_vec()).is_err(),
        "a home relay that isn't one"
    );
}

#[test]
fn capabilities_past_their_bounds_are_refused_and_at_them_read() {
    let hello_listing = |capabilities| Msg::Hello(Hello { capabilities, ..hello(Purpose::Pair { both: false }) });
    let welcome_listing = |capabilities| Msg::Welcome(Welcome { capabilities, ..welcome() });
    for listing in [hello_listing as fn(Vec<String>) -> Msg, welcome_listing] {
        let many = listing(vec!["c".into(); MAX_CAPABILITIES + 1]);
        assert!(format!("{:#}", decode(&encode(&many)).unwrap_err()).contains("17 capabilities listed"));
        let long = listing(vec!["c".repeat(MAX_CAPABILITY + 1)]);
        assert!(format!("{:#}", decode(&encode(&long)).unwrap_err()).contains("a capability of 33 bytes"));
        let most = listing(vec!["c".repeat(MAX_CAPABILITY); MAX_CAPABILITIES]);
        assert!(most.encode(yori_proto::major::Major::One).is_ok(), "the most fits a message");
        assert_eq!(decode(&encode(&most)).unwrap(), most);
    }
}
