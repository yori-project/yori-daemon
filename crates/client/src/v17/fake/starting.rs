//! Starting a terminal: a conversation goes only to a daemon that keeps one.

use super::*;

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
async fn a_conversation_goes_only_to_a_daemon_that_keeps_one_and_an_older_one_is_sent_starts_in_its_shape() {
    // A daemon of the version before says everything but
    // "conversation".
    let older = proto::CAPABILITIES.iter().filter(|c| **c != "conversation").map(|c| c.to_string()).collect();
    let (core, mut d) = connected_saying(older).await;
    let conversation = proto::Conversation { program: "an-agent".into(), id: "c-1".into() };
    let refused = core.start(agent_start(Some(conversation.clone()))).await;
    assert!(matches!(&refused, Err(Error::NotAnswered(why)) if why.contains("older")), "{refused:?}");
    // The next thing it hears is the next start, in its own shape.
    let sent = sent_for_start(&core, &mut d, agent_start(None)).await;
    assert!(matches!(sent, ClientMsg::Create { conversation: None, .. }), "{sent:?}");
    // One that keeps one is sent it.
    let (core, mut d) = connected_saying(proto::CAPABILITIES.iter().map(|c| c.to_string()).collect()).await;
    let sent = sent_for_start(&core, &mut d, agent_start(Some(conversation.clone()))).await;
    assert!(matches!(&sent, ClientMsg::Create { conversation: Some(c), .. } if *c == conversation), "{sent:?}");
}
