//! A welcome offered to a person here, against
//! real daemons: while it waits for one, the home stands offered whatever
//! else the chat's status says meanwhile.

use super::{Chatting, device_of, member, session_of};
use crate::support::Machine;
use yori_client::Role;
use yori_client::chat::DeviceKey;
use yori_client::session_chat::{ChatEvent, Standing};

/// Whether `chatting` was told `device` is in the chat.
fn told_in(chatting: &Chatting, device: DeviceKey) -> bool {
    chatting.seen.iter().any(|event| matches!(event, ChatEvent::Status(s) if s.devices.contains(&device)))
}

#[tokio::test]
async fn an_offer_stays_offered_while_the_chat_changes_around_it() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    let mut bobs = Chatting::open(&bob, &session);
    bobs.until_standing(Standing::Inside).await;
    let (_kai_home, kai) = member(&studio, &bob, &session, "kai", Role::Editor).await;
    let mut kais = Chatting::open_accepting_nothing(&kai, &session);
    let offered = Standing::Offered { by: device_of(&studio.home), the_machine: true };
    kais.until_standing(offered).await;

    // Mia is let in by the next commit: kai is told the chat changed, and
    // its welcome still waits for a person.
    let (mia_home, mia) = member(&studio, &bob, &session, "mia", Role::Viewer).await;
    let mia_device = device_of(&mia_home.home);
    let mut mias = Chatting::open(&mia, &session);
    mias.until_up_to_date_inside().await;
    kais.until("mia in the chat", |c| told_in(c, mia_device)).await;
    assert_eq!(kais.standing(), Some(offered), "the offer was told away: {:#?}", kais.seen);
}
