//! Only an owner's device opens a session's chat and lets others in: a member
//! who opens chat first waits for an owner to; a machine paired with the
//! session's machine is let in by the client whose window paired it, in every
//! session there; and a session is kept by its id however it is named.

use super::{Chatting, device_of, member, paired, session_of};
use crate::support::Machine;
use yori_client::Role;
use yori_client::SessionId;
use yori_client::session_chat::{Happened, Standing};

#[tokio::test]
async fn a_member_who_opens_chat_first_waits_for_an_owner_and_a_paired_machine_is_let_in_by_its_window() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let started = session_of(&bob).await;
    let session = started.session.clone();
    let (_kai_home, kai) = member(&studio, &bob, &session, "kai", Role::Editor).await;

    // Kai first: refused as no owner's device, kai waits for one.
    let mut kais = Chatting::open(&kai, &session);
    kais.until_standing(Standing::Unopened).await;

    // Opened by name: the chat is kept by the session's id all the same.
    let name = bob.session_name(&session).expect("listed");
    let mut bobs = Chatting::open(&bob, &SessionId::new(name.as_str()));
    bobs.until_standing(Standing::Inside).await;
    kais.until_standing(Standing::Inside).await;
    bobs.say("hello kai").await;
    kais.until_said("hello kai").await;
    drop(bobs);
    let mut bobs = Chatting::open(&bob, &session);
    bobs.until("what was kept, by the id", |c| c.texts() == ["hello kai"]).await;

    // A laptop paired by bob's window: let in by bob's client, in this
    // session and in one started after.
    let (laptop_home, laptop) = paired(&studio, &bob, "laptop").await;
    let laptop_device = device_of(&laptop_home.home);
    let mut laptops = Chatting::open(&laptop, &session);
    laptops.until_said("hello kai").await;
    let added = Happened::Joined { device: laptop_device, added_by: device_of(&studio.home) };
    kais.until("the laptop's join", |c| c.entries().iter().any(|entry| entry.what == added)).await;
    let later = session_of(&bob).await.session;
    let mut bobs_later = Chatting::open(&bob, &later);
    bobs_later.until_standing(Standing::Inside).await;
    let mut laptops_later = Chatting::open(&laptop, &later);
    laptops_later.until_standing(Standing::Inside).await;
}
