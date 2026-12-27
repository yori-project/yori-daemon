//! The daemon's listing as this client takes it in ([`super::listing`]),
//! and as the app's sessions ([`super::sessions`]).

use super::LOCAL;
use super::levels_logged::levels_logged;
use super::listing::{Listing, Took, skip_change, take};
use super::reader::after_unread_change;
use super::sessions::{find, sessions};
use super::speech::{Read, read_told};
use crate::{Role, Terminal, TerminalState};
use std::collections::HashMap;
use yori_proto::{self as proto, Change, MemberInfo, ServerMsg, SessionInfo, TerminalInfo};

fn terminal(id: u64, number: u32, name: Option<&str>) -> TerminalInfo {
    TerminalInfo {
        id,
        number,
        name: name.map(Into::into),
        command: "/bin/sh".into(),
        folder: Some("/home/me/api".into()),
        title: Some("make".into()),
        cols: 80,
        rows: 24,
        state: proto::TerminalState::Running,
        approximate: false,
        cap_hit: false,
        keep: false,
        program: Some(proto::Program { name: "make".into(), script: None }),
        started_by: None,
        agent: None,
        parent: None,
        conversation: None,
        ports: Vec::new(),
        mic_ready: false,
    }
}

fn listing() -> Vec<SessionInfo> {
    let me = MemberInfo {
        id: 7,
        name: "me".into(),
        fingerprint: None,
        role: proto::Role::Owner,
        watching: vec![1, 2],
        driving: vec![2],
        you: true,
        counted_as: None,
        this_connection: false,
    };
    let kai = MemberInfo {
        id: 9,
        name: "kai".into(),
        fingerprint: None,
        role: proto::Role::Editor,
        watching: vec![1],
        driving: vec![1],
        you: false,
        counted_as: None,
        this_connection: false,
    };
    vec![SessionInfo {
        id: 0x5f,
        name: "api".into(),
        members: vec![me, kai],
        terminals: vec![terminal(1, 1, None), terminal(2, 2, Some("build"))],
        structure: proto::Structure::default(),
        role: Some(proto::Role::Editor),
        shared: true,
    }]
}

#[test]
fn whether_a_session_is_shared_is_the_daemons_word() {
    // As the daemon says, kept current by its events.
    let mut list = listing();
    assert!(sessions(&list, &HashMap::new())[0].shared);
    Change::Shared { session: 0x5f, shared: false }.apply(&mut list);
    assert!(!sessions(&list, &HashMap::new())[0].shared);
}

#[test]
fn who_is_you_and_the_sessions_role_are_the_daemons_word() {
    // Its daemon said `me` (7) is this client's person and kai isn't,
    // and that its grant gives it Editor in `api`.
    let told = sessions(&listing(), &HashMap::new());
    let watchers = &told[0].terminals[0].watchers;
    let you: Vec<(&str, bool)> = watchers.iter().map(|m| (m.name.as_str(), m.is_you)).collect();
    assert_eq!(you, [("me", true), ("kai", false)], "as the daemon said");
    assert_eq!(told[0].role, Role::Editor);
}

/// Every daemon able to connect says each session's role: one sent
/// without it is left out, never the whole listing.
#[test]
fn a_session_sent_without_its_role_is_left_out_and_the_rest_kept() {
    let mut list = listing();
    let without = SessionInfo { id: 0x60, name: "web".into(), role: None, ..list[0].clone() };
    list.push(without);
    let told = sessions(&list, &HashMap::new());
    let names: Vec<&str> = told.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["api"]);
}

/// A session sent without its role is logged as it arrives, in a snapshot
/// or added, once each: never again each time the listing is shown.
#[test]
fn a_session_sent_without_its_role_is_logged_once_as_it_arrives() {
    let mut list = listing();
    let without = SessionInfo { id: 0x60, name: "web".into(), role: None, ..list[0].clone() };
    list.push(without.clone());
    let snapshot = ServerMsg::Snapshot { id: None, epoch: 1, seq: 100, sessions: list, pins: None };
    let added = ServerMsg::Event { seq: 101, change: Change::SessionAdded(SessionInfo { id: 0x61, ..without }) };
    let logged = levels_logged(|| {
        let mut l = None;
        for msg in [&snapshot, &added] {
            take(&mut l, msg, true);
            for _ in 0..3 {
                sessions(&l.as_ref().unwrap().sessions, &HashMap::new());
            }
        }
    });
    assert_eq!(logged, [tracing::Level::WARN, tracing::Level::WARN], "once for each session, as it came");
}

#[test]
fn the_listing_becomes_the_apps_sessions_with_ids_folders_titles_and_who_drives_each() {
    let s = sessions(&listing(), &HashMap::new());
    assert_eq!(s[0].id.as_str(), "#000000000000005f");
    let (first, build) = (&s[0].terminals[0], &s[0].terminals[1]);
    assert_eq!(first.id.as_str(), "#0000000000000001");
    assert_eq!((first.name.as_str(), build.name.as_str()), ("1", "build"));
    assert_eq!(first.folder.as_deref(), Some(std::path::Path::new("/home/me/api")));
    assert_eq!(first.title.as_deref(), Some("make"));
    let driver = |t: &Terminal| t.driver.as_ref().map(|d| (d.name.clone(), d.is_you));
    assert_eq!(driver(first), Some(("kai".into(), false)), "control is per terminal");
    assert_eq!(driver(build), Some(("me".into(), true)));
    let watchers: Vec<&str> = first.watchers.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(watchers, ["me", "kai"]);
    assert_eq!(build.watchers.len(), 1);
}

#[test]
fn an_exited_terminal_stays_listed_until_its_removal_comes() {
    let mut list = listing();
    let mut ended = terminal(1, 1, None);
    ended.state = proto::TerminalState::Exited { code: Some(3), ended_by: None };
    Change::Terminal { session: 0x5f, terminal: ended }.apply(&mut list);
    let s = sessions(&list, &HashMap::new());
    assert_eq!(s[0].terminals[0].state, TerminalState::Exited { code: Some(3), ended_by: None });
    Change::TerminalRemoved { session: 0x5f, terminal: 1, by: None }.apply(&mut list);
    assert_eq!(sessions(&list, &HashMap::new())[0].terminals.len(), 1);
}

fn at(epoch: u64, seq: u64) -> Option<Listing> {
    Some(Listing { epoch, seq, sessions: listing(), pins: None, resyncing: false, began: HashMap::new() })
}

fn event(seq: u64) -> ServerMsg {
    let mut ended = terminal(1, 1, None);
    ended.state = proto::TerminalState::Exited { code: Some(seq as u32), ended_by: None };
    ServerMsg::Event { seq, change: Change::Terminal { session: 0x5f, terminal: ended } }
}

#[test]
fn resuming_moves_the_seq_only_as_each_replayed_event_is_applied() {
    let mut l = at(1, 100);
    assert_eq!(take(&mut l, &ServerMsg::Resumed { id: 3, seq: 105 }, true), Took::Same);
    assert_eq!(l.as_ref().unwrap().seq, 100, "the events since 100 haven't come yet");
    assert_eq!(take(&mut l, &event(101), true), Took::Changed);
    assert_eq!(l.as_ref().unwrap().seq, 101);
    assert_eq!(take(&mut l, &event(101), true), Took::Same, "one applied already");
    assert_eq!(l.as_ref().unwrap().seq, 101);
}

#[test]
fn an_event_after_a_gap_asks_for_a_fresh_snapshot_and_nothing_more_is_applied_until_it_comes() {
    let mut l = at(1, 100);
    assert_eq!(take(&mut l, &event(102), true), Took::Gap);
    assert_eq!(l.as_ref().unwrap().seq, 100);
    assert_eq!(take(&mut l, &event(103), true), Took::Same, "waiting for the snapshot");
    let snapshot = ServerMsg::Snapshot { id: Some(9), epoch: 1, seq: 110, sessions: Vec::new(), pins: None };
    assert_eq!(take(&mut l, &snapshot, true), Took::Changed);
    assert_eq!(take(&mut l, &event(111), true), Took::Changed);
    assert_eq!(l.as_ref().unwrap().seq, 111);
}

#[test]
fn a_connection_whose_transport_doesnt_own_the_machine_never_resubscribes_on_a_gap() {
    // Granted some sessions: the others' changes are gaps in its seqs.
    let mut some = at(1, 100);
    for seq in [104, 110, 111, 500] {
        assert_eq!(take(&mut some, &event(seq), false), Took::Changed, "seq {seq}");
    }
    assert_eq!(some.as_ref().unwrap().seq, 500);
    assert!(!some.as_ref().unwrap().resyncing);
    const { assert!(LOCAL.owns_machine, "the local socket is Owner of the machine") };
}

/// A change this client can't read is missed: whatever the connection
/// sees, owner or not, it takes a fresh snapshot, and its seq moves past it.
/// The log says which.
#[test]
fn a_change_this_client_cant_read_asks_for_a_fresh_snapshot_whatever_it_sees() {
    let mut l = at(1, 100);
    let took = skip_change(&mut l, 101);
    assert_eq!(took, Took::Gap);
    assert_eq!(after_unread_change(&took), "the sessions are listed afresh");
    assert_eq!((l.as_ref().unwrap().seq, l.as_ref().unwrap().resyncing), (101, true));
    assert_eq!(take(&mut l, &event(102), false), Took::Same, "waiting for the snapshot");
    let took = skip_change(&mut l, 103);
    assert_eq!(took, Took::Same, "asked once");
    assert!(after_unread_change(&took).starts_with("passed over"), "{}", after_unread_change(&took));
    let snapshot = ServerMsg::Snapshot { id: Some(9), epoch: 1, seq: 110, sessions: Vec::new(), pins: None };
    assert_eq!(take(&mut l, &snapshot, false), Took::Changed);
    assert!(!l.as_ref().unwrap().resyncing);
}

/// An answer this client can't read, or the daemon not knowing a request,
/// leaves the request it answers not answered, saying why and by which
/// field, for the log: nothing waits
/// for it for ever, and it is never the daemon's refusal, which a value
/// the daemon refused by itself is.
#[test]
fn an_answer_this_client_cant_read_leaves_its_request_not_answered() {
    let why = "why the sessions file was left alone is missing".to_string();
    let read = read_told(proto::m1::Told::Unreadable { channel: 0, id: 9, field: 12, why });
    let Read::NotAnswered { id: 9, field: 12, why } = read else { panic!("not request 9 not answered") };
    assert!(why.contains("couldn't be read: why the sessions file"), "{why}");
    let unknown = proto::m1::Unsupported { channel: 0, id: 7, field: 900 };
    let Read::NotAnswered { id: 7, field: 900, why } = read_told(proto::m1::Told::Unsupported(unknown)) else {
        panic!("not request 7 not answered")
    };
    assert_eq!(why, "the daemon doesn't know this request (field 900): it runs an older release");
    let refused = proto::m1::Refusal { id: 6, why: "rows 70000 is past 65535".into() };
    let Read::Message(0, msg) = read_told(proto::m1::Told::Refused(refused)) else { panic!("not an answer") };
    assert_eq!(*msg, ServerMsg::Error { id: Some(6), message: "rows 70000 is past 65535".into() });
}

/// A message this client can't read that answers nothing is passed over
/// for the log, by its kind and naming what couldn't be read; one of a
/// kind it doesn't know that answers a request leaves it not answered.
#[test]
fn a_message_this_client_cant_read_is_logged_by_its_kind_naming_why() {
    use super::unread::{Unread, UnreadKind};
    let why = "the machine's home relay is missing".to_string();
    let read = read_told(proto::m1::Told::Unreadable { channel: 0, id: 0, field: 70, why });
    let Read::Unread(Unread { kind: UnreadKind::Message { field: 70 }, why }) = read else { panic!("not passed over") };
    assert_eq!(why, "on channel 0: the machine's home relay is missing");
    let read = read_told(proto::m1::Told::Unknown { channel: 0, id: 0, field: 140 });
    let Read::Unread(Unread { kind: UnreadKind::Message { field: 140 }, why }) = read else {
        panic!("not passed over")
    };
    assert_eq!(why, "on channel 0: of a kind this release doesn't know (field 140)");
    let read = read_told(proto::m1::Told::Unknown { channel: 0, id: 8, field: 140 });
    let Read::NotAnswered { id: 8, field: 140, why } = read else { panic!("not request 8 not answered") };
    assert!(why.contains("(field 140)"), "{why}");
    let unread = read_told(proto::m1::Told::ChangeUnread { seq: 4, why: "a change of 9".into() });
    assert!(matches!(unread, Read::ChangeUnread { seq: 4, why } if why == "a change of 9"));
}

/// One on a channel other than 0 keeps that channel, the id of the
/// request it answers (0 for none), its field and why: the reader closes a
/// channel an unreadable answer opened, and ends whatever reads one already
/// open. One of a kind this build doesn't know is kept so too.
#[test]
fn a_message_on_a_channel_this_client_cant_read_keeps_its_channel_id_and_why() {
    let why = "the session's chat is missing".to_string();
    let read = read_told(proto::m1::Told::Unreadable { channel: 4, id: 9, field: 113, why: why.clone() });
    let Read::UnreadOnChannel { channel: 4, id: 9, field: 113, why: kept } = read else {
        panic!("not kept with its channel")
    };
    assert_eq!(kept, why);
    let read = read_told(proto::m1::Told::Unknown { channel: 4, id: 0, field: 140 });
    let Read::UnreadOnChannel { channel: 4, id: 0, field: 140, why } = read else {
        panic!("not kept with its channel")
    };
    assert_eq!(why, "of a kind this release doesn't know (field 140)");
}

#[test]
fn a_terminal_is_found_by_id_or_by_address() {
    let s = sessions(&listing(), &HashMap::new());
    assert_eq!(find(&s, "#0000000000000002").map(|t| t.name.as_str()), Some("build"));
    assert_eq!(find(&s, "api/build").map(|t| t.name.as_str()), Some("build"));
    assert_eq!(find(&s, "api/1").map(|t| t.name.as_str()), Some("1"));
    assert!(find(&s, "api").is_none(), "a session of several names none of them");
    assert!(find(&s, "api/3").is_none());
}

#[test]
fn it_speaks_the_version_the_protocol_crate_defines() {
    assert_eq!(super::VERSION, proto::PROTOCOL_VERSION);
}
