//! `yori trust role` asks only a daemon that says it can change a role.

use super::*;
use yori_proto::{Greeting, Role, Welcome};

/// A daemon on the other end of an in-memory connection, welcoming as
/// one that can do `capabilities`: once the client has gone, every
/// message it was sent after the hello.
async fn daemon_saying(capabilities: &[&str]) -> (Conn, tokio::task::JoinHandle<Vec<ClientMsg>>) {
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let capabilities: Vec<String> = capabilities.iter().map(|c| c.to_string()).collect();
    let daemon = tokio::spawn(async move {
        let (r, w) = tokio::io::split(theirs);
        let (mut rd, mut wr) = (yori_proto::reader(r), yori_proto::writer(w));
        yori_proto::recv_hello(&mut rd).await.unwrap().unwrap();
        let welcome = Greeting::Welcome(Welcome { client_id: 1, role: Role::Owner, capabilities });
        yori_proto::send_greeting(&mut wr, &welcome).await.unwrap();
        let mut sent = Vec::new();
        while let Ok(Some((channel, msg))) = yori_proto::recv_on::<_, ClientMsg>(&mut rd).await {
            if let ClientMsg::MemberRole { id, .. } = &msg {
                yori_proto::send_on(&mut wr, channel, &ServerMsg::Done { id: *id }).await.unwrap();
            }
            sent.push(msg);
        }
        sent
    });
    let (r, w) = tokio::io::split(ours);
    let conn = crate::hello_over(Box::new(r), Box::new(w)).await.unwrap();
    (conn, daemon)
}

#[tokio::test]
async fn a_role_is_changed_only_where_the_daemon_says_it_can_and_nothing_is_sent_to_an_older_one() {
    // A daemon of version 18 lists "asks" but not "roles".
    let (conn, daemon) = daemon_saying(&["asks"]).await;
    let refused = role(conn, "kai".into(), "api".into(), Role::Viewer).await.unwrap_err().to_string();
    assert!(refused.contains("yori is older and can't change a role"), "{refused}");
    assert!(daemon.await.unwrap().is_empty(), "nothing was sent to it");
    // One that can: `MemberRole`, as asked.
    let (conn, daemon) = daemon_saying(&["asks", "roles"]).await;
    role(conn, "kai".into(), "api".into(), Role::Viewer).await.unwrap();
    let sent = daemon.await.unwrap();
    assert!(
        matches!(sent.as_slice(), [ClientMsg::MemberRole { who, session, role: Role::Viewer, .. }]
            if who == "kai" && session == "api"),
        "{sent:?}"
    );
}
