//! A caller of a session's chat that doesn't read what it is told: the client
//! never waits on it, so it goes on taking what the machine holds and a caller
//! that only sends is answered, however much is left unread; once the caller
//! reads, it is told each entry once, in the chat's order, from the kept chat.
//! That what the client holds for such a caller stays a few events is decided,
//! and tested, in the runner (`runner::untold`).

use super::{Chatting, member, session_of};
use crate::support::{Machine, WAIT, eventually};
use std::path::Path;
use yori_client::Role;
use yori_client::session_chat::Standing;

/// More messages than a caller's queue holds (16): with any fewer the
/// queue would never fill.
const MORE_THAN_QUEUED: usize = 40;

#[tokio::test]
async fn a_caller_that_reads_nothing_holds_up_nothing_and_once_it_reads_is_told_each_entry_once_in_order() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    let mut bobs = Chatting::open(&bob, &session);
    bobs.until_standing(Standing::Inside).await;
    let (_kai_home, kai) = member(&studio, &bob, &session, "kai", Role::Editor).await;
    let mut kais = Chatting::open(&kai, &session);
    kais.until_up_to_date_inside().await;

    // From here kai's caller reads nothing, while bob says more than its
    // queue holds. Kai's client takes it all the same: the machine holds
    // nothing more for anyone.
    let said: Vec<String> = (0..MORE_THAN_QUEUED).map(|n| format!("unread {n}")).collect();
    for text in &said {
        bobs.say(text).await;
    }
    let taken = eventually(WAIT, async || match held_items(&studio.home) {
        0 => Ok(()),
        held => Err(held),
    })
    .await;
    assert_eq!(taken, Ok(()), "kai's client stopped taking what was held while its caller didn't read");
    // A caller that only sends is answered, its queue full.
    kais.say("sent unread").await;

    let mut expected = kais.texts();
    expected.extend(said);
    expected.push("sent unread".into());
    kais.until("everything told", |c| c.texts().len() >= expected.len()).await;
    assert_eq!(kais.texts(), expected, "each entry once, in the chat's order");
}

/// How many items the machine whose home is `home` holds for devices that
/// haven't taken them, over all its chats.
fn held_items(home: &Path) -> usize {
    let chats = std::fs::read_dir(home.join("state/chat-relay")).into_iter().flatten().flatten();
    let files = chats.flat_map(|chat| std::fs::read_dir(chat.path()).into_iter().flatten().flatten());
    files.filter(|file| file.file_name().to_string_lossy().ends_with(".item")).count()
}
