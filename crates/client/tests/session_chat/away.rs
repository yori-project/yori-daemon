//! A home whose clients were all closed: what was said meanwhile waits
//! at the session's machine and is there when a client opens the chat
//! again; once the session ends, the chat's state goes
//! and what was kept stays, for 30 days.

use super::{Chatting, chat_states, member, session_of};
use crate::support::{Machine, WAIT, eventually, within};
use yori_client::Role;
use yori_client::chat::End;
use yori_client::session_chat::{ChatEvent, Placed, Standing};

#[tokio::test]
async fn a_home_that_was_away_catches_up_and_keeps_the_chat_once_the_session_ends() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let started = session_of(&bob).await;
    let session = started.session.clone();
    let mut bobs = Chatting::open(&bob, &session);
    bobs.until_standing(Standing::Inside).await;
    let (kai_home, kai) = member(&studio, &bob, &session, "kai", Role::Editor).await;
    let mut kais = Chatting::open(&kai, &session);
    kais.until_standing(Standing::Inside).await;
    kais.say("before the app closed").await;
    bobs.until_said("before the app closed").await;

    // Kai's app closes: nothing of this home works the chat.
    drop(kais);
    bobs.say("while you were away").await;
    bobs.say("and again").await;

    // Opened again: what was kept, then what waited, in the chat's order,
    // all of it told by the time the chat says it is up to date.
    let mut kais = Chatting::open(&kai, &session);
    kais.until("up to date", |c| c.seen.contains(&ChatEvent::UpToDate)).await;
    assert_eq!(kais.texts(), ["before the app closed", "while you were away", "and again"]);
    let orders: Vec<u64> = kais
        .entries()
        .iter()
        .filter_map(|entry| match entry.placed {
            Placed::Ordered { order, .. } => Some(order),
            Placed::PassedOn { .. } | Placed::NotOrdered { .. } => None,
        })
        .collect();
    assert!(orders.is_sorted(), "kept in the chat's order: {orders:?}");
    kais.until_standing(Standing::Inside).await;

    // The session ends: its chat with it. Each home's state of it goes,
    // and what it kept stays.
    within("ending the terminal", bob.end(&started.terminal)).await.unwrap();
    // Its last terminal removed once it exited, the session goes.
    eventually(WAIT, async || bob.remove(&started.terminal).await).await.expect("the terminal removed");
    let ended = ChatEvent::Ended(End::SessionEnded);
    kais.until("the session's end", |c| c.seen.contains(&ended)).await;
    assert_eq!(within("the chat's end", kais.chat.next()).await, None, "nothing follows");
    assert_eq!(chat_states(&kai_home.home), Vec::<std::path::PathBuf>::new(), "the chat's state is deleted");
    let kept = super::files_under(&kai_home.home.join("chat/machines"));
    assert!(kept.iter().any(|file| file.ends_with("gone")), "when it ended is written: {kept:?}");
    let mut reopened = Chatting::open(&kai, &session);
    reopened.until("what was kept, told again", |c| c.texts().len() == 3).await;
}

/// A member whose only session ends is told so, and that the machine lets
/// its home in no more, on the connection's stream (#231): with the
/// closing packet's reason lost, its client still never shows the machine
/// offline, nor dials it again.
#[tokio::test]
async fn a_member_whose_only_session_ends_is_shown_it_ended_never_offline_though_the_closing_packet_is_lost() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let started = session_of(&bob).await;
    let session = started.session.clone();
    let mut bobs = Chatting::open(&bob, &session);
    bobs.until_standing(Standing::Inside).await;
    let (_kai_home, kai) = member(&studio, &bob, &session, "kai", Role::Editor).await;
    kai.lose_close_reasons_for_tests();
    let mut kais = Chatting::open(&kai, &session);
    kais.until_standing(Standing::Inside).await;
    // Every state Kai's client shows the machine in, from here.
    let mut states = kai.state();
    let shown = tokio::spawn(async move {
        let mut shown = Vec::new();
        while let Some(state) = states.next().await {
            let told = matches!(state, yori_client::MachineState::NotTrusted { .. });
            shown.push(state);
            if told {
                return shown;
            }
        }
        shown
    });

    within("ending the terminal", bob.end(&started.terminal)).await.unwrap();
    eventually(WAIT, async || bob.remove(&started.terminal).await).await.expect("the terminal removed");
    let ended = ChatEvent::Ended(End::SessionEnded);
    kais.until("the session's end", |c| c.seen.contains(&ended)).await;
    let shown = within("told it is let in no more", shown).await.unwrap();
    assert!(matches!(shown.last(), Some(yori_client::MachineState::NotTrusted { .. })), "{shown:?}");
    let offline = shown.iter().any(|state| matches!(state, yori_client::MachineState::Offline { .. }));
    assert!(!offline, "shown offline: {shown:?}");
}
