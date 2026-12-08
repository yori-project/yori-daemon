//! Inviting and roles: an invite's end and a role change, as each daemon version is asked.

use super::*;

#[tokio::test]
async fn an_invite_this_clock_calls_expired_is_waited_on_again_and_the_machine_decides() {
    // Owner-approved (architecture audit of PR #106): studio's clock is
    // behind this one, so its invite's `expires` is in this machine's past
    // while still live there. The connection ends; the invitation waits on
    // it again on the next one, never giving up by this clock, and a join
    // with it is still asked about.
    use crate::InviteEvent;
    let (core, mut d) = connected_saying(vec!["invites".into()]).await;
    let opening = tokio::spawn({
        let core = core.clone();
        async move { core.invite("api", crate::Role::Viewer, Duration::from_secs(600), crate::JoinFrom::Networks).await }
    });
    let (0, ClientMsg::Invite { id, .. }) = d.next().await else { panic!("no invite") };
    let past = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() - 3600;
    let invite = proto::InviteInfo {
        id: 77,
        session: 1,
        session_name: Some("api".into()),
        role: proto::Role::Viewer,
        expires: past,
        uses: 1,
        failures: 0,
        waiting: true,
        expires_in: None,
        anywhere: None,
    };
    let inviting = ServerMsg::Inviting { id, invite: invite.clone(), code: Some("otter-lamp-49-river".into()) };
    d.send(9, &inviting).await;
    let (link, opening) = opening.await.unwrap().unwrap();
    let (events_tx, mut events) = tokio::sync::mpsc::channel(8);
    let (_confirms, confirms_rx) = tokio::sync::mpsc::channel(8);
    let task = tokio::spawn(crate::v17::sharing::run_invitation(link, opening, events_tx, confirms_rx, core.clone()));
    // The connection ends; the machine answers again.
    drop(d);
    let (established, mut d) = dial(&core, Some(vec!["invites".into()])).await;
    established.unwrap();
    let (0, ClientMsg::InviteWait { id, invite: 77 }) = d.next().await else { panic!("not waited on again") };
    d.send(11, &ServerMsg::Inviting { id, invite, code: None }).await;
    let fp = proto::Fingerprint([0x4f, 0x2c, 0x91, 0xd0, 0x77, 0xab, 0xa9, 0x1e]);
    let asked = ServerMsg::JoinAsked { join: 3, name: "kai".into(), fingerprint: fp, code: "482913".into(), key: None };
    d.send(11, &asked).await;
    let got = tokio::time::timeout(Duration::from_secs(10), events.recv()).await.unwrap();
    assert!(matches!(&got, Some(InviteEvent::JoinRequest { name, .. }) if name == "kai"), "{got:?}");
    // The machine says it is gone: only then has it ended, in its words.
    d.send(11, &ServerMsg::InviteEnded { why: "it expired".into() }).await;
    let got = tokio::time::timeout(Duration::from_secs(10), events.recv()).await.unwrap();
    assert_eq!(got, Some(InviteEvent::Ended(crate::InviteEnd::Said("it expired".into()))));
    task.await.unwrap();
}

#[tokio::test]
async fn a_role_change_is_refused_with_nothing_sent_to_a_daemon_without_roles_and_asked_of_one_with_it() {
    // A daemon of version 18 lists "asks", not "roles".
    let (core, mut d) = connected_saying(vec!["asks".into()]).await;
    let refused = core.set_role("kai", "api", crate::Role::Viewer).await;
    assert!(matches!(&refused, Err(Error::NotAnswered(why)) if why.contains("older")), "{refused:?}");
    // The next thing it hears is the next request: nothing was sent for it.
    let listing = tokio::spawn({
        let core = core.clone();
        async move { core.invites().await }
    });
    let (_, msg) = d.next().await;
    let ClientMsg::Invites { id } = msg else { panic!("sent {msg:?} before it") };
    d.send(0, &ServerMsg::Invites { id, invites: Vec::new() }).await;
    listing.await.unwrap().unwrap();
    // One that can is asked, and its answer is the answer.
    let (core, mut d) = connected_saying(vec!["asks".into(), "roles".into()]).await;
    let asking = tokio::spawn({
        let core = core.clone();
        async move { core.set_role("kai", "api", crate::Role::Editor).await }
    });
    let (channel, msg) = d.next().await;
    let ClientMsg::MemberRole { id, who, session, role: proto::Role::Editor } = msg else { panic!("{msg:?}") };
    assert_eq!((channel, who.as_str(), session.as_str()), (0, "kai", "api"));
    d.send(0, &ServerMsg::Done { id }).await;
    asking.await.unwrap().unwrap();
}
