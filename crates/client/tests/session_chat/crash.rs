//! A client that dies while it sends: the message it
//! sealed is set aside in the home's chat folder, posted or not. The
//! next client of the home posts it if the session's machine never took
//! it, and never twice: everyone reads it once, the home keeps it once.

use super::{Chatting, member, session_of};
use crate::support::Machine;
use yori_client::Role;
use yori_client::session_chat::{ChatEvent, Dying, Standing};

#[tokio::test]
async fn what_a_client_that_died_sending_sealed_is_posted_by_the_next_client_of_its_home_and_read_once() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    let mut bobs = Chatting::open(&bob, &session);
    bobs.until_standing(Standing::Inside).await;
    let (_kai_home, kai) = member(&studio, &bob, &session, "kai", Role::Editor).await;

    let said = [
        ("sealed, then its client died", Dying::BeforePosting),
        ("taken, then its client died", Dying::BeforeHearingBack),
    ];
    for (text, dying) in said {
        let mut kais = Chatting::open(&kai, &session);
        kais.until_up_to_date_inside().await;
        kais.chat.die_while_sending_for_tests(text, dying).await.expect("it dies sending");
        drop(kais);
        // The next client of kai's home, up to date, has it once.
        let mut next = Chatting::open(&kai, &session);
        next.until_up_to_date_inside().await;
        next.until_said(text).await;
        assert_eq!(next.texts().iter().filter(|said| *said == text).count(), 1, "{:?}", next.texts());
    }
    // Bob reads each once: anything posted twice would come before this.
    let mut kais = Chatting::open(&kai, &session);
    kais.until_up_to_date_inside().await;
    kais.say("after both").await;
    bobs.until_said("after both").await;
    for (text, _) in said {
        assert_eq!(bobs.texts().iter().filter(|said| *said == text).count(), 1, "{:?}", bobs.texts());
    }
    assert!(!bobs.seen.iter().any(|event| matches!(event, ChatEvent::Refused(_))), "{:?}", bobs.seen);
}
