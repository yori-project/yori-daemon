//! Starting a terminal: a conversation goes only to a daemon that keeps one.

use super::major_one::{connected_in_major_one, establishing_welcomed, welcomed_as_an_owner};
use super::*;
use crate::Feature;
use crate::forking::ForkError;
use proto::{Change, m1};

/// A start of the stand-in agent, with its conversation `with`.
fn agent_start(with: Option<proto::Conversation>) -> crate::StartTerminal {
    crate::StartTerminal {
        session: None,
        folder: None,
        command: Some(vec!["an-agent".into(), "--session-id".into(), "c-1".into()]),
        size: Size::new(80, 24),
        keep: None,
        conversation: with,
    }
}

/// `start` is asked of `d`: what it was sent, its refusal said back.
async fn sent_for_start(core: &Arc<Core>, d: &mut Daemon, start: crate::StartTerminal) -> ClientMsg {
    let starting = tokio::spawn({
        let core = core.clone();
        async move { core.start(start).await }
    });
    let (_, msg) = d.next().await;
    d.send(0, &ServerMsg::Error { id: msg.id(), message: "no".into() }).await;
    assert!(matches!(starting.await.unwrap(), Err(Error::Refused(_))));
    msg
}

#[tokio::test]
async fn a_conversation_goes_only_to_a_daemon_that_keeps_one_and_an_older_one_is_sent_starts_without_it() {
    // A daemon of the version before says everything but
    // "conversation".
    let older = proto::CAPABILITIES.iter().filter(|c| **c != "conversation").map(|c| c.to_string()).collect();
    let (core, mut d) = connected_saying(older).await;
    let conversation = proto::Conversation { program: "an-agent".into(), id: "c-1".into() };
    let refused = core.start(agent_start(Some(conversation.clone()))).await;
    assert!(matches!(&refused, Err(Error::NotAnswered(why)) if why.contains("older")), "{refused:?}");
    // The next thing it hears is the next start, without one.
    let sent = sent_for_start(&core, &mut d, agent_start(None)).await;
    assert!(matches!(sent, ClientMsg::Create { conversation: None, .. }), "{sent:?}");
    // One that keeps one is sent it.
    let (core, mut d) = connected_saying(proto::CAPABILITIES.iter().map(|c| c.to_string()).collect()).await;
    let sent = sent_for_start(&core, &mut d, agent_start(Some(conversation.clone()))).await;
    assert!(matches!(&sent, ClientMsg::Create { conversation: Some(c), .. } if *c == conversation), "{sent:?}");
}

#[tokio::test]
async fn a_fork_returns_confirmed_exact_ids_before_any_listing() {
    let (core, mut daemon) = connected_in_major_one().await;
    assert!(core.can(Feature::ForkConversation));
    let forking =
        tokio::spawn(async move { core.fork_conversation(proto::id_address(41), Size::new(132, 43), true).await });
    let (0, ClientMsg::ForkConversation { id, terminal, cols, rows, keep }) = daemon.next().await else {
        panic!("expected a fork on channel zero")
    };
    assert_eq!((terminal, cols, rows, keep), (proto::id_address(41), 132, 43, true));
    daemon.send(0, &ServerMsg::ForkCreated { id, session: 7, terminal: 42 }).await;
    let started = tokio::time::timeout(Duration::from_secs(5), forking).await.unwrap().unwrap().unwrap();
    assert_eq!(started.session.as_str(), proto::id_address(7));
    assert_eq!(started.terminal.as_str(), proto::id_address(42));
}

#[tokio::test]
async fn a_delayed_fork_answer_never_selects_a_replacement_at_the_same_address() {
    let (core, mut daemon) = connected_in_major_one().await;
    let forking =
        tokio::spawn(async move { core.fork_conversation(proto::id_address(41), Size::new(80, 24), false).await });
    let (0, ClientMsg::ForkConversation { id, .. }) = daemon.next().await else { panic!("no fork") };
    let change = Change::SessionAdded(session_with(vec![running_terminal(43, 1)]));
    daemon.send(0, &ServerMsg::Event { seq: 1, change }).await;
    daemon.send(0, &ServerMsg::ForkCreated { id, session: 7, terminal: 42 }).await;
    let started = forking.await.unwrap().unwrap();
    assert_eq!(started.terminal.as_str(), proto::id_address(42));
    assert_eq!(started.session.as_str(), proto::id_address(7));
}

#[tokio::test]
async fn a_fork_refuses_an_address_instead_of_an_exact_destination_id() {
    let (core, mut daemon) = connected_in_major_one().await;
    let forking =
        tokio::spawn(async move { core.fork_conversation(proto::id_address(41), Size::new(80, 24), false).await });
    let (0, ClientMsg::ForkConversation { id, .. }) = daemon.next().await else { panic!("no fork") };
    let change = Change::SessionAdded(session_with(vec![running_terminal(43, 1)]));
    daemon.send(0, &ServerMsg::Event { seq: 1, change }).await;
    daemon.send(0, &ServerMsg::Created { id, terminal: "api/1".into() }).await;
    assert!(matches!(forking.await.unwrap(), Err(ForkError::Unknown(Error::NotAnswered(_)))));
}

#[tokio::test]
async fn a_daemon_that_keeps_conversations_but_cannot_fork_is_sent_nothing_for_a_fork() {
    let mut welcome = welcomed_as_an_owner();
    welcome.capabilities.retain(|c| c != proto::capability::FORK_CONVERSATION);
    let (core, established, mut daemon) = establishing_welcomed(welcome, |id| {
        m1::encode_server(0, &ServerMsg::Snapshot { id: Some(id), epoch: 1, seq: 0, sessions: vec![], pins: None })
            .unwrap()
    })
    .await;
    established.unwrap();
    assert!(core.can(Feature::Conversation));
    assert!(!core.can(Feature::ForkConversation));
    expect_update(&core).await;
    let asking = tokio::spawn(async move { core.last_update().await });
    let (0, ClientMsg::LastUpdate { id }) = daemon.next().await else {
        panic!("unexpected request before last update")
    };
    daemon.send(0, &ServerMsg::LastUpdate { id, update: None }).await;
    asking.await.unwrap().unwrap();
}

async fn expect_update(core: &Core) {
    let result = core.fork_conversation(proto::id_address(41), Size::new(80, 24), false);
    let refused = tokio::time::timeout(Duration::from_secs(10), result).await.expect("waited for a reply");
    assert!(
        matches!(&refused, Err(ForkError::Refused(why)) if why.contains("update") && why.contains("fork")),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_legacy_daemon_is_never_asked_to_fork() {
    // Even if a legacy welcome claims the capability, it cannot carry a fork.
    let (core, mut daemon) = connected_saying(proto::CAPABILITIES.iter().map(|c| c.to_string()).collect()).await;
    assert!(!core.can(Feature::ForkConversation));
    expect_update(&core).await;
    let next = sent_for_start(&core, &mut daemon, agent_start(None)).await;
    assert!(matches!(next, ClientMsg::Create { .. }));
}

#[tokio::test]
async fn a_fork_passes_on_a_refusal_and_never_retries_a_lost_answer() {
    let (core, mut daemon) = connected_in_major_one().await;
    let fork = || {
        let core = core.clone();
        tokio::spawn(async move { core.fork_conversation(proto::id_address(41), Size::new(80, 24), false).await })
    };
    let first = fork();
    let (0, ClientMsg::ForkConversation { id, keep: false, .. }) = daemon.next().await else { panic!("no fork") };
    daemon.send(0, &ServerMsg::Error { id: Some(id), message: "no saved conversation".into() }).await;
    assert!(matches!(first.await.unwrap(), Err(ForkError::Refused(why)) if why == "no saved conversation"));
    let second = fork();
    assert!(matches!(daemon.next().await, (0, ClientMsg::ForkConversation { .. })));
    drop(daemon);
    let lost = tokio::time::timeout(Duration::from_secs(10), second).await.expect("waited for another connection");
    assert!(matches!(lost.unwrap(), Err(ForkError::Unknown(Error::Disconnected))));
}

#[tokio::test]
async fn a_daemon_cannot_confirm_a_fork_after_losing_its_holder_answer() {
    let (core, mut daemon) = connected_in_major_one().await;
    let forking = tokio::spawn({
        let core = core.clone();
        async move { core.fork_conversation(proto::id_address(41), Size::new(80, 24), true).await }
    });
    let (0, ClientMsg::ForkConversation { id, .. }) = daemon.next().await else { panic!("no fork") };
    daemon.send(0, &ServerMsg::ForkUncertain { id }).await;
    assert!(matches!(forking.await.unwrap(), Err(ForkError::Unknown(_))));
    let next = tokio::spawn(async move { core.last_update().await });
    let (0, ClientMsg::LastUpdate { id }) = daemon.next().await else { panic!("fork was retried") };
    daemon.send(0, &ServerMsg::LastUpdate { id, update: None }).await;
    next.await.unwrap().unwrap();
}
