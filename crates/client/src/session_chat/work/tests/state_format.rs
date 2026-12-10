//! A chat's state file says the format it was written in: a later release's is
//! refused in words and left as it is; one that can't be read, an older build's
//! included, is moved aside with a note of why, and the home starts afresh in
//! that chat, holding nothing of it, as a home whose chat folder was lost does.

use super::Machine;
use crate::chat::Standing as ToldStanding;
use crate::session_chat::events::Failure;
use crate::session_chat::folder::chat_folder::hex;
use crate::session_chat::work::look::{Look, Told};

/// What a state file starts with, as this build writes it.
const MAGIC: &[u8; 8] = b"yorihome";

#[test]
fn a_newer_builds_state_is_refused_in_words_and_left_as_it_is() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let file = ben.file(&format!("chats/{}/state", hex(&machine.chat)));
    let mut newer = std::fs::read(&file).unwrap();
    assert_eq!(&newer[..8], MAGIC);
    newer[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
    std::fs::write(&file, &newer).unwrap();
    let Err(Failure::Folder(why)) = ben.step(|step| step.held().map(|held| held.is_some())) else { panic!("read") };
    assert!(why.contains("a later release"), "{why}");
    assert_eq!(std::fs::read(&file).unwrap(), newer);
}

#[test]
fn a_state_that_cant_be_read_is_moved_aside_with_why_and_the_home_starts_afresh() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let folder = ben.file(&format!("chats/{}", hex(&machine.chat)));
    // As a build before formats wrote it: its state with no header.
    let state = std::fs::read(folder.join("state")).unwrap();
    std::fs::write(folder.join("state"), &state[12..]).unwrap();

    assert!(ben.step(|step| step.held().unwrap()).is_none(), "nothing held, and no failure");
    let names: Vec<String> =
        std::fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    assert!(!names.contains(&"state".to_string()), "{names:?}");
    let aside = names.iter().find(|name| name.starts_with("state.corrupt-") && !name.ends_with(".why"));
    let aside = aside.unwrap_or_else(|| panic!("moved aside: {names:?}"));
    assert_eq!(std::fs::read(folder.join(aside)).unwrap(), state[12..]);
    let why = std::fs::read_to_string(folder.join(format!("{aside}.why"))).unwrap();
    assert!(why.contains("isn't a chat's state"), "{why}");
    // In the chat by the machine's word, holding nothing of it.
    let info = machine.info(vec![machine.home.device(), ben.device()], vec![], ToldStanding::Inside);
    let told =
        Told { chat: &crate::chat::Now::Open { relay: machine.relay.clone(), info: info.clone() }, dialed: None };
    let look = ben.step(|step| step.look(&told)).unwrap();
    assert!(matches!(look, Look::CannotFollow { why: crate::chat::CannotFollow::NoState, .. }), "{look:?}");
}

/// The files of the chat's folder that hold a state moved aside, or why.
fn set_aside(folder: &std::path::Path) -> Vec<String> {
    let names = std::fs::read_dir(folder).map(|entries| entries.map(|entry| entry.unwrap().file_name()));
    let names = names.into_iter().flatten().map(|name| name.into_string().unwrap());
    names.filter(|name| name.starts_with("state.corrupt-")).collect()
}

#[test]
fn a_state_moved_aside_goes_with_the_chats_state_as_its_secrets_would() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let folder = ben.file(&format!("chats/{}", hex(&machine.chat)));
    let state = std::fs::read(folder.join("state")).unwrap();
    std::fs::write(folder.join("state"), &state[12..]).unwrap();
    assert!(ben.step(|step| step.held().unwrap()).is_none());
    assert_eq!(set_aside(&folder).len(), 2, "the state and why");
    // The chat's state goes (this home let go of it): so does the one
    // moved aside, with that epoch's secrets.
    ben.step(|step| step.let_go(&machine.chat, crate::session_chat::folder::kept_chat::unsent::GivenUp::NeverSent))
        .unwrap();
    assert_eq!(set_aside(&folder), Vec::<String>::new());

    // And with a new device key, which deletes every chat's state.
    std::fs::write(folder.join("state.corrupt-1"), &state[12..]).unwrap();
    std::fs::write(folder.join("state.corrupt-1.why"), b"it isn't a chat's state").unwrap();
    yori_net::key::make_new(&ben.scratch.0).unwrap();
    ben.step(|_| ());
    assert_eq!(set_aside(&folder), Vec::<String>::new());
}

#[test]
fn a_newer_builds_kept_chat_and_devices_let_in_are_refused_in_words() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let kept = ben.session_folder().join("kept").join(hex(&machine.chat));
    let file = std::fs::read_dir(&kept).unwrap().next().unwrap().unwrap().path();
    let mut newer = std::fs::read(&file).unwrap();
    assert_eq!(&newer[..8], b"yorikept");
    newer[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
    std::fs::write(&file, &newer).unwrap();
    let read = ben.step(|step| {
        step.kept_next(&mut crate::session_chat::folder::kept_chat::kept_reader::KeptReader::default(), 8)
    });
    let Err(Failure::Folder(why)) = read else { panic!("read: {read:?}") };
    assert!(why.contains("a later release"), "{why}");

    let let_in = ben.file("let-in");
    crate::session_chat::folder::sessions::let_in::let_in(
        &ben.scratch.0,
        crate::session_chat::folder::sessions::let_in::LetIn::as_owner(machine.home.place.machine, [3; 32]),
    )
    .unwrap();
    let mut newer = std::fs::read(&let_in).unwrap();
    assert_eq!(&newer[..8], b"yorilets");
    newer[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
    std::fs::write(&let_in, &newer).unwrap();
    let again = crate::session_chat::folder::sessions::let_in::LetIn::as_owner(machine.home.place.machine, [4; 32]);
    let Err(Failure::Folder(why)) = crate::session_chat::folder::sessions::let_in::let_in(&ben.scratch.0, again) else {
        panic!("written over a later release's")
    };
    assert!(why.contains("a later release"), "{why}");
    assert_eq!(std::fs::read(&let_in).unwrap(), newer);
}

#[test]
fn after_a_new_device_key_a_newer_builds_state_is_left_as_it_is_and_every_other_chat_goes_on() {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    let folder = ben.file(&format!("chats/{}", hex(&machine.chat)));
    let mut newer = std::fs::read(folder.join("state")).unwrap();
    // Another chat's state, as this build writes one.
    let other = ben.file(&format!("chats/{}", hex(&[5; 32])));
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("state"), &newer).unwrap();
    newer[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
    std::fs::write(folder.join("state"), &newer).unwrap();

    yori_net::key::make_new(&ben.scratch.0).unwrap();
    ben.step(|_| ());
    assert_eq!(std::fs::read(folder.join("state")).unwrap(), newer, "left as it is");
    assert!(!other.join("state").exists(), "every other chat's state goes, as with any new device key");
    // Its own chat's steps say why, and no other's.
    let Err(Failure::Folder(why)) = ben.step(|step| step.held().map(|held| held.is_some())) else {
        panic!("a later release's state was opened")
    };
    assert!(why.contains("a later release"), "{why}");
}
