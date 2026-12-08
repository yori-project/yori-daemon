//! Who drives and who asks to, as each daemon version says it, and asks sent as it reads them.

use super::*;

/// This client (member 1) driving, and kai (2) asking for control.
fn driving_with_kai_asking() -> ServerMsg {
    let present = |id: u64, name: &str, driving, asking| proto::Present {
        id,
        name: name.into(),
        fingerprint: None,
        role: proto::Role::Editor,
        watching: true,
        driving,
        looking: false,
        asking,
        you: id == 1,
        ask_order: asking.then_some(0),
    };
    ServerMsg::Presence(proto::Presence {
        members: vec![present(1, "me", true, false), present(2, "kai", false, true)],
        driver: Some(1),
        cols: 80,
        rows: 24,
    })
}

#[tokio::test]
async fn from_a_daemon_of_17_a_presence_in_its_shape_still_says_who_drives_and_nobody_asks() {
    // A daemon of 17 lets this version in and doesn't say "asks".
    let older = proto::CAPABILITIES.iter().filter(|c| **c != "asks").map(|c| c.to_string()).collect();
    let (core, mut d) = connected_saying(older).await;
    let mut opened = attached(&core, &mut d).await;
    d.send_as(17, TERMINAL, &driving_with_kai_asking()).await;
    let events = events_until(&mut opened, |e| matches!(e, crate::Event::Lead(true))).await;
    assert!(
        events.iter().any(|e| matches!(e, crate::Event::Driver(Some(m)) if m.is_you)),
        "this client drives: {events:?}"
    );
    assert!(!events.iter().any(|e| matches!(e, crate::Event::Asking(a) if !a.is_empty())), "{events:?}");
}

#[tokio::test]
async fn from_a_daemon_of_this_version_a_presence_says_who_drives_and_who_asks() {
    let all = proto::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let (core, mut d) = connected_saying(all).await;
    let mut opened = attached(&core, &mut d).await;
    d.send_as(proto::PROTOCOL_VERSION, TERMINAL, &driving_with_kai_asking()).await;
    let events = events_until(&mut opened, |e| matches!(e, crate::Event::Asking(a) if !a.is_empty())).await;
    assert!(events.iter().any(|e| matches!(e, crate::Event::Driver(Some(m)) if m.is_you)), "{events:?}");
    let Some(crate::Event::Asking(asking)) = events.last() else { unreachable!() };
    assert_eq!(asking.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["kai"]);
}

#[tokio::test]
async fn to_a_daemon_without_asks_an_ask_goes_as_a_take_and_cancelling_or_turning_down_is_refused_here() {
    let older = proto::CAPABILITIES.iter().filter(|c| **c != "asks").map(|c| c.to_string()).collect();
    let (core, mut d) = connected_saying(older).await;
    let mut opened = attached(&core, &mut d).await;
    opened.commands.send(Command::AskOnly).await.unwrap();
    opened.commands.send(Command::CancelAsk).await.unwrap();
    opened.commands.send(Command::NotNow(crate::MemberId(2))).await.unwrap();
    opened.commands.send(Command::Resize(crate::Size::new(81, 24))).await.unwrap();
    // It reads `TakeControl` (an Editor's is an ask there, an Owner's a
    // take); nothing it can't read is sent.
    let sent = terminal_messages(&mut d, |got| got.iter().any(|m| matches!(m, ClientMsg::Resize { .. }))).await;
    assert!(matches!(&sent[..], [ClientMsg::TakeControl { .. }, ClientMsg::Resize { .. }]), "{sent:?}");
    let old = |e: &crate::Event| matches!(e, crate::Event::Error(why) if why.contains("too old"));
    let events = events_until(&mut opened, old).await;
    let mut more = events_until(&mut opened, old).await;
    more.extend(events);
    assert_eq!(more.iter().filter(|e| old(e)).count(), 2, "{more:?}");
}

#[tokio::test]
async fn to_a_daemon_with_asks_an_ask_only_asks() {
    let all = proto::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let (core, mut d) = connected_saying(all).await;
    let opened = attached(&core, &mut d).await;
    opened.commands.send(Command::AskOnly).await.unwrap();
    opened.commands.send(Command::CancelAsk).await.unwrap();
    opened.commands.send(Command::NotNow(crate::MemberId(2))).await.unwrap();
    let sent = terminal_messages(&mut d, |got| got.len() == 3).await;
    assert!(
        matches!(
            &sent[..],
            [ClientMsg::AskControl { .. }, ClientMsg::CancelAsk { .. }, ClientMsg::TurnDown { by: 2, .. }]
        ),
        "{sent:?}"
    );
}

#[tokio::test]
async fn handing_back_is_the_daemons_to_decide_and_a_daemon_without_control_news_is_asked_to_stop_driving() {
    let all: Vec<String> = proto::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let older = all.iter().filter(|c| *c != "control-news").cloned().collect();
    let (core, mut d) = connected_saying(all).await;
    let opened = attached(&core, &mut d).await;
    opened.commands.send(Command::HandBack).await.unwrap();
    let sent = terminal_messages(&mut d, |got| !got.is_empty()).await;
    assert!(matches!(&sent[..], [ClientMsg::HandBack { .. }]), "{sent:?}");
    let (core, mut d) = connected_saying(older).await;
    let opened = attached(&core, &mut d).await;
    opened.commands.send(Command::HandBack).await.unwrap();
    let sent = terminal_messages(&mut d, |got| !got.is_empty()).await;
    assert!(matches!(&sent[..], [ClientMsg::ReleaseControl { .. }]), "{sent:?}");
}
