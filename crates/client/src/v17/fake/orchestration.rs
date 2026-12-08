//! Orchestration's sends and waits, and a daemon too old for them.

use super::*;

/// A [`crate::Client`] over `core`, for the orchestration tests.
fn client_of(core: &Arc<Core>) -> Arc<crate::Client> {
    Arc::new(crate::Client { core: core.clone(), runtime: Arc::new(crate::Runtime::new().unwrap()) })
}

/// Terminal `api/1` (id 5), its agent `agent`, in `state`.
fn orchestrated(agent: Option<proto::AgentInfo>, state: proto::TerminalState) -> proto::SessionInfo {
    let terminal = proto::TerminalInfo {
        id: 5,
        number: 1,
        name: None,
        command: "agent".into(),
        folder: None,
        title: None,
        cols: 80,
        rows: 24,
        state,
        approximate: false,
        cap_hit: false,
        keep: false,
        program: None,
        started_by: None,
        agent,
        parent: None,
        conversation: None,
    };
    proto::SessionInfo {
        id: 7,
        name: "api".into(),
        members: vec![],
        terminals: vec![terminal],
        structure: proto::Structure::default(),
        role: None,
        shared: false,
    }
}

fn agent_at(state: proto::AgentState, turn: u64, asked_at: Option<u64>, moved: bool) -> Option<proto::AgentInfo> {
    Some(proto::AgentInfo {
        state,
        needs: None,
        app: None,
        title: None,
        msg: None,
        progress: None,
        turn,
        since: 0,
        seen: 0,
        asked_at,
        moved_since_asked: moved,
    })
}

/// A send, then a wait on the terminal, which returns only
/// once the turn owed since the send has ended (from the listing's events
/// alone, asking nothing), never on the state from before it.
#[tokio::test]
async fn a_send_then_a_wait_returns_once_the_turn_owed_has_ended() {
    use proto::{AgentState, Change, TerminalState};
    let all: Vec<String> = proto::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let (core, mut d) = connected_saying(all).await;
    let client = client_of(&core);
    let listing = |agent, seq| ServerMsg::Event {
        seq,
        change: Change::SessionAdded(orchestrated(agent, TerminalState::Running)),
    };
    d.send(0, &listing(agent_at(AgentState::Idle, 0, None, false), 1)).await;
    let sending = tokio::spawn({
        let client = client.clone();
        async move { client.send("api/1", "go".into(), true).await }
    });
    let (0, ClientMsg::Send { id, terminal, text, enter }) = d.next().await else { panic!("not a send") };
    assert_eq!((terminal.as_str(), text.as_str(), enter), ("api/1", "go", true));
    // Asked at turn 0, as the daemon lists it before it answers.
    d.send(0, &listing(agent_at(AgentState::Idle, 0, Some(0), false), 2)).await;
    d.send(0, &ServerMsg::Done { id }).await;
    assert_eq!(sending.await.unwrap(), Ok(Ok(())));
    let waiting = tokio::spawn({
        let client = client.clone();
        async move { client.wait(&[crate::TerminalId::new("#0000000000000005")], Duration::from_secs(10)).await }
    });
    // Working: the turn owed hasn't ended.
    let mut list = core.sessions.subscribe();
    d.send(0, &listing(agent_at(AgentState::Working, 0, Some(0), true), 3)).await;
    let working = |s: &Vec<crate::Session>| {
        s.iter().flat_map(|s| &s.terminals).any(|t| t.agent.as_ref().is_some_and(|a| a.state == AgentState::Working))
    };
    tokio::time::timeout(Duration::from_secs(10), list.wait_for(working)).await.unwrap().unwrap();
    tokio::task::yield_now().await;
    assert!(!waiting.is_finished(), "returned before the turn owed ended");
    d.send(0, &listing(agent_at(AgentState::Done, 1, Some(0), true), 4)).await;
    let waited = waiting.await.unwrap().unwrap();
    assert_eq!(waited, [(crate::TerminalId::new("#0000000000000005"), crate::orchestrate::Waited::Finished)]);
    // A wait asked after the turn ended returns at once.
    let again = client.wait(&[crate::TerminalId::new("#0000000000000005")], Duration::from_secs(10)).await.unwrap();
    assert_eq!(again[0].1, crate::orchestrate::Waited::Finished);
}

/// A program that doesn't report is waited on until it
/// ends; a refusal comes back as its value; a daemon before orchestration
/// isn't asked at all.
#[tokio::test]
async fn a_non_reporter_is_waited_on_until_it_ends_and_refusals_are_values() {
    use proto::{Change, TerminalState};
    let all: Vec<String> = proto::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let (core, mut d) = connected_saying(all).await;
    let client = client_of(&core);
    let listing = |state, seq| ServerMsg::Event { seq, change: Change::SessionAdded(orchestrated(None, state)) };
    d.send(0, &listing(TerminalState::Running, 1)).await;
    let mut list = core.sessions.subscribe();
    tokio::time::timeout(Duration::from_secs(10), list.wait_for(|s| !s.is_empty())).await.unwrap().unwrap();
    let id = crate::TerminalId::new("#0000000000000005");
    let waiting = tokio::spawn({
        let (client, id) = (client.clone(), id.clone());
        async move { client.wait(&[id], Duration::from_secs(10)).await }
    });
    d.send(0, &listing(TerminalState::Exited { code: Some(3) }, 2)).await;
    assert_eq!(waiting.await.unwrap().unwrap(), [(id, crate::orchestrate::Waited::Exited(Some(3)))]);
    // Refused: the value.
    let sending = tokio::spawn({
        let client = client.clone();
        async move { client.send("api/1", "go".into(), true).await }
    });
    let (0, ClientMsg::Send { id, .. }) = d.next().await else { panic!("not a send") };
    let kai = proto::Person { name: "kai".into(), fingerprint: None, you: false };
    d.send(0, &ServerMsg::Refused { id, refusal: proto::Refusal::DrivenBy { by: kai } }).await;
    match sending.await.unwrap() {
        Ok(Err(crate::orchestrate::Refusal::DrivenBy(by))) => assert_eq!(by.name, "kai"),
        other => panic!("{other:?}"),
    }
    // A daemon of 23 can't: refused here, nothing sent.
    let older: Vec<String> =
        proto::CAPABILITIES.iter().filter(|c| **c != "orchestrate").map(|c| c.to_string()).collect();
    let (core, mut d) = connected_saying(older).await;
    let client = client_of(&core);
    assert!(matches!(client.send("api/1", "go".into(), true).await, Err(Error::NotAnswered(_))));
    assert!(d.next_within(Duration::from_millis(200)).await.is_none(), "nothing asked of it");
}
