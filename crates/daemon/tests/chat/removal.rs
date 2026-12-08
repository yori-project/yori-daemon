//! Devices leaving a chat: a key whose role in the
//! session is taken away is told nothing more at once, and the machine
//! asks the chat to remove its device, again after every commit until it
//! is gone; a device a commit removed is passed that commit and nothing
//! after.

use super::harness::{Person, Room, Took, start_session};
use yori_chat::{OwnCommit, ProposedChange, Proposer};
use yori_proto::{ChatEnd, ChatPost, ChatRefusal, ChatStanding, ClientMsg, Role, ServerMsg};

/// A room with ben and cy in the chat. Cy has a role in another session
/// too, so losing this one doesn't close his connection.
async fn three() -> (Room, Person, Person) {
    let mut room = Room::new().await;
    let mut ben = room.joined("ben", Role::Editor).await;
    let cy = room.joined("cy", Role::Editor).await;
    assert!(matches!(ben.take().await, Took::Commit(..)));
    start_session(&room.home, &mut room.alice.link, "web").await;
    let web = room.d.session_id("web").unwrap();
    room.d.trust_member(&cy.key(), "cy", web, Role::Viewer).await.unwrap();
    (room, ben, cy)
}

/// `took` is the relay's request to remove `device`.
fn asks_to_remove(took: &Took, device: &Person) -> bool {
    matches!(took, Took::Proposal(p) if p.by == Proposer::Relay
        && matches!(&p.change, ProposedChange::Remove(removed) if *removed.device() == device.key()))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_who_loses_their_only_role_is_told_their_watch_ended_before_the_connection_closes() {
    let (mut room, mut ben, _cy) = three().await;
    room.untrust("ben", "api").await;
    // No longer trusted at all, his connection closes: his watch said why
    // first (were it closed first, reading would find the daemon hung up).
    loop {
        match ben.told().await {
            ServerMsg::ChatEnded(end) => break assert_eq!(end, ChatEnd::NoRole),
            ServerMsg::ChatItem(_) | ServerMsg::ChatNews(_) => {}
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_whose_role_is_taken_away_is_told_nothing_more_and_the_chat_is_asked_to_remove_it() {
    let (mut room, mut ben, mut cy) = three().await;
    room.untrust("cy", "api").await;

    // Cy's watch ends, saying why (after news of where he stood, told as
    // he took his welcome), and he is refused as anyone with no role.
    let ended = loop {
        match cy.told().await {
            ServerMsg::ChatNews(_) => {}
            other => break other,
        }
    };
    assert_eq!(ended, ServerMsg::ChatEnded(ChatEnd::NoRole));
    let again = cy.link.ask(|id| yori_proto::ClientMsg::ChatWatch { id, session: "api".into() }).await.1;
    assert!(matches!(&again, ServerMsg::ChatRefused { refusal: yori_proto::ChatRefusal::NoSession, .. }), "{again:?}");

    // Everyone still in is passed the machine's request, shown as its
    // doing, and the first to commit it removes Cy.
    assert!(asks_to_remove(&room.alice.take().await, &cy));
    assert!(asks_to_remove(&ben.take().await, &cy));
    let commit = ben.committing();
    ben.post(commit).await.expect("the removal is ordered");
    let Took::Commit(commit, OwnCommit::Applied) = ben.take().await else { panic!("no commit") };
    assert_eq!(commit.removed.len(), 1);
    assert_eq!((*commit.removed[0].device.device(), &commit.removed[0].asked_by), (cy.key(), &Proposer::Relay));
    assert!(matches!(room.alice.take().await, Took::Commit(..)));

    // The chat goes on without him; nothing is held for him.
    room.alice.say("cy is gone").await;
    assert_eq!(ben.take().await, Took::Said("cy is gone".into()));
    assert_eq!(room.alice.take().await, Took::Own);
    assert_eq!(room.kept(), [] as [String; 0], "everyone it was for took it");
    ben.unwatch().await;
    assert_eq!(ben.watch().await.open().cloned().unwrap().devices, [room.alice.device(), ben.device()]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_request_dies_with_its_epoch_and_is_made_again_after_a_commit_without_it() {
    let (mut room, mut ben, cy) = three().await;
    let mut dee = Person::member(&room.d, "dee", "api", Role::Viewer).await;
    dee.watch().await;
    dee.give_key_packages(1).await;
    // Alice builds her add before Cy's role goes: it carries no removal.
    let add = room.alice.adding(&dee.key()).await;
    room.untrust("cy", "api").await;
    room.alice.post(add).await.expect("ordered: the first commit of its epoch");

    // Ben is passed the request, the commit that left it out, and the
    // request made again for the new epoch, which he commits.
    assert!(asks_to_remove(&ben.take().await, &cy));
    let Took::Commit(without, _) = ben.take().await else { panic!("no commit") };
    assert!(without.removed.is_empty());
    assert!(asks_to_remove(&ben.take().await, &cy));
    let commit = ben.committing();
    ben.post(commit).await.expect("the removal is ordered");
    assert!(matches!(ben.take().await, Took::Commit(_, OwnCommit::Applied)));
    ben.unwatch().await;
    assert_eq!(ben.watch().await.open().cloned().unwrap().devices, [room.alice.device(), ben.device(), dee.device()]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_a_commit_removed_is_passed_that_commit_and_nothing_after() {
    let mut room = Room::new().await;
    let mut ben = room.joined("ben", Role::Viewer).await;
    // A member removes nobody who still has a role
    // (a Viewer the Owner, here); an owner of the machine does, from the
    // chat alone.
    let removing = ben.chat.as_mut().unwrap().remove(&room.alice.key()).unwrap();
    let refused = ben.post(ChatPost::ToChat(removing.commit.into())).await;
    assert_eq!(refused, Err(ChatRefusal::NotYoursToRemove { device: room.alice.device() }));
    ben.chat.as_mut().unwrap().withdraw().unwrap();
    let removal = room.alice.chat.as_mut().unwrap().remove(&ben.key()).unwrap();
    room.alice.post(ChatPost::ToChat(removal.commit.into())).await.expect("ordered");
    assert!(matches!(room.alice.take().await, Took::Commit(_, OwnCommit::Applied)));
    room.alice.say("after ben").await;
    assert_eq!(room.alice.take().await, Took::Own);

    assert_eq!(ben.take().await, Took::Removed);
    assert_eq!(room.kept(), [] as [String; 0], "nothing sent after it is held for him");
    // He still has his role: outside the chat, he may wait to be let in again.
    assert_eq!(
        ben.post(ChatPost::ToChat(bytes::Bytes::new())).await,
        Err(ChatRefusal::NotInChat { device: ben.device() })
    );
    ben.give_key_packages(1).await;
    ben.unwatch().await;
    assert_eq!(ben.watch().await.open().cloned().unwrap().you, ChatStanding::Outside { key_packages: 1 });
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_let_in_again_before_it_took_its_removal_is_passed_the_removal_first_then_its_welcome() {
    let mut room = Room::new().await;
    let mut ben = room.joined("ben", Role::Editor).await;
    // Key packages given while in the chat are there when he is out of it.
    ben.give_key_packages(1).await;
    ben.unwatch().await;
    let removal = room.alice.chat.as_mut().unwrap().remove(&ben.key()).unwrap();
    room.alice.post(ChatPost::ToChat(removal.commit.into())).await.expect("ordered");
    assert!(matches!(room.alice.take().await, Took::Commit(_, OwnCommit::Applied)));
    room.alice.say("while ben was out").await;
    room.alice.let_in(&ben.key()).await;

    ben.watch().await;
    assert_eq!(ben.take().await, Took::Removed, "he learns he was out, and starts afresh");
    ben.forget_chat();
    ben.join().await;
    assert_eq!(ben.heard(), ["while ben was out"], "from the history, not from what was held");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_whose_only_device_lost_its_role_is_deleted_and_the_next_to_open_chat_starts_afresh() {
    let mut room = Room::unopened().await;
    // Another device of the owner's opens the session's chat.
    let mut ben = Person::paired(&room.d, &mut room.alice.link, "ben", "api").await;
    ben.watch().await;
    assert!(matches!(ben.open().await, ServerMsg::Done { .. }));
    room.alice.watch().await;
    room.alice.give_key_packages(1).await;
    assert!(room.alice.news().await.open().is_some());

    // Nobody is left who could commit his removal or let anyone in.
    let (who, session) = ("ben".to_string(), None);
    let (_, answer) = room.alice.link.ask(|id| ClientMsg::Untrust { id, who, session, check: false }).await;
    assert!(matches!(answer, ServerMsg::Untrusted { .. }), "{answer:?}");
    assert_eq!(room.alice.news().await.open(), None);
    assert_eq!(room.kept(), [] as [String; 0]);
    assert!(matches!(room.alice.open().await, ServerMsg::Done { .. }));
}

/// A watch that runs on as its session's chat ends and is opened afresh
/// is passed the new chat's items from its first, which count from 1
/// again.
#[tokio::test(flavor = "multi_thread")]
async fn a_watch_that_runs_on_as_its_chat_is_opened_afresh_is_passed_the_new_chats_items() {
    let mut room = Room::new().await;
    let _ben = room.joined("ben", Role::Editor).await;
    room.alice.say("in the first").await;
    // Alice's device, the only owner's, says it missed something: the chat
    // ends, and alice's watch is told so.
    let ended = room.alice.chat_id().unwrap();
    let chat = ended.clone();
    let epoch = room.alice.chat.as_ref().unwrap().epoch();
    let why = yori_proto::CannotFollow::Missed;
    let said = room.alice.ask(|id, session| ClientMsg::ChatCannotFollow { id, session, chat, epoch, why }).await;
    assert!(matches!(said, ServerMsg::Done { .. }), "{said:?}");
    while room.alice.news().await.open().is_some() {}
    // Alice's device opens it afresh, on the same watch, and speaks there.
    room.alice.chat = None;
    room.alice.forget_chat();
    assert!(matches!(room.alice.open().await, ServerMsg::Done { .. }));
    assert_ne!(room.alice.chat_id(), Some(ended), "a chat that ended is never opened again");
    room.alice.say("in the new").await;
    let first = tokio::time::timeout(std::time::Duration::from_secs(10), room.alice.item()).await;
    let first = first.expect("the new chat's first item never came to the watch that ran on");
    assert_eq!(first.order, 1, "{first:?}");
}
