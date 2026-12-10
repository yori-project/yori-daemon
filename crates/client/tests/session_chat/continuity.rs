//! The continuity rule, against real daemons: a
//! session's machine that opens the next chat as its own home and adds
//! everyone reads nothing, each home offering that welcome apart and none
//! joining it; and a re-add by the machine's own device into the very chat
//! a home was in is offered apart too, though that home saw it there. (A
//! re-add by another device it saw there, joined by itself, is the rule's
//! own test: `work::continuity`.)

use super::{Chatting, chat_states, device_of, let_in, member, paired, session_of};
use crate::support::{Machine, within};
use yori_client::Role;
use yori_client::session_chat::{ChatEvent, Standing};

/// Whether `chatting` was told `device` waits to be let in.
fn told_waiting(chatting: &Chatting, device: [u8; 32]) -> bool {
    chatting.seen.iter().any(|event| matches!(event, ChatEvent::Status(s) if s.waiting.contains(&device)))
}

/// The machine's own device's welcome is offered to `kais`, apart: it
/// joins nothing of it.
async fn offered_by_the_machine(kais: &mut Chatting, studio: &Machine, kai_home: &Machine) {
    let offered = Standing::Offered { by: device_of(&studio.home), the_machine: true };
    kais.until("the machine's welcome offered apart", |c| c.standing() == Some(offered)).await;
    assert!(chat_states(&kai_home.home).is_empty(), "kai holds a chat's state: it joined");
}

#[tokio::test]
async fn a_machine_that_opens_the_next_chat_as_its_own_home_and_adds_everyone_reads_nothing() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    // The chat is the laptop's; kai, let in by its invite, joins by itself.
    let (laptop, lap) = paired(&studio, &bob, "laptop").await;
    let mut laps = Chatting::open(&lap, &session);
    laps.until_standing(Standing::Inside).await;
    let kai_home = Machine::new();
    let kai = let_in(&studio, &lap, &session, &kai_home, "kai", Role::Editor).await;
    let kai_device = device_of(&kai_home.home);
    let mut kais = Chatting::open_accepting_nothing(&kai, &session);
    kais.until_up_to_date_inside().await;
    drop((kais, laps));
    // The laptop is trusted no more: no owner's device is left in its
    // chat, which ends. The machine opens the next as its own home, and
    // adds kai.
    let laptop_fingerprint = yori_net::key::fingerprint(&device_of(&laptop.home)).hex();
    studio.yori(&["trust", "rm", &laptop_fingerprint, "--yes"]);
    let mut bobs = Chatting::open(&bob, &session);
    bobs.until_standing(Standing::Inside).await;
    let mut kais = Chatting::open_accepting_nothing(&kai, &session);
    bobs.until("kai waiting", |c| told_waiting(c, kai_device)).await;
    assert_eq!(within("adding kai", bobs.chat.add(kai_device)).await, Ok(Ok(())));
    offered_by_the_machine(&mut kais, &studio, &kai_home).await;
}

#[tokio::test]
async fn a_re_add_by_the_machines_own_device_into_the_chat_a_home_was_in_is_offered_apart() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    // Kai is let in by bob's invite, the machine's own: a person accepts.
    let mut bobs = Chatting::open(&bob, &session);
    bobs.until_standing(Standing::Inside).await;
    let (kai_home, kai) = member(&studio, &bob, &session, "kai", Role::Editor).await;
    let mut kais = Chatting::open(&kai, &session);
    kais.until_up_to_date_inside().await;
    // Kai's state goes: asked out, and the machine's own client re-adds it
    // (its invite let kai in): offered apart, though kai saw it there.
    kais.close().await;
    lose_state(&kai_home);
    let mut kais = Chatting::open_accepting_nothing(&kai, &session);
    offered_by_the_machine(&mut kais, &studio, &kai_home).await;
}

/// Kai's chat state can't be read as its next client opens: it reports it
/// holds nothing of the chat, and is asked out.
fn lose_state(kai_home: &Machine) {
    for state in chat_states(&kai_home.home) {
        std::fs::write(&state, b"not a chat's state").unwrap();
    }
}
