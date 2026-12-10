use super::*;

/// Everything `yori restart` sends a daemon of an older version it
/// asks in its own words ([`OLDEST_RESTARTABLE`]), and reads back, as
/// frames: the greeting, `Status`, `Handover`, `HandoverInPlace` and
/// their answers, with every body in them (`BuildInfo`, `DaemonStatus`,
/// `LimitsStatus`), and every variant of the enums inside them
/// (`MemoryGuard`, `ProcessCap`, a cap said and none).
fn restart_frames() -> Vec<(&'static str, Vec<u8>)> {
    let (status, limits) = status();
    // Every other variant of the enums inside `Status`: no memory
    // guard, and caps by rlimit, none (saying why) and none said.
    let other_limits = LimitsStatus {
        memory: MemoryGuard::None { why: "no user manager".into() },
        holders: vec![HolderLimits {
            build: "ab".into(),
            pid: Some(43),
            cap: Some(ProcessCap::Rlimit { max: 4096, why: "no cgroup".into() }),
        }],
        terminals: vec![
            TerminalLimit {
                name: "api/1".into(),
                cap: Some(ProcessCap::None { why: "near the cap".into() }),
                hit: false,
            },
            TerminalLimit { name: "api/2".into(), cap: None, hit: false },
        ],
    };
    let other_status = encode_on(0, &ServerMsg::Status { id: 4, status: status.clone(), limits: other_limits });
    let welcome = Greeting::Welcome(Welcome {
        client_id: 9,
        role: Role::Owner,
        capabilities: vec!["sessions".into(), "in-place".into()],
    });
    vec![
        ("welcome", encode_greeting(&welcome).unwrap()),
        ("refused", encode_greeting(&Greeting::Refused("no".into())).unwrap()),
        ("status", encode_on(0, &ClientMsg::Status { id: 1 }).unwrap()),
        (
            "handover",
            encode_on(0, &ClientMsg::Handover { id: 2, successor: build(), force: true, check: false }).unwrap(),
        ),
        ("in-place", encode_on(0, &ClientMsg::HandoverInPlace { id: 3, successor: build(), force: false }).unwrap()),
        ("status answer", encode_on(0, &ServerMsg::Status { id: 4, status, limits }).unwrap()),
        ("status answer, other limits", other_status.unwrap()),
        ("handover answer", encode_on(0, &ServerMsg::HandoverOk { id: 5, terminals: 2 }).unwrap()),
        ("in-place answer", encode_on(0, &ServerMsg::HandingOverInPlace { id: 6, terminals: 3 }).unwrap()),
        ("done", encode_on(0, &ServerMsg::Done { id: 7 }).unwrap()),
        ("error", encode_on(0, &ServerMsg::Error { id: Some(8), message: "no".into() }).unwrap()),
    ]
}

/// Byte for byte as version 8 encoded them: a field added inside one
/// of these bodies, or a variant moved, fails here, and the version
/// that does so can't be in [`OLDEST_RESTARTABLE`]'s range (protocol.md,
/// Rules for changing the protocol).
#[test]
fn the_restart_messages_encode_byte_for_byte_as_the_oldest_restartable_version_did() {
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let got: Vec<(&str, String)> = restart_frames().into_iter().map(|(n, b)| (n, hex(&b))).collect();
    assert_eq!(got.len(), RESTART_GOLDEN.len());
    for ((name, bytes), (want_name, want)) in got.iter().zip(RESTART_GOLDEN) {
        assert_eq!((name, bytes.as_str()), (want_name, *want), "{name} no longer encodes as version 8 did");
    }
}

/// `restart_frames` as a version 8 build encoded them. A status's build
/// says the numbers 0.1.1 reads (holder generation 1, revision 9, state
/// format 15) whatever the daemon, since this build's own status keeps none.
const RESTART_GOLDEN: &[(&str, &str)] = &[
    ("welcome", "000902020873657373696f6e7308696e2d706c616365"),
    ("refused", "0a026e6f"),
    ("status", "000801"),
    ("handover", "00090205302e312e300c3031323334353637383961620104050100"),
    ("in-place", "002d0305302e312e300c30313233343536373839616201040500"),
    (
        "status answer",
        "00060405302e312e300c30313233343536373839616201090f2a010c30313233343536373839616205302e312e300104012b02010001056170692f310c303132333435363738396162011572656275696c7420616674657220612063726173680001056170692f3201056170692f330107000a796f72692e736c69636580808080048080808008010c303132333435363738396162012b0100802002056170692f310100802001056170692f320000",
    ),
    (
        "status answer, other limits",
        "00060405302e312e300c30313233343536373839616201090f2a010c30313233343536373839616205302e312e300104012b02010001056170692f310c303132333435363738396162011572656275696c7420616674657220612063726173680001056170692f3201056170692f330107010f6e6f2075736572206d616e6167657201026162012b01018020096e6f206367726f757002056170692f3101020c6e656172207468652063617000056170692f320000",
    ),
    ("handover answer", "00070502"),
    ("in-place answer", "00320603"),
    ("done", "000807"),
    ("error", "00090108026e6f"),
];

/// `yori restart` says hello with the previous version to a daemon of
/// the last build (protocol.md, Rules): what it sends and reads there
/// must encode as that version did, so their variants keep their
/// numbers (only appended to since) and their bodies are unchanged.
#[test]
fn what_restarting_an_older_daemon_sends_and_reads_keeps_its_numbers() {
    let variant = |frame: Vec<u8>| {
        // After the channel (0, one byte): the variant, a varint.
        let (n, _) = postcard::take_from_bytes::<u32>(&frame[1..]).unwrap();
        n
    };
    assert!(restartable(OLDEST_RESTARTABLE) && restartable(PROTOCOL_VERSION - 1));
    assert!(!restartable(PROTOCOL_VERSION) && !restartable(OLDEST_RESTARTABLE - 1));
    assert_eq!(variant(encode_on(0, &ClientMsg::Status { id: 1 }).unwrap()), 8);
    let handover = ClientMsg::Handover { id: 1, successor: build(), force: false, check: true };
    assert_eq!(variant(encode_on(0, &handover).unwrap()), 9);
    let in_place = ClientMsg::HandoverInPlace { id: 1, successor: build(), force: false };
    assert_eq!(variant(encode_on(0, &in_place).unwrap()), 45);
    let (status, limits) = status();
    assert_eq!(variant(encode_on(0, &ServerMsg::Status { id: 1, status, limits }).unwrap()), 6);
    assert_eq!(variant(encode_on(0, &ServerMsg::HandoverOk { id: 1, terminals: 2 }).unwrap()), 7);
    assert_eq!(variant(encode_on(0, &ServerMsg::Done { id: 1 }).unwrap()), 8);
    assert_eq!(variant(encode_on(0, &ServerMsg::Error { id: None, message: "x".into() }).unwrap()), 9);
    assert_eq!(variant(encode_on(0, &ServerMsg::HandingOverInPlace { id: 1, terminals: 2 }).unwrap()), 50);
}
