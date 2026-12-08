//! A home whose role in the session is taken away: its chat ends, its
//! state of the chat is deleted, the session's machine asks the chat to
//! remove its device and a client in the chat commits it, and it reads
//! nothing said after. Let in again, it waits and is added
//! afresh by the client that let it in.

use super::{Chatting, chat_states, device_of, let_in, member, session_of};
use crate::support::{Machine, within};
use yori_client::Role;
use yori_client::chat::End;
use yori_client::session_chat::{ChatEvent, Happened, Passing, Placed, Remover, Standing};

#[tokio::test]
async fn a_removed_home_reads_nothing_more_its_state_is_deleted_and_it_is_let_in_again() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    let mut bobs = Chatting::open(&bob, &session);
    bobs.until_standing(Standing::Inside).await;
    let (kai_home, kai) = member(&studio, &bob, &session, "kai", Role::Editor).await;
    // Kai has a role in another session too, so it stays trusted there
    // and its client goes on reaching the machine.
    let elsewhere = session_of(&bob).await.session;
    let_in(&studio, &bob, &elsewhere, &kai_home, "kai", Role::Viewer).await;
    let kai_device = device_of(&kai_home.home);
    let mut kais = Chatting::open(&kai, &session);
    kais.until_standing(Standing::Inside).await;
    kais.say("before").await;
    bobs.until_said("before").await;

    // Kai's role is taken away: kai's chat ends at once, its state goes.
    let preview = within("previewing", bob.untrust_preview("kai", Some(&session))).await.unwrap();
    within("untrusting", bob.untrust(&preview)).await.unwrap();
    let ended = ChatEvent::Ended(End::NoRole);
    kais.until("kai's chat ending", |c| c.seen.contains(&ended)).await;
    assert_eq!(chat_states(&kai_home.home), Vec::<std::path::PathBuf>::new(), "kai's state of the chat is deleted");
    // Bob's client commits the machine's request: everyone sees it.
    let left = Happened::Left { device: kai_device, by: Remover::Machine };
    bobs.until("kai's leaving", |c| c.entries().iter().any(|entry| entry.what == left)).await;
    bobs.say("after kai left").await;
    drop(kais);

    // Let in again by an invite bob's client confirms: kai waits, bob's
    // client adds it afresh, and passes on the chat it keeps. What was
    // said while kai was out comes only that way.
    let kai = let_in(&studio, &bob, &session, &kai_home, "kai", Role::Editor).await;
    let mut kais = Chatting::open(&kai, &session);
    kais.until_said("after kai left").await;
    assert_eq!(within("asking", bobs.chat.passing(kai_device)).await, Ok(Passing::Here { whole: true }));
    kais.until_standing(Standing::Inside).await;
    let after = kais
        .entries()
        .into_iter()
        .find(|entry| matches!(&entry.what, Happened::Message { text, .. } if text == "after kai left"));
    assert_eq!(after.map(|entry| entry.placed), Some(Placed::PassedOn { by: device_of(&studio.home) }));
    kais.say("back").await;
    bobs.until_said("back").await;
}

/// A home its machine stopped trusting while its client was away: the
/// machine refuses its key when it dials again, so its chat can never be
/// watched again, and ends saying so, rather than waiting for a
/// connection that never comes (D27: the transport tells).
#[tokio::test]
async fn a_home_no_longer_trusted_while_away_is_told_so_and_its_chat_ends() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    let mut bobs = Chatting::open(&bob, &session);
    bobs.until_standing(Standing::Inside).await;
    let (kai_home, kai) = member(&studio, &bob, &session, "kai", Role::Editor).await;
    let mut kais = Chatting::open(&kai, &session);
    kais.until_standing(Standing::Inside).await;

    kai.hold_disconnected(true);
    kais.until("kai away", |c| c.seen.contains(&ChatEvent::Away)).await;
    // A live invite keeps studio listening, so kai's dial is answered.
    let ten = std::time::Duration::from_secs(600);
    let _listening =
        within("inviting", bob.invite(&session, Role::Viewer, ten, yori_client::JoinFrom::Networks)).await.unwrap();
    let preview = within("previewing", bob.untrust_preview("kai", None)).await.unwrap();
    within("untrusting", bob.untrust(&preview)).await.unwrap();
    kai.hold_disconnected(false);

    let cut_off = |c: &Chatting| c.seen.iter().any(|event| matches!(event, ChatEvent::Ended(End::CutOff { .. })));
    kais.until("kai's chat ending, cut off", cut_off).await;
    let Some(ChatEvent::Ended(End::CutOff { why })) = kais.seen.last() else {
        panic!("the chat ended otherwise: {:?}", kais.seen.last())
    };
    assert!(why.starts_with("your access to ") && why.ends_with(" was removed"), "{why}");
    assert_eq!(kais.chat.next().await, None, "nothing follows");
    // Its role over, its chat is given up as the session's end gives it up.
    assert!(super::chat_states(&kai_home.home).is_empty(), "its chat's state is kept");
}
