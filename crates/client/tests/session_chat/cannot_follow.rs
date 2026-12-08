//! A home that can't take a commit the session's machine ordered: a member
//! sealed its parts so that this home can't open them, which the machine can't
//! check. The home gives the chat up and tells the machine, which asks the chat
//! to remove it as one behind; the client that let it in adds it again, and
//! passes it the chat. Nobody notices by hand.

use super::{Chatting, device_of, member, session_of};
use crate::support::Machine;
use yori_client::Role;
use yori_client::session_chat::{DAMAGE_NEXT_COMMIT, Happened, Remover, Standing};

#[tokio::test]
async fn a_home_that_cant_take_a_commit_is_asked_out_and_let_in_again_by_the_client_that_let_it_in() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    let mut bobs = Chatting::open(&bob, &session);
    bobs.until_standing(Standing::Inside).await;
    let (kai_home, kai) = member(&studio, &bob, &session, "kai", Role::Editor).await;
    let kai_device = device_of(&kai_home.home);
    let mut kais = Chatting::open(&kai, &session);
    kais.until_up_to_date_inside().await;
    kais.say("before").await;
    bobs.until_said("before").await;

    // The next change kai's client takes comes so that it can't take it:
    // bob's client adds bo, whom bob invited.
    std::fs::write(kai_home.home.join("chat").join(DAMAGE_NEXT_COMMIT), b"").unwrap();
    let (_bo_home, bo) = member(&studio, &bob, &session, "bo", Role::Editor).await;
    let mut bos = Chatting::open(&bo, &session);
    bos.until_standing(Standing::Inside).await;

    // Kai's home gives the chat up and says so; the machine asks it out,
    // and bob's client commits that, then adds kai again (bob's invite let
    // kai in) and passes it the chat.
    let left = Happened::Left { device: kai_device, by: Remover::Machine };
    bobs.until("kai asked out", |c| c.entries().iter().any(|entry| entry.what == left)).await;
    let joined_again = |c: &Chatting| {
        let joins = c
            .entries()
            .into_iter()
            .filter(|entry| matches!(entry.what, Happened::Joined { device, .. } if device == kai_device));
        joins.count() == 2
    };
    bobs.until("kai let in again", joined_again).await;
    kais.until_said("before").await;
    bobs.say("after kai came back").await;
    kais.until_said("after kai came back").await;
    kais.say("back").await;
    bobs.until_said("back").await;
    assert!(kais.seen.iter().any(|event| matches!(event, yori_client::session_chat::ChatEvent::Refused(_))));
}

#[tokio::test]
async fn a_chat_no_owners_device_can_follow_ends_and_an_owners_opens_a_new_one_letting_the_members_in_again() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    let mut bobs = Chatting::open(&bob, &session);
    bobs.until_standing(Standing::Inside).await;
    let (kai_home, kai) = member(&studio, &bob, &session, "kai", Role::Editor).await;
    let kai_device = device_of(&kai_home.home);
    let mut kais = Chatting::open(&kai, &session);
    kais.until_up_to_date_inside().await;
    kais.say("in the first chat").await;
    bobs.until_said("in the first chat").await;

    // Bob's, the only owner's device in the chat, can't take the next
    // change: nobody left in the chat may let anyone in.
    std::fs::write(studio.home.join("chat").join(DAMAGE_NEXT_COMMIT), b"").unwrap();
    let (_bo_home, bo) = member(&studio, &bob, &session, "bo", Role::Editor).await;
    let mut bos = Chatting::open(&bo, &session);
    // The machine ends that chat; bob's client opens a new one, and lets
    // kai and bo in again by the invites that let them in.
    // Bo's welcome into the first chat was offered as the chat ended (the
    // machine's own device let it in): in the new one, offered again.
    let in_new = |c: &Chatting| {
        let offers = c.seen.iter().filter(|event| {
            matches!(event, yori_client::session_chat::ChatEvent::Status(s) if matches!(s.standing, Standing::Offered { .. }))
        });
        c.standing() == Some(Standing::Inside) && offers.count() >= 2
    };
    bos.until("bo in the new chat", in_new).await;
    let joined = |c: &Chatting| {
        let joins = c
            .entries()
            .into_iter()
            .filter(|entry| matches!(entry.what, Happened::Joined { device, .. } if device == kai_device));
        joins.count() == 2
    };
    kais.until("kai in the new chat", joined).await;
    bobs.say("in the new chat").await;
    kais.until_said("in the new chat").await;
    bos.until_said("in the new chat").await;
    // Every home keeps what it had of the first.
    assert!(kais.texts().contains(&"in the first chat".to_string()));
}
