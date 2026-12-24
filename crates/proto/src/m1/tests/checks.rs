//! Values checked as they become Yori's own: one out of range, a field the
//! domain requires missing, a fingerprint of another length or a role this
//! build doesn't know refuses that message alone, naming what was wrong.

use crate::m1::{Refusal, Request, Told, decode_request, decode_told};
use crate::wire::yori::client::m1 as wire;
use prost::Message as _;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;

fn request(id: u64, message: ToDaemon) -> Vec<u8> {
    wire::ToDaemon { channel: 0, id, message: Some(message) }.encode_to_vec()
}

fn told(message: FromDaemon) -> Vec<u8> {
    wire::FromDaemon { channel: 0, id: 0, message: Some(message) }.encode_to_vec()
}

/// Why `frame`, an event, has a change this client can't read.
fn change_unread(frame: &[u8]) -> String {
    match decode_told(frame).unwrap() {
        Told::ChangeUnread { seq: 3, why } => why,
        other => panic!("read as {other:?}"),
    }
}

/// Why `frame`, a message on channel 0 answering request `id`, can't be read.
fn unreadable(frame: &[u8], id: u64) -> String {
    match decode_told(frame).unwrap() {
        Told::Unreadable { channel: 0, id: got, why, .. } if got == id => why,
        other => panic!("read as {other:?}"),
    }
}

#[test]
fn existing_messages_keep_their_channel_zero_classification() {
    let requests = [
        "Subscribe",
        "Create",
        "Start",
        "Join",
        "Leave",
        "Attach",
        "Kill",
        "EndChecked",
        "KillAll",
        "Status",
        "LegacyHandover",
        "LegacyHandoverInPlace",
        "Remove",
        "Keep",
        "Exec",
        "ReadFile",
        "WriteFile",
        "EditFile",
        "ListFolder",
        "Put",
        "Key",
        "Net",
        "Trust",
        "Untrust",
        "TrustName",
        "TrustAdd",
        "Machines",
        "MachineAdd",
        "MachineRemove",
        "MachineName",
        "Invite",
        "InviteWait",
        "Invites",
        "InviteRemove",
        "PairOpen",
        "PairDial",
        "Nearby",
        "Arrange",
        "EditPins",
        "LeaveForGood",
        "AttachWithHistory",
        "MachineReached",
        "MachineSsh",
        "Update",
        "LastUpdate",
        "MemberRole",
        "SessionHistory",
        "SessionsEnded",
        "Run",
        "Send",
        "Keys",
        "Read",
        "Caller",
        "MovePrivate",
        "ReachedMachine",
        "WatchNearby",
        "Worktrees",
        "RemoveWorktree",
        "Relay",
        "Forwarding",
        "ChatWatch",
        "ChatOpen",
        "ChatPost",
        "ChatKeyPackages",
        "ChatKeyPackage",
        "ChatTaken",
        "ChatCannotFollow",
        "ChatDrop",
        "ChatRead",
        "Handover",
        "HandoverInPlace",
        "Ports",
        "UsageId",
    ];
    let variants = yori_golden::variant_names::<crate::ClientMsg>();
    for (number, name) in variants.iter().enumerate() {
        for message in yori_golden::samples_of_variant::<crate::ClientMsg>(number) {
            assert_eq!(message.is_request(), requests.contains(name), "{name}");
        }
    }
    assert!(requests.iter().all(|name| variants.contains(name)));
}

#[test]
fn a_fork_is_a_major_one_request_only() {
    let msg =
        crate::ClientMsg::ForkConversation { id: 9, terminal: crate::id_address(41), cols: 132, rows: 43, keep: true };
    assert!(msg.is_request());
    assert_eq!(msg.kind(), "ForkConversation");
    assert_eq!(msg.id(), Some(9));
    assert!(crate::encode_on(0, &msg).is_err());
    // Legacy numbers cases by position. Even a peer writing the next case by
    // hand must not be able to start a fork on a legacy connection.
    let cases = yori_golden::variant_names::<crate::ClientMsg>();
    let next = cases.iter().position(|&name| name == "Ports").unwrap() + 1;
    let legacy = crate::encode_on(0, &(next, 9u64, crate::id_address(41), 132u16, 43u16, true)).unwrap();
    assert!(crate::decode_on::<crate::ClientMsg>(&legacy).is_err());
    let frame = crate::m1::encode_client(0, &msg).unwrap();
    assert_eq!(decode_request(&frame).unwrap(), Request::Message { channel: 0, msg });
}

#[test]
fn a_fork_refuses_oversized_dimensions_on_its_own_id() {
    for (cols, rows, field) in [(70_000, 24, "cols"), (80, 70_000, "rows")] {
        let fork = wire::ForkConversation { terminal: crate::id_address(41), cols, rows, keep: false };
        let frame = request(5, ToDaemon::ForkConversation(fork));
        let why = format!("{field} 70000 is past 65535");
        assert_eq!(decode_request(&frame).unwrap(), Request::Refused(Refusal { id: 5, why }));
    }
}

#[test]
fn a_size_past_a_terminals_is_refused_on_its_id_naming_it() {
    let attach = wire::Attach { terminal: "api".into(), cols: 80, rows: 70_000, history: None };
    let Request::Refused(refusal) = decode_request(&request(4, ToDaemon::Attach(attach))).unwrap() else {
        panic!("not refused")
    };
    assert_eq!(refusal, Refusal { id: 4, why: "rows 70000 is past 65535".into() });
}

#[test]
fn a_change_a_role_or_a_fingerprint_that_isnt_one_refuses_the_message() {
    let event = wire::Event { seq: 3, change: None };
    let why = change_unread(&told(FromDaemon::Event(event)));
    assert!(why.contains("missing"), "{why}");

    let unknown_role =
        wire::Change { change: Some(wire::change::Change::Role(wire::change::OwnRole { session: 1, role: 9 })) };
    let event = wire::Event { seq: 3, change: Some(unknown_role) };
    let why = change_unread(&told(FromDaemon::Event(event)));
    assert!(why.contains("role 9"), "{why}");

    let short = wire::Person { name: "alice".into(), fingerprint: Some(vec![1, 2, 3]), you: false, this_device: false };
    let requested = wire::ControlRequested { by: 7 };
    assert!(decode_told(&told(FromDaemon::ControlRequested(requested))).is_ok());
    let moved = wire::ControlMoved {
        from: Some(short),
        to: None,
        how: Some(wire::ControlHow { how: Some(wire::control_how::How::Took(wire::Nothing {})) }),
    };
    let why = unreadable(&told(FromDaemon::ControlMoved(moved)), 0);
    assert!(why.contains("3 bytes, not 8"), "{why}");
}

/// A request's answer that can't be read keeps its id, so the request is
/// answered so, never left waiting: here a file left alone for a reason of
/// a later release, a case of `why` this release doesn't know.
#[test]
fn an_answer_that_cant_be_read_keeps_the_id_it_answers() {
    let status = wire::DaemonStatus {
        build: Some(wire::Build { release: "0.1.2".into(), build: "b".into(), ..Default::default() }),
        limits: Some(wire::Limits {
            memory: Some(wire::MemoryGuard { guard: Some(wire::memory_guard::Guard::None("none".into())) }),
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut frame = wire::FromDaemon { channel: 0, id: 9, message: Some(FromDaemon::Status(status)) }.encode_to_vec();
    // `left_alone` (8) of `status` (16), merged into the status above: a
    // `FileLeftAlone` of kind `sessions` whose `why` is field 4, which
    // this release doesn't know.
    let later_why = [&[0x0a, 8][..], b"sessions", &[0x20, 1]].concat();
    let left_alone = [&[0x42, later_why.len() as u8][..], &later_why].concat();
    frame.extend([&[0x82, 0x01, left_alone.len() as u8][..], &left_alone].concat());
    let why = unreadable(&frame, 9);
    assert!(why.contains("why the sessions file was left alone is missing"), "{why}");
}

/// A successor saying a major past a byte, none, what it reads of a kind
/// twice, or a list or a text past its bound is refused, naming what was
/// wrong: a daemon checking it would otherwise take one of its lists for
/// another, or hold more than any build says.
#[test]
fn a_successor_with_a_major_past_a_byte_a_kind_said_twice_or_too_much_or_none_is_refused() {
    let reading = |kind: &str| wire::successor::FileReading { kind: kind.into(), majors: vec![16], features: vec![] };
    let successor = |holder_majors: Vec<u32>, files| wire::Successor {
        release: "0.1.2".into(),
        build: "0123456789ab".into(),
        protocol_majors: vec![0, 1],
        holder_majors,
        files,
    };
    let cases = [
        (Some(successor(vec![0, 256], vec![reading("sessions")])), "a holder major 256 is past 255"),
        (Some(successor(vec![0, 1], vec![reading("sessions"), reading("sessions")])), "of sessions twice"),
        (None, "the successor is missing"),
        (
            Some(wire::Successor { release: "0.1.2".repeat(13), ..successor(vec![0], vec![]) }),
            "its release is 65 bytes",
        ),
        (Some(successor(vec![0; 257], vec![])), "its holder majors are 257, past 256"),
        (Some(successor(vec![0], (0..257).map(|n| reading(&n.to_string())).collect())), "its kinds of file are 257"),
        (
            Some(successor(vec![0], vec![wire::successor::FileReading { majors: vec![1; 257], ..reading("trust") }])),
            "the file majors of trust are 257",
        ),
        (
            Some(successor(
                vec![0],
                vec![wire::successor::FileReading { features: vec!["f".repeat(65)], ..reading("trust") }],
            )),
            "a feature of trust is 65 bytes",
        ),
    ];
    for (successor, why) in cases {
        let asked = wire::Handover { successor, force: true, check: false };
        let Request::Refused(refusal) = decode_request(&request(5, ToDaemon::Handover(asked))).unwrap() else {
            panic!("not refused: {why}")
        };
        assert_eq!(refusal.id, 5);
        assert!(refusal.why.contains(why), "{}", refusal.why);
    }
}
