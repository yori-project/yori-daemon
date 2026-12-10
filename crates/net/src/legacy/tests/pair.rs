//! Pairing and joining at pairing version 3: every message, both
//! purposes, a home relay with a pin, and a message in its frame.

use super::golden;
use crate::legacy::pair::{Hello, Msg, Purpose, VERSION};
use crate::legacy::relay::RelayAddress;
use tokio::io::AsyncReadExt as _;
use yori_golden::{debug, decode_in_a_row, legacy_holds, legacy_holds_every_variant, variant_names};
use yori_proto::major::Major;

/// The home relay with a pin: its text is the most legacy's bytes say of
/// a relay.
const PINNED_FILE: &str = "pair/home-relay-pinned.bin";

/// A `Hello` as it goes on the stream, in its frame.
const FRAME_FILE: &str = "pair/frame.bin";

#[test]
fn legacy_holds_every_pairing_message() {
    legacy_holds_every_variant::<Msg>(&golden(), "pair/Msg");
}

#[test]
fn legacy_holds_both_purposes() {
    legacy_holds_every_variant::<Purpose>(&golden(), "pair/Purpose");
}

#[test]
fn legacy_holds_a_home_relay_with_a_pin() {
    legacy_holds(&golden(), PINNED_FILE, &[pinned()]);
}

#[test]
fn legacy_holds_a_message_in_its_frame() {
    let kept = golden().read(FRAME_FILE);
    assert_eq!(framed().framed().expect("framing"), kept, "legacy frames otherwise");
    let (length, message) = kept.split_at(4);
    assert_eq!(u32::from_be_bytes(length.try_into().expect("four bytes")) as usize, message.len());
    assert_eq!(Msg::decode(message).expect("the message"), framed());
}

/// This build says pairing in legacy through legacy's own encoding, so its
/// bytes are 0.1.1's whatever this build's types: every message legacy
/// holds converts to this build's and back unchanged, and this build says
/// them in the golden file's bytes and reads those back to them. A hello's
/// samples are at versions 0.1.1 never says, so each is said at version 3,
/// the only one it does, and its bytes are held by the frame's file
/// ([`this_build_frames_a_message_as_legacy_does`]). Read-only: nothing
/// here writes a golden file, which only 0.1.1's own encoding may.
#[test]
fn this_build_says_every_pairing_message_in_legacys_bytes() {
    let golden = golden();
    let files = variant_names::<Msg>().iter().map(|name| format!("pair/Msg/{name}.bin")).chain([PINNED_FILE.into()]);
    for file in files {
        let kept = golden.read(&file);
        let mut said_in_a_row = Vec::new();
        for legacy in decode_in_a_row::<Msg>(&kept).expect(&file).into_iter().map(at_version_3) {
            let own = crate::pair::Msg::try_from(legacy.clone()).expect(&file);
            assert_eq!(debug(&Msg::from(own.clone())), debug(&legacy), "{file}: converts otherwise");
            let said = own.encode(Major::Legacy).expect(&file);
            assert_eq!(crate::pair::Msg::decode(Major::Legacy, &said).expect(&file), own, "{file}: reads otherwise");
            said_in_a_row.extend(said);
        }
        if file != HELLO_FILE {
            assert_eq!(said_in_a_row, kept, "{file}: this build says it otherwise");
        }
    }
}

/// The hellos' file, whose samples are at versions 0.1.1 never says.
const HELLO_FILE: &str = "pair/Msg/Hello.bin";

#[tokio::test]
async fn this_build_frames_a_message_as_legacy_does() {
    let own = crate::pair::Msg::try_from(framed()).expect("the hello");
    let (ours, mut theirs) = tokio::io::duplex(crate::pair::MAX_MESSAGE * 2);
    let mut wire = crate::pair::Wire::new(Major::Legacy, tokio::io::empty(), ours);
    wire.send(&own).await.expect("sending");
    drop(wire);
    let mut sent = Vec::new();
    theirs.read_to_end(&mut sent).await.expect("reading what was sent");
    assert_eq!(sent, golden().read(FRAME_FILE), "this build frames otherwise");
}

/// A dialer from before 0.1.1 says hello at another pairing version: it is
/// refused, saying which side to update, in words for both.
#[test]
fn a_hello_at_another_pairing_version_is_refused_naming_the_side_to_update() {
    for version in [2, VERSION + 1] {
        let Msg::Hello(hello) = framed() else { unreachable!("the sample is a hello") };
        let bytes = Msg::Hello(Hello { version, ..hello }).encode().expect("the hello");
        let why = format!("{:#}", crate::pair::Msg::decode(Major::Legacy, &bytes).unwrap_err());
        assert!(why.contains(&format!("speaks pairing version {version}")), "{why}");
        assert!(why.contains("update yori on the device that dialed"), "{why}");
    }
}

/// `msg` as 0.1.1 says it: a hello at version 3.
fn at_version_3(msg: Msg) -> Msg {
    match msg {
        Msg::Hello(hello) => Msg::Hello(Hello { version: VERSION, ..hello }),
        other => other,
    }
}

fn pinned() -> Msg {
    Msg::HomeRelay(Some(RelayAddress(format!("203.0.113.7:8443#sha256:{}", "ab".repeat(32)))))
}

/// A pairing's first message, both ways.
fn framed() -> Msg {
    Msg::Hello(Hello {
        version: VERSION,
        purpose: Purpose::Pair { both: true },
        name: "laptop".into(),
        user: "alice".into(),
        addresses: vec!["192.0.2.4:4710".into()],
    })
}
