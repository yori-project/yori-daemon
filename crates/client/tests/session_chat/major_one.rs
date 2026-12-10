//! A session's chat between majors: the machine's own home, its client
//! in major 1 as every client of this build is, opens the chat, adds a
//! Viewer whose client offers legacy alone, as 0.1.1's does, is passed
//! what they say and posts what it says (sending asks first which terminal
//! the client runs in).

use super::{Chatting, device_of, let_in_as, session_of};
use crate::support::Machine;
use yori_client::session_chat::{Happened, Standing};
use yori_client::{Options, Role};
use yori_proto::major::Major;

#[tokio::test]
async fn a_home_in_major_1_opens_the_chat_adds_a_member_in_legacy_and_each_reads_what_the_other_says() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    assert_eq!(bob.major_for_tests(), Some(Major::One), "the home's client settled major 1");
    let session = session_of(&bob).await.session;

    let mut bobs = Chatting::open(&bob, &session);
    bobs.until_standing(Standing::Inside).await;

    let kai_home = Machine::new();
    let legacy = Options::offering_legacy_alone;
    let kai = let_in_as(&studio, &bob, &session, &kai_home, ("kai", Role::Viewer), legacy).await;
    assert_eq!(kai.major_for_tests(), Some(Major::Legacy), "the member's client offered legacy alone");
    let mut kais = Chatting::open(&kai, &session);
    kais.until_standing(Standing::Inside).await;
    let joined = Happened::Joined { device: device_of(&kai_home.home), added_by: device_of(&studio.home) };
    assert!(kais.entries().iter().any(|entry| entry.what == joined), "added by the home in major 1");

    kais.say("said in legacy").await;
    bobs.until_said("said in legacy").await;
    assert!(bobs.messages().contains(&(device_of(&kai_home.home), "said in legacy".into())), "as kai's");

    bobs.say("said in major 1").await;
    kais.until_said("said in major 1").await;
    assert!(kais.messages().contains(&(device_of(&studio.home), "said in major 1".into())), "as the home's");
}
