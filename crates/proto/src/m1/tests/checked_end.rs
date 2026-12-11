//! A checked end in major 1: the request, its refusals, whom a listing
//! counts each member as, who ended or removed a terminal and whether it
//! was this device go each way; a member's bytes that aren't a fingerprint
//! or more people than a checked end names refuse it alone; and legacy's
//! bytes carry none of it.

use crate::m1::{Request, Told, decode_request, decode_told, encode_client, encode_server};
use crate::wire::yori::client::m1 as wire;
use crate::{
    Change, ClientMsg, Fingerprint, Happened, HistoryEntry, MAX_OTHERS, MemberInfo, Person, PersonId, Refusal, Role,
    ServerMsg, TerminalState, Watcher, decode_on, encode_on,
};
use prost::Message as _;
use wire::to_daemon::Message as ToDaemon;

const KAI: Fingerprint = Fingerprint([0x4f, 0x2c, 0x91, 0xd0, 0x77, 0xab, 0xa9, 0x1e]);

fn everyone() -> Vec<PersonId> {
    vec![PersonId::Owners, PersonId::Member(KAI), PersonId::Connection(u64::MAX)]
}

/// Alice on this machine's own socket, this connection's own device.
fn alice_here() -> Person {
    Person { name: "alice".into(), fingerprint: None, you: true, this_device: true }
}

fn goes_each_way_to_a_client(msg: ServerMsg) {
    let frame = encode_server(0, &msg).expect("major 1 carries it");
    assert_eq!(decode_told(&frame).unwrap(), Told::Message { channel: 0, msg });
}

#[test]
fn a_checked_end_and_each_of_its_answers_go_each_way() {
    let asked = ClientMsg::EndChecked { id: 4, terminal: "api/2".into(), others: everyone() };
    let frame = encode_client(0, &asked).expect("major 1 carries it");
    assert_eq!(decode_request(&frame).unwrap(), Request::Message { channel: 0, msg: asked });
    let people = vec![
        Watcher { id: PersonId::Owners, name: "studio".into() },
        Watcher { id: PersonId::Member(KAI), name: "kai".into() },
        Watcher { id: PersonId::Connection(9), name: "laptop".into() },
    ];
    for refusal in [Refusal::Watched { people }, Refusal::Watched { people: Vec::new() }, Refusal::Unreachable] {
        goes_each_way_to_a_client(ServerMsg::Refused { id: 4, refusal });
    }
}

#[test]
fn whom_a_member_counts_as_and_who_ended_or_removed_a_terminal_go_each_way() {
    let member = MemberInfo {
        id: 3,
        name: "kai".into(),
        fingerprint: Some(KAI),
        role: Role::Editor,
        watching: vec![1],
        driving: Vec::new(),
        you: false,
        counted_as: Some(Watcher { id: PersonId::Member(KAI), name: "kai".into() }),
        this_connection: true,
    };
    goes_each_way_to_a_client(ServerMsg::Event { seq: 2, change: Change::Member { session: 7, member } });
    let by = Some(alice_here());
    goes_each_way_to_a_client(ServerMsg::Event {
        seq: 3,
        change: Change::TerminalRemoved { session: 7, terminal: 1, by: by.clone() },
    });
    let mut terminal = crate::tests::terminal(1, 1);
    terminal.state = TerminalState::Exited { code: Some(129), ended_by: by.clone() };
    goes_each_way_to_a_client(ServerMsg::Event { seq: 4, change: Change::Terminal { session: 7, terminal } });
    let what = Happened::TerminalEnded { terminal: 1, address: "api/1".into(), code: None, by };
    goes_each_way_to_a_client(ServerMsg::HistoryAdded { session: 7, entry: HistoryEntry { number: 1, at: 2, what } });
}

/// A member a later release counts in a way this build doesn't know (a
/// `PersonId` case it lacks, which reads as none set) is still listed,
/// counted as nothing said; the rest of the member is read as sent.
#[test]
fn a_member_counted_in_a_way_this_build_doesnt_know_is_listed_counted_as_not_said() {
    use wire::from_daemon::Message as FromDaemon;
    let member = MemberInfo {
        id: 3,
        name: "kai".into(),
        fingerprint: Some(KAI),
        role: Role::Editor,
        watching: vec![1],
        driving: Vec::new(),
        you: false,
        counted_as: Some(Watcher { id: PersonId::Owners, name: "studio".into() }),
        this_connection: false,
    };
    let event = ServerMsg::Event { seq: 2, change: Change::Member { session: 7, member: member.clone() } };
    let mut sent = wire::FromDaemon::decode(encode_server(0, &event).unwrap().as_slice()).unwrap();
    let Some(FromDaemon::Event(wire::Event { change: Some(change), .. })) = &mut sent.message else { panic!() };
    let Some(wire::change::Change::Member(wire::change::Member { member: Some(m), .. })) = &mut change.change else {
        panic!()
    };
    // A later release's case, unknown here: no case is set once read.
    m.counted_as.as_mut().unwrap().id = Some(wire::PersonId { who: None });
    let read = decode_told(&sent.encode_to_vec()).expect("the member is still read");
    let unsaid = MemberInfo { counted_as: None, ..member };
    let listed = ServerMsg::Event { seq: 2, change: Change::Member { session: 7, member: unsaid } };
    assert_eq!(read, Told::Message { channel: 0, msg: listed });
}

/// What a checked end added inside messages an earlier release sent,
/// every new field set: no sample made from the types' shape sets them,
/// as legacy has no place for them.
fn every_new_field_set() -> Vec<ServerMsg> {
    let member = MemberInfo {
        id: 3,
        name: "kai".into(),
        fingerprint: Some(KAI),
        role: Role::Editor,
        watching: vec![1],
        driving: vec![1],
        you: false,
        counted_as: Some(Watcher { id: PersonId::Member(KAI), name: "kai".into() }),
        this_connection: true,
    };
    let owners = MemberInfo {
        id: 4,
        counted_as: Some(Watcher { id: PersonId::Owners, name: "studio".into() }),
        this_connection: false,
        ..member.clone()
    };
    let window = MemberInfo {
        id: 5,
        counted_as: Some(Watcher { id: PersonId::Connection(5), name: "laptop".into() }),
        ..owners.clone()
    };
    let by = Some(alice_here());
    let mut terminal = crate::tests::terminal(1, 1);
    terminal.state = TerminalState::Exited { code: Some(129), ended_by: by.clone() };
    let what = Happened::TerminalEnded { terminal: 1, address: "api/1".into(), code: Some(129), by: by.clone() };
    let mut told: Vec<ServerMsg> = [member, owners, window]
        .into_iter()
        .map(|member| ServerMsg::Event { seq: 2, change: Change::Member { session: 7, member } })
        .collect();
    told.extend([
        ServerMsg::Event { seq: 3, change: Change::Terminal { session: 7, terminal } },
        ServerMsg::Event { seq: 4, change: Change::TerminalRemoved { session: 7, terminal: 1, by } },
        ServerMsg::HistoryAdded { session: 7, entry: HistoryEntry { number: 1, at: 2, what } },
    ]);
    told
}

/// The new fields hold their golden bytes, in the folder of the release
/// that added them, and read back as sent: every later release of the
/// major reads them alike.
#[test]
fn every_field_a_checked_end_added_holds_its_golden_bytes() {
    let sent = every_new_field_set();
    let frames: Vec<Vec<u8>> = sent.iter().map(|msg| encode_server(0, msg).expect("major 1 carries it")).collect();
    let golden = super::golden_of("0.1.4");
    let file = "daemon/checked-end-fields.bin";
    golden.check(file, &super::messages::in_a_row(&frames));
    let read: Vec<ServerMsg> = super::messages::apart(&golden.read(file))
        .into_iter()
        .map(|frame| match decode_told(frame) {
            Ok(Told::Message { msg, .. }) => msg,
            other => panic!("{file}: read as {other:?}"),
        })
        .collect();
    assert_eq!(read, sent);
}

/// Why `EndChecked` with id 6, naming `others`, is refused alone.
fn end_refused(others: Vec<wire::PersonId>) -> String {
    let end = ToDaemon::EndChecked(wire::EndChecked { terminal: "api/2".into(), others });
    let frame = wire::ToDaemon { channel: 0, id: 6, message: Some(end) }.encode_to_vec();
    match decode_request(&frame).unwrap() {
        Request::Refused(crate::m1::Refusal { id: 6, why }) => why,
        other => panic!("not refused: {other:?}"),
    }
}

#[test]
fn a_member_that_isnt_a_fingerprint_or_too_many_people_refuse_a_checked_end_alone() {
    use wire::person_id::Who;
    let member = |bytes: Vec<u8>| wire::PersonId { who: Some(Who::Member(bytes)) };
    assert_eq!(end_refused(vec![member(vec![1; 7])]), "a fingerprint of 7 bytes, not 8");
    assert_eq!(end_refused(vec![wire::PersonId { who: None }]), "whom a checked end counts is missing");
    let owners = wire::PersonId { who: Some(Who::Owners(wire::person_id::Owners {})) };
    let too_many = vec![owners; MAX_OTHERS + 1];
    assert_eq!(end_refused(too_many), format!("a checked end names {} people, past {MAX_OTHERS}", MAX_OTHERS + 1));
    let most = vec![member(vec![1; 8]); MAX_OTHERS];
    assert!(matches!(decode_request(&request(most)).unwrap(), Request::Message { .. }), "{MAX_OTHERS} are taken");
}

fn request(others: Vec<wire::PersonId>) -> Vec<u8> {
    let end = ToDaemon::EndChecked(wire::EndChecked { terminal: "api/2".into(), others });
    wire::ToDaemon { channel: 0, id: 6, message: Some(end) }.encode_to_vec()
}

#[test]
fn legacy_carries_no_ender_remover_or_this_device_and_its_bytes_are_unchanged() {
    let by = Some(alice_here());
    let plain = Person { this_device: false, ..alice_here() };
    let pairs = [
        (
            Change::TerminalRemoved { session: 7, terminal: 1, by: by.clone() },
            Change::TerminalRemoved { session: 7, terminal: 1, by: None },
        ),
        (
            Change::TakenPrivate { session: 7, terminal: 1, by: alice_here(), to: None },
            Change::TakenPrivate { session: 7, terminal: 1, by: plain, to: None },
        ),
    ];
    for (with, without) in pairs {
        let said = encode_on(0, &ServerMsg::Event { seq: 1, change: with }).unwrap();
        assert_eq!(said, encode_on(0, &ServerMsg::Event { seq: 1, change: without.clone() }).unwrap());
        let (_, read): (u16, ServerMsg) = decode_on(&said).unwrap();
        assert_eq!(read, ServerMsg::Event { seq: 1, change: without });
    }
    let ended = |by| TerminalState::Exited { code: Some(1), ended_by: by };
    assert_eq!(encode_on(0, &ended(by.clone())).unwrap(), encode_on(0, &ended(None)).unwrap());
    let happened = |by| Happened::TerminalEnded { terminal: 1, address: "api/1".into(), code: None, by };
    assert_eq!(encode_on(0, &happened(by)).unwrap(), encode_on(0, &happened(None)).unwrap());
}
