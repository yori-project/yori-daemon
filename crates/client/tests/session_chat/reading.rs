//! What the app needs of a session's chat besides its entries: each device's
//! role and what its person hasn't read, as the session's machine tells them, a
//! read on one of a person's clients going on all of them; the waiting devices
//! this home's client adds by itself; and the sessions whose chat this home
//! holds.

use super::{Chatting, device_of, member, paired, session_of};
use crate::support::{Machine, within};
use yori_client::Role;
use yori_client::session_chat::{ChatEvent, ChatStatus, Happened, Placed, Standing};

/// The last status a chat was told.
fn status(chatting: &Chatting) -> Option<&ChatStatus> {
    chatting.seen.iter().rev().find_map(|event| match event {
        ChatEvent::Status(status) => Some(status),
        _ => None,
    })
}

fn unread(chatting: &Chatting) -> Option<u64> {
    status(chatting).map(|status| status.unread)
}

/// The order of the last message `chatting` kept.
fn last_order(chatting: &Chatting) -> u64 {
    let order = |entry: &&yori_client::session_chat::Entry| match (&entry.what, entry.placed) {
        (Happened::Message { .. }, Placed::Ordered { order, .. }) => Some(order),
        _ => None,
    };
    chatting.entries().iter().filter_map(order).max().expect("a message kept")
}

#[tokio::test]
async fn roles_and_unread_are_the_machines_and_a_read_on_one_of_a_persons_clients_goes_on_all() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    let bob_device = device_of(&studio.home);
    let mut bobs = Chatting::open(&bob, &session);
    bobs.until_standing(Standing::Inside).await;
    assert_eq!(
        within("held", bob.chats_held()).await.unwrap(),
        std::slice::from_ref(&session),
        "this home holds the chat now"
    );

    let (laptop, lap) = paired(&studio, &bob, "laptop").await;
    let mut laps = Chatting::open(&lap, &session);
    laps.until_up_to_date_inside().await;
    let (kai_home, kai) = member(&studio, &bob, &session, "kai", Role::Viewer).await;
    let kai_device = device_of(&kai_home.home);
    let mut kais = Chatting::open(&kai, &session);
    kais.until_up_to_date_inside().await;

    let roles = &status(&kais).expect("a status").roles;
    let laptop_device = device_of(&laptop.home);
    for (device, role) in [(bob_device, Role::Owner), (laptop_device, Role::Owner), (kai_device, Role::Viewer)] {
        assert!(roles.contains(&(device, role)), "{device:?} as {role:?} among {roles:?}");
    }

    kais.say("one").await;
    kais.say("two").await;
    bobs.until("two unread at bob", |c| unread(c) == Some(2)).await;
    laps.until("two unread at the laptop", |c| unread(c) == Some(2) && c.texts().len() == 2).await;
    kais.until("nothing of his own unread", |c| c.texts().len() == 2).await;
    assert_eq!(unread(&kais), Some(0));

    // Read on the laptop: the owners' one count goes at bob's client too.
    within("reading", laps.chat.read(last_order(&laps))).await.unwrap();
    bobs.until("read on the laptop, read at bob", |c| unread(c) == Some(0)).await;
    laps.until("read at the laptop", |c| unread(c) == Some(0)).await;

    // A handle to the requests outlives the chat only to say it is closed.
    let requests = kais.chat.requests();
    drop(kais);
    let closed = within("asking a dropped chat", requests.read(1)).await;
    assert!(matches!(closed, Err(yori_client::Error::Closed)), "{closed:?}");
}

#[tokio::test]
async fn a_device_this_homes_client_let_in_is_told_as_one_it_adds_by_itself() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    let mut bobs = Chatting::open(&bob, &session);
    bobs.until_standing(Standing::Inside).await;
    drop(bobs);

    // Kai, let in by bob's invite, waits while no client of bob's runs.
    let (kai_home, kai) = member(&studio, &bob, &session, "kai", Role::Editor).await;
    let kai_device = device_of(&kai_home.home);
    let mut kais = Chatting::open(&kai, &session);
    kais.until_standing(Standing::Waiting).await;

    // Bob's next client is told kai waits, as one it adds itself, and does.
    let mut bobs = Chatting::open(&bob, &session);
    bobs.until("kai waiting, told", |c| status(c).is_some_and(|s| s.waiting.contains(&kai_device))).await;
    let told = status(&bobs).unwrap();
    assert_eq!(told.adding, [kai_device], "{told:?}");
    kais.until_standing(Standing::Inside).await;
}
