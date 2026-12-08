//! Devices in a chat write to each other: two, then
//! three, both ways.

use crate::support::rogue::Rogue;
use crate::support::{Person, Room, START, say, text};
use yori_chat::{ChatMessage, Error, IDENTITY_LEN, MAX_TEXT_BYTES, MessageId, Origin, Received, Refusal, Taken};
use yori_chat::{Text, Time};

#[test]
fn two_devices_chat_both_ways() {
    let mut room = Room::new();
    let ben = Person::new();
    let mut ben_chat = room.let_in(&ben, &mut []);
    assert_eq!(ben_chat.id(), room.ana_chat.id());
    assert_eq!(ben_chat.devices().unwrap(), [*room.ana.home.device(), *ben.home.device()]);
    assert_eq!(room.relay.devices().unwrap(), ben_chat.devices().unwrap());

    let hello = say(&mut room.ana_chat, &mut room.relay, "hello ben", &mut [&mut ben_chat]);
    assert_eq!(hello.text().as_str(), "hello ben");
    assert_eq!(hello.sender(), room.ana.home.device());
    assert_eq!(hello.sent_at(), Time::from_unix_millis(START));
    let reply = say(&mut ben_chat, &mut room.relay, "hello ana", &mut [&mut room.ana_chat]);
    assert_eq!(reply.sender(), ben.home.device());
}

#[test]
fn a_message_says_where_it_was_written_and_its_sender_signed_that_too() {
    let mut room = Room::new();
    let ben = Person::new();
    let mut ben_chat = room.let_in(&ben, &mut []);
    let origin = Origin::new("claude: fixing tests").unwrap();
    let sent = room.ana_chat.send_from(origin.clone(), text("from my agent")).unwrap();
    assert_eq!(room.relay.take(&sent.ciphertext), Ok(Taken::Message));
    let Ok(Received::Message(read)) = ben_chat.receive(&sent.ciphertext) else { panic!("ben reads it") };
    assert_eq!(read.origin(), Some(&origin));
    assert_eq!(read.text().as_str(), "from my agent");
    let plain = say(&mut room.ana_chat, &mut room.relay, "by hand", &mut [&mut ben_chat]);
    assert_eq!(plain.origin(), None);

    // Kept and passed on, the origin proves itself with the rest: changed,
    // the signature no longer holds.
    let bytes = read.to_bytes();
    assert_eq!(ChatMessage::from_bytes(ben_chat.id(), &bytes), Ok(read));
    let mut forged = bytes.clone();
    let at = bytes.len() - 64 - 1;
    forged[at] ^= 1;
    assert_eq!(ChatMessage::from_bytes(ben_chat.id(), &forged), Err(Refusal::BadSignature));
}

#[test]
fn three_devices_chat_and_each_reads_the_other_two() {
    let mut room = Room::new();
    let (ben, cy) = (Person::new(), Person::new());
    let mut ben_chat = room.let_in(&ben, &mut []);
    let mut cy_chat = room.let_in(&cy, &mut [&mut ben_chat]);
    assert_eq!(cy_chat.devices().unwrap().len(), 3);
    assert_eq!(cy_chat.epoch(), room.relay.epoch());

    say(&mut room.ana_chat, &mut room.relay, "from ana", &mut [&mut ben_chat, &mut cy_chat]);
    say(&mut ben_chat, &mut room.relay, "from ben", &mut [&mut room.ana_chat, &mut cy_chat]);
    say(&mut cy_chat, &mut room.relay, "from cy", &mut [&mut room.ana_chat, &mut ben_chat]);
}

#[test]
fn each_sender_numbers_its_own_messages_from_zero() {
    let mut room = Room::new();
    let ben = Person::new();
    let mut ben_chat = room.let_in(&ben, &mut []);
    let counters: Vec<u64> = ["a", "b", "c"]
        .map(|words| say(&mut room.ana_chat, &mut room.relay, words, &mut [&mut ben_chat]).counter())
        .into();
    assert_eq!(counters, [0, 1, 2]);
    assert_eq!(say(&mut ben_chat, &mut room.relay, "d", &mut [&mut room.ana_chat]).counter(), 0);
}

#[test]
fn a_text_over_4_kib_is_refused_and_one_of_4_kib_goes() {
    assert_eq!(Text::new("x".repeat(MAX_TEXT_BYTES + 1)), Err(Error::Refused(Refusal::TextTooLong)));
    // The limit is in bytes: 1366 three-byte characters are 4098.
    assert_eq!(Text::new("€".repeat(1366)), Err(Error::Refused(Refusal::TextTooLong)));

    let mut room = Room::new();
    let ben = Person::new();
    let mut ben_chat = room.let_in(&ben, &mut []);
    let longest = "x".repeat(MAX_TEXT_BYTES);
    let read = say(&mut room.ana_chat, &mut room.relay, &longest, &mut [&mut ben_chat]);
    assert_eq!(read.text().as_str(), longest);
}

#[test]
fn a_text_keeps_its_control_characters_as_sent() {
    let mut room = Room::new();
    let ben = Person::new();
    let mut ben_chat = room.let_in(&ben, &mut []);
    let read = say(&mut room.ana_chat, &mut room.relay, "bell\x07 and \x1b[31mred", &mut [&mut ben_chat]);
    assert_eq!(read.text().as_str(), "bell\x07 and \x1b[31mred");
}

#[test]
fn a_device_cannot_open_its_own_message_or_one_twice() {
    let mut room = Room::new();
    let ben = Person::new();
    let mut ben_chat = room.let_in(&ben, &mut []);
    let sent = room.ana_chat.send(text("once")).unwrap();
    assert_eq!(room.ana_chat.receive(&sent.ciphertext), Err(Error::Refused(Refusal::OwnMessage)));
    assert_eq!(ben_chat.receive(&sent.ciphertext), Ok(Received::Message(sent.message)));
    assert_eq!(ben_chat.receive(&sent.ciphertext), Err(Error::Refused(Refusal::Unreadable)));
    // Neither refusal broke anything.
    say(&mut ben_chat, &mut room.relay, "still here", &mut [&mut room.ana_chat]);
}

#[test]
fn bytes_that_are_no_message_are_refused_by_devices_and_relay() {
    let mut room = Room::new();
    assert_eq!(room.ana_chat.receive(b"not mls"), Err(Error::Refused(Refusal::Malformed)));
    assert_eq!(room.relay.take(b"not mls"), Err(Error::Refused(Refusal::Malformed)));
    assert_eq!(room.ana_chat.receive(&[]), Err(Error::Refused(Refusal::Malformed)));
}

#[test]
fn a_message_of_another_chat_is_refused_by_devices_and_relay() {
    let mut room = Room::new();
    let mut other = Room::new();
    let (ben, dee) = (Person::new(), Person::new());
    let mut ben_chat = room.let_in(&ben, &mut []);
    let _dee_chat = other.let_in(&dee, &mut []);
    let elsewhere = other.ana_chat.send(text("for the other chat")).unwrap();
    assert_eq!(ben_chat.receive(&elsewhere.ciphertext), Err(Error::Refused(Refusal::WrongChat)));
    assert_eq!(room.relay.take(&elsewhere.ciphertext), Err(Error::Refused(Refusal::WrongChat)));
    assert_eq!(other.relay.take(&elsewhere.ciphertext), Ok(Taken::Message));
}

#[test]
fn a_message_is_from_the_device_that_sealed_it() {
    let mut room = Room::new();
    let (ben, cy) = (Person::new(), Person::new());
    let mut ben_chat = room.let_in(&ben, &mut []);
    let mut cy_chat = room.let_in(&cy, &mut [&mut ben_chat]);
    let anas = say(&mut room.ana_chat, &mut room.relay, "ana said this", &mut [&mut ben_chat, &mut cy_chat]);

    // Ben's client, changed, seals Ana's signed words as a message of
    // his own: inside it is all Ana's, and MLS says Ben sent it.
    let id = ben_chat.id().clone();
    drop(ben_chat);
    let mut rogue_ben = Rogue::with_keys_of(&ben).load(&id);
    let anas_words = &anas.to_bytes()[IDENTITY_LEN..];
    let passed_off = rogue_ben.encrypt_application_message(anas_words, Vec::new()).unwrap().to_bytes().unwrap();
    assert_eq!(cy_chat.receive(&passed_off), Err(Error::Refused(Refusal::BadSignature)));
    assert_eq!(
        cy_chat.receive(&rogue_ben.encrypt_application_message(b"junk", Vec::new()).unwrap().to_bytes().unwrap()),
        Err(Error::Refused(Refusal::Malformed))
    );
}

#[test]
fn the_relay_orders_a_message_in_the_epoch_it_was_sealed_in_alone_so_every_device_then_can_open_it() {
    let mut room = Room::new();
    let ben = Person::new();
    let mut ben_chat = room.let_in(&ben, &mut []);
    // Sealed in this epoch, held back while Ana's commit moves the chat on.
    let held_back = ben_chat.send(text("sealed before the change")).unwrap();
    let renewal = room.ana_chat.commit().unwrap();
    assert!(matches!(room.relay.take(&renewal.commit), Ok(Taken::Commit { .. })));
    room.ana_chat.receive(&renewal.commit).unwrap();
    ben_chat.receive(&renewal.commit).unwrap();
    // Ordered now, after the change, a device let in by it couldn't open
    // it: the relay refuses it, and its sender seals it again.
    assert_eq!(room.relay.take(&held_back.ciphertext), Err(Error::Refused(Refusal::StaleEpoch)));
    let again = ben_chat.send(text("sealed before the change")).unwrap();
    assert_eq!(room.relay.take(&again.ciphertext), Ok(Taken::Message));
    assert_eq!(room.ana_chat.receive(&again.ciphertext), Ok(Received::Message(again.message.clone())));
    // Nor can any device open it now: a home's store keeps no past epoch's
    // keys, whatever store it is given, so its state, stolen, opens
    // nothing earlier.
    let id = room.ana_chat.id().clone();
    let ana = room.ana.restarted();
    let mut ana_chat = ana.home.load(&id).unwrap();
    assert_eq!(ana_chat.receive(&held_back.ciphertext), Err(Error::Refused(Refusal::Unreadable)));
    room.ana = ana;
    room.ana_chat = ana_chat;

    // Nor one sealed in an epoch still to come: Ana applies her own commit
    // the relay never took.
    let ahead = room.ana_chat.commit().unwrap();
    room.ana_chat.receive(&ahead.commit).unwrap();
    let early = room.ana_chat.send(text("from an epoch to come")).unwrap();
    assert_eq!(room.relay.take(&early.ciphertext), Err(Error::Refused(Refusal::StaleEpoch)));
}

#[test]
fn a_message_posted_again_has_the_id_it_had_and_another_message_another() {
    let mut room = Room::new();
    let ben = Person::new();
    let mut ben_chat = room.let_in(&ben, &mut []);
    let (first, second) = (ben_chat.send(text("same")).unwrap(), ben_chat.send(text("same")).unwrap());
    assert_eq!(MessageId::of(&first.ciphertext), MessageId::of(&first.ciphertext.clone()));
    assert_ne!(MessageId::of(&first.ciphertext), MessageId::of(&second.ciphertext));
}
