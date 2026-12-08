//! Messages the session's machine refused for what it holds, against a daemon
//! the test plays: one sealed while the machine's request to remove a device
//! waits for its commit is sealed again once this home took that commit, and
//! posted, never shown to its caller as refused; one the machine has no room
//! for is told to its caller as refused and kept as not sent.

use super::played::Played;
use yori_chat::Received;
use yori_client::chat::Refusal;
use yori_client::fake::proto;
use yori_client::session_chat::NotSent;

#[tokio::test]
async fn a_message_refused_until_a_commit_is_sealed_again_after_it_and_one_without_room_is_not_sent() {
    let Played { chat, machine: mut played, studio: _studio, client: _client } = Played::joined().await;
    let machine = async {
        let asked = played.next_asked().await;
        let proto::ClientMsg::ChatPost { id, post: proto::ChatPost::ToChat(first), .. } = asked else {
            panic!("not posted: {asked:?}")
        };
        played.refuse(id, proto::ChatRefusal::CommitFirst { epoch: 1 }).await;
        // The commit comes: sealed again in the epoch after it.
        let commit = played.commit();
        played.tell_status(proto::ChatStanding::Inside).await;
        played.pass(proto::ChatPassed::ToChat(commit.into())).await;
        let again = loop {
            match played.next_asked().await {
                proto::ClientMsg::ChatTaken { id, .. } => played.answer_done(id).await,
                proto::ClientMsg::ChatPost { id, post: proto::ChatPost::ToChat(again), .. } => break (id, again),
                other => panic!("{other:?}"),
            }
        };
        assert_ne!(again.1, first, "posted again as it was sealed");
        let opened = played.opener.receive(&again.1).unwrap();
        assert!(
            matches!(&opened, Received::Message(said) if said.text().as_str() == "after the removal"),
            "{opened:?}"
        );
        played.d.send(0, &proto::ServerMsg::ChatPosted { id: again.0, order: 9, at: 9 }).await;
    };
    let (sent, ()) = tokio::join!(chat.send("after the removal"), machine);
    assert!(matches!(sent, Ok(Ok(_))), "{sent:?}");

    let machine = async {
        let proto::ClientMsg::ChatPost { id, .. } = played.next_asked().await else { panic!("not posted") };
        played.refuse(id, proto::ChatRefusal::MachineFull { most: 4096 }).await;
    };
    let (sent, ()) = tokio::join!(chat.send("no room"), machine);
    assert_eq!(sent, Ok(Err(NotSent::Refused(Refusal::MachineFull(4096)))));
}
