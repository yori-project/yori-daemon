//! Two clients of one home chat at once: the app and a
//! `yori chat`, say. Each step locks the home's chat folder, so neither
//! seals from a state the other moved past, and each tells what the
//! other kept.

use super::{Chatting, member, session_of};
use crate::support::{Machine, within};
use yori_client::Role;
use yori_client::session_chat::Standing;

#[tokio::test]
async fn two_clients_of_one_home_chat_at_once_and_each_tells_what_the_other_kept() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    let mut bobs = Chatting::open(&bob, &session);
    bobs.until_standing(Standing::Inside).await;
    let (kai_home, kai) = member(&studio, &bob, &session, "kai", Role::Editor).await;
    let mut kais = Chatting::open(&kai, &session);
    kais.until_standing(Standing::Inside).await;

    // A second client of kai's home, as `yori chat` beside the app.
    let other = within(
        "a second client",
        yori_client::Client::connect_to_with(kai_home.options("kai"), &kai_remote_name(&kai_home).await),
    )
    .await
    .unwrap();
    let mut others = Chatting::open(&other, &session);
    others.until_standing(Standing::Inside).await;
    let sends = (0..3).map(|n| format!("app {n}")).zip((0..3).map(|n| format!("cli {n}")));
    for (app, cli) in sends {
        let (said_app, said_cli) = tokio::join!(kais.chat.send(app.as_str()), others.chat.send(cli.as_str()));
        assert!(matches!((&said_app, &said_cli), (Ok(Ok(_)), Ok(Ok(_)))), "{said_app:?} {said_cli:?}");
    }
    for chatting in [&mut kais, &mut others, &mut bobs] {
        chatting.until("all six", |c| c.texts().len() == 6).await;
        let mut texts = chatting.texts();
        texts.sort();
        assert_eq!(texts, ["app 0", "app 1", "app 2", "cli 0", "cli 1", "cli 2"]);
    }
}

/// The name kai's home dials the studio by.
async fn kai_remote_name(kai_home: &Machine) -> String {
    let local = kai_home.connect("kai").await;
    let machines = within("kai's machines", local.machines()).await.unwrap();
    machines.first().expect("kai dials the studio").name.clone()
}

/// Two clients of the owner's home open a session's chat at once, before
/// it has one: both make it from the home's one state, one is opened and
/// the other told it is open already, and both are in it then (the app
/// and a `yori chat` started together; S-125 found the second losing the
/// home's state of the chat the first opened).
#[tokio::test]
async fn two_clients_of_one_home_opening_a_chat_at_once_are_both_in_it() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    let second = studio.connect("bob").await;
    let mut bobs = Chatting::open(&bob, &session);
    let mut seconds = Chatting::open(&second, &session);
    bobs.until_standing(Standing::Inside).await;
    seconds.until_standing(Standing::Inside).await;
    seconds.say("both in it").await;
    bobs.until_said("both in it").await;
}
