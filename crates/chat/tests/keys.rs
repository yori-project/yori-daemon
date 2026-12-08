//! Chat keys, relay keys and what they sign.

use crate::support::{Person, Room, TestClock, TestStores, say, text};
use yori_chat::{BindingError, ChatKey, ChatMessage, Device, Error, Home, Refusal, RelayIdentity, RelayKey, Taken};
use yori_net::DeviceKey;

#[test]
fn a_key_never_prints_its_secret() {
    let (chat_key, relay_key) = (ChatKey::generate().unwrap(), RelayKey::generate().unwrap());
    let shown = format!("{chat_key:?} {chat_key:#?} {relay_key:?} {:?} {:?}", chat_key.secret(), relay_key.secret());
    assert!(shown.contains("[secret]"), "{shown}");
    for secret in [chat_key.secret(), relay_key.secret()] {
        let hex: String = secret.expose().iter().map(|byte| format!("{byte:02x}")).collect();
        let list = format!("{:?}", secret.expose());
        assert!(!shown.contains(&hex) && !shown.contains(&list), "{shown}");
    }
}

#[test]
fn a_key_comes_back_from_its_secret() {
    let key = ChatKey::generate().unwrap();
    assert_eq!(ChatKey::from_secret(&key.secret()).unwrap().public(), key.public());
    assert_ne!(ChatKey::generate().unwrap().public(), key.public());
    let relay_key = RelayKey::generate().unwrap();
    assert_eq!(RelayKey::from_secret(&relay_key.secret()).unwrap().public(), relay_key.public());
}

#[test]
fn a_binding_holds_only_for_the_device_the_key_and_the_use_it_was_signed_for() {
    let device_key = DeviceKey::generate().unwrap();
    let key = ChatKey::generate().unwrap();
    let device = key.bind(&device_key);
    assert_eq!((*device.device(), *device.chat_key()), (device_key.public(), key.public()));
    let bytes = device.to_bytes();
    assert_eq!(Device::from_bytes(&bytes), Ok(device));

    // Another device's key in the device's place, another chat key in
    // the key's place, a changed signature.
    for changed in [0, 32, 64] {
        let mut forged = bytes;
        forged[changed..changed + 32]
            .copy_from_slice(&ChatKey::generate().unwrap().bind(&device_key).to_bytes()[32..64]);
        assert_eq!(Device::from_bytes(&forged), Err(BindingError::NotSigned), "at {changed}");
    }
    assert_eq!(Device::from_bytes(&bytes[..127]), Err(BindingError::Malformed));
    assert_eq!(Device::from_bytes(&[0; 128]), Err(BindingError::NotAKey));

    // A relay key is no chat key, and a chat key no relay key.
    let relay = RelayKey::generate().unwrap().bind(&device_key);
    assert_eq!(RelayIdentity::from_bytes(&relay.to_bytes()), Ok(relay));
    assert_eq!(Device::from_bytes(&relay.to_bytes()), Err(BindingError::NotSigned));
    assert_eq!(RelayIdentity::from_bytes(&bytes), Err(BindingError::NotSigned));
}

#[test]
fn a_home_is_its_chat_key_with_that_keys_binding() {
    let device_key = DeviceKey::generate().unwrap();
    let another = ChatKey::generate().unwrap().bind(&device_key);
    let home = Home::new(ChatKey::generate().unwrap(), another, TestStores::default(), TestClock::new());
    assert_eq!(home.err(), Some(Error::NotThisKey));
}

#[test]
fn a_kept_message_proves_itself_for_its_chat_alone() {
    let mut room = Room::new();
    let ben = Person::new();
    let mut ben_chat = room.let_in(&ben, &mut []);
    let message = say(&mut room.ana_chat, &mut room.relay, "kept", &mut [&mut ben_chat]);
    let id = ben_chat.id().clone();
    let bytes = message.to_bytes();
    assert_eq!(ChatMessage::from_bytes(&id, &bytes), Ok(message));

    let other_chat = Room::new();
    assert_eq!(ChatMessage::from_bytes(other_chat.ana_chat.id(), &bytes), Err(Refusal::BadSignature));
    // Its counter (after the sender's 128 bytes), its time, its text.
    for changed in [128 + 7, 128 + 15, 128 + 18] {
        let mut forged = bytes.clone();
        forged[changed] ^= 1;
        assert_eq!(ChatMessage::from_bytes(&id, &forged), Err(Refusal::BadSignature), "at {changed}");
    }
    assert_eq!(ChatMessage::from_bytes(&id, &bytes[..bytes.len() - 1]), Err(Refusal::Malformed));
    assert_eq!(ChatMessage::from_bytes(&id, &[bytes.as_slice(), &[0]].concat()), Err(Refusal::Malformed));
}

#[test]
fn a_key_package_is_added_only_within_its_lifetime_by_the_adders_and_the_relays_clocks() {
    let mut room = Room::new();
    let (ben, cy) = (Person::new(), Person::new());
    let package = ben.home.key_package().unwrap();
    room.ana.clock.advance_days(366);
    let late = room.ana_chat.add(&package, &ben.key());
    assert_eq!(late, Err(Error::Refused(Refusal::OutsideLifetime)));

    // The relay's clock is the one that is a year on: it refuses the
    // commit, and no device is left behind by it.
    let mut room = Room::new();
    let change = room.ana_chat.add(&cy.home.key_package().unwrap(), &cy.key()).unwrap();
    room.relay_side.clock.advance_days(366);
    assert_eq!(room.relay.take(&change.commit), Err(Error::Refused(Refusal::OutsideLifetime)));
    room.ana_chat.withdraw().unwrap();
    assert_eq!(room.ana_chat.devices().unwrap().len(), 1);
}

#[test]
fn a_device_takes_an_ordered_commit_whatever_its_own_clock_says() {
    let mut room = Room::new();
    let (ben, cy) = (Person::new(), Person::new());
    let mut ben_chat = room.let_in(&ben, &mut []);
    // Ben's clock is two years off. The commit that adds Cy was checked
    // by Ana's clock and the relay's, and Ben takes it.
    ben.clock.advance_days(730);
    let mut cy_chat = room.let_in(&cy, &mut [&mut ben_chat]);
    assert_eq!(ben_chat.devices().unwrap().len(), 3);
    let sent = ben_chat.send(text("from the future")).unwrap();
    assert_eq!(room.relay.take(&sent.ciphertext), Ok(Taken::Message));
    cy_chat.receive(&sent.ciphertext).unwrap();
}

#[test]
fn what_people_wrote_never_prints_through_debug() {
    let mut room = Room::new();
    let ben = Person::new();
    let mut ben_chat = room.let_in(&ben, &mut []);
    let sent = room.ana_chat.send(text("the launch code is 0451")).unwrap();
    let read = ben_chat.receive(&sent.ciphertext).unwrap();
    let shown = format!("{:?} {:?} {read:?} {:#?}", sent.message.text(), sent.message, sent);
    assert!(shown.contains("Text(23 bytes)"), "{shown}");
    assert!(!shown.contains("launch") && !shown.contains("0451"), "{shown}");
}
