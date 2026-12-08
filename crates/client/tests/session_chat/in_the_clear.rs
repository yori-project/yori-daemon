//! S-123's substance: while homes chat in a session on
//! a machine none of its own clients chat from, nothing under that
//! machine's home holds a message in the clear or a chat key. The chat is
//! opened by another of its owner's machines, which adds by hand the
//! people the machine's own invites let in.

use super::{Chatting, device_of, files_under, member, paired, session_of};
use crate::support::{Machine, within};
use yori_client::Role;
use yori_client::chat::Refusal;
use yori_client::session_chat::{ChatEvent, NotAdded, Standing};

#[tokio::test]
async fn nothing_under_the_session_machines_home_holds_a_message_in_the_clear_or_a_chat_key() {
    let studio = Machine::new();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    let (laptop_home, laptop) = paired(&studio, &bob, "laptop").await;
    let (kai_home, kai) = member(&studio, &bob, &session, "kai", Role::Editor).await;
    let (lin_home, lin) = member(&studio, &bob, &session, "lin", Role::Viewer).await;

    let mut laptops = Chatting::open(&laptop, &session);
    laptops.until_standing(Standing::Inside).await;
    laptops.say("a secret plan").await;
    let (kai_device, lin_device) = (device_of(&kai_home.home), device_of(&lin_home.home));
    let mut kais = Chatting::open(&kai, &session);
    kais.until_standing(Standing::Waiting).await;
    let waits = |device| {
        move |c: &Chatting| c.seen.iter().any(|e| matches!(e, ChatEvent::Status(s) if s.waiting.contains(&device)))
    };
    laptops.until("kai waiting", waits(kai_device)).await;
    assert_eq!(within("adding kai", laptops.chat.add(kai_device)).await, Ok(Ok(())));
    // Kai's home knows the device that let it in (studio's own), not the
    // laptop: its welcome is offered, and kai accepts it.
    let laptop_device = device_of(&laptop_home.home);
    accept(&mut kais, laptop_device).await;
    kais.until_said("a secret plan").await;

    // A member adds nobody: the machine takes an add only from a device
    // of its owner's.
    let mut lins = Chatting::open(&lin, &session);
    lins.until_standing(Standing::Waiting).await;
    kais.until("lin waiting", waits(lin_device)).await;
    let refused = within("kai adding lin", kais.chat.add(lin_device)).await;
    assert_eq!(refused, Ok(Err(NotAdded::Refused(Refusal::OwnersOnly))));
    assert_eq!(within("adding lin", laptops.chat.add(lin_device)).await, Ok(Ok(())));
    accept(&mut lins, laptop_device).await;
    lins.until_said("a secret plan").await;
    lins.say("a second secret").await;
    kais.until_said("a second secret").await;
    laptops.until_said("a second secret").await;

    let secrets: Vec<Vec<u8>> = [&laptop_home, &kai_home, &lin_home]
        .iter()
        .map(|home| std::fs::read(home.home.join("chat/key")).unwrap()[..32].to_vec())
        .collect();
    let clear = [b"a secret plan".to_vec(), b"a second secret".to_vec()];
    let files = files_under(&studio.home);
    assert!(files.iter().any(|file| file.to_string_lossy().contains("chat-relay")), "the machine relayed: {files:?}");
    for file in files {
        let Ok(bytes) = std::fs::read(&file) else { continue };
        for needle in clear.iter().chain(&secrets) {
            assert!(
                !bytes.windows(needle.len()).any(|window| window == needle.as_slice()),
                "{} holds it",
                file.display()
            );
        }
    }
    assert!(!studio.home.join("chat/key").exists(), "the machine's home holds no chat key");
}

/// Until `by`'s welcome is offered to `chatting`'s home, then a person
/// there accepts it.
async fn accept(chatting: &mut Chatting, by: [u8; 32]) {
    let offered = Standing::Offered { by, the_machine: false };
    chatting.until("its welcome offered", |c| c.standing() == Some(offered)).await;
    assert_eq!(within("accepting", chatting.chat.accept(by)).await, Ok(Ok(())));
}
