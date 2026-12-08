//! A welcome this home can't join: its key package's
//! secret isn't in this home's chat folder (something else gave it), so
//! the home says it can't follow the chat (`Welcome`), keeps nothing of
//! it, and the machine takes it as behind, to be let in again.

use super::{Chatting, chat_states, device_of, member, session_of};
use crate::support::{Machine, within};
use std::sync::Arc;
use yori_chat::{ChatKey, Clock, Home, MemoryStores, Time};
use yori_client::Role;
use yori_client::session_chat::{ChatEvent, Happened, Refused, Standing};

struct WallClock;

impl Clock for WallClock {
    fn now(&self) -> Time {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
        Time::from_unix_millis(u64::try_from(since.as_millis()).unwrap())
    }
}

#[tokio::test]
async fn a_welcome_this_home_cant_join_is_reported_and_nothing_of_it_is_kept() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    let mut bobs = Chatting::open(&bob, &session);
    bobs.until_standing(Standing::Inside).await;
    let (kai_home, kai) = member(&studio, &bob, &session, "kai", Role::Editor).await;
    let kai_device = device_of(&kai_home.home);

    // Key packages of kai's device, given by something other than kai's
    // chat folder (a client of kai's home that kept nothing): bob's
    // client adds kai with one, and the welcome waits for kai's device.
    let device_key = yori_net::key::load(&kai_home.home).unwrap();
    let key = ChatKey::generate().unwrap();
    let bound = key.bind(&device_key);
    let elsewhere = Home::new(key, bound, MemoryStores::default(), Arc::new(WallClock)).unwrap();
    let packages = vec![elsewhere.key_package().unwrap()];
    assert_eq!(within("giving", kai.give_chat_key_packages(&session, packages)).await, Ok(Ok(())));
    let joined = |c: &super::Chatting| {
        c.entries().iter().any(|entry| matches!(entry.what, Happened::Joined { device, .. } if device == kai_device))
    };
    bobs.until("kai's device added", joined).await;

    // Kai's own client never gave key packages there: told it is joining,
    // it can't join the welcome, holds no state of the chat, and says so.
    let mut kais = Chatting::open(&kai, &session);
    kais.until("the welcome refused", |c| {
        c.seen.iter().any(|event| matches!(event, ChatEvent::Refused(Refused::Item { .. })))
    })
    .await;
    kais.until_standing(Standing::Behind).await;
    assert_eq!(chat_states(&kai_home.home), Vec::<std::path::PathBuf>::new());
    assert!(kais.entries().is_empty(), "nothing kept: {:?}", kais.entries());
}
