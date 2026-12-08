//! An owner removes a device, against the session's
//! machine's real daemon: `yori chat --remove` at an owner's device takes
//! a member's device out of the chat, which keeps its role and waits,
//! never let in again by the record of the home that let it in; the same
//! from a member's device is refused `NotYoursToRemove`, and nobody
//! removes their own device.

use super::{Chatting, device_of, member, session_of};
use crate::support::{Machine, within};
use yori_client::Role;
use yori_client::chat::Refusal;
use yori_client::session_chat::{Happened, NotRemoved, Remover, Standing};

#[tokio::test]
async fn an_owner_takes_a_members_device_out_which_keeps_its_role_and_waits_and_a_member_cant() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    let mut bobs = Chatting::open(&bob, &session);
    bobs.until_standing(Standing::Inside).await;
    let (kai_home, kai) = member(&studio, &bob, &session, "kai", Role::Editor).await;
    let kai_device = device_of(&kai_home.home);
    let mut kais = Chatting::open(&kai, &session);
    kais.until_up_to_date_inside().await;
    let (_cy_home, cy) = member(&studio, &bob, &session, "cy", Role::Editor).await;
    let mut cys = Chatting::open(&cy, &session);
    cys.until_up_to_date_inside().await;

    // A member's device removes nobody who has a role; nobody their own.
    let bob_device = device_of(&studio.home);
    let refused = within("removing", cys.chat.remove(bob_device)).await;
    assert_eq!(refused, Ok(Err(NotRemoved::Refused(Refusal::NotYoursToRemove(bob_device)))));
    assert_eq!(within("removing", bobs.chat.remove(bob_device)).await, Ok(Err(NotRemoved::Yourself)));

    // At the command line of an owner's device: kai is taken out.
    let said = studio.yori(&["chat", session.as_str(), "--remove", "kai", "--yes", "--json"]);
    let said: serde_json::Value = serde_json::from_str(&said).unwrap();
    assert_eq!((&said["outcome"], &said["removed"]), (&"ok".into(), &true.into()), "{said}");
    let left = Happened::Left { device: kai_device, by: Remover::Device(bob_device) };
    cys.until("kai taken out by bob", |c| c.entries().iter().any(|entry| entry.what == left)).await;
    // Kai keeps its role and waits; bob's home lets it in no more.
    kais.until_standing(Standing::Waiting).await;
    bobs.until("kai waiting", |c| last_status_waits(c, kai_device)).await;
    bobs.say("after kai was taken out").await;
    cys.until_said("after kai was taken out").await;
    assert_eq!(kais.standing(), Some(Standing::Waiting), "let in again: {:?}", kais.seen);
    assert!(!kais.texts().iter().any(|said| said == "after kai was taken out"));
}

/// Whether the last status `chatting` was told has `device` waiting.
fn last_status_waits(chatting: &Chatting, device: [u8; 32]) -> bool {
    let last = chatting.seen.iter().rev().find_map(|event| match event {
        yori_client::session_chat::ChatEvent::Status(status) => Some(status),
        _ => None,
    });
    last.is_some_and(|status| status.waiting.contains(&device))
}
