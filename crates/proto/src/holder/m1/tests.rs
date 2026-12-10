//! Major 1's holder messages: each way, the golden bytes this release
//! writes (`golden/0.1.2/holder-m1/`), which every later release of the
//! major must read alike, and what is passed over or refused.

use super::*;
use crate::holder::{FromHolder, Held, Limits, ProcessCap, Started, TerminalLimits, ToHolder};
use crate::wire::yori::holder::m1 as wire;
use yori_golden::GoldenFolder;

fn golden() -> GoldenFolder {
    GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.2/holder-m1"))
}

fn hello() -> Hello {
    Hello { release: "0.1.2".into(), build: "0123456789ab".into(), pid: 7, instance: 9, capabilities: vec![] }
}

/// Every message a daemon sends, each once, by the name of its file.
fn to_holder() -> Vec<(&'static str, ToHolder)> {
    vec![
        (
            "Spawn",
            ToHolder::Spawn {
                id: 1,
                name: "demo".into(),
                command: "cat".into(),
                argv: Some(vec!["cat".into()]),
                cwd: Some("/tmp".into()),
                env: vec![("A".into(), "b".into())],
                cols: 80,
                rows: 24,
            },
        ),
        ("Input", ToHolder::Input { id: 1, bytes: b"hi\r".to_vec() }),
        ("Resize", ToHolder::Resize { id: 1, cols: 100, rows: 30 }),
        ("Kill", ToHolder::Kill { id: 1 }),
        ("Watch", ToHolder::Watch { id: 1, from: 5 }),
        ("Forget", ToHolder::Forget { id: 1 }),
        ("Retire", ToHolder::Retire),
        ("Nudge", ToHolder::Nudge { id: 1 }),
        ("Release", ToHolder::Release { id: 1 }),
        (
            "Exec",
            ToHolder::Exec {
                id: 2,
                argv: vec!["make".into(), "test".into()],
                cwd: Some("/src".into()),
                env: vec![("YORI_TERMINAL_TOKEN".into(), "00".into())],
                stdin: true,
            },
        ),
        ("EndInput", ToHolder::EndInput { id: 2 }),
    ]
}

/// Every message a holder sends, each once, by the name of its file.
fn from_holder() -> Vec<(&'static str, FromHolder)> {
    let started = Started { id: 3, pid: 8, started: Some(43), cgroup: Some("/sys/fs/cgroup/x/terminal-3".into()) };
    let limits = Limits {
        cap: ProcessCap::Cgroup { max: 4096 },
        terminals: vec![
            TerminalLimits { id: 1, cap: ProcessCap::Cgroup { max: 4096 }, hit: true },
            TerminalLimits { id: 2, cap: ProcessCap::Rlimit { max: 4096, why: "no cgroup".into() }, hit: false },
            TerminalLimits { id: 3, cap: ProcessCap::None { why: "no rlimit".into() }, hit: false },
        ],
    };
    let program = crate::Program { name: "node".into(), script: Some("agent".into()) };
    vec![
        (
            "Terminals",
            FromHolder::Terminals {
                held: vec![
                    Held {
                        token: Some("5ec7e7a1b2c3d4e5f60718293a4b5c6d".into()),
                        ..held(Some(None), Some("/home/me"))
                    },
                    held(None, None),
                ],
                more: false,
            },
        ),
        ("TerminalsPiece", FromHolder::Terminals { held: vec![held(None, Some("/home/me"))], more: true }),
        ("Busy", FromHolder::Busy),
        ("Started", FromHolder::Started { started, folder: Some("/home/me".into()) }),
        ("SpawnFailed", FromHolder::SpawnFailed { id: 2, reason: "no such program".into() }),
        ("Output", FromHolder::Output { id: 1, at: 3, bytes: b"abc".to_vec() }),
        ("Exited", FromHolder::Exited { id: 1, code: Some(0) }),
        ("Limits", FromHolder::Limits(limits)),
        ("ExecOutput", FromHolder::ExecOutput { id: 2, stderr: true, bytes: b"warning".to_vec() }),
        (
            "ExecEnded",
            FromHolder::ExecEnded { id: 2, code: None, signal: Some(15), stdout_cut: true, stderr_cut: false },
        ),
        ("Wrote", FromHolder::Wrote { id: 1, bytes: 65536 }),
        ("Program", FromHolder::Program { id: 1, program: Some(program) }),
        ("Folder", FromHolder::Folder { id: 1, folder: Some("/home/me/src/api".into()) }),
    ]
}

fn held(exited: Option<Option<u32>>, started_in: Option<&str>) -> Held {
    Held {
        id: 1,
        name: "demo".into(),
        command: "cat".into(),
        pid: 7,
        cols: 80,
        rows: 24,
        start: 3,
        end: 9,
        exited,
        started_in: started_in.map(Into::into),
        token: None,
    }
}

#[test]
fn the_hellos_go_each_way_and_hold_their_golden_bytes() {
    golden().check("hello-to-holder.bin", &encode_hello_to_holder(&hello()));
    assert_eq!(decode_hello_to_holder(&golden().read("hello-to-holder.bin")).unwrap(), hello());
    golden().check("hello-from-holder.bin", &encode_hello_from_holder(&hello()));
    assert_eq!(decode_hello_from_holder(&golden().read("hello-from-holder.bin")).unwrap(), hello());
}

#[test]
fn every_message_to_a_holder_goes_and_holds_its_golden_bytes() {
    for (name, msg) in to_holder() {
        let file = format!("ToHolder/{name}.bin");
        golden().check(&file, &encode_to_holder(msg.clone()));
        assert_eq!(decode_to_holder(&golden().read(&file)).unwrap(), Received::Message(msg), "{name}");
    }
}

#[test]
fn every_message_from_a_holder_goes_and_holds_its_golden_bytes() {
    for (name, msg) in from_holder() {
        let file = format!("FromHolder/{name}.bin");
        golden().check(&file, &encode_from_holder(msg.clone()));
        assert_eq!(decode_from_holder(&golden().read(&file)).unwrap(), Received::Message(msg), "{name}");
    }
}

#[test]
fn what_may_be_absent_comes_back_absent() {
    let spawn = ToHolder::Spawn {
        id: 1,
        name: String::new(),
        command: String::new(),
        argv: None,
        cwd: None,
        env: vec![],
        cols: 1,
        rows: 1,
    };
    assert_eq!(decode_to_holder(&encode_to_holder(spawn.clone())).unwrap(), Received::Message(spawn));
    for msg in [
        FromHolder::Program { id: 1, program: None },
        FromHolder::Folder { id: 1, folder: None },
        FromHolder::Exited { id: 1, code: None },
        FromHolder::Started { started: Started { id: 4, pid: 9, started: None, cgroup: None }, folder: None },
    ] {
        assert_eq!(
            decode_from_holder(&encode_from_holder(msg.clone())).unwrap(),
            Received::Message(msg.clone()),
            "{msg:?}"
        );
    }
}

#[test]
fn a_message_a_later_release_added_is_passed_over() {
    // A case of the `oneof` this build lacks: field 40, two bytes.
    let mut frame = wire::ToHolder { message: None }.encode_to_vec();
    frame.extend([0xc2, 0x02, 2, 8, 1]);
    assert_eq!(decode_to_holder(&frame).unwrap(), Received::Unknown);
    let mut frame = wire::FromHolder { message: None }.encode_to_vec();
    frame.extend([0xc2, 0x02, 0]);
    assert_eq!(decode_from_holder(&frame).unwrap(), Received::Unknown);
}

#[test]
fn a_long_list_of_terminals_goes_in_pieces_each_within_a_frame_and_whole_in_order() {
    let long = |id| Held { id, started_in: Some("/".repeat(crate::holder::MAX_FOLDER)), ..held(None, None) };
    let list: Vec<Held> = (1..=300).map(long).collect();
    let pieces = pieces(list.clone());
    assert!(pieces.len() > 1, "300 terminals with long folders need several frames");
    let mut gathered = Vec::new();
    for (n, piece) in pieces.into_iter().enumerate() {
        let frame = encode_from_holder(piece);
        assert!(frame.len() <= crate::holder::MAX_FRAME, "piece {n} is {} bytes", frame.len());
        let Received::Message(FromHolder::Terminals { held, more }) = decode_from_holder(&frame).unwrap() else {
            panic!("piece {n} isn't terminals")
        };
        gathered.extend(held);
        assert_eq!(more, gathered.len() < list.len(), "piece {n} says whether more follow");
    }
    assert_eq!(gathered, list);
    assert_eq!(super::pieces(Vec::new()), vec![FromHolder::Terminals { held: Vec::new(), more: false }]);
}

#[test]
fn a_size_out_of_range_refuses_its_message_alone() {
    let resize = wire::Resize { id: 1, cols: 70_000, rows: 24 };
    let frame = wire::ToHolder { message: Some(wire::to_holder::Message::Resize(resize)) }.encode_to_vec();
    let Received::Refused(why) = decode_to_holder(&frame).unwrap() else { panic!("refused") };
    assert!(why.contains("70000"), "{why}");
    let held = wire::Held { rows: 1 << 20, ..Default::default() };
    let terminals = wire::Terminals { terminals: vec![held], more: false };
    let frame = wire::FromHolder { message: Some(wire::from_holder::Message::Terminals(terminals)) }.encode_to_vec();
    assert!(matches!(decode_from_holder(&frame).unwrap(), Received::Refused(_)));
}

#[test]
fn a_path_an_argument_or_a_variable_that_isnt_utf8_refuses_its_message_alone_naming_it() {
    use wire::from_holder::Message as From;
    use wire::to_holder::Message as To;
    let not_utf8 = || b"/home/kai/caf\xe9".to_vec();
    let argv = Some(wire::Argv { args: vec!["vim".into(), not_utf8()] });
    let variable = |name, value| wire::Variable { name, value };
    let to_holder = [
        (To::Spawn(wire::Spawn { argv, ..Default::default() }), "an argument"),
        (To::Spawn(wire::Spawn { cwd: Some(not_utf8()), ..Default::default() }), "the working folder"),
        (To::Exec(wire::Exec { argv: vec![not_utf8()], ..Default::default() }), "an argument"),
        (
            To::Spawn(wire::Spawn { env: vec![variable(not_utf8(), "1".into())], ..Default::default() }),
            "an environment variable's name",
        ),
        (
            To::Exec(wire::Exec { env: vec![variable("LANG".into(), not_utf8())], ..Default::default() }),
            "an environment variable's value",
        ),
    ];
    for (message, field) in to_holder {
        let frame = wire::ToHolder { message: Some(message) }.encode_to_vec();
        assert_eq!(decode_to_holder(&frame).unwrap(), Received::Refused(format!("{field} isn't UTF-8")));
    }
    let held = wire::Held { started_in: Some(not_utf8()), ..Default::default() };
    let from_holder = [
        (From::Started(wire::Started { folder: Some(not_utf8()), ..Default::default() }), "the folder it started in"),
        (From::Terminals(wire::Terminals { terminals: vec![held], more: false }), "the folder it started in"),
        (From::Folder(wire::Folder { id: 1, folder: Some(not_utf8()) }), "the terminal's folder"),
    ];
    for (message, field) in from_holder {
        let frame = wire::FromHolder { message: Some(message) }.encode_to_vec();
        assert_eq!(decode_from_holder(&frame).unwrap(), Received::Refused(format!("{field} isn't UTF-8")));
    }
}

#[test]
fn a_cgroup_whose_directory_isnt_utf8_comes_through_as_its_exact_bytes() {
    use std::os::unix::ffi::OsStrExt as _;
    let cgroup = b"/sys/fs/cgroup/caf\xe9".to_vec();
    let started = wire::Started { id: 4, pid: 9, cgroup: Some(cgroup.clone()), ..Default::default() };
    let frame = wire::FromHolder { message: Some(wire::from_holder::Message::Started(started)) }.encode_to_vec();
    let Received::Message(FromHolder::Started { started, .. }) = decode_from_holder(&frame).unwrap() else {
        panic!("not read")
    };
    assert_eq!(started.cgroup.as_deref().map(|dir| dir.as_os_str().as_bytes()), Some(cgroup.as_slice()));
    assert_eq!(encode_from_holder(FromHolder::Started { started, folder: None })[..], frame[..], "said back alike");
}

#[test]
fn limits_without_a_cap_this_release_knows_are_refused() {
    let limits = wire::Limits { cap: Some(wire::ProcessCap { cap: None }), terminals: vec![] };
    let frame = wire::FromHolder { message: Some(wire::from_holder::Message::Limits(limits)) }.encode_to_vec();
    assert!(matches!(decode_from_holder(&frame).unwrap(), Received::Refused(why) if why.contains("cap")));
}

#[test]
fn a_second_hello_and_bytes_that_arent_an_envelope_end_the_connection() {
    assert!(decode_to_holder(&encode_hello_to_holder(&hello())).is_err());
    assert!(decode_from_holder(&encode_hello_from_holder(&hello())).is_err());
    assert!(decode_to_holder(&[0xff, 0xff]).is_err());
    assert!(decode_from_holder(&[0xff, 0xff]).is_err());
    assert!(decode_hello_to_holder(&encode_to_holder(ToHolder::Retire)).is_err(), "a hello must be one");
    assert!(decode_hello_from_holder(&encode_from_holder(FromHolder::Busy)).is_err(), "a hello must be one");
}

#[test]
fn a_hello_listing_too_many_capabilities_is_refused() {
    let many = Hello { capabilities: vec!["x".into(); crate::m1::MAX_CAPABILITIES + 1], ..hello() };
    assert!(decode_hello_from_holder(&encode_hello_from_holder(&many)).is_err());
}
