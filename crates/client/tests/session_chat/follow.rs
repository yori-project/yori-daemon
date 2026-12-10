//! "Can't follow", one rule, against the session's
//! machine's real daemon, the adder an owner's device that isn't the
//! machine's own (a paired laptop, which invited the member): a home
//! whose chat state was moved aside, or whose chat folder was put back
//! from an older copy, says it can't follow the chat, is asked out, held
//! back a while, and let in again with nobody acting.

use super::{Chatting, chat_states, device_of, files_under, let_in, paired, session_of};
use crate::support::Machine;
use yori_client::session_chat::{Happened, Standing};
use yori_client::{Client, Role, SessionId};

/// A session on a studio, a paired laptop in its chat, and kai, a member
/// the laptop invited, in it too.
struct Scene {
    studio: Machine,
    _laptop: Machine,
    /// The laptop's client of the studio, and its chat.
    lap: Client,
    laps: Chatting,
    kai_home: Machine,
    kai: Client,
    session: SessionId,
}

async fn kai_in_the_chat() -> Scene {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    let (laptop, lap) = paired(&studio, &bob, "laptop").await;
    let mut laps = Chatting::open(&lap, &session);
    laps.until_standing(Standing::Inside).await;
    let kai_home = Machine::new();
    let kai = let_in(&studio, &lap, &session, &kai_home, "kai", Role::Editor).await;
    let mut kais = Chatting::open(&kai, &session);
    kais.until_up_to_date_inside().await;
    // Each test changes kai's folder by hand next.
    kais.close().await;
    let marks = files_under(&kai_home.home.join("chat/clients"));
    assert!(marks.is_empty(), "a client of kai's home still marked running: {marks:?}");
    Scene { studio, _laptop: laptop, lap, laps, kai_home, kai, session }
}

/// Until the laptop's chat has kai joined twice: let in again.
async fn let_in_again(laps: &mut Chatting, kai: [u8; 32]) {
    let joined_again = |c: &Chatting| {
        let joins = c
            .entries()
            .into_iter()
            .filter(|entry| matches!(entry.what, Happened::Joined { device, .. } if device == kai));
        joins.count() == 2
    };
    laps.until("kai let in again", joined_again).await;
}

#[tokio::test]
async fn a_home_whose_chat_state_was_moved_aside_is_let_in_again_with_nobody_acting() {
    // Every machine kept for the test: one dropped is deleted.
    let Scene { studio: _studio, _laptop, lap: _lap, mut laps, kai_home, kai, session } = kai_in_the_chat().await;
    let kai_device = device_of(&kai_home.home);
    // Its state can't be read: moved aside as the next client reads it.
    let states = chat_states(&kai_home.home);
    assert_eq!(states.len(), 1, "{states:?}");
    std::fs::write(&states[0], b"not a chat's state").unwrap();
    let mut kais = Chatting::open(&kai, &session);
    kais.until_standing(Standing::Behind).await;
    let_in_again(&mut laps, kai_device).await;
    kais.until_up_to_date_inside().await;
    laps.say("after kai came back").await;
    kais.until_said("after kai came back").await;
}

#[tokio::test]
async fn a_home_whose_chat_folder_was_put_back_from_an_older_copy_is_let_in_again_with_nobody_acting() {
    let Scene { studio, _laptop, lap, mut laps, kai_home, kai, session } = kai_in_the_chat().await;
    let kai_device = device_of(&kai_home.home);
    let folder = kai_home.home.join("chat");
    let older = kai_home.home.join("chat.older");
    copy_folder(&folder, &older);
    // The chat moves on, and kai takes it: the laptop lets cy in.
    let cy_home = Machine::new();
    let cy = let_in(&studio, &lap, &session, &cy_home, "cy", Role::Editor).await;
    let mut cys = Chatting::open(&cy, &session);
    cys.until_up_to_date_inside().await;
    let mut kais = Chatting::open(&kai, &session);
    let cy_device = device_of(&cy_home.home);
    kais.until("cy joined", |c| {
        c.entries().iter().any(|entry| matches!(entry.what, Happened::Joined { device, .. } if device == cy_device))
    })
    .await;
    kais.until_up_to_date_inside().await;
    kais.close().await;
    // Kai's folder put back from before that, and something said in the
    // epoch it never reaches now.
    std::fs::remove_dir_all(&folder).unwrap();
    std::fs::rename(&older, &folder).unwrap();
    laps.say("past what kai's state holds").await;
    let mut kais = Chatting::open(&kai, &session);
    kais.until_standing(Standing::Behind).await;
    let_in_again(&mut laps, kai_device).await;
    kais.until_up_to_date_inside().await;
    laps.say("after kai came back").await;
    kais.until_said("after kai came back").await;
}

fn copy_folder(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let path = entry.path();
        let target = to.join(entry.file_name());
        match entry.file_type().unwrap().is_dir() {
            true => copy_folder(&path, &target),
            false => drop(std::fs::copy(&path, &target).unwrap()),
        }
    }
}
