use super::*;

/// `Present` as versions before 16 had it, written as they wrote it.
#[derive(Serialize)]
struct PresentTo15 {
    id: u64,
    name: String,
    fingerprint: Option<Fingerprint>,
    role: Role,
    watching: bool,
    driving: bool,
}

/// `Present` as versions 16 and 17 had it.
#[derive(Serialize)]
struct PresentTo17 {
    id: u64,
    name: String,
    fingerprint: Option<Fingerprint>,
    role: Role,
    watching: bool,
    driving: bool,
    looking: bool,
}

/// `Present` as versions 18 and 19 had it.
#[derive(Serialize)]
struct PresentTo19 {
    id: u64,
    name: String,
    fingerprint: Option<Fingerprint>,
    role: Role,
    watching: bool,
    driving: bool,
    looking: bool,
    asking: bool,
}

/// `Presence` with its members in an older version's shape.
#[derive(Serialize)]
struct PresenceOf<P> {
    members: Vec<P>,
    driver: Option<u64>,
    cols: u16,
    rows: u16,
}

impl<P> PresenceOf<P> {
    fn shaped(p: &Presence, shape: impl Fn(&Present) -> P) -> Self {
        PresenceOf { members: p.members.iter().map(shape).collect(), driver: p.driver, cols: p.cols, rows: p.rows }
    }
}

/// The bytes `ServerMsg::Presence` starts with (its variant number).
fn presence_tag() -> Vec<u8> {
    let empty = Presence { members: Vec::new(), driver: None, cols: 0, rows: 0 };
    let body = postcard::to_stdvec(&empty).unwrap();
    let mut whole = postcard::to_stdvec(&ServerMsg::Presence(empty)).unwrap();
    whole.truncate(whole.len() - body.len());
    whole
}

/// A frame as a daemon of `version` (before 20) sent `presence`: its
/// channel, `ServerMsg::Presence`'s number, then that version's shape.
fn old_presence_frame(channel: u16, presence: &Presence, version: u32) -> Vec<u8> {
    if version >= ASKING_SINCE {
        let mut frame = postcard::to_stdvec(&channel).unwrap();
        frame.extend_from_slice(&presence_tag());
        let body = postcard::to_stdvec(&PresenceOf::shaped(presence, |m| PresentTo19 {
            id: m.id,
            name: m.name.clone(),
            fingerprint: m.fingerprint,
            role: m.role,
            watching: m.watching,
            driving: m.driving,
            looking: m.looking,
            asking: m.asking,
        }));
        frame.extend(body.unwrap());
        return frame;
    }
    let mut frame = postcard::to_stdvec(&channel).unwrap();
    frame.extend_from_slice(&presence_tag());
    let body = match version >= LOOKING_SINCE {
        true => postcard::to_stdvec(&PresenceOf::shaped(presence, |m| PresentTo17 {
            id: m.id,
            name: m.name.clone(),
            fingerprint: m.fingerprint,
            role: m.role,
            watching: m.watching,
            driving: m.driving,
            looking: m.looking,
        })),
        false => postcard::to_stdvec(&PresenceOf::shaped(presence, |m| PresentTo15 {
            id: m.id,
            name: m.name.clone(),
            fingerprint: m.fingerprint,
            role: m.role,
            watching: m.watching,
            driving: m.driving,
        })),
    };
    frame.extend(body.unwrap());
    frame
}

#[test]
fn presence_goes_in_the_shape_the_other_sides_version_reads() {
    let presence = a_presence();
    let msg = ServerMsg::Presence(presence.clone());
    // This version's shape doesn't read as an older one's, nor the other
    // way: the gap encode_server_on and decode_server_on close.
    let new = encode_on(2, &msg).unwrap();
    assert!(decode_server_on(&new, 17).is_err(), "a version 18 presence doesn't read as 17's");
    assert!(decode_on::<ServerMsg>(&old_presence_frame(2, &presence, 17)).is_err());

    // A daemon of this version to a client of 17 or 15: the client's
    // own shape, byte for byte.
    for version in [15, 16, 17] {
        let frame = encode_server_on(2, &msg, version).unwrap();
        assert_eq!(frame, old_presence_frame(2, &presence, version), "version {version}");
    }
    // A daemon of 17 or 15 to a client of this version: read in its
    // shape, what it doesn't send false.
    let read = |version| match decode_server_on(&old_presence_frame(2, &presence, version), version).unwrap() {
        (2, ServerMsg::Presence(p)) => p,
        other => panic!("{other:?}"),
    };
    let from17 = read(17);
    assert_eq!(from17.driver, Some(3));
    assert_eq!((from17.cols, from17.rows), (80, 24));
    assert_eq!(
        from17.members.iter().map(|m| (m.id, m.driving, m.looking, m.asking)).collect::<Vec<_>>(),
        [(3, true, true, false), (4, false, false, false)]
    );
    let from15 = read(15);
    assert!(from15.members.iter().all(|m| !m.looking && !m.asking));
    assert_eq!(from15.members[0].fingerprint, Some(Fingerprint([3; 8])));
    // Two of this version: as encode_on and decode_on.
    assert_eq!(encode_server_on(2, &msg, PROTOCOL_VERSION).unwrap(), new);
    assert_eq!(decode_server_on(&new, PROTOCOL_VERSION).unwrap(), (2, msg));
}

#[test]
fn presence_in_the_shapes_of_17_and_15_is_these_bytes() {
    // As a daemon of 17 encoded it (checked against main's), and of 15:
    // channel 2, `Presence`'s number (13), two members (id, "m3", a
    // fingerprint, Editor, watching, driving, then `looking` from 16),
    // the driver Some(3), 80 × 24. No `asking`.
    let to17 = [
        2, 13, 2, 3, 2, 109, 51, 1, 3, 3, 3, 3, 3, 3, 3, 3, 1, 1, 1, 1, 4, 2, 109, 52, 1, 4, 4, 4, 4, 4, 4, 4, 4, 1, 1,
        0, 0, 1, 3, 80, 24,
    ];
    let to15 = [
        2, 13, 2, 3, 2, 109, 51, 1, 3, 3, 3, 3, 3, 3, 3, 3, 1, 1, 1, 4, 2, 109, 52, 1, 4, 4, 4, 4, 4, 4, 4, 4, 1, 1, 0,
        1, 3, 80, 24,
    ];
    let msg = ServerMsg::Presence(a_presence());
    assert_eq!(encode_server_on(2, &msg, 17).unwrap(), to17);
    assert_eq!(encode_server_on(2, &msg, 16).unwrap(), to17);
    assert_eq!(encode_server_on(2, &msg, 15).unwrap(), to15);
    // Read back by a client of this version, what wasn't sent false.
    let read = |frame: &[u8], v| match decode_server_on(frame, v).unwrap() {
        (2, ServerMsg::Presence(p)) => p.members.iter().map(|m| (m.id, m.looking, m.asking)).collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    assert_eq!(read(&to17, 17), [(3, true, false), (4, false, false)]);
    assert_eq!(read(&to15, 15), [(3, false, false), (4, false, false)]);
}

/// `msg` as a peer of `version` reads it: every field appended since
/// then at its default (what [`decode_server_on`] fills in).
fn as_version(msg: &ServerMsg, version: u32) -> ServerMsg {
    let present = |m: &Present| Present {
        looking: m.looking && version >= LOOKING_SINCE,
        asking: m.asking && version >= ASKING_SINCE,
        you: m.you && version >= TELLS_SINCE,
        ask_order: m.ask_order.filter(|_| version >= TELLS_SINCE),
        ..m.clone()
    };
    let member = |m: &MemberInfo| MemberInfo { you: m.you && version >= TELLS_SINCE, ..m.clone() };
    let agent = |a: &AgentInfo| AgentInfo {
        seen: if version >= SEEN_SINCE { a.seen } else { 0 },
        asked_at: a.asked_at.filter(|_| version >= ORCHESTRATE_SINCE),
        moved_since_asked: a.moved_since_asked && version >= ORCHESTRATE_SINCE,
        ..a.clone()
    };
    let terminal = |t: &TerminalInfo| TerminalInfo {
        started_by: t.started_by.clone().filter(|_| version >= AGENT_LIST_SINCE),
        agent: t.agent.as_ref().map(agent).filter(|_| version >= AGENT_LIST_SINCE),
        parent: t.parent.filter(|_| version >= ORCHESTRATE_SINCE),
        conversation: t.conversation.clone().filter(|_| version >= CONVERSATION_SINCE),
        ..t.clone()
    };
    let session = |s: &SessionInfo| SessionInfo {
        members: s.members.iter().map(member).collect(),
        terminals: s.terminals.iter().map(terminal).collect(),
        role: s.role.filter(|_| version >= TELLS_SINCE),
        shared: s.shared && version >= SHARED_SINCE,
        ..s.clone()
    };
    // (What version 38 added to these says nothing in what is
    // listed here: `relay`'s own tests have it said.)
    let invite =
        |i: &InviteInfo| InviteInfo { expires_in: i.expires_in.filter(|_| version >= TELLS_SINCE), ..i.clone() };
    let machine = |m: &MachineInfo| MachineInfo {
        seen_ago: m.seen_ago.filter(|_| version >= MACHINE_SEEN_SINCE),
        let_in: if version >= CHAT_SINCE { m.let_in.clone() } else { vec![] },
        ..m.clone()
    };
    match msg.clone() {
        ServerMsg::Machines { id, machines } => {
            ServerMsg::Machines { id, machines: machines.iter().map(machine).collect() }
        }
        ServerMsg::MachineAdded { id, machine: m } => ServerMsg::MachineAdded { id, machine: machine(&m) },
        ServerMsg::Net { id, net } if version < RELAY_SINCE => {
            ServerMsg::Net { id, net: NetStatus { direct_paths: DirectPaths::default(), ..net } }
        }
        ServerMsg::Attached { id, terminal, cols, rows, screen, terminal_id } => ServerMsg::Attached {
            id,
            terminal,
            cols,
            rows,
            screen,
            terminal_id: terminal_id.filter(|_| version >= HISTORY_SINCE),
        },
        ServerMsg::Presence(p) => {
            ServerMsg::Presence(Presence { members: p.members.iter().map(present).collect(), ..p })
        }
        ServerMsg::Snapshot { id, epoch, seq, sessions, pins } => {
            ServerMsg::Snapshot { id, epoch, seq, sessions: sessions.iter().map(session).collect(), pins }
        }
        ServerMsg::Joined { id, session: s } => ServerMsg::Joined { id, session: session(&s) },
        ServerMsg::Event { seq, change: Change::SessionAdded(s) } => {
            ServerMsg::Event { seq, change: Change::SessionAdded(session(&s)) }
        }
        ServerMsg::Event { seq, change: Change::Member { session, member: m } } => {
            ServerMsg::Event { seq, change: Change::Member { session, member: member(&m) } }
        }
        ServerMsg::Event { seq, change: Change::Terminal { session, terminal: t } } => {
            ServerMsg::Event { seq, change: Change::Terminal { session, terminal: terminal(&t) } }
        }
        ServerMsg::Invites { id, invites } => ServerMsg::Invites { id, invites: invites.iter().map(invite).collect() },
        ServerMsg::Inviting { id, invite: i, code } => ServerMsg::Inviting { id, invite: invite(&i), code },
        ServerMsg::SessionHistory { id, entries, more } => ServerMsg::SessionHistory {
            id,
            entries: entries.into_iter().map(|e| HistoryEntry { what: happened(e.what, version), ..e }).collect(),
            more,
        },
        ServerMsg::HistoryAdded { session, entry } => {
            ServerMsg::HistoryAdded { session, entry: HistoryEntry { what: happened(entry.what, version), ..entry } }
        }
        ServerMsg::AskEnded { outcome: AskOutcome::TurnedDown { .. } } if version < TELLS_SINCE => {
            ServerMsg::AskEnded { outcome: AskOutcome::TurnedDown { by: None } }
        }
        ServerMsg::AskWithdrawn { by, outcome: AskOutcome::TurnedDown { .. } } if version < TELLS_SINCE => {
            ServerMsg::AskWithdrawn { by, outcome: AskOutcome::TurnedDown { by: None } }
        }
        other => other,
    }
}

/// `what` as a peer of `version` reads it: a terminal's start without
/// its conversation and folder before [`CONVERSATION_SINCE`].
fn happened(what: Happened, version: u32) -> Happened {
    match what {
        Happened::TerminalStarted { terminal, address, by, command, conversation, folder } => {
            let new = version >= CONVERSATION_SINCE;
            let (conversation, folder) = (conversation.filter(|_| new), folder.filter(|_| new));
            Happened::TerminalStarted { terminal, address, by, command, conversation, folder }
        }
        other => other,
    }
}

/// It holds a terminal's start, whose fields since
/// [`CONVERSATION_SINCE`] are left out for an older peer even when
/// `None`.
fn records_a_start(msg: &ServerMsg) -> bool {
    let start = |e: &HistoryEntry| matches!(e.what, Happened::TerminalStarted { .. });
    match msg {
        ServerMsg::SessionHistory { entries, .. } => entries.iter().any(start),
        ServerMsg::HistoryAdded { entry, .. } => start(entry),
        _ => false,
    }
}

/// It holds a terminal's listing, whose fields since
/// [`AGENT_LIST_SINCE`] are left out for an older peer even when
/// `None`.
fn lists_a_terminal(msg: &ServerMsg) -> bool {
    match msg {
        ServerMsg::Snapshot { sessions, .. } => sessions.iter().any(|s| !s.terminals.is_empty()),
        ServerMsg::Joined { session, .. } => !session.terminals.is_empty(),
        ServerMsg::Event { change: Change::SessionAdded(s), .. } => !s.terminals.is_empty(),
        ServerMsg::Event { change: Change::Terminal { .. }, .. } => true,
        _ => false,
    }
}

/// It holds a terminal's agent, whose seen turn ([`SEEN_SINCE`]) is
/// left out for an older peer even when 0.
fn lists_an_agent(msg: &ServerMsg) -> bool {
    let any = |ts: &[TerminalInfo]| ts.iter().any(|t| t.agent.is_some());
    match msg {
        ServerMsg::Snapshot { sessions, .. } => sessions.iter().any(|s| any(&s.terminals)),
        ServerMsg::Joined { session, .. } => any(&session.terminals),
        ServerMsg::Event { change: Change::SessionAdded(s), .. } => any(&s.terminals),
        ServerMsg::Event { change: Change::Terminal { terminal, .. }, .. } => terminal.agent.is_some(),
        _ => false,
    }
}

#[test]
fn a_letter_goes_in_a_machine_add_only_to_and_from_a_peer_of_chats_version_as_these_bytes() {
    let add = |let_in_by| ClientMsg::MachineAdd {
        id: 5,
        key: [1; 32],
        name: "s".into(),
        addresses: vec![],
        gives: Gives::Owner,
        let_in_by,
    };
    // `MachineAdd` (32), id 5, the key, name "s", no address, Owner (0).
    let before = [&[0, 32, 5][..], &[1; 32], &[1, b's', 0, 0]].concat();
    let older = CHAT_SINCE - 1;
    // An older daemon is never sent it, and an older client's is read
    // as naming no letter.
    assert_eq!(encode_client_on(0, &add(Some([2; 32])), older).unwrap(), before);
    assert_eq!(decode_client_on(&before, older).unwrap(), (0, add(None)));
    // From chat's version: appended.
    let named = [&before[..], &[1], &[2; 32]].concat();
    assert_eq!(encode_client_on(0, &add(Some([2; 32])), CHAT_SINCE).unwrap(), named);
    assert_eq!(decode_client_on(&named, CHAT_SINCE).unwrap(), (0, add(Some([2; 32]))));
}

/// Whether `msg` carries a machine, whose letters chat's version added.
fn lists_a_machine(msg: &ServerMsg) -> bool {
    match msg {
        ServerMsg::Machines { machines, .. } => !machines.is_empty(),
        ServerMsg::MachineAdded { .. } => true,
        _ => false,
    }
}

#[test]
fn when_a_machine_was_last_reached_goes_only_to_a_peer_of_the_version_that_added_it_as_these_bytes() {
    // `Machines` (36), id 74, one machine: its name, fingerprint, key,
    // one address, Owner (0), since 9, no refusal, no SSH address;
    // then from [`MACHINE_SEEN_SINCE`] how long ago it was last
    // reached: 2 days (172800 s, varint 128 198 10), or `None` (0).
    let msg = |seen_ago| ServerMsg::Machines { id: 74, machines: vec![a_machine(seen_ago)] };
    let mut machine = vec![5, b'b', b'u', b'i', b'l', b'd'];
    machine.extend(fp().0);
    machine.extend([5; 32]);
    machine.extend([1, 10]);
    machine.extend(b"build:4710");
    machine.extend([0, 9, 0, 0]);
    let listed = [&[0, 36, 74, 1][..], &machine].concat();
    // A peer of the version before, as this build has it.
    let older = MACHINE_SEEN_SINCE - 1;
    assert_eq!(daemon_version(PROTOCOL_VERSION, &without_machine_seen()), older);
    // To an older peer: left out, whatever it is, and read as `None`.
    for seen_ago in [Some(172_800), None] {
        assert_eq!(encode_server_on(0, &msg(seen_ago), older).unwrap(), listed);
        assert_eq!(encode_server_on(0, &msg(seen_ago), ORCHESTRATE_SINCE).unwrap(), listed);
    }
    assert_eq!(decode_server_on(&listed, older).unwrap(), (0, msg(None)));
    // From the version that added it: appended.
    let two_days = [&listed[..], &[1, 128, 198, 10]].concat();
    assert_eq!(encode_server_on(0, &msg(Some(172_800)), MACHINE_SEEN_SINCE).unwrap(), two_days);
    assert_eq!(encode_server_on(0, &msg(Some(172_800)), RELAY_SINCE - 1).unwrap(), two_days);
    // And from chat's version, after its home relay (none, 0), the
    // letters kept for it: none (0).
    let with_letters = [&two_days[..], &[0, 0]].concat();
    assert_eq!(encode_server_on(0, &msg(Some(172_800)), CHAT_SINCE).unwrap(), with_letters);
    assert_eq!(decode_server_on(&two_days, MACHINE_SEEN_SINCE).unwrap(), (0, msg(Some(172_800))));
    let never = [&listed[..], &[0]].concat();
    assert_eq!(encode_server_on(0, &msg(None), MACHINE_SEEN_SINCE).unwrap(), never);
    assert_eq!(decode_server_on(&never, MACHINE_SEEN_SINCE).unwrap(), (0, msg(None)));
    // `MachineAdded` (37) carries the machine the same way.
    let added = ServerMsg::MachineAdded { id: 75, machine: a_machine(Some(0)) };
    assert_eq!(encode_server_on(0, &added, older).unwrap(), [&[0, 37, 75][..], &machine].concat());
    assert_eq!(
        encode_server_on(0, &added, MACHINE_SEEN_SINCE).unwrap(),
        [&[0, 37, 75][..], &machine, &[1, 0]].concat()
    );
}

/// This build's capabilities but `"machine-seen"`: a daemon of the
/// version before [`MACHINE_SEEN_SINCE`].
fn without_machine_seen() -> Vec<String> {
    CAPABILITIES.iter().filter(|c| **c != "machine-seen").map(|c| c.to_string()).collect()
}

#[test]
fn every_other_daemon_message_is_the_same_to_every_version() {
    for (channel, msg) in every_server_msg() {
        let frame = encode_on(channel, &msg).unwrap();
        for version in [
            15,
            17,
            19,
            21,
            HISTORY_SINCE,
            AGENT_LIST_SINCE,
            SEEN_SINCE,
            ORCHESTRATE_SINCE,
            SHARED_SINCE,
            PRIVATE_MOVE_SINCE,
            MACHINE_SEEN_SINCE,
            CONVERSATION_SINCE - 1,
            RELAY_SINCE,
            PROTOCOL_VERSION,
        ] {
            // Never sent to a peer older than the version that added it.
            if msg.since() > version {
                continue;
            }
            let shaped = encode_server_on(channel, &msg, version).unwrap();
            // Types with fields from later versions are shaped even when
            // those fields are at their defaults.
            let later_fields = matches!(
                msg,
                ServerMsg::Presence(_)
                    | ServerMsg::Attached { .. }
                    | ServerMsg::AskEnded { outcome: AskOutcome::TurnedDown { .. } }
                    | ServerMsg::AskWithdrawn { outcome: AskOutcome::TurnedDown { .. }, .. }
            ) || (lists_a_terminal(&msg) && version < CONVERSATION_SINCE)
                || (records_a_start(&msg) && version < CONVERSATION_SINCE)
                || (lists_an_agent(&msg) && version < SEEN_SINCE)
                || (relay::tests::says_of_relays(&msg) && version < RELAY_SINCE)
                || (lists_a_machine(&msg) && version < CHAT_SINCE);
            if as_version(&msg, version) == msg && !later_fields {
                assert_eq!(shaped, frame, "version {version}: {msg:?}");
            }
            let (got_channel, got) = decode_server_on(&shaped, version).unwrap();
            assert_eq!(got_channel, channel);
            assert_eq!(got, as_version(&msg, version), "version {version}");
        }
    }
    assert!(decode_server_on(&[0x81, 0x02, 0], 17).is_err(), "a channel past the last is refused");
}

#[test]
fn version_20s_messages_are_never_for_an_older_peer_and_its_changes_come_last() {
    let variant = |frame: Vec<u8>| postcard::take_from_bytes::<u32>(&frame[1..]).unwrap().0;
    // Appended after every message version 19 has (`AskWithdrawn`, 54).
    let new = [
        ServerMsg::ControlMoved(ControlMove { from: None, to: None, how: ControlHow::Ended }),
        ServerMsg::Notice(Notice::InputTakenAgain),
        ServerMsg::Refused { id: 1, refusal: Refusal::NotNow { by: a_person("kai", false), seconds: 1 } },
        ServerMsg::InviteOver { how: InviteEnd::Expired },
    ];
    for (msg, n) in new.iter().zip(55..) {
        assert_eq!(variant(encode_on(2, msg).unwrap()), n, "{msg:?}");
        assert_eq!(msg.since(), TELLS_SINCE);
    }
    assert_eq!(variant(encode_on(2, &ServerMsg::AskWithdrawn { by: 1, outcome: AskOutcome::Ended }).unwrap()), 54);
    assert_eq!(variant(encode_on(2, &ClientMsg::HandBack { id: 1 }).unwrap()), 60, "after MemberRole (59)");
    // The changes come after `Machines` (8).
    let change = |c: Change| {
        let frame = encode_on(0, &ServerMsg::Event { seq: 1, change: c }).unwrap();
        frame[3]
    };
    assert_eq!(change(Change::Machines), 8);
    assert_eq!(change(Change::Role { session: 1, role: Role::Viewer }), 9);
    assert_eq!(
        ServerMsg::Event { seq: 1, change: Change::Role { session: 1, role: Role::Viewer } }.since(),
        TELLS_SINCE
    );
    assert_eq!(variant(encode_on(0, &ServerMsg::AccessChanged).unwrap()), 59, "unnumbered: no event");
    assert_eq!(ServerMsg::Event { seq: 1, change: Change::Machines }.since(), 14);
}

#[test]
fn version_22_appends_the_session_history_and_its_messages_are_never_for_an_older_peer() {
    let variant = |frame: Vec<u8>| postcard::take_from_bytes::<u32>(&frame[1..]).unwrap().0;
    // After every message version 21 has: `HandBack` (60) of the
    // client's, `AgentStatus` (60) of the daemon's.
    let asks = [
        ClientMsg::SessionHistory { id: 1, session: "api".into(), before: None, limit: 1 },
        ClientMsg::SessionsEnded { id: 1 },
    ];
    for (msg, n) in asks.iter().zip(61..) {
        assert_eq!(variant(encode_on(0, msg).unwrap()), n, "{msg:?}");
        assert!(msg.is_request());
    }
    let agent = AgentStatus { state: None, needs: None, app: None, turn: 0, live: false };
    assert_eq!(variant(encode_on(1, &ServerMsg::AgentStatus(agent)).unwrap()), 60);
    let entry = every_history_entry().remove(1);
    let answers = [
        ServerMsg::SessionHistory { id: 1, entries: vec![], more: false },
        ServerMsg::SessionsEnded { id: 1, sessions: vec![] },
        ServerMsg::HistoryAdded { session: 7, entry },
    ];
    for (msg, n) in answers.iter().zip(61..) {
        assert_eq!(variant(encode_on(0, msg).unwrap()), n, "{msg:?}");
        assert_eq!(msg.since(), HISTORY_SINCE);
    }
    // A new entry is no event: unnumbered, no id, and the changes end
    // with `Role` (9), as in 21.
    assert_eq!(answers[2].id(), None);
    let role = ServerMsg::Event { seq: 1, change: Change::Role { session: 1, role: Role::Viewer } };
    assert_eq!(encode_on(0, &role).unwrap()[3], 9);
}

#[test]
fn attached_carries_the_terminals_id_from_22_in_the_other_sides_shape() {
    // Channel 1, `Attached` (10), id 5, "a/1", 80 × 24, the screen
    // (one byte, `$`), then from 22 the terminal's id (Some(0x105): 1,
    // 133, 2).
    let tag = encode_on(1, &ServerMsg::Output(Bytes::new())).unwrap()[1] - 1;
    let msg = ServerMsg::Attached {
        id: 5,
        terminal: "a/1".into(),
        cols: 80,
        rows: 24,
        screen: Bytes::from_static(b"$"),
        terminal_id: Some(0x105),
    };
    let to21 = [1, tag, 5, 3, 97, 47, 49, 80, 24, 1, 36];
    let to22 = [1, tag, 5, 3, 97, 47, 49, 80, 24, 1, 36, 1, 133, 2];
    assert_eq!(encode_server_on(1, &msg, 21).unwrap(), to21);
    assert_eq!(encode_server_on(1, &msg, 15).unwrap(), to21);
    assert_eq!(encode_server_on(1, &msg, 22).unwrap(), to22);
    match decode_server_on(&to21, 21).unwrap() {
        (1, ServerMsg::Attached { terminal_id, terminal, .. }) => {
            assert_eq!((terminal_id, terminal.as_str()), (None, "a/1"), "an older daemon names only the address");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(decode_server_on(&to22, 22).unwrap(), (1, msg));
}

#[test]
fn presence_members_and_invites_in_the_shapes_of_19_and_20_are_these_bytes() {
    // A presence: channel 2, `Presence`'s number (13), one member (id 3,
    // "m3", no fingerprint, Editor, watching, driving, looking, asking,
    // then from 20 `you` and `ask_order`), no driver, 80 × 24.
    let p = Presence {
        members: vec![Present {
            id: 3,
            name: "m3".into(),
            fingerprint: None,
            role: Role::Editor,
            watching: true,
            driving: false,
            looking: true,
            asking: true,
            you: true,
            ask_order: Some(2),
        }],
        driver: None,
        cols: 80,
        rows: 24,
    };
    let msg = ServerMsg::Presence(p.clone());
    let to19 = [2, 13, 1, 3, 2, 109, 51, 0, 1, 1, 0, 1, 1, 0, 80, 24];
    let to20 = [2, 13, 1, 3, 2, 109, 51, 0, 1, 1, 0, 1, 1, 1, 1, 2, 0, 80, 24];
    assert_eq!(encode_server_on(2, &msg, 19).unwrap(), to19);
    assert_eq!(encode_server_on(2, &msg, 18).unwrap(), to19);
    assert_eq!(encode_server_on(2, &msg, 20).unwrap(), to20);
    assert_eq!(old_presence_frame(2, &p, 19), to19, "as a daemon of 19 wrote it");
    let read = |frame: &[u8], v| match decode_server_on(frame, v).unwrap() {
        (2, ServerMsg::Presence(p)) => p.members[0].clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!((read(&to19, 19).you, read(&to19, 19).ask_order, read(&to19, 19).asking), (false, None, true));
    assert_eq!(read(&to20, 20), p.members[0]);

    // A member in an event: channel 0, `Event` (2), seq 1, `Member`
    // (2), session 7, the member (id 3, "kai", no fingerprint, Owner, no
    // terminals, then from 20 `you`).
    let m = MemberInfo {
        id: 3,
        name: "kai".into(),
        fingerprint: None,
        role: Role::Owner,
        watching: vec![],
        driving: vec![],
        you: true,
    };
    let msg = ServerMsg::Event { seq: 1, change: Change::Member { session: 7, member: m.clone() } };
    let to19 = [0, 2, 1, 2, 7, 3, 3, 107, 97, 105, 0, 2, 0, 0];
    let to20 = [0, 2, 1, 2, 7, 3, 3, 107, 97, 105, 0, 2, 0, 0, 1];
    assert_eq!(encode_server_on(0, &msg, 19).unwrap(), to19);
    assert_eq!(encode_server_on(0, &msg, 20).unwrap(), to20);
    let read = |frame: &[u8], v| match decode_server_on(frame, v).unwrap() {
        (0, ServerMsg::Event { change: Change::Member { member, .. }, .. }) => member,
        other => panic!("{other:?}"),
    };
    assert!(!read(&to19, 19).you);
    assert_eq!(read(&to20, 20), m);

    // A session in a snapshot: its members, terminals and structure,
    // then from 20 the subscriber's role (Some(Viewer): 1, 0).
    let s = SessionInfo {
        id: 7,
        name: "api".into(),
        members: vec![],
        terminals: vec![],
        structure: Structure::default(),
        role: Some(Role::Viewer),
        shared: false,
    };
    let msg = ServerMsg::Snapshot { id: None, epoch: 1, seq: 2, sessions: vec![s.clone()], pins: None };
    let to19 = [0, 0, 0, 1, 2, 1, 7, 3, 97, 112, 105, 0, 0, 0, 0, 0];
    let to20 = [0, 0, 0, 1, 2, 1, 7, 3, 97, 112, 105, 0, 0, 0, 0, 1, 0, 0];
    assert_eq!(encode_server_on(0, &msg, 19).unwrap(), to19);
    assert_eq!(encode_server_on(0, &msg, 20).unwrap(), to20);
    match decode_server_on(&to19, 19).unwrap() {
        (0, ServerMsg::Snapshot { sessions, .. }) => assert_eq!(sessions[0].role, None),
        other => panic!("{other:?}"),
    }
    assert_eq!(decode_server_on(&to20, 20).unwrap(), (0, msg));

    // "Not now" told to the asker: channel 2, `AskEnded`, `TurnedDown`
    // (1), then from 20 who said it (Some, the person: "kai", no
    // fingerprint, not you).
    let tag = encode_on(2, &ServerMsg::AskEnded { outcome: AskOutcome::Handed }).unwrap()[1];
    let msg = ServerMsg::AskEnded {
        outcome: AskOutcome::TurnedDown { by: Some(Person { name: "kai".into(), fingerprint: None, you: false }) },
    };
    let to19 = [2, tag, 1];
    let to20 = [2, tag, 1, 1, 3, 107, 97, 105, 0, 0];
    assert_eq!(encode_server_on(2, &msg, 19).unwrap(), to19);
    assert_eq!(encode_server_on(2, &msg, 18).unwrap(), to19);
    assert_eq!(encode_server_on(2, &msg, 20).unwrap(), to20);
    assert_eq!(
        decode_server_on(&to19, 19).unwrap(),
        (2, ServerMsg::AskEnded { outcome: AskOutcome::TurnedDown { by: None } })
    );
    assert_eq!(decode_server_on(&to20, 20).unwrap(), (2, msg));

    // Lowered by an owner not in the session: channel 2, `ControlMoved`
    // (55), from kai (Some: "kai", no fingerprint, not you), to nobody
    // (0), `Lowered` (7), no `by` (0), by an owner (1). Only ever to a
    // peer of 20 (`ControlMoved` is 20's).
    let lowered = ServerMsg::ControlMoved(ControlMove {
        from: Some(Person { name: "kai".into(), fingerprint: None, you: false }),
        to: None,
        how: ControlHow::Lowered { by: None, owner: true },
    });
    let bytes = [2, 55, 1, 3, 107, 97, 105, 0, 0, 0, 7, 0, 1];
    assert_eq!(encode_server_on(2, &lowered, 20).unwrap(), bytes);
    assert_eq!(decode_server_on(&bytes, 20).unwrap(), (2, lowered.clone()));
    assert_eq!(lowered.since(), TELLS_SINCE);

    // An invite: then from 20 its seconds left (Some(599): 1, 215, 4).
    let i = an_invite();
    let msg = ServerMsg::Invites { id: 1, invites: vec![i.clone()] };
    let to19 = encode_server_on(0, &msg, 19).unwrap();
    let to20 = encode_server_on(0, &msg, 20).unwrap();
    assert_eq!(to20.len(), to19.len() + 3);
    assert_eq!(&to20[..to19.len()], &to19[..], "20 appends, at the end");
    assert_eq!(&to20[to19.len()..], [1, 215, 4]);
    match decode_server_on(&to19, 19).unwrap() {
        (0, ServerMsg::Invites { invites, .. }) => assert_eq!(invites[0].expires_in, None),
        other => panic!("{other:?}"),
    }
    assert_eq!(decode_server_on(&to20, 20).unwrap(), (0, msg));
}

#[test]
fn a_terminals_agent_and_starter_go_only_to_a_peer_of_the_version_that_added_them_as_these_bytes() {
    // A terminal in an event: channel 0, `Event` (2), seq 1, `Terminal`
    // (4), session 7, then the terminal: id 5, number 2, no name, "sh",
    // no folder or title, 80 × 24, Running, not approximate, no cap
    // hit, not kept, no program; from [`AGENT_LIST_SINCE`] who started
    // it (Some: "kai", no fingerprint, you) and its agent (Some:
    // Blocked (3), needs Some(Permission (0)), app Some("x"), no title,
    // msg Some("go?"), progress Some(40), turn 2, since 61).
    let t = TerminalInfo {
        id: 5,
        number: 2,
        name: None,
        command: "sh".into(),
        folder: None,
        title: None,
        cols: 80,
        rows: 24,
        state: TerminalState::Running,
        approximate: false,
        cap_hit: false,
        keep: false,
        program: None,
        started_by: Some(Person { name: "kai".into(), fingerprint: None, you: true }),
        agent: Some(AgentInfo {
            state: AgentState::Blocked,
            needs: Some(AgentNeeds::Permission),
            app: Some("x".into()),
            title: None,
            msg: Some("go?".into()),
            progress: Some(40),
            turn: 2,
            since: 61,
            // Not seen: what a peer of [`AGENT_LIST_SINCE`] reads.
            seen: 0,
            asked_at: None,
            moved_since_asked: false,
        }),
        parent: None,
        conversation: None,
    };
    let msg = ServerMsg::Event { seq: 1, change: Change::Terminal { session: 7, terminal: t.clone() } };
    let before = [0, 2, 1, 4, 7, 5, 2, 0, 2, 115, 104, 0, 0, 80, 24, 0, 0, 0, 0, 0];
    let appended = [1, 3, 107, 97, 105, 0, 1, 1, 3, 1, 0, 1, 1, 120, 0, 1, 3, 103, 111, 63, 1, 40, 2, 61];
    let since = [&before[..], &appended[..]].concat();
    for older in [AGENT_STATUS_SINCE, AGENT_LIST_SINCE - 1] {
        assert_eq!(encode_server_on(0, &msg, older).unwrap(), before, "to {older}");
        match decode_server_on(&before, older).unwrap() {
            (0, ServerMsg::Event { change: Change::Terminal { terminal, .. }, .. }) => {
                assert_eq!((terminal.started_by, terminal.agent), (None, None));
            }
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(encode_server_on(0, &msg, AGENT_LIST_SINCE).unwrap(), since);
    // From [`SEEN_SINCE`] the agent ends with this person's seen turn.
    assert_eq!(encode_server_on(0, &msg, SEEN_SINCE).unwrap(), [&since[..], &[0]].concat());
    assert_eq!(decode_server_on(&since, AGENT_LIST_SINCE).unwrap(), (0, msg.clone()));
    // With neither: two `None`s from that version on.
    let plain = TerminalInfo { started_by: None, agent: None, ..t.clone() };
    let msg = ServerMsg::Event { seq: 1, change: Change::Terminal { session: 7, terminal: plain } };
    assert_eq!(encode_server_on(0, &msg, AGENT_LIST_SINCE - 1).unwrap(), before);
    assert_eq!(encode_server_on(0, &msg, AGENT_LIST_SINCE).unwrap(), [&before[..], &[0, 0]].concat());

    // From [`ORCHESTRATE_SINCE`] the agent ends, after
    // its seen turn (0), with the turn it was last asked at (Some(1):
    // 1, 1) and whether it moved since (true: 1), and the terminal with
    // its parent (Some(9): 1, 9); a peer of 23 or 24 is sent none of
    // them, and reads `None` for both.
    let asked = AgentInfo { asked_at: Some(1), moved_since_asked: true, ..t.agent.clone().unwrap() };
    let helper = TerminalInfo { agent: Some(asked), parent: Some(9), ..t };
    let msg = ServerMsg::Event { seq: 1, change: Change::Terminal { session: 7, terminal: helper.clone() } };
    let to24 = [&since[..], &[0]].concat();
    let to25 = [&to24[..], &[1, 1, 1], &[1, 9]].concat();
    assert_eq!(encode_server_on(0, &msg, AGENT_LIST_SINCE).unwrap(), since, "a peer of 23 reads it as 23 wrote it");
    assert_eq!(encode_server_on(0, &msg, SEEN_SINCE).unwrap(), to24, "and one of 24 as 24 wrote it");
    const { assert!(SEEN_SINCE < ORCHESTRATE_SINCE, "25 is built on 24") };
    assert_eq!(encode_server_on(0, &msg, ORCHESTRATE_SINCE).unwrap(), to25);
    assert_eq!(encode_server_on(0, &msg, CONVERSATION_SINCE - 1).unwrap(), to25);
    // From [`CONVERSATION_SINCE`], no conversation (None: 0) after it.
    assert_eq!(encode_server_on(0, &msg, CONVERSATION_SINCE).unwrap(), [&to25[..], &[0]].concat());
    assert_eq!(decode_server_on(&to25, ORCHESTRATE_SINCE).unwrap(), (0, msg));
    for (bytes, older) in [(&since, AGENT_LIST_SINCE), (&to24, SEEN_SINCE)] {
        match decode_server_on(bytes, older).unwrap() {
            (0, ServerMsg::Event { change: Change::Terminal { terminal, .. }, .. }) => {
                assert_eq!((terminal.parent, terminal.agent.and_then(|a| a.asked_at)), (None, None));
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn orchestrations_messages_come_after_every_other_and_only_for_a_peer_of_their_version() {
    let variant = |frame: Vec<u8>| postcard::take_from_bytes::<u32>(&frame[1..]).unwrap().0;
    // Requests after `Seen` (63).
    let asks = [
        ClientMsg::Run { id: 1, name: None, command: vec!["sh".into()], cwd: None, outlive: false },
        ClientMsg::Send { id: 1, terminal: "a/1".into(), text: "x".into(), enter: true },
        ClientMsg::Keys { id: 1, terminal: "a/1".into(), keys: vec![] },
        ClientMsg::Read { id: 1, terminal: "a/1".into(), history: 0 },
        ClientMsg::Caller { id: 1 },
    ];
    for (msg, n) in asks.iter().zip(64..) {
        assert_eq!(variant(encode_on(0, msg).unwrap()), n, "{msg:?}");
        assert!(msg.is_request());
    }
    // Answers after the session history's `HistoryAdded` (63).
    let placed = Placed { id: 1, address: "a/1".into() };
    let text = ScreenText {
        lines: vec![],
        history: vec![],
        cursor: (0, 0),
        cols: 1,
        rows: 1,
        title: None,
        folder: None,
        alternate: false,
        agent: None,
    };
    let answers = [
        ServerMsg::Ran { id: 1, helper: placed.clone(), parent: placed.clone() },
        ServerMsg::Text { id: 1, text },
        ServerMsg::Caller { id: 1, caller: None },
    ];
    for (msg, n) in answers.iter().zip(64..) {
        assert_eq!(variant(encode_on(0, msg).unwrap()), n, "{msg:?}");
        assert_eq!(msg.since(), ORCHESTRATE_SINCE);
    }
    // Refusals after `NotNow` (0), each only for a peer of 25; `NotNow`
    // still for 20's.
    let refused = |refusal| ServerMsg::Refused { id: 1, refusal };
    assert_eq!(refused(Refusal::NotNow { by: a_person("kai", false), seconds: 1 }).since(), TELLS_SINCE);
    let driven = refused(Refusal::DrivenBy { by: a_person("kai", false) });
    assert_eq!(driven.since(), ORCHESTRATE_SINCE);
    // Channel 0, `Refused` (57), id 1, `DrivenBy` (3), "kai", its
    // fingerprint (Some, its 8 bytes), not you.
    let bytes = [0, 57, 1, 3, 3, 107, 97, 105, 1, 79, 44, 145, 208, 119, 171, 169, 30, 0];
    assert_eq!(encode_server_on(0, &driven, ORCHESTRATE_SINCE).unwrap(), bytes);
    assert_eq!(decode_server_on(&bytes, ORCHESTRATE_SINCE).unwrap(), (0, driven));
    assert_eq!(encode_on(0, &refused(Refusal::TooManyHelpers { most: 32 })).unwrap(), [0, 57, 1, 8, 32]);
    // Its history entries come after `SessionEnded` (13), only for a
    // peer of 25: an entry of 22's still for 22's.
    let kai = a_person("kai", false);
    let typed = Happened::TypedInto {
        terminal: 2,
        address: "a/2".into(),
        by: kai.clone(),
        from: None,
        from_address: None,
        times: 12,
        last: 9,
    };
    let helper = Happened::HelperStarted {
        terminal: 2,
        address: "a/t".into(),
        parent: 1,
        parent_address: "a/1".into(),
        by: kai,
    };
    for (what, n) in [(helper, 14u8), (typed, 15), (Happened::TypingDropped { entries: 3 }, 16)] {
        assert_eq!(what.since(), ORCHESTRATE_SINCE);
        let added = ServerMsg::HistoryAdded { session: 7, entry: HistoryEntry { number: 1, at: 2, what } };
        assert_eq!(added.since(), ORCHESTRATE_SINCE);
        assert_eq!(encode_on(0, &added).unwrap()[5], n, "{added:?}");
    }
    let ended =
        ServerMsg::HistoryAdded { session: 7, entry: HistoryEntry { number: 1, at: 2, what: Happened::SessionEnded } };
    assert_eq!(ended.since(), HISTORY_SINCE);
}

#[test]
fn the_reachs_kind_comes_after_every_other_client_message_as_these_bytes() {
    // The request after `MovePrivate`
    // (69), sent only to a daemon that says "reach-kind".
    let ask = ClientMsg::ReachedMachine { id: 1, key: [7; 32], kind: ReachKind::Ended };
    assert!(ask.is_request() && ask.id() == Some(1));
    // Channel 0, `ReachedMachine` (70), id 1, the key's 32 bytes, `Ended` (2).
    let mut bytes = vec![0, 70, 1];
    bytes.extend([7; 32]);
    bytes.push(2);
    assert_eq!(encode_on(0, &ask).unwrap(), bytes);
    assert_eq!(decode_on::<ClientMsg>(&bytes).unwrap(), (0, ask));
    assert!(CAPABILITIES.contains(&"reach-kind"));
}

#[test]
fn a_daemon_that_says_restarting_as_it_closes_says_it_can() {
    // Nothing new in any message, so
    // the capability and the version are all there is here.
    assert!(CAPABILITIES.contains(&"restarting"));
    let all: Vec<String> = CAPABILITIES.iter().map(|c| c.to_string()).collect();
    assert_eq!(daemon_version(RESTARTING_SINCE, &all), RESTARTING_SINCE);
}

#[test]
fn the_worktree_messages_come_after_every_other_and_only_for_a_peer_of_their_version_as_these_bytes() {
    // The two requests after `WatchNearby` (71), sent
    // only to a daemon that says "worktrees".
    let list = ClientMsg::Worktrees { id: 1 };
    assert!(list.is_request() && list.id() == Some(1));
    // Channel 0, `Worktrees` (72), id 1.
    assert_eq!(encode_on(0, &list).unwrap(), [0, 72, 1]);
    assert_eq!(decode_on::<ClientMsg>(&[0, 72, 1]).unwrap(), (0, list));
    let remove = ClientMsg::RemoveWorktree { id: 2, path: "/w".into(), force: true, delete_branch: false };
    assert!(remove.is_request() && remove.id() == Some(2));
    // Channel 0, `RemoveWorktree` (73), id 2, "/w", forced, the branch left.
    let bytes = [0, 73, 2, 2, b'/', b'w', 1, 0];
    assert_eq!(encode_on(0, &remove).unwrap(), bytes);
    assert_eq!(decode_on::<ClientMsg>(&bytes).unwrap(), (0, remove));

    // Their answers, after `Release` (73), on channel 0.
    let worktree = Worktree {
        path: "/w".into(),
        main: false,
        head: Head::Branch("f".into()),
        locked: true,
        gone: false,
        made_at: Some(5),
        state: WorktreeState::Read(WorktreeFacts {
            last_commit_at: None,
            compared_with: ComparedWith::MergeBase {
                branch: "m".into(),
                commit: "b".into(),
                counts: AgainstDefault { ahead: 1, behind: 2, files_changed: 3, insertions: 4, deletions: 5 },
            },
            uncommitted: 6,
        }),
        terminals: vec![7],
        size: None,
    };
    let compared = |path: &str, compared_with| Worktree {
        path: path.into(),
        main: false,
        head: Head::Branch("f".into()),
        locked: false,
        gone: false,
        made_at: None,
        state: WorktreeState::Read(WorktreeFacts { last_commit_at: None, compared_with, uncommitted: 0 }),
        terminals: vec![],
        size: None,
    };
    let unreadable = Worktree {
        path: "/u".into(),
        main: true,
        head: Head::Detached("c".into()),
        locked: false,
        gone: false,
        made_at: None,
        state: WorktreeState::Unreadable { reason: "no".into() },
        terminals: vec![],
        size: None,
    };
    let repository = Repository {
        path: "/r".into(),
        bare: true,
        default_branch: Some("m".into()),
        worktrees: vec![
            worktree,
            compared("/h", ComparedWith::Head),
            compared("/n", ComparedWith::Nothing),
            unreadable,
        ],
    };
    let listed = ServerMsg::WorktreeList {
        id: 1,
        searched_at: 9,
        cut: true,
        now: 10,
        generation: 11,
        repositories: vec![repository],
    };
    // As a peer of 34 is sent it, byte for byte what 34 always sent:
    // channel 0, `WorktreeList` (74), id 1, searched at 9, cut, now
    // 10, generation 11, one repository: "/r", bare, its default
    // branch "m", four worktrees. "/w", linked, on branch (0) "f",
    // locked, not gone, made at 5, read (0): no commit, compared with
    // the merge base (0) with "m", "b": 1 ahead, 2 behind, 3 files,
    // +4, -5; 6 uncommitted; terminal 7. "/h" and "/n", linked, on
    // "f", neither locked nor gone, no made time, read: no commit,
    // compared with its own commit (1) and with nothing (2), 0
    // uncommitted, no terminals. "/u", main, detached (1) at "c", not
    // locked, not gone, no made time, unreadable (1): "no"; no
    // terminals.
    let mut bytes = vec![0, 74, 1, 9, 1, 10, 11, 1];
    bytes.extend([2, b'/', b'r', 1, 1, 1, b'm', 4]);
    bytes.extend([2, b'/', b'w', 0, 0, 1, b'f', 1, 0, 1, 5, 0, 0]);
    bytes.extend([0, 1, b'm', 1, b'b', 1, 2, 3, 4, 5, 6, 1, 7]);
    bytes.extend([2, b'/', b'h', 0, 0, 1, b'f', 0, 0, 0, 0, 0, 1, 0, 0]);
    bytes.extend([2, b'/', b'n', 0, 0, 1, b'f', 0, 0, 0, 0, 0, 2, 0, 0]);
    bytes.extend([2, b'/', b'u', 1, 1, 1, b'c', 0, 0, 0, 1, 2, b'n', b'o', 0]);
    assert_eq!(encode_server_on(0, &listed, WORKTREES_SINCE).unwrap(), bytes);
    assert_eq!(decode_server_on(&bytes, WORKTREES_SINCE).unwrap(), (0, listed.clone()));
    let removed =
        ServerMsg::WorktreeRemoved { id: 2, branch: BranchOutcome::Deleted { branch: "f".into() }, generation: 12 };
    // Channel 0, `WorktreeRemoved` (75), id 2, its branch deleted (1),
    // "f", generation 12.
    assert_eq!(encode_on(0, &removed).unwrap(), [0, 75, 2, 1, 1, b'f', 12]);
    for (id, msg) in [(1, listed), (2, removed)] {
        assert_eq!(msg.since(), WORKTREES_SINCE, "{msg:?}");
        assert_eq!(msg.id(), Some(id), "{msg:?}");
        let frame = encode_on(0, &msg).unwrap();
        assert_eq!(decode_on::<ServerMsg>(&frame).unwrap(), (0, msg.clone()));
    }
    assert!(CAPABILITIES.contains(&"worktrees"));
}

#[test]
fn the_nearby_watchs_messages_come_after_every_other_and_only_for_a_peer_of_their_version_as_these_bytes() {
    // The request after
    // `ReachedMachine` (70), sent only to a daemon that says
    // "nearby-pushed".
    let ask = ClientMsg::WatchNearby { id: 1 };
    assert!(ask.is_request() && ask.id() == Some(1));
    // Channel 0, `WatchNearby` (71), id 1.
    assert_eq!(encode_on(0, &ask).unwrap(), [0, 71, 1]);
    assert_eq!(decode_on::<ClientMsg>(&[0, 71, 1]).unwrap(), (0, ask));

    // Its answer and what it tells, after `TakenPrivate` (68), on the
    // watch's channel.
    let watching = ServerMsg::WatchingNearby { id: 1 };
    assert_eq!(watching.id(), Some(1));
    // Channel 4, `WatchingNearby` (69), id 1.
    assert_eq!(encode_on(4, &watching).unwrap(), [4, 69, 1]);
    let studio = NearbyMachine {
        name: "studio".into(),
        fingerprint: Fingerprint([0x4f, 0x2c, 0x91, 0xd0, 0x77, 0xab, 0xa9, 0x1e]),
        addresses: vec!["10.0.0.4:4710".into()],
        tag: None,
    };
    let found = ServerMsg::NearbyFound(studio.clone());
    // Channel 4, `NearbyFound` (70), "studio", its fingerprint's 8
    // bytes, one address, no tag.
    let mut bytes = vec![4, 70, 6];
    bytes.extend(b"studio");
    bytes.extend([0x4f, 0x2c, 0x91, 0xd0, 0x77, 0xab, 0xa9, 0x1e]);
    bytes.extend([1, 13]);
    bytes.extend(b"10.0.0.4:4710");
    bytes.push(0);
    assert_eq!(encode_on(4, &found).unwrap(), bytes);
    let gone = ServerMsg::NearbyGone { fingerprint: studio.fingerprint };
    // Channel 4, `NearbyGone` (71), the fingerprint's 8 bytes.
    assert_eq!(encode_on(4, &gone).unwrap(), [4, 71, 0x4f, 0x2c, 0x91, 0xd0, 0x77, 0xab, 0xa9, 0x1e]);
    let ended = ServerMsg::NearbyEnded { why: "gone".into() };
    // Channel 4, `NearbyEnded` (72), "gone".
    assert_eq!(encode_on(4, &ended).unwrap(), [4, 72, 4, b'g', b'o', b'n', b'e']);
    for msg in [watching, found, gone, ended] {
        assert_eq!(msg.since(), NEARBY_PUSHED_SINCE, "{msg:?}");
        let frame = encode_on(4, &msg).unwrap();
        assert_eq!(decode_on::<ServerMsg>(&frame).unwrap(), (4, msg.clone()));
    }
    assert!(CAPABILITIES.contains(&"nearby-pushed"));
}

#[test]
fn the_private_moves_messages_come_after_every_other_and_only_for_a_peer_of_their_version_as_these_bytes() {
    let variant = |frame: Vec<u8>| postcard::take_from_bytes::<u32>(&frame[1..]).unwrap().0;
    // The request after orchestration's `Caller` (68).
    let ask = ClientMsg::MovePrivate { id: 1, terminal: "a/3".into() };
    assert!(ask.is_request() && ask.id() == Some(1));
    // Channel 0, `MovePrivate` (69), id 1, "a/3".
    assert_eq!(encode_on(0, &ask).unwrap(), [0, 69, 1, 3, 97, 47, 51]);
    // Its answer and the channel's news after orchestration's `Caller`
    // (66), each only for a peer of 27.
    let answer = ServerMsg::MovedPrivate { id: 1, session: 8, terminal: "a-2/3".into() };
    assert_eq!(encode_on(0, &answer).unwrap(), [0, 67, 1, 8, 5, 97, 45, 50, 47, 51]);
    let taken = ServerMsg::TakenPrivate { by: a_person("kai", false) };
    // Channel 3, `TakenPrivate` (68), "kai", its fingerprint (Some, its
    // 8 bytes), not you.
    let bytes = [3, 68, 3, 107, 97, 105, 1, 79, 44, 145, 208, 119, 171, 169, 30, 0];
    assert_eq!(encode_server_on(3, &taken, PRIVATE_MOVE_SINCE).unwrap(), bytes);
    assert_eq!(decode_server_on(&bytes, PRIVATE_MOVE_SINCE).unwrap(), (3, taken.clone()));
    for msg in [&answer, &taken] {
        assert_eq!(msg.since(), PRIVATE_MOVE_SINCE, "{msg:?}");
    }
    assert_eq!(variant(encode_on(0, &answer).unwrap()), 67);
    // The change after 26's `Shared` (10), in an event only for a peer
    // of 27; the change it stands in for, for every version.
    let change = Change::TakenPrivate { session: 7, terminal: 5, by: a_person("kai", false), to: None };
    let event = ServerMsg::Event { seq: 2, change: change.clone() };
    assert_eq!(event.since(), PRIVATE_MOVE_SINCE);
    // Channel 0, `Event` (2), seq 2, `TakenPrivate` (11), session 7, terminal 5.
    assert_eq!(&encode_on(0, &event).unwrap()[..6], [0, 2, 2, 11, 7, 5]);
    assert_eq!(Change::TerminalRemoved { session: 7, terminal: 5 }.since(), 0);
    assert_eq!(change.session(), Some(7));
    let mut sessions = vec![session()];
    let had = sessions[0].terminals.len();
    let gone = sessions[0].terminals[0].id;
    Change::TakenPrivate { session: sessions[0].id, terminal: gone, by: a_person("kai", false), to: Some(8) }
        .apply(&mut sessions);
    assert_eq!(sessions[0].terminals.len(), had - 1, "it leaves its session's listing, as a removal does");
    // Its history entry after `TypingDropped` (16), only for a peer of 27.
    let what =
        Happened::TakenPrivate { terminal: 5, address: "a/3".into(), to: "a-2/3".into(), by: a_person("kai", true) };
    assert_eq!(what.since(), PRIVATE_MOVE_SINCE);
    let added = ServerMsg::HistoryAdded { session: 7, entry: HistoryEntry { number: 1, at: 2, what } };
    assert_eq!(added.since(), PRIVATE_MOVE_SINCE);
    assert_eq!(encode_on(0, &added).unwrap()[5], 17, "{added:?}");
    // Control ending with it after `Ended` (8), only for a peer of 27,
    // in news and in the history alike.
    let moved = ControlMove {
        from: Some(a_person("kai", false)),
        to: None,
        how: ControlHow::TakenPrivate { by: a_person("alice", false) },
    };
    let news = ServerMsg::ControlMoved(moved.clone());
    assert_eq!(news.since(), PRIVATE_MOVE_SINCE);
    // Channel 2, `ControlMoved` (55), from kai (14 bytes), to nobody, then how.
    assert_eq!(encode_on(2, &news).unwrap()[18], 9, "{news:?}");
    let ended = ControlMove { how: ControlHow::Ended, ..moved.clone() };
    assert_eq!(ServerMsg::ControlMoved(ended.clone()).since(), TELLS_SINCE);
    let recorded = Happened::Control { terminal: 5, address: "a/3".into(), moved };
    assert_eq!(recorded.since(), PRIVATE_MOVE_SINCE);
    assert_eq!(Happened::Control { terminal: 5, address: "a/3".into(), moved: ended }.since(), HISTORY_SINCE);
    assert!(CAPABILITIES.contains(&"private-move"));
}

#[test]
fn a_persons_seen_turn_goes_only_to_a_peer_of_the_version_that_added_it_as_these_bytes() {
    // The same terminal: its agent (Working (1), no needs, no app,
    // title or msg, no progress, turn 3, since 9), then from
    // [`SEEN_SINCE`] the turn this person has seen (2).
    let t = TerminalInfo {
        id: 5,
        number: 2,
        name: None,
        command: "sh".into(),
        folder: None,
        title: None,
        cols: 80,
        rows: 24,
        state: TerminalState::Running,
        approximate: false,
        cap_hit: false,
        keep: false,
        program: None,
        started_by: None,
        agent: Some(AgentInfo {
            state: AgentState::Working,
            needs: None,
            app: None,
            title: None,
            msg: None,
            progress: None,
            turn: 3,
            since: 9,
            seen: 2,
            asked_at: None,
            moved_since_asked: false,
        }),
        parent: None,
        conversation: None,
    };
    let msg = ServerMsg::Event { seq: 1, change: Change::Terminal { session: 7, terminal: t.clone() } };
    let terminal = [0, 2, 1, 4, 7, 5, 2, 0, 2, 115, 104, 0, 0, 80, 24, 0, 0, 0, 0, 0, 0];
    let agent = [1, 1, 0, 0, 0, 0, 0, 3, 9];
    let listed = [&terminal[..], &agent[..]].concat();
    // To a peer of the version before: no seen, and read as 0.
    let older = SEEN_SINCE - 1;
    assert_eq!(encode_server_on(0, &msg, older).unwrap(), listed);
    match decode_server_on(&listed, older).unwrap() {
        (0, ServerMsg::Event { change: Change::Terminal { terminal, .. }, .. }) => {
            assert_eq!(terminal.agent.map(|a| (a.turn, a.seen)), Some((3, 0)));
        }
        other => panic!("{other:?}"),
    }
    let with_seen = [&listed[..], &[2]].concat();
    assert_eq!(encode_server_on(0, &msg, SEEN_SINCE).unwrap(), with_seen);
    // From 25, after it: never asked (None: 0), not
    // moved (0), no parent (None: 0).
    assert_eq!(encode_server_on(0, &msg, ORCHESTRATE_SINCE).unwrap(), [&with_seen[..], &[0, 0, 0]].concat());
    assert_eq!(decode_server_on(&with_seen, SEEN_SINCE).unwrap(), (0, msg));
}

#[test]
fn seen_goes_on_a_terminals_channel_after_every_other_client_message_as_these_bytes() {
    // Channel 3, then the variant after `SessionsEnded` (63), then the turn.
    let frame = encode_on(3, &ClientMsg::Seen { turn: 300 }).unwrap();
    assert_eq!(frame, [3, 63, 172, 2]);
    assert_eq!(decode_on::<ClientMsg>(&frame).unwrap(), (3, ClientMsg::Seen { turn: 300 }));
    assert_eq!(ClientMsg::Seen { turn: 1 }.id(), None);
    assert!(!ClientMsg::Seen { turn: 1 }.is_request());
}

#[test]
fn a_daemon_that_lets_a_newer_hello_in_is_told_by_what_it_can_do() {
    let mine: Vec<String> = CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let without = |gone: &[&str]| mine.iter().filter(|c| !gone.contains(&c.as_str())).cloned().collect::<Vec<_>>();
    let before_seen = without(&["seen", "orchestrate"]);
    assert_eq!(daemon_version(PROTOCOL_VERSION, &before_seen), AGENT_LIST_SINCE);
    let before_list = without(&["agent-list", "seen", "orchestrate"]);
    let v21 = without(&["session-history", "agent-list", "seen", "orchestrate"]);
    let v20 = without(&["agent-status", "session-history", "agent-list", "seen", "orchestrate"]);
    let v19 = without(&[
        "control-news",
        "access-news",
        "agent-status",
        "session-history",
        "agent-list",
        "seen",
        "orchestrate",
    ]);
    let v18 = without(&["control-news", "access-news", "roles"]);
    let v17 = without(&["control-news", "access-news", "roles", "asks"]);
    assert_eq!(daemon_version(PROTOCOL_VERSION, &mine), PROTOCOL_VERSION);
    // Without the listing's agent status: 22, the session history's.
    assert_eq!(daemon_version(PROTOCOL_VERSION, &before_list), HISTORY_SINCE);
    assert_eq!(daemon_version(PROTOCOL_VERSION, &v21), 21);
    // Without orchestration: 24, seen's, which it is built on.
    assert_eq!(daemon_version(PROTOCOL_VERSION, &without(&["orchestrate"])), SEEN_SINCE);
    // Without whether sessions are shared: 25, orchestration's.
    assert_eq!(daemon_version(PROTOCOL_VERSION, &without(&["shared"])), ORCHESTRATE_SINCE);
    // Without the private move: 26, the shared fact's.
    assert_eq!(daemon_version(PROTOCOL_VERSION, &without(&["private-move"])), SHARED_SINCE);
    // Without the machines' last reach: 27, the private move's, which it is built on.
    assert_eq!(daemon_version(PROTOCOL_VERSION, &without(&["machine-seen"])), PRIVATE_MOVE_SINCE);
    // Without the reach's kind: 28, the machines' last reach's, which it is built on.
    assert_eq!(daemon_version(PROTOCOL_VERSION, &without(&["reach-kind"])), MACHINE_SEEN_SINCE);
    // Without the nearby watch: 29, the reach's kind's, which it is built on.
    assert_eq!(daemon_version(PROTOCOL_VERSION, &without(&["nearby-pushed"])), REACH_KIND_SINCE);
    // Without saying restarting: 30, the nearby watch's, which it is built on.
    assert_eq!(daemon_version(PROTOCOL_VERSION, &without(&["restarting"])), NEARBY_PUSHED_SINCE);
    assert_eq!(NEARBY_PUSHED_SINCE, RESTARTING_SINCE - 1);
    // Without the release told: 31, the restart's close code's, never
    // the number between them, which no daemon speaks.
    assert_eq!(daemon_version(PROTOCOL_VERSION, &without(&["release"])), RESTARTING_SINCE);
    assert_eq!(NO_VERSIONS, [RELEASE_SINCE - 1, CONVERSATION_SINCE - 1]);
    // Without the worktrees: 33, the release told's, which it is built on.
    assert_eq!(daemon_version(PROTOCOL_VERSION, &without(&["worktrees"])), RELEASE_SINCE);
    assert_eq!(RELEASE_SINCE, WORKTREES_SINCE - 1);
    // Without the sizes: 34, the worktrees', which they are built on.
    assert_eq!(daemon_version(PROTOCOL_VERSION, &without(&["worktree-sizes"])), WORKTREES_SINCE);
    assert_eq!(WORKTREES_SINCE, WORKTREE_SIZES_SINCE - 1);
    // Without the conversation: 35, the sizes', never the number
    // between them, which no daemon speaks.
    assert_eq!(daemon_version(PROTOCOL_VERSION, &without(&["conversation", "relay"])), WORKTREE_SIZES_SINCE);
    // Without relays: 37, the conversation's, which they are built on.
    assert_eq!(daemon_version(PROTOCOL_VERSION, &without(&["relay"])), CONVERSATION_SINCE);
    assert_eq!(CONVERSATION_SINCE, RELAY_SINCE - 1);
    // Without chat: 38, the relays', which it is built on.
    assert_eq!(daemon_version(PROTOCOL_VERSION, &without(&["chat"])), RELAY_SINCE);
    assert_eq!(RELAY_SINCE, CHAT_SINCE - 1);
    assert_eq!(daemon_version(PROTOCOL_VERSION, &v20), 20);
    assert_eq!(daemon_version(PROTOCOL_VERSION, &v19), 19);
    assert_eq!(daemon_version(PROTOCOL_VERSION, &v18), 18);
    assert_eq!(daemon_version(PROTOCOL_VERSION, &v17), 17);
    // Said hello to in the version it named: that one.
    assert_eq!(daemon_version(16, &v17), 16);
}

#[test]
fn whether_a_session_is_shared_goes_only_to_a_peer_of_the_version_that_added_it_as_these_bytes() {
    // A session in a snapshot, as 20's test has it (no members,
    // terminals or tabs; the subscriber's role Some(Viewer): 1, 0),
    // then from [`SHARED_SINCE`] whether it is shared (true: 1); the
    // snapshot's pins last (None: 0).
    let s = SessionInfo {
        id: 7,
        name: "api".into(),
        members: vec![],
        terminals: vec![],
        structure: Structure::default(),
        role: Some(Role::Viewer),
        shared: true,
    };
    let msg = ServerMsg::Snapshot { id: None, epoch: 1, seq: 2, sessions: vec![s.clone()], pins: None };
    let older = [0, 0, 0, 1, 2, 1, 7, 3, 97, 112, 105, 0, 0, 0, 0, 1, 0, 0];
    let newer = [&older[..17], &[1, 0]].concat();
    assert_eq!(encode_server_on(0, &msg, SHARED_SINCE - 1).unwrap(), older);
    assert_eq!(encode_server_on(0, &msg, SHARED_SINCE).unwrap(), newer);
    match decode_server_on(&older, SHARED_SINCE - 1).unwrap() {
        (0, ServerMsg::Snapshot { sessions, .. }) => assert!(!sessions[0].shared, "false from an older daemon"),
        other => panic!("{other:?}"),
    }
    assert_eq!(decode_server_on(&newer, SHARED_SINCE).unwrap(), (0, msg));

    // Channel 0, `Event` (2), seq 1, then `Shared` after the other
    // changes (`Role`, 9), and only to a peer of 26 or later.
    let change = Change::Shared { session: 7, shared: true };
    let event = ServerMsg::Event { seq: 1, change: change.clone() };
    let frame = encode_on(0, &event).unwrap();
    assert_eq!(frame, [0, 2, 1, 10, 7, 1]);
    assert_eq!(event.since(), SHARED_SINCE);
    assert_eq!(change.session(), Some(7));
    let mut sessions = vec![SessionInfo { shared: false, ..session() }];
    change.apply(&mut sessions);
    change.apply(&mut sessions);
    assert!(sessions[0].shared);
    Change::Shared { session: 7, shared: false }.apply(&mut sessions);
    assert!(!sessions[0].shared);
    Change::Shared { session: 8, shared: true }.apply(&mut sessions);
    assert!(!sessions[0].shared, "another session's changes nothing here");
}

/// Version 19's one new message, `MemberRole`, is appended after every
/// message version 18 has: a version 18 peer reads
/// every message the two share as before, and finds only that one a
/// variant it doesn't know, which it refuses alone (protocol.md,
/// Rules). Nothing either version shares changed shape: `Done`, its
/// answer, is version 8's.
#[test]
fn version_19_appends_member_role_and_moves_nothing_version_18_reads() {
    let variant = |frame: Vec<u8>| postcard::take_from_bytes::<u32>(&frame[1..]).unwrap().0;
    let role = ClientMsg::MemberRole { id: 1, who: "kai".into(), session: "api".into(), role: Role::Viewer };
    assert_eq!(variant(encode_on(0, &role).unwrap()), 59);
    // Version 18's last messages keep their numbers.
    assert_eq!(variant(encode_on(2, &ClientMsg::AskControl { id: 1 }).unwrap()), 58);
    assert_eq!(variant(encode_on(2, &ClientMsg::CancelAsk { id: 1 }).unwrap()), 57);
    assert_eq!(variant(encode_on(0, &ClientMsg::LastUpdate { id: 1 }).unwrap()), 55);
    // As a version 18 peer sees it: a variant past its last, nothing else.
    let v18_last = 58;
    assert!(variant(encode_on(0, &role).unwrap()) > v18_last);
    let frame = encode_on(0, &role).unwrap();
    assert_eq!(decode_on::<ClientMsg>(&frame).unwrap(), (0, role));
}
