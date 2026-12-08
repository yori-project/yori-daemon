//! The daemon's listing as this client takes it in ([`super::listing`]),
//! and as the app's sessions ([`super::sessions`]).

use super::LOCAL;
use super::listing::{Listing, Took, take};
use super::sessions::{Says, find, sessions};
use crate::{Role, Terminal, TerminalState};
use std::collections::HashMap;
use yori_proto::{self as proto, Change, MemberInfo, ServerMsg, SessionInfo, TerminalInfo};

/// What a listing says, for the tests: told or not, seen kept or not,
/// and whether sessions are shared said.
fn says(tells: bool, keeps_seen: bool) -> Says {
    Says { tells, keeps_seen, shared: true }
}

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
    };
    let kai = MemberInfo {
        id: 9,
        name: "kai".into(),
        fingerprint: None,
        role: proto::Role::Editor,
        watching: vec![1],
        driving: vec![1],
        you: false,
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
fn whether_a_session_is_shared_is_the_daemons_word_and_unknown_from_an_older_one() {
    // From 26: as the daemon says, kept current by
    // its events.
    let mut list = listing();
    assert_eq!(sessions(&list, &HashMap::new(), 7, false, says(true, true))[0].shared, Some(true));
    Change::Shared { session: 0x5f, shared: false }.apply(&mut list);
    assert_eq!(sessions(&list, &HashMap::new(), 7, false, says(true, true))[0].shared, Some(false));
    // An older daemon keeps every session's structure: not known, never
    // guessed from its members.
    let older = Says { tells: true, keeps_seen: true, shared: false };
    assert_eq!(sessions(&listing(), &HashMap::new(), 7, false, older)[0].shared, None);
}

#[test]
fn from_protocol_20_who_is_you_and_the_sessions_role_are_the_daemons_word() {
    // Its daemon said `me` (7) is this client's person and kai isn't,
    // and that its grant gives it Editor in `api`.
    let told = sessions(&listing(), &HashMap::new(), 3, true, says(true, true));
    let watchers = &told[0].terminals[0].watchers;
    let you: Vec<(&str, bool)> = watchers.iter().map(|m| (m.name.as_str(), m.is_you)).collect();
    assert_eq!(you, [("me", true), ("kai", false)], "as the daemon said, whatever this connection's id");
    assert_eq!(told[0].role, Some(Role::Editor));
    // From an older daemon (no role in its listing), as this crate can tell.
    let mut old = listing();
    old[0].role = None;
    let guessed = sessions(&old, &HashMap::new(), 7, false, says(false, true));
    assert_eq!(guessed[0].role, None);
}

#[test]
fn the_listing_becomes_the_apps_sessions_with_ids_folders_titles_and_who_drives_each() {
    let s = sessions(&listing(), &HashMap::new(), 7, false, says(false, true));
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
    ended.state = proto::TerminalState::Exited { code: Some(3) };
    Change::Terminal { session: 0x5f, terminal: ended }.apply(&mut list);
    let s = sessions(&list, &HashMap::new(), 7, false, says(false, true));
    assert_eq!(s[0].terminals[0].state, TerminalState::Exited { code: Some(3) });
    Change::TerminalRemoved { session: 0x5f, terminal: 1 }.apply(&mut list);
    assert_eq!(sessions(&list, &HashMap::new(), 7, false, says(false, true))[0].terminals.len(), 1);
}

fn at(epoch: u64, seq: u64) -> Option<Listing> {
    Some(Listing { epoch, seq, sessions: listing(), pins: None, resyncing: false, began: HashMap::new() })
}

fn event(seq: u64) -> ServerMsg {
    let mut ended = terminal(1, 1, None);
    ended.state = proto::TerminalState::Exited { code: Some(seq as u32) };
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

#[test]
fn a_terminal_is_found_by_id_or_by_address() {
    let s = sessions(&listing(), &HashMap::new(), 7, false, says(false, true));
    assert_eq!(find(&s, "#0000000000000002").map(|t| t.name.as_str()), Some("build"));
    assert_eq!(find(&s, "api/build").map(|t| t.name.as_str()), Some("build"));
    assert_eq!(find(&s, "api/1").map(|t| t.name.as_str()), Some("1"));
    assert!(find(&s, "api").is_none(), "a session of several names none of them");
    assert!(find(&s, "api/3").is_none());
}
