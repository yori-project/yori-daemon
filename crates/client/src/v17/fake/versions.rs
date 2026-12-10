//! What each daemon is read and sent: a daemon too old refused, a listing's agents, starters and seen turns, and when a machine was last reached.

use super::*;

/// A daemon older than 0.1.1 refuses this version, naming its own: the
/// dial ends there, in words naming the side to update, and never says
/// hello in another version.
#[tokio::test]
async fn a_daemon_older_than_0_1_1_is_refused_naming_the_side_to_update() {
    let core = new_core();
    let ((refused, _), said) = dial_saying(&core, None).await;
    assert_eq!(said, crate::v17::VERSION);
    let Err(Error::NoDaemon(why)) = refused else { panic!("{refused:?}") };
    assert!(why.contains("older than 0.1.1 (protocol 15)") && why.contains("update Yori there"), "{why}");
}

/// A terminal's agent status and who started it come from its daemon's
/// listing, as this crate's types, when its state began counted from when
/// the listing came. The same state said again a second on keeps when it
/// began.
#[tokio::test]
async fn a_listings_agent_and_starter_are_read_as_this_crates_types() {
    use proto::{AgentInfo, AgentState, Change, SessionInfo, TerminalInfo};
    let agent = AgentInfo {
        state: AgentState::Working,
        needs: None,
        app: Some("yori-fake-agent".into()),
        title: Some("Fix the login bug".into()),
        msg: None,
        progress: Some(40),
        turn: 2,
        since: 90,
        seen: 0,
        asked_at: None,
        moved_since_asked: false,
    };
    let terminal = |agent: AgentInfo| TerminalInfo {
        id: 5,
        number: 1,
        name: None,
        command: "agent".into(),
        folder: None,
        title: None,
        cols: 80,
        rows: 24,
        state: proto::TerminalState::Running,
        approximate: false,
        cap_hit: false,
        keep: false,
        program: None,
        started_by: Some(proto::Person { name: "alice".into(), fingerprint: None, you: true }),
        agent: Some(agent),
        parent: None,
        conversation: None,
    };
    let (core, mut d) = connected_saying(proto::CAPABILITIES.iter().map(|c| c.to_string()).collect()).await;
    let mut sessions = core.sessions.subscribe();
    let session = SessionInfo {
        id: 7,
        name: "api".into(),
        members: vec![],
        terminals: vec![terminal(agent.clone())],
        structure: proto::Structure::default(),
        role: None,
        shared: false,
    };
    d.send(0, &ServerMsg::Event { seq: 1, change: Change::SessionAdded(session) }).await;
    let listed = |s: &Vec<crate::Session>| s.first().and_then(|s| s.terminals.first()).cloned();
    let wait = Duration::from_secs(10);
    let got = tokio::time::timeout(wait, sessions.wait_for(|s| listed(s).is_some())).await.unwrap().unwrap();
    let t = listed(&got).unwrap();
    drop(got);
    let by = t.started_by.unwrap();
    assert_eq!((by.name.as_str(), by.is_you), ("alice", true));
    let a = t.agent.unwrap();
    assert_eq!(
        (a.state, a.turn, a.title.as_deref(), a.progress),
        (AgentState::Working, 2, Some("Fix the login bug"), Some(40))
    );
    assert!((90..100).contains(&a.held().as_secs()), "{:?}", a.held());
    // Said again with what it has held since: when it began stays.
    let again = AgentInfo { since: 91, progress: Some(50), ..agent.clone() };
    d.send(0, &ServerMsg::Event { seq: 2, change: Change::Terminal { session: 7, terminal: terminal(again) } }).await;
    let got = tokio::time::timeout(
        wait,
        sessions.wait_for(|s| listed(s).and_then(|t| t.agent).is_some_and(|a| a.progress == Some(50))),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        listed(&got).and_then(|t| t.agent).map(|b| (b.held_when_heard, b.heard)),
        Some((a.held_when_heard, a.heard))
    );
    drop(got);
    // Another state begins now.
    let blocked = AgentInfo { state: AgentState::Blocked, since: 0, ..agent.clone() };
    d.send(0, &ServerMsg::Event { seq: 3, change: Change::Terminal { session: 7, terminal: terminal(blocked) } }).await;
    let got = tokio::time::timeout(
        wait,
        sessions.wait_for(|s| listed(s).and_then(|t| t.agent).is_some_and(|a| a.state == AgentState::Blocked)),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(listed(&got).and_then(|t| t.agent).is_some_and(|b| b.held() < Duration::from_secs(5)));
    drop(got);
    // Held for longer than this machine has been up: counted on, never
    // measured against this machine's clock.
    let years = AgentInfo { state: AgentState::Idle, since: 400_000_000, ..agent.clone() };
    d.send(0, &ServerMsg::Event { seq: 4, change: Change::Terminal { session: 7, terminal: terminal(years) } }).await;
    let got = tokio::time::timeout(
        wait,
        sessions.wait_for(|s| listed(s).and_then(|t| t.agent).is_some_and(|a| a.state == AgentState::Idle)),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(listed(&got).and_then(|t| t.agent).is_some_and(|b| b.held() >= Duration::from_secs(400_000_000)));
}

/// A daemon lists this client's person's seen turn, and one that says it
/// keeps it ("seen") is told what they have seen; any other is sent
/// nothing it can't read.
#[tokio::test]
async fn seen_is_read_from_every_daemon_and_said_only_to_one_that_keeps_it() {
    use proto::{AgentInfo, AgentState, Change, SessionInfo, TerminalInfo};
    let agent = AgentInfo {
        state: AgentState::Done,
        needs: None,
        app: None,
        title: None,
        msg: None,
        progress: None,
        turn: 3,
        since: 1,
        seen: 2,
        asked_at: None,
        moved_since_asked: false,
    };
    let session = SessionInfo {
        id: 7,
        name: "api".into(),
        members: vec![],
        terminals: vec![TerminalInfo {
            id: 1,
            number: 1,
            name: None,
            command: "agent".into(),
            folder: None,
            title: None,
            cols: 80,
            rows: 24,
            state: proto::TerminalState::Running,
            approximate: false,
            cap_hit: false,
            keep: false,
            program: None,
            started_by: None,
            agent: Some(agent),
            parent: None,
            conversation: None,
        }],
        structure: proto::Structure::default(),
        role: None,
        shared: false,
    };
    for keeps in [false, true] {
        let capabilities =
            proto::CAPABILITIES.iter().filter(|c| keeps || **c != "seen").map(|c| c.to_string()).collect();
        let (core, mut d) = connected_saying(capabilities).await;
        let mut sessions = core.sessions.subscribe();
        d.send(0, &ServerMsg::Event { seq: 1, change: Change::SessionAdded(session.clone()) }).await;
        let listed =
            |s: &Vec<crate::Session>| s.first().and_then(|s| s.terminals.first()).and_then(|t| t.agent.clone());
        let got = tokio::time::timeout(Duration::from_secs(10), sessions.wait_for(|s| listed(s).is_some()))
            .await
            .unwrap()
            .unwrap();
        let a = listed(&got).unwrap();
        drop(got);
        assert_eq!((a.turn, a.seen, a.shown()), (3, 2, crate::agents::State::Finished));
        // Said to the daemon that keeps it; nothing to the one before.
        let opened = attached(&core, &mut d).await;
        opened.commands.send(Command::Seen(3)).await.unwrap();
        opened.commands.send(Command::Resize(crate::Size::new(81, 24))).await.unwrap();
        let sent = terminal_messages(&mut d, |got| got.iter().any(|m| matches!(m, ClientMsg::Resize { .. }))).await;
        if keeps {
            assert!(matches!(&sent[..], [ClientMsg::Seen { turn: 3 }, ClientMsg::Resize { .. }]), "{sent:?}");
        } else {
            assert!(matches!(&sent[..], [ClientMsg::Resize { .. }]), "{sent:?}");
        }
    }
}

/// A daemon that keeps when each machine
/// was last reached lists how long ago, by its clock; this crate makes it
/// a time by this one's, counted from when it was told. A daemon before it
/// lists none, and its list still reads.
#[tokio::test]
async fn when_a_machine_was_last_reached_is_read_from_a_daemon_that_keeps_it_and_none_from_one_before() {
    let machine = |seen_ago| proto::MachineInfo { seen_ago, ..crate::reach::dial::tests::listed(None) };
    let mine: Vec<String> = proto::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let older: Vec<String> = mine.iter().filter(|c| *c != "machine-seen").cloned().collect();
    for (capabilities, keeps) in [(mine, true), (older, false)] {
        let (core, mut d) = connected_saying(capabilities).await;
        assert_eq!(core.can(crate::Feature::MachineSeen), keeps);
        let asking = tokio::spawn({
            let core = core.clone();
            async move { core.machines().await }
        });
        let (0, ClientMsg::Machines { id }) = d.next().await else { panic!("not asked for the machines") };
        let told = std::time::SystemTime::now();
        // Two days ago, and never: a daemon before it sends neither.
        d.send(0, &ServerMsg::Machines { id, machines: vec![machine(Some(172_800)), machine(None)] }).await;
        let listed = asking.await.unwrap().unwrap();
        let ago = |m: &crate::Machine| m.last_seen.map(|at| told.duration_since(at).unwrap_or_default().as_secs());
        if keeps {
            assert!(ago(&listed[0]).is_some_and(|a| (172_799..=172_801).contains(&a)), "{:?}", listed[0]);
            assert_eq!(
                crate::seen_words(std::time::SystemTime::now().duration_since(listed[0].last_seen.unwrap()).unwrap()),
                "seen 2 days ago"
            );
        } else {
            assert_eq!(listed[0].last_seen, None, "{:?}", listed[0]);
        }
        assert_eq!(listed[1].last_seen, None, "never reached");
    }
}
