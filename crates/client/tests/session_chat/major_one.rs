//! A session's chat said in major 1 by the client crate: the machine's
//! own home, its client speaking major 1, opens the chat, adds a Viewer
//! whose client speaks legacy, and is passed what they say. Clients offer
//! legacy until major 1 carries every message they send, so the home's
//! chat goes through the crate's seam for tests, and its invite through a
//! legacy client of the same home. Sending asks which terminal the client
//! runs in, which major 1 doesn't carry yet, so the home in major 1 only
//! reads here; what major 1 posts is the daemon's tests'.

use super::{Chatting, device_of, member, session_of};
use crate::support::{Machine, within};
use yori_client::session_chat::{Happened, Standing};
use yori_client::{Client, Role};

#[tokio::test]
async fn a_home_speaking_major_1_opens_the_chat_adds_a_member_in_legacy_and_reads_what_they_say() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    let connecting = Client::connect_in_major_one_for_tests(studio.options("bob"));
    let bob_in_one = within("connecting in major 1", connecting).await.expect("connected in major 1");

    let mut bobs = Chatting::open(&bob_in_one, &session);
    bobs.until_standing(Standing::Inside).await;

    let (kai_home, kai) = member(&studio, &bob, &session, "kai", Role::Viewer).await;
    let mut kais = Chatting::open(&kai, &session);
    kais.until_standing(Standing::Inside).await;
    let joined = Happened::Joined { device: device_of(&kai_home.home), added_by: device_of(&studio.home) };
    assert!(kais.entries().iter().any(|entry| entry.what == joined), "added by the home speaking major 1");

    kais.say("said in legacy").await;
    bobs.until_said("said in legacy").await;
    assert!(bobs.messages().contains(&(device_of(&kai_home.home), "said in legacy".into())), "as kai's");
}
