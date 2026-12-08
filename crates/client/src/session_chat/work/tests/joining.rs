//! Told it is joining: a home whose state of that chat is at the
//! welcome's epoch or past it was joined by another client of the home;
//! one whose state is from before it was re-added while away, gives that
//! state up and takes the welcome. A welcome into a chat it had there,
//! not past the epoch it held, is refused before anything decides who it
//! is from.

use super::{Machine, TestHome};
use crate::chat::{Info, Now, Standing as ToldStanding};
use crate::session_chat::folder::sessions::known::Known;
use crate::session_chat::work::look::{Look, Told};

fn told_joining(ben: &TestHome, machine: &Machine, epoch: u64) -> Look {
    let devices = vec![machine.home.device(), ben.device()];
    let info = Info {
        id: machine.chat.clone(),
        epoch,
        devices,
        waiting: vec![],
        held_back: vec![],
        you: ToldStanding::Joining { epoch },
        roles: vec![],
        unread: 0,
    };
    let told = Now::Open { relay: machine.relay.clone(), info };
    ben.step(|step| step.look(&Told { chat: &told, dialed: None })).unwrap()
}

#[test]
fn a_home_told_it_is_joining_with_a_state_from_before_gives_it_up_and_one_at_that_epoch_is_in() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let epoch = machine.epoch();
    // Another client of ben's home joined with that very welcome.
    assert!(matches!(told_joining(&ben, &machine, epoch), Look::Inside));
    assert!(ben.holds_state(&machine.chat));
    // Re-added while away, past the state it holds: given up, to join.
    assert!(matches!(told_joining(&ben, &machine, epoch + 3), Look::Join));
    assert!(!ben.holds_state(&machine.chat), "its state from before is kept");
}

#[test]
fn a_home_whose_record_of_its_chats_is_damaged_or_gone_was_in_a_chat_still() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let was_in_a_chat = || ben.step(|step| step.was_in_a_chat(&Known::read(&step.locked, &step.files)?)).unwrap();
    assert!(was_in_a_chat());
    // Damaged: moved aside, the record starts empty; its letter is
    // trusted no more for it.
    std::fs::write(ben.session_folder().join("chats"), b"damaged").unwrap();
    assert!(was_in_a_chat(), "a damaged record made it trust its letter again");
    assert!(was_in_a_chat(), "a record moved aside made it trust its letter again");
    // Put back from a copy that lacks it, with what it knows there kept.
    for name in std::fs::read_dir(ben.session_folder()).unwrap().flatten().map(|entry| entry.file_name()) {
        if name.to_string_lossy().starts_with("chats") {
            std::fs::remove_file(ben.session_folder().join(name)).unwrap();
        }
    }
    assert!(was_in_a_chat(), "what it knows there says it was in a chat");
}

#[test]
fn a_welcome_into_a_chat_this_home_had_not_past_its_epoch_is_refused_before_it_is_offered() {
    use crate::chat::{Item, Passed};
    use crate::session_chat::folder::chat_folder::hex;
    use crate::session_chat::work::take::{Admits, ItemTold};
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let held = machine.epoch();
    // Ben's client gave the chat up: nothing of it held, its record kept.
    std::fs::remove_dir_all(ben.file(&format!("chats/{}", hex(&machine.chat)))).unwrap();
    std::fs::remove_file(ben.session_folder().join("chat")).unwrap();
    let info = machine.info(vec![machine.home.device()], vec![], ToldStanding::Outside { key_packages: 0 });
    let outside = Now::Open { relay: machine.relay.clone(), info };
    let Look::Give(packages) = ben.step(|step| step.look(&Told { chat: &outside, dialed: None })).unwrap() else {
        panic!("no key packages")
    };
    // A device Ben doesn't know makes a chat under that id, naming the
    // machine's relay, and adds Ben into an epoch not past the one it held.
    let device_key = yori_net::DeviceKey::generate().unwrap();
    let chat_key = yori_chat::ChatKey::generate().unwrap();
    let bound = chat_key.bind(&device_key);
    let stores = yori_chat::MemoryStores::default();
    let rogue = yori_chat::Home::new(chat_key, bound, stores, std::sync::Arc::new(super::Fixed)).unwrap();
    let relay = yori_chat::RelayIdentity::from_bytes(&machine.relay).unwrap();
    let mut chat = rogue.create(&relay, &yori_chat::ChatId::from_bytes(machine.chat.clone())).unwrap();
    let ben_key = yori_net::PublicKey::from_bytes(ben.device()).unwrap();
    let welcome = chat.add(&packages[0], &ben_key).unwrap().welcome.unwrap();
    // Its add is the commit made in its first epoch: the welcome is into the next.
    let into = chat.epoch() + 1;
    assert!(into <= held, "the rogue's epoch {into} is past {held}");
    let item = Item { order: 50, at: 50, what: Passed::Welcome(welcome) };
    let joining = ToldStanding::Joining { epoch: into };
    let told = ItemTold { chat: &machine.chat, epoch: into, you: joining, admits: Admits::default() };
    let took = ben.step(|step| step.take(&item, Some(&told)));
    let refused = took.as_ref().map_err(ToString::to_string).unwrap_err();
    assert!(refused.contains("can't be the same chat"), "{refused}");
}
