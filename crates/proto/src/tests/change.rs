use super::*;

#[test]
fn changes_rebuild_the_daemons_listing_and_applying_one_twice_changes_nothing_more() {
    let mut sessions = Vec::new();
    let mut s = session();
    Change::SessionAdded(s.clone()).apply(&mut sessions);
    assert_eq!(sessions, [s.clone()]);
    // A terminal numbered 2 goes between 1 and 3; a changed one is replaced.
    let two = terminal(99, 2);
    let changes = [
        Change::Terminal { session: 7, terminal: two.clone() },
        Change::Terminal { session: 7, terminal: TerminalInfo { title: None, ..s.terminals[0].clone() } },
        Change::Member {
            session: 7,
            member: MemberInfo {
                id: 1,
                name: "ana".into(),
                fingerprint: None,
                role: Role::Owner,
                watching: vec![99],
                driving: vec![],
                you: false,
                counted_as: None,
                this_connection: false,
            },
        },
        Change::MemberLeft { session: 7, member: 3 },
        Change::TerminalRemoved { session: 7, terminal: 0x9e37_79b9_7f4a_7c16, by: None },
    ];
    for c in &changes {
        c.apply(&mut sessions);
        let once = sessions.clone();
        c.apply(&mut sessions);
        assert_eq!(sessions, once, "{c:?} applied twice");
    }
    s.terminals = vec![TerminalInfo { title: None, ..s.terminals[0].clone() }, two];
    s.members = vec![MemberInfo {
        id: 1,
        name: "ana".into(),
        fingerprint: None,
        role: Role::Owner,
        watching: vec![99],
        driving: vec![],
        you: false,
        counted_as: None,
        this_connection: false,
    }];
    assert_eq!(sessions, [s]);
    // About a session it doesn't have: nothing.
    Change::Terminal { session: 8, terminal: terminal(5, 1) }.apply(&mut sessions);
    assert_eq!(sessions.len(), 1);
    Change::SessionRemoved { session: 7 }.apply(&mut sessions);
    assert!(sessions.is_empty());
    assert!(every_change().iter().all(|c| matches!(c, Change::Pins(_) | Change::Machines) || c.session() == Some(7)));
    assert_eq!(Change::Pins(pins()).session(), None);
    assert_eq!(Change::Machines.session(), None);
}

#[test]
fn the_machines_changing_changes_no_session_nor_the_pins() {
    let mut sessions = vec![session()];
    let mut pins_now = Some(pins());
    Change::Machines.apply(&mut sessions);
    Change::Machines.apply_pins(&mut pins_now);
    assert_eq!(sessions, [session()]);
    assert_eq!(pins_now, Some(pins()));
}

#[test]
fn a_structure_change_replaces_the_sessions_and_pins_change_only_the_pins() {
    let mut sessions = vec![SessionInfo { structure: Structure::default(), ..session() }];
    let change = Change::Structure { session: 7, structure: structure() };
    change.apply(&mut sessions);
    change.apply(&mut sessions);
    assert_eq!(sessions, [session()]);
    // Another session's: nothing.
    Change::Structure { session: 8, structure: Structure::default() }.apply(&mut sessions);
    assert_eq!(sessions, [session()]);
    let mut pins_now = None;
    Change::Pins(pins()).apply(&mut sessions);
    assert_eq!(sessions, [session()]);
    Change::Pins(pins()).apply_pins(&mut pins_now);
    assert_eq!(pins_now, Some(pins()));
    change.apply_pins(&mut pins_now);
    assert_eq!(pins_now, Some(pins()));
}

#[test]
fn a_session_goes_with_its_last_terminal_removed_or_taken_private() {
    let ids: Vec<u64> = session().terminals.iter().map(|t| t.id).collect();
    for last in [
        Change::TerminalRemoved { session: 7, terminal: ids[1], by: None },
        Change::TakenPrivate { session: 7, terminal: ids[1], by: a_person("alice", true), to: None },
    ] {
        let mut sessions = vec![session()];
        Change::TerminalRemoved { session: 7, terminal: ids[0], by: None }.apply(&mut sessions);
        assert_eq!(sessions.len(), 1, "a terminal left in it");
        last.apply(&mut sessions);
        assert_eq!(sessions, [], "{last:?} took its last");
        // Its own removal after changes nothing more.
        Change::SessionRemoved { session: 7 }.apply(&mut sessions);
        assert_eq!(sessions, []);
    }
}
