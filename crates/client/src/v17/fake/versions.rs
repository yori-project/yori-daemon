//! What each daemon version is read and sent: the hello's version, a listing's agents, starters and seen turns, and when a machine was last reached.

use super::*;

#[tokio::test]
async fn a_version_a_daemon_refused_for_is_said_once_and_the_next_dial_starts_at_this_ones() {
    let core = new_core();
    let without_asks: Vec<String> =
        proto::CAPABILITIES.iter().filter(|c| **c != "asks").map(|c| c.to_string()).collect();
    // A daemon of 15 refuses this version, naming its own: said hello to
    // again in 15 at once.
    let ((refused, _), said) = dial_saying(&core, None).await;
    assert_eq!(said, crate::v17::VERSION);
    assert!(matches!(refused, Err(Error::Disconnected)), "{refused:?}");
    let ((welcomed, _old), said) = dial_saying(&core, Some(without_asks.clone())).await;
    assert_eq!(said, 15);
    welcomed.unwrap();
    assert_eq!(core.current().unwrap().version, 15);
    // It moves onto a build of 17, which lets every version in: the next
    // dial says this version, and reads that daemon as 17.
    let ((welcomed, _new), said) = dial_saying(&core, Some(without_asks)).await;
    assert_eq!(said, crate::v17::VERSION);
    welcomed.unwrap();
    assert_eq!(core.current().unwrap().version, 17);
}

/// A terminal's agent status and who started it come from a
/// daemon that lists them ("agent-list"), as this crate's types, when its
/// state began counted from when the listing came; a daemon before it
/// lists neither, and its listing still reads. The same state said again
/// a second on keeps when it began.
#[tokio::test]
async fn a_listings_agent_and_starter_are_read_from_a_daemon_that_lists_them_and_none_from_one_before() {
    use proto::{AgentInfo, AgentState, Change, SessionInfo, TerminalInfo};
    // Of version 23 (no seen kept) or 21.
    let capabilities = |list: bool| -> Vec<String> {
        // A daemon of 23 or 21: no seen kept, nor orchestration.
        let later = |c: &str| c == "seen" || c == "orchestrate" || (!list && c == "agent-list");
        proto::CAPABILITIES.iter().filter(|c| !later(c)).map(|c| c.to_string()).collect()
    };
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
    for list in [false, true] {
        let (core, mut d) = connected_saying(capabilities(list)).await;
        assert_eq!(d.speaks == proto::AGENT_LIST_SINCE, list);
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
        if !list {
            assert_eq!((t.agent, t.started_by), (None, None), "a daemon before it says neither");
            continue;
        }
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
        d.send(0, &ServerMsg::Event { seq: 2, change: Change::Terminal { session: 7, terminal: terminal(again) } })
            .await;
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
        d.send(0, &ServerMsg::Event { seq: 3, change: Change::Terminal { session: 7, terminal: terminal(blocked) } })
            .await;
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
        d.send(0, &ServerMsg::Event { seq: 4, change: Change::Terminal { session: 7, terminal: terminal(years) } })
            .await;
        let got = tokio::time::timeout(
            wait,
            sessions.wait_for(|s| listed(s).and_then(|t| t.agent).is_some_and(|a| a.state == AgentState::Idle)),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(listed(&got).and_then(|t| t.agent).is_some_and(|b| b.held() >= Duration::from_secs(400_000_000)));
    }
}

/// A daemon that keeps each person's seen turn
/// lists this client's person's, and is told what they have seen; one
/// before it lists none (0), and is sent nothing it can't read.
#[tokio::test]
async fn seen_is_read_from_and_said_to_a_daemon_that_keeps_it_and_never_sent_to_one_before() {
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
        assert_eq!(d.speaks >= proto::SEEN_SINCE, keeps);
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
        // Read in its daemon's shape: one before it keeps no seen, and every
        // turn counts as seen, so nothing shows Finished for ever.
        let (seen, shown) = if keeps { (2, crate::agents::State::Finished) } else { (3, crate::agents::State::Idle) };
        assert_eq!((a.turn, a.seen, a.shown()), (3, seen, shown));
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
