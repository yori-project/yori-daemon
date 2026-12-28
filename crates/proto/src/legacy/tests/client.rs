//! The client protocol at version 39: every message each way, the
//! changes events carry, and the frames a connection opens with and goes
//! on in, each as it goes on the wire, its length first.

use super::{golden, release_agrees_on_every_variant_but};
use crate::Refusal;
use crate::legacy::{self, PROTOCOL_VERSION};
use yori_golden::{debug, legacy_holds_every_variant, samples};

#[test]
fn legacy_holds_every_client_message() {
    legacy_holds_every_variant::<legacy::ClientMsg>(&golden(), "client/ClientMsg");
}

#[test]
fn legacy_holds_every_daemon_message() {
    legacy_holds_every_variant::<legacy::ServerMsg>(&golden(), "client/ServerMsg");
}

#[test]
fn legacy_holds_every_change() {
    legacy_holds_every_variant::<legacy::Change>(&golden(), "client/Change");
}

#[test]
fn legacy_holds_the_hello() {
    let kept = golden().read(HELLO_FILE);
    let hello = legacy::encode_hello(&sample_hello()).expect("the hello");
    assert_eq!(legacy::frame(&hello).expect("its frame"), kept, "legacy says hello otherwise");
    let read: Vec<legacy::Hello> = bodies(&kept).into_iter().map(|b| legacy::decode_hello(b).expect("hello")).collect();
    assert_eq!(read, [sample_hello()], "legacy reads the hello otherwise");
}

#[test]
fn legacy_holds_every_greeting() {
    let golden = golden();
    for (file, greetings) in greetings() {
        let kept = golden.read(file);
        assert_eq!(legacy_framed(&greetings), kept, "{file}: legacy encodes otherwise");
        let read: Vec<_> = bodies(&kept).into_iter().map(|b| legacy::decode_greeting(b).expect(file)).collect();
        assert_eq!(read, greetings, "{file}: legacy reads otherwise");
    }
}

/// A client of 0.1.1 that reads the welcome 0.1.1's daemon sends speaks
/// version 39 to it: its capabilities tell it so.
#[test]
fn legacy_takes_the_welcome_as_sent_to_mean_version_39() {
    let kept = golden().read(WELCOME_AS_SENT_FILE);
    let [body] = bodies(&kept)[..] else { panic!("one frame") };
    let legacy::Greeting::Welcome(welcome) = legacy::decode_greeting(body).expect("the welcome") else {
        panic!("a welcome");
    };
    assert_eq!(legacy::daemon_version(PROTOCOL_VERSION, &welcome.capabilities), PROTOCOL_VERSION);
}

#[test]
fn legacy_holds_a_frame_on_a_channel() {
    let kept = golden().read(CHANNEL_FILE);
    let body = legacy::encode_on(CHANNEL, &framed()).expect("encoding");
    assert_eq!(legacy::frame(&body).expect("its frame"), kept);
    let [body] = bodies(&kept)[..] else { panic!("one frame") };
    assert_eq!(legacy::decode_on::<legacy::ClientMsg>(body).expect("decoding"), (CHANNEL, framed()));
}

/// Every client message but `Relay`, which holds `SetHomeRelay` (major 1's
/// alone, tested below). Legacy's `Handover` and `HandoverInPlace` are
/// this release's `LegacyHandover` and `LegacyHandoverInPlace`, in their
/// places, since major 1's own took their names: the same bytes, by
/// another name.
#[test]
fn release_agrees_on_every_client_message() {
    let shown = |msg: &crate::ClientMsg| {
        let shown = format!("{msg:?}");
        match msg {
            crate::ClientMsg::LegacyHandover { .. } | crate::ClientMsg::LegacyHandoverInPlace { .. } => {
                shown.replacen("Legacy", "", 1)
            }
            _ => shown,
        }
    };
    for (number, name) in yori_golden::variant_names::<legacy::ClientMsg>().iter().enumerate() {
        if *name == "Relay" {
            continue;
        }
        let samples = (
            &yori_golden::samples_of_variant::<legacy::ClientMsg>(number)[..],
            &yori_golden::samples_of_variant::<crate::ClientMsg>(number)[..],
        );
        yori_golden::release_agrees(&golden(), &format!("client/ClientMsg/{name}.bin"), samples, shown);
    }
}

/// Every relay ask legacy has agrees with 0.1.1's; `SetHomeRelay` is major
/// 1's alone and fails to encode in legacy rather than sending a case 0.1.1
/// can't read.
#[test]
fn release_agrees_on_every_relay_ask_legacy_has_and_says_none_of_major_1s_alone() {
    let number_in = |names: &[&str]| names.iter().position(|n| *n == "Relay").expect("Relay");
    let legacy_number = number_in(yori_golden::variant_names::<legacy::ClientMsg>());
    let release_number = number_in(yori_golden::variant_names::<crate::ClientMsg>());
    let major_1s_alone =
        |msg: &crate::ClientMsg| matches!(msg, crate::ClientMsg::Relay(crate::relay::RelayAsk::SetHomeRelay { .. }));
    super::release_agrees("client/ClientMsg/Relay.bin", || {
        let release: Vec<crate::ClientMsg> = yori_golden::samples_of_variant::<crate::ClientMsg>(release_number);
        let (alone, legacys): (Vec<_>, Vec<_>) = release.into_iter().partition(major_1s_alone);
        assert!(!alone.is_empty(), "a sample of major 1's own SetHomeRelay");
        (yori_golden::samples_of_variant::<legacy::ClientMsg>(legacy_number), legacys)
    });
    let set = crate::ClientMsg::Relay(crate::relay::RelayAsk::SetHomeRelay { id: 1, relay: None });
    assert!(crate::encode_on(0, &set).is_err(), "said in legacy: {set:?}");
}

/// Every daemon message but `Status`, whose type is 0.1.1's no longer: its
/// build is the release and build alone, and it says the files left alone;
/// and but those holding a session's structure or the pins, whose types
/// say what is kept unseen too. The golden bytes hold legacy's
/// (`legacy_holds_every_daemon_message`), and the numbers this build says
/// in a status, and what it leaves out of a structure, the tests below.
/// `Refused`, whose cases major 1 alone has, has a test of its own.
#[test]
fn release_agrees_on_every_daemon_message_but_status_and_the_structures() {
    release_agrees_on_every_variant_but::<legacy::ServerMsg, crate::ServerMsg>(
        "client/ServerMsg",
        &["Status", "Snapshot", "Joined", "Event", "Refused"],
        |_| true,
    );
}

/// Every refusal legacy has agrees with 0.1.1's; those of major 1's alone
/// (someone on a checked end's terminal, nothing at a path, a holder that
/// can't be told) are never said in legacy: encoding one fails, rather
/// than sending a case 0.1.1 can't read.
#[test]
fn release_agrees_on_every_refusal_legacy_has_and_says_none_of_major_1s_alone() {
    let number_in = |names: &[&str]| names.iter().position(|n| *n == "Refused").expect("a refusal");
    let legacy_number = number_in(yori_golden::variant_names::<legacy::ServerMsg>());
    let release_number = number_in(yori_golden::variant_names::<crate::ServerMsg>());
    let major_1s_alone = |msg: &crate::ServerMsg| match msg {
        crate::ServerMsg::Refused { refusal, .. } => {
            matches!(refusal, Refusal::Watched { .. } | Refusal::NotThere { .. } | Refusal::Unreachable)
        }
        _ => false,
    };
    super::release_agrees("client/ServerMsg/Refused.bin", || {
        let release: Vec<crate::ServerMsg> = yori_golden::samples_of_variant::<crate::ServerMsg>(release_number);
        let (alone, legacys): (Vec<_>, Vec<_>) = release.into_iter().partition(major_1s_alone);
        let refusal = |m: &crate::ServerMsg| match m {
            crate::ServerMsg::Refused { refusal, .. } => std::mem::discriminant(refusal),
            _ => unreachable!("partitioned as a refusal"),
        };
        let kinds: std::collections::HashSet<_> = alone.iter().map(refusal).collect();
        assert_eq!(kinds.len(), 3, "a sample of each of major 1's own refusals");
        (yori_golden::samples_of_variant::<legacy::ServerMsg>(legacy_number), legacys)
    });
    let watched = Refusal::Watched { people: Vec::new() };
    let path = || "/x".to_string();
    let at_a_path = [
        Refusal::NotThere { path: path() },
        Refusal::AlreadyExists { path: path() },
        Refusal::NotEmpty { path: path() },
    ];
    for refusal in at_a_path.into_iter().chain([watched, Refusal::Unreachable]) {
        let refused = crate::ServerMsg::Refused { id: 1, refusal };
        assert!(crate::encode_on(0, &refused).is_err(), "said in legacy: {refused:?}");
    }
}

/// This build's status said in legacy says its release and build, with
/// the numbers 0.1.1 reads (this build speaks 0.1.1's holder generation
/// and revision and reads its state format), never 0, and read back from
/// legacy it is the same release and build. 0.1.1's own, whose version
/// says its commit, is read with that commit.
#[test]
fn a_status_said_in_legacy_carries_0_1_1s_build_numbers() {
    let build = crate::Build { release: "0.1.2".into(), build: "0123456789ab".into(), made: crate::Made::Unsaid };
    let status = crate::DaemonStatus {
        build: build.clone(),
        pid: 1,
        holders: Vec::new(),
        terminals: Vec::new(),
        lost: Vec::new(),
        ended: Vec::new(),
        left_alone: Vec::new(),
        set_aside: Vec::new(),
    };
    let said = legacy::DaemonStatus::from(status.clone()).build;
    let expected = legacy::BuildInfo {
        version: "0.1.2".into(),
        build: "0123456789ab".into(),
        generation: 1,
        holder_revision: 9,
        state_format: 15,
    };
    assert_eq!(said, expected);
    let read = crate::DaemonStatus::from(legacy::DaemonStatus::from(status));
    assert_eq!(read.build, build);
    let with_commit = legacy::BuildInfo { version: "0.1.1+a1b2c3d".into(), ..expected };
    let from_0_1_1 = legacy::DaemonStatus { build: with_commit, ..legacy::DaemonStatus::from(read) };
    let build = crate::DaemonStatus::from(from_0_1_1).build;
    assert_eq!((build.release.as_str(), build.made), ("0.1.1", crate::Made::Released { commit: "a1b2c3d".into() }));
}

/// What a daemon keeps unseen, which legacy has no place for, leaves the
/// bytes legacy says as they are: a snapshot and a change whose structure
/// and pins keep 3 unseen are said in legacy exactly as with none, and read
/// back with none.
#[test]
fn what_is_kept_unseen_leaves_the_bytes_said_in_legacy_as_with_none() {
    let tab = crate::Tab { id: 1, parts: vec![crate::Part::Pane { id: 2, terminal: 3 }] };
    let structure = |kept_unseen| crate::Structure { tabs: vec![tab.clone()], read_only: None, kept_unseen };
    let pinned = vec![crate::Pinned::Pin(crate::Pin { id: 4, path: "/src/api".into() })];
    let pins = |kept_unseen| crate::Pins { pinned: pinned.clone(), read_only: None, kept_unseen };
    let session = |kept_unseen| crate::SessionInfo {
        id: 7,
        name: "api".into(),
        members: Vec::new(),
        terminals: Vec::new(),
        structure: structure(kept_unseen),
        role: None,
        shared: true,
    };
    let snapshot = |kept_unseen| crate::ServerMsg::Snapshot {
        id: Some(1),
        epoch: 1,
        seq: 2,
        sessions: vec![session(kept_unseen)],
        pins: Some(pins(kept_unseen)),
    };
    let event = |kept_unseen| crate::ServerMsg::Event {
        seq: 3,
        change: crate::Change::Structure { session: 7, structure: structure(kept_unseen) },
    };
    let said_with: [&dyn Fn(usize) -> crate::ServerMsg; 2] = [&snapshot, &event];
    for msg in said_with {
        let said = crate::encode_on(0, &msg(3)).unwrap();
        assert_eq!(said, crate::encode_on(0, &msg(0)).unwrap(), "{:?}", msg(3));
        assert_eq!(crate::decode_on::<crate::ServerMsg>(&said).unwrap(), (0, msg(0)));
    }
}

/// A terminal's ports, which legacy has no place for, leave the bytes said
/// in legacy as they are: a change of a terminal listening on a port is
/// said in legacy exactly as with none, and read back with none.
#[test]
fn a_terminals_ports_leave_the_bytes_said_in_legacy_as_with_none() {
    let port = crate::Port::at(5173, std::net::Ipv4Addr::LOCALHOST.into());
    let terminal = |ports: Vec<crate::Port>| crate::TerminalInfo { ports, ..crate::tests::terminal(3, 1) };
    let event = |ports| crate::ServerMsg::Event {
        seq: 3,
        change: crate::Change::Terminal { session: 7, terminal: terminal(ports) },
    };
    let said = crate::encode_on(0, &event(vec![port])).unwrap();
    assert_eq!(said, crate::encode_on(0, &event(Vec::new())).unwrap());
    assert_eq!(crate::decode_on::<crate::ServerMsg>(&said).unwrap(), (0, event(Vec::new())));
}

/// Every change but those holding a session's structure or the pins,
/// whose types say what is kept unseen too, and a terminal's, whose
/// listing has its ports too: the golden bytes hold legacy's
/// (`legacy_holds_every_change`), and what this build leaves out of them
/// the tests above.
#[test]
fn release_agrees_on_every_change_but_the_structures_and_a_terminals() {
    release_agrees_on_every_variant_but::<legacy::Change, crate::Change>(
        "client/Change",
        &["SessionAdded", "Structure", "Pins", "Terminal"],
        |_| true,
    );
}

/// This build says its hello and greetings through legacy's own
/// encoding, so they are 0.1.1's whatever this build's types: each of
/// legacy's converts to this build's and back unchanged, and this build
/// says it in legacy's bytes. Read-only: nothing here writes a golden
/// file, which only 0.1.1's own encoding may.
#[tokio::test]
async fn this_builds_hello_and_greetings_convert_to_legacys_and_back() {
    let hello = sample_hello();
    let own: crate::Hello = hello.clone().into();
    assert_eq!(debug(&legacy::Hello::from(own.clone())), debug(&hello), "the hello converts otherwise");
    let mut sent = crate::writer(Vec::new());
    crate::send_hello(&mut sent, &own).await.expect("the hello");
    let kept = legacy::frame(&legacy::encode_hello(&hello).expect("the hello")).expect("its frame");
    assert_eq!(sent.get_ref(), &kept, "this build says hello otherwise");
    assert!(crate::CAPABILITIES.starts_with(legacy::CAPABILITIES), "legacy's are registered first, in its order");
    for (file, greetings) in greetings() {
        for greeting in greetings {
            let own: crate::Greeting = greeting.clone().into();
            assert_eq!(debug(&legacy::Greeting::from(own.clone())), debug(&greeting), "{file}: converts otherwise");
            let said = crate::encode_greeting(&own).expect(file);
            assert_eq!(said, legacy::encode_greeting(&greeting).expect(file), "{file}: said otherwise");
        }
    }
}

/// The version a client takes each list of capabilities to mean, legacy's
/// as 0.1.1's: every list a daemon of an older version sends (legacy's
/// up to a capability), and legacy's but one, for every hello.
#[test]
fn release_agrees_on_what_capabilities_mean() {
    let all = || legacy::CAPABILITIES.iter().map(|c| c.to_string());
    let older = (0..=legacy::CAPABILITIES.len()).map(|n| all().take(n).collect::<Vec<_>>());
    let all_but_one =
        (0..legacy::CAPABILITIES.len()).map(|n| all().enumerate().filter(|(i, _)| *i != n).map(|(_, c)| c).collect());
    for capabilities in older.chain(all_but_one) {
        for hello in 1..=PROTOCOL_VERSION {
            let (release, legacy) =
                (crate::daemon_version(hello, &capabilities), legacy::daemon_version(hello, &capabilities));
            assert_eq!(release, legacy, "hello {hello}, {capabilities:?}: 0.1.1 speaks otherwise");
        }
    }
}

#[tokio::test]
async fn release_agrees_on_a_frame_on_a_channel() {
    let golden = golden();
    let kept = legacy::frame(&legacy::encode_on(CHANNEL, &framed()).expect("encoding")).expect("its frame");
    let body = crate::recv_frame(&mut crate::reader(&kept[..])).await.expect("a frame").expect("a frame");
    let (channel, message) = crate::decode_on::<crate::ClientMsg>(&body).expect("decoding");
    assert_eq!((channel, debug(&message)), (CHANNEL, debug(&framed())), "0.1.1 reads otherwise");
    let mut sent = crate::writer(Vec::new());
    let body = crate::encode_on(channel, &message).expect("encoding");
    crate::send_frame(&mut sent, body.into()).await.expect("sending");
    assert_eq!(sent.get_ref(), &kept, "0.1.1 frames otherwise");
    golden.check(CHANNEL_FILE, sent.get_ref());
}

const HELLO_FILE: &str = "client/hello.bin";
const WELCOME_AS_SENT_FILE: &str = "client/greeting-welcome-as-sent.bin";
const CHANNEL_FILE: &str = "client/frame-on-channel.bin";

/// The channel the framed sample goes on: a terminal's, past 127 so its
/// number takes two bytes.
const CHANNEL: u16 = 200;

/// The id 0.1.1's daemon gives its first connection.
const FIRST_CLIENT: u64 = 1;

const REFUSAL: &str = "protocol 38 is not supported (this daemon speaks 39)";

/// What a terminal's channel carries most: input.
fn framed() -> legacy::ClientMsg {
    legacy::ClientMsg::Input(bytes::Bytes::from_static(b"ls\r"))
}

fn sample_hello() -> legacy::Hello {
    legacy::Hello { version: PROTOCOL_VERSION, name: "s1".into() }
}

/// The greetings each greeting file holds, one after another: a welcome
/// of every role, the welcome 0.1.1's daemon sends its first owner, and a
/// refusal.
fn greetings() -> [(&'static str, Vec<legacy::Greeting>); 3] {
    let welcomes = samples::<legacy::Welcome>();
    let capabilities = legacy::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let as_sent = legacy::Welcome { client_id: FIRST_CLIENT, role: legacy::Role::Owner, capabilities };
    [
        ("client/greeting-welcome.bin", welcomes.into_iter().map(legacy::Greeting::Welcome).collect()),
        (WELCOME_AS_SENT_FILE, vec![legacy::Greeting::Welcome(as_sent)]),
        ("client/greeting-refused.bin", vec![legacy::Greeting::Refused(REFUSAL.into())]),
    ]
}

/// `greetings` as legacy frames them, one after another.
fn legacy_framed(greetings: &[legacy::Greeting]) -> Vec<u8> {
    let framed = |greeting| legacy::frame(&legacy::encode_greeting(greeting).expect("encoding")).expect("its frame");
    greetings.iter().flat_map(framed).collect()
}

/// The bodies of the frames in `bytes`, as legacy reads them.
fn bodies(mut bytes: &[u8]) -> Vec<&[u8]> {
    let mut bodies = Vec::new();
    while !bytes.is_empty() {
        let (body, rest) = legacy::unframe(bytes).expect("a frame");
        bodies.push(body);
        bytes = rest;
    }
    bodies
}
