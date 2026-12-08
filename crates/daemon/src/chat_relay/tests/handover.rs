//! A chat relay while its daemon hands over: a
//! request that would change anything is refused `Restarting` as a value,
//! a look still answers; a handover that fails tells every watch it may
//! ask again (`ChatAgain(Unsealed)`), and what was refused is then taken
//! once; a session that ends while sealed still ends its watches.

use super::carry_on::{connect, open_as, start_session, started};
use super::room::{Device, Machine, ROOMY, SESSION};
use super::watching::{until, watch};
use crate::worktrees::scratch::Scratch;
use bytes::Bytes;
use std::time::Duration;
use yori_chat::Text;
use yori_proto::{Again, ChatPost, ChatRefusal, ServerMsg};

#[tokio::test(flavor = "multi_thread")]
async fn while_sealed_a_change_is_refused_restarting_and_a_failed_handover_tells_the_watch_to_ask_again() {
    let home = Scratch::new();
    let (d, _) = started(&home).await;
    let session = start_session(&home, &d).await;
    let own = d.identity.device_key().unwrap();
    let device = *own.public().as_bytes();
    let mut chat = open_as(&d, session, &own);
    let mut link = connect(&d).await;
    let watching = watch(&mut link, 1).await;
    assert!(matches!(watching, (on, ServerMsg::ChatWatching { .. }) if on != 0), "{watching:?}");

    d.chat_relays.seal();
    let sent = chat.send(Text::new("across the handover").unwrap()).unwrap();
    let post = || ChatPost::ToChat(Bytes::from(sent.ciphertext.clone()));
    assert_eq!(d.chat_relays.post(session, &device, post()).unwrap(), Err(ChatRefusal::Restarting));
    assert!(
        d.chat_relays.look(session, &device, 0).unwrap().expect("its session lives").status.open().is_some(),
        "a look answers"
    );
    // The handover failed: the daemon carries on, and the watch is told.
    d.carry_on_relaying_chats().await;
    let again = until(&mut link, |msg| matches!(msg, ServerMsg::ChatAgain(_))).await;
    assert_eq!(again, ServerMsg::ChatAgain(Again::Unsealed));
    let posted = d.chat_relays.post(session, &device, post()).unwrap().unwrap();
    // Posted again by a client that didn't hear back: held once.
    assert_eq!(d.chat_relays.post(session, &device, post()).unwrap().unwrap(), posted);
}

#[tokio::test]
async fn a_session_that_ends_while_sealed_ends_its_watches_and_writes_nothing() {
    let machine = Machine::new(ROOMY);
    let _ana = Device::opening(&machine, SESSION);
    let mut woken = machine.relays.changes(SESSION);
    machine.relays.seal();
    machine.relays.session_ended(SESSION);
    // A watch is woken, finds its session gone and ends `SessionEnded`;
    // what it waits on goes with the session.
    let woke = tokio::time::timeout(Duration::from_secs(10), woken.changed()).await;
    assert!(matches!(woke, Ok(Ok(()))), "the watch was never woken: {woke:?}");
    let gone = tokio::time::timeout(Duration::from_secs(10), woken.changed()).await;
    assert!(matches!(gone, Ok(Err(_))), "what the watch waits on is kept: {gone:?}");
    assert!(machine.folder(SESSION).exists(), "a sealed relay wrote");
}

#[test]
fn a_drop_while_sealed_is_refused_restarting() {
    let machine = Machine::new(ROOMY);
    let ana = Device::opening(&machine, SESSION);
    machine.relays.seal();
    assert_eq!(machine.relays.drop_stuck(SESSION, &ana.key).unwrap(), Err(ChatRefusal::Restarting));
}
