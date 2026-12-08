//! Homes chat together in a session: two both ways, then a third, each
//! newcomer let in by an invite and added by the inviter's client, which
//! passes it the whole chat it keeps.

use super::{Chatting, device_of, member, session_of};
use crate::support::Machine;
use yori_client::Role;
use yori_client::session_chat::{Happened, Placed, Standing};

#[tokio::test]
async fn homes_chat_both_ways_and_each_newcomer_an_invite_let_in_is_added_by_the_inviters_client_with_the_whole_chat() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    let bob_device = device_of(&studio.home);

    // The first home to open the session's chat makes it.
    let mut bobs = Chatting::open(&bob, &session);
    bobs.until_standing(Standing::Inside).await;
    bobs.say("before anyone came").await;

    // Kai, let in as a Viewer by an invite bob's client confirmed, opens
    // the chat: waits, and bob's client adds exactly kai's device by
    // itself and passes the chat on. Viewers chat too.
    let (kai_home, kai) = member(&studio, &bob, &session, "kai", Role::Viewer).await;
    let kai_device = device_of(&kai_home.home);
    let mut kais = Chatting::open(&kai, &session);
    kais.until_standing(Standing::Inside).await;
    kais.until_said("before anyone came").await;
    let passed_on = kais.entries().into_iter().find(|entry| matches!(&entry.what, Happened::Message { .. })).cloned();
    assert_eq!(passed_on.map(|entry| entry.placed), Some(Placed::PassedOn { by: bob_device }));
    let joined = Happened::Joined { device: kai_device, added_by: bob_device };
    assert!(kais.entries().iter().any(|entry| entry.what == joined), "kai sees it joined, added by bob");
    bobs.until("kai's join shown to bob", |c| c.entries().iter().any(|entry| entry.what == joined)).await;

    kais.say("hello from a viewer").await;
    bobs.until_said("hello from a viewer").await;
    bobs.say("hello kai").await;
    kais.until_said("hello kai").await;
    assert!(bobs.messages().contains(&(kai_device, "hello from a viewer".into())), "bob reads kai's, as kai's");

    // Lin, a third: the whole chat so far, everyone's, and then a group.
    let (lin_home, lin) = member(&studio, &bob, &session, "lin", Role::Editor).await;
    let lin_device = device_of(&lin_home.home);
    let mut lins = Chatting::open(&lin, &session);
    lins.until_standing(Standing::Inside).await;
    lins.until("the whole chat passed to lin", |c| c.texts().len() >= 3).await;
    assert_eq!(lins.texts(), ["before anyone came", "hello from a viewer", "hello kai"]);
    lins.say("hello both").await;
    bobs.until_said("hello both").await;
    kais.until_said("hello both").await;
    kais.say("hello lin").await;
    lins.until_said("hello lin").await;
    bobs.until_said("hello lin").await;
    let added = Happened::Joined { device: lin_device, added_by: bob_device };
    kais.until("lin's join shown to kai", |c| c.entries().iter().any(|entry| entry.what == added)).await;
}
