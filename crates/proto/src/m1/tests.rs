//! Major 1's first frames and requests: each way, refusals, and the
//! golden bytes this release writes (`golden/0.1.2/client-m1/`), which
//! every later release of the major must read alike.

use super::*;
use crate::wire::yori::client::m1 as wire;
use crate::{Build, Role};
use prost::Message as _;
use yori_golden::GoldenFolder;

fn golden() -> GoldenFolder {
    GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.2/client-m1"))
}

fn hello() -> Hello {
    Hello { name: "alice".into(), capabilities: vec!["sessions".into(), "chat".into()] }
}

fn welcome() -> Welcome {
    let build = Build { release: "0.1.2".into(), build: "0123456789ab".into() };
    Welcome { client_id: 9, role: Role::Editor, capabilities: vec!["sessions".into()], build }
}

#[test]
fn the_first_frames_go_each_way_and_hold_their_golden_bytes() {
    let said = encode_hello(&hello());
    golden().check("hello.bin", &said);
    assert_eq!(decode_hello(&golden().read("hello.bin")).unwrap(), hello());
    for (file, greeting) in [("welcome.bin", Greeting::Welcome(welcome())), ("refused.bin", refused())] {
        let said = encode_greeting(&greeting);
        golden().check(file, &said);
        assert_eq!(decode_greeting(&golden().read(file)).unwrap(), greeting, "{file}");
    }
}

fn refused() -> Greeting {
    Greeting::Refused("t1 was started by someone who has no access to this machine now".into())
}

#[test]
fn a_request_the_daemon_doesnt_know_is_answered_unsupported_naming_its_field() {
    // A later release's request: a case of the `oneof` this build lacks.
    let mut frame = wire::ToDaemon { channel: 3, id: 77, message: None }.encode_to_vec();
    frame.extend([0xc2, 0x02, 2, 8, 1]); // field 40, length-delimited: two bytes.
    let Request::Unknown(unsupported) = decode_request(&frame).unwrap() else { panic!("unknown") };
    assert_eq!(unsupported, Unsupported { channel: 3, id: 77, field: 40 });
    let answer = encode_unsupported(&unsupported);
    golden().check("unsupported.bin", &answer);
    assert_eq!(decode_told(&golden().read("unsupported.bin")).unwrap(), Told::Unsupported(unsupported));
}

#[test]
fn an_envelope_with_nothing_in_it_names_no_field() {
    let frame = wire::ToDaemon { channel: 0, id: 5, message: None }.encode_to_vec();
    let Request::Unknown(unsupported) = decode_request(&frame).unwrap() else { panic!("unknown") };
    assert_eq!(unsupported, Unsupported { channel: 0, id: 5, field: 0 });
}

#[test]
fn a_request_on_a_channel_past_the_last_is_refused_alone_on_its_id() {
    let past = wire::ToDaemon { channel: u32::from(crate::MAX_CHANNELS) + 1, id: 9, message: None };
    let Request::Refused(refusal) = decode_request(&past.encode_to_vec()).unwrap() else { panic!("refused") };
    assert_eq!(refusal, Refusal { id: 9, why: "there is no channel 257: channels go up to 256".into() });
    golden().check("request-refused.bin", &encode_refusal(&refusal));
    assert_eq!(decode_told(&golden().read("request-refused.bin")).unwrap(), Told::Refused(refusal));
}

#[test]
fn a_second_hello_and_bytes_that_arent_an_envelope_are_refused() {
    assert!(decode_request(&encode_hello(&hello())).is_err());
    assert!(decode_request(&[0xff, 0xff]).is_err());
    assert!(decode_hello(&wire::ToDaemon::default().encode_to_vec()).is_err(), "a hello must be one");
}

#[test]
fn a_client_passes_over_what_it_doesnt_know_and_refuses_a_second_greeting() {
    let mut frame = wire::FromDaemon { channel: 1, id: 0, message: None }.encode_to_vec();
    frame.extend([0xc2, 0x02, 0]);
    assert_eq!(decode_told(&frame).unwrap(), Told::Unknown { channel: 1, id: 0, field: 40 });
    assert!(decode_told(&encode_greeting(&Greeting::Welcome(welcome()))).is_err());
    assert!(decode_told(&encode_greeting(&refused())).is_err(), "a connection's refusal after its welcome");
}

#[test]
fn a_welcome_without_a_role_or_a_build_is_refused() {
    let w = welcome();
    let without = |role: i32, build: Option<wire::Build>| {
        let w = wire::Welcome { client_id: w.client_id, role, capabilities: vec![], build };
        wire::FromDaemon { channel: 0, id: 0, message: Some(wire::from_daemon::Message::Welcome(w)) }.encode_to_vec()
    };
    let build = Some(wire::Build { release: "0.1.2".into(), build: "b".into() });
    assert!(decode_greeting(&without(0, build.clone())).is_err(), "no role");
    assert!(decode_greeting(&without(17, build)).is_err(), "a role this build doesn't know");
    assert!(decode_greeting(&without(wire::Role::Owner.into(), None)).is_err(), "no build");
}

#[test]
fn capabilities_past_their_bounds_are_refused() {
    let many = Hello { name: "a".into(), capabilities: vec!["c".into(); MAX_CAPABILITIES + 1] };
    assert!(decode_hello(&encode_hello(&many)).is_err());
    let long = Hello { name: "a".into(), capabilities: vec!["c".repeat(MAX_CAPABILITY + 1)] };
    assert!(decode_hello(&encode_hello(&long)).is_err());
    let most = Hello { name: "a".into(), capabilities: vec!["c".repeat(MAX_CAPABILITY); MAX_CAPABILITIES] };
    assert_eq!(decode_hello(&encode_hello(&most)).unwrap(), most);
}

mod access;
mod carried;
mod chat;
mod checks;
mod files;
mod history;
mod messages;
mod orchestration;
mod paths;
mod structure;
