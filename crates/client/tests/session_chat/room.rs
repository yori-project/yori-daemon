//! A piece of history the session's machine has no room for, against its real
//! daemon with small bounds (`YORI_TEST_CHAT_BOUNDS=small`: 32 KiB counted past
//! each chat's first 16): one session's away device holds the machine nearly
//! full, so the history bob's client passes to a device let into another
//! session is refused `MachineFull`; once the away device takes what it was
//! held, the machine says there is room, and the history goes on with nobody
//! acting.

use super::{Chatting, member, session_of};
use crate::support::Machine;
use yori_client::Role;
use yori_client::session_chat::{ChatEvent, Standing};

/// A line of about 3.5 KiB, numbered: sealed, about 4.1 KiB.
fn line(n: usize) -> String {
    format!("{n:02} {}", "z".repeat(3500))
}

#[tokio::test]
async fn a_piece_of_history_the_machine_has_no_room_for_goes_on_once_it_has() {
    let studio = Machine::holding_little();
    let bob = studio.connect("bob").await;
    let (filling, other) = (session_of(&bob).await.session, session_of(&bob).await.session);
    let mut bobs_filling = Chatting::open(&bob, &filling);
    bobs_filling.until_standing(Standing::Inside).await;
    let (_kai_home, kai) = member(&studio, &bob, &filling, "kai", Role::Editor).await;
    let mut kais = Chatting::open(&kai, &filling);
    kais.until_up_to_date_inside().await;
    drop(kais);

    // The history the other session's newcomer is to be passed.
    let mut bobs_other = Chatting::open(&bob, &other);
    bobs_other.until_standing(Standing::Inside).await;
    for n in 0..8 {
        bobs_other.say(&line(n)).await;
    }
    // Kai, away, is held eleven long messages: 46 KiB, 30 of them counted,
    // short of the 32 the machine counts, so none is pushed out.
    for n in 0..11 {
        bobs_filling.say(&line(n)).await;
    }
    let (_cy_home, cy) = member(&studio, &bob, &other, "cy", Role::Editor).await;
    let mut cys = Chatting::open(&cy, &other);
    cys.until_standing(Standing::Inside).await;
    assert!(cys.texts().is_empty(), "passed history the machine had no room for: {:?}", cys.texts().len());

    // Kai comes back and takes what it was held: room again.
    let mut kais = Chatting::open(&kai, &filling);
    kais.until_said(&line(10)).await;
    cys.until_said(&line(7)).await;
    let fell_behind =
        kais.seen.iter().any(|event| matches!(event, ChatEvent::Status(status) if status.standing == Standing::Behind));
    assert!(!fell_behind, "kai fell behind: the machine was filled past its bound");
}
