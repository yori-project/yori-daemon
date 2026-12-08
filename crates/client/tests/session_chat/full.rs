//! A chat whose waiting list is full,
//! on a machine whose chat relay lets 2 devices wait at once
//! (`YORI_TEST_CHAT_BOUNDS=small`; 64 for real): a home that opens the
//! chat then is told so, as a value of its own (`yori chat` words it),
//! never left believing it waits.

use super::{Chatting, member, session_of};
use crate::support::Machine;
use yori_client::Role;
use yori_client::chat::{End, Refusal};
use yori_client::session_chat::{ChatEvent, Standing};

#[tokio::test]
async fn a_home_that_opens_a_chat_whose_waiting_list_is_full_is_told_so() {
    let studio = Machine::holding_little();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    // Bob opens the chat, then closes it: nobody lets anyone in meanwhile.
    let mut bobs = Chatting::open(&bob, &session);
    bobs.until_standing(Standing::Inside).await;
    drop(bobs);

    let mut waiting = Vec::new();
    for name in ["kai", "cy"] {
        let (home, client) = member(&studio, &bob, &session, name, Role::Viewer).await;
        let mut chat = Chatting::open(&client, &session);
        chat.until_standing(Standing::Waiting).await;
        waiting.push((home, client, chat));
    }
    let (_dee_home, dee) = member(&studio, &bob, &session, "dee", Role::Viewer).await;
    let mut dees = Chatting::open(&dee, &session);
    let full = ChatEvent::Ended(End::Refused(Refusal::TooManyWaiting(2)));
    dees.until("told the waiting list is full", |c| c.seen.contains(&full)).await;
    assert_eq!(dees.standing(), None, "it never stood waiting: {:?}", dees.seen);
}
