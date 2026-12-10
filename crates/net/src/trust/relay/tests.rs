//! What the trust store keeps of relays: a machine's relay as it tells
//! it and as its owner turns it on, and the keys and invites that want
//! this machine at its own.

use super::super::{Added, Decoded, GivenSession};
use super::*;
use crate::key::DeviceKey;

pub(in crate::trust) fn key() -> PublicKey {
    DeviceKey::generate().unwrap().public()
}

pub(in crate::trust) fn relay(text: &str) -> RelayAddress {
    RelayAddress::parse(text).unwrap()
}

pub(in crate::trust) fn reread(trust: &Trust) -> Trust {
    reread_text(&String::from_utf8(trust.encode().unwrap()).unwrap())
}

fn reread_text(text: &str) -> Trust {
    match Trust::decode(text.as_bytes()).unwrap() {
        Decoded::Trust(read) => read,
        Decoded::LeftAlone(why) => panic!("left alone: {why:?}"),
    }
}

#[test]
fn a_machine_wants_its_relay_while_a_key_reaches_it_through_one_or_an_invite_is_for_anywhere() {
    let mut trust = Trust::default();
    let (laptop, kai) = (key(), key());
    trust.add_device(laptop, "laptop", Added::Pair, 1).unwrap();
    trust.give(kai, "kai", 7, TrustRole::Viewer, None, 1).unwrap();
    assert!(!trust.wants_relay(10), "paired and joined from the LAN");

    assert!(trust.reach_through_relay(&laptop, true).unwrap());
    assert!(!trust.reach_through_relay(&laptop, true).unwrap(), "said twice changes nothing");
    assert!(trust.wants_relay(10));
    assert!(reread(&trust).wants_relay(10), "kept across a restart");
    assert!(trust.reach_through_relay(&laptop, false).unwrap());
    assert!(!trust.wants_relay(10));

    trust.reach_through_relay(&kai, true).unwrap();
    assert!(trust.wants_relay(10), "a member counts as a device does");
    trust.untrust(&kai, None).unwrap();
    assert!(!trust.wants_relay(10), "gone with the key");
    assert!(trust.reach_through_relay(&key(), true).is_err(), "a key that isn't let in");

    let lan = NewInvite { session: 7, role: TrustRole::Viewer, expires: 600, anywhere: false };
    trust.add_invite_for(lan).unwrap();
    assert!(!trust.wants_relay(10), "an invite for the LAN");
    trust.add_invite_for(NewInvite { anywhere: true, ..lan }).unwrap();
    assert!(trust.wants_relay(10) && reread(&trust).wants_relay(10));
    assert!(!trust.wants_relay(600), "only while it is live");
}

#[test]
fn nothing_of_relays_is_written_until_there_is_something_to_say() {
    let mut trust = Trust::default();
    trust.add_device(key(), "laptop", Added::Pair, 1).unwrap();
    trust.give(key(), "kai", 7, TrustRole::Viewer, None, 1).unwrap();
    trust.add_machine(key(), "studio", &["studio.example".into()], Gives::Owner, 1).unwrap();
    trust.add_invite(7, TrustRole::Viewer, 600).unwrap();
    let written = String::from_utf8(trust.encode().unwrap()).unwrap();
    for word in ["relay", "anywhere"] {
        assert!(!written.contains(word), "{word} in {written}");
    }
}

#[test]
fn a_machine_added_at_its_relay_needs_no_address_and_is_dialed_through_it() {
    let mut trust = Trust::default();
    let studio = key();
    let sessions = Gives::Sessions(vec![GivenSession {
        session: 1,
        name: "pair".into(),
        role: OrUnknown::Known(TrustRole::Viewer),
        other: OtherKeys::default(),
    }]);
    let new = NewMachine { key: studio, name: "studio", addresses: &[], gives: sessions };
    let kept = trust.add_machine_at_relay(new.clone(), relay("relay.example.org"), JoinedAt::Relay, 5).unwrap();
    assert_eq!((kept.name.as_str(), kept.addresses.len()), ("studio", 0));
    assert_eq!(
        kept.relay,
        Some(OrUnknown::Known(MachineRelay { at: relay("relay.example.org"), on: true, other: OtherKeys::default() }))
    );
    assert_eq!(reread(&trust).machines, trust.machines);

    // Added again, with an address and as its owner now: one entry.
    let addresses = ["studio.example".to_string()];
    let again = NewMachine { addresses: &addresses, gives: Gives::Owner, ..new };
    let kept = trust.add_machine_at_relay(again, relay("other.example.org:8443"), JoinedAt::Relay, 6).unwrap();
    assert_eq!((kept.gives_owner(), kept.addresses.clone()), (true, addresses.to_vec()));
    assert_eq!(kept.known_relay().unwrap().at, relay("other.example.org:8443"));
    assert_eq!(trust.machines.len(), 1);
}

#[test]
fn a_machine_only_its_relay_reaches_keeps_its_relay_on() {
    let mut trust = Trust::default();
    let studio = key();
    let new = NewMachine { key: studio, name: "studio", addresses: &[], gives: Gives::Owner };
    trust.add_machine_at_relay(new, relay("relay.example.org"), JoinedAt::Relay, 5).unwrap();
    let refused = trust.dial_through_relay(&studio, false).unwrap_err().to_string();
    assert_eq!(refused, "studio has no address to be dialed at: only its relay reaches it, so it stays on");
    assert!(trust.machine(&studio).unwrap().known_relay().unwrap().on);
    assert!(!trust.dial_through_relay(&studio, true).unwrap());
}

#[test]
fn a_machine_only_its_relay_reaches_keeps_its_relay_though_it_tells_of_none() {
    let mut trust = Trust::default();
    let studio = key();
    let new = NewMachine { key: studio, name: "studio", addresses: &[], gives: Gives::Owner };
    trust.add_machine_at_relay(new, relay("relay.example.org"), JoinedAt::Relay, 5).unwrap();
    assert!(!trust.machine_relay_is(&studio, Err(None)).unwrap(), "only its relay reaches it");
    let kept = MachineRelay { at: relay("relay.example.org"), on: true, other: OtherKeys::default() };
    assert_eq!(trust.machine(&studio).unwrap().known_relay(), Some(&kept));
    // Another relay is kept as it tells it.
    assert!(trust.machine_relay_is(&studio, Ok(relay("other.example.org"))).unwrap());
}

#[test]
fn a_relay_that_cant_be_read_is_kept_whole_and_never_dialed_through_until_its_machine_tells_another() {
    let mut trust = Trust::default();
    let (studio, desk) = (key(), key());
    trust.add_machine(studio, "studio", &["studio.example".into()], Gives::Owner, 1).unwrap();
    trust.add_machine(desk, "desk", &["desk.example".into()], Gives::Owner, 1).unwrap();
    trust.machine_relay_is(&studio, Ok(relay("relay.example.org"))).unwrap();
    trust.machine_relay_is(&desk, Ok(relay("relay.example.org"))).unwrap();
    trust.dial_through_relay(&studio, true).unwrap();
    let written = String::from_utf8(trust.encode().unwrap()).unwrap();
    // Studio's, as a later release might write it.
    let changed = written.replacen("\"at\": \"relay.example.org\"", "\"at\": \"yori+quic://relay.example.org\"", 1);
    assert_ne!(changed, written);

    let mut read = reread_text(&changed);
    assert!(read.notes.is_empty(), "{:?}", read.notes);
    let first = read.machine(&studio).unwrap();
    assert!(matches!(&first.relay, Some(OrUnknown::Unknown(_))), "{:?}", first.relay);
    assert_eq!((first.known_relay(), first.told_relay()), (None, None), "never dialed through");
    assert_eq!(read.machines[1].relay, trust.machines[1].relay, "desk's relay is read");
    assert_eq!(String::from_utf8(read.encode().unwrap()).unwrap(), changed, "written back as it was read");
    let refused = read.dial_through_relay(&studio, false).unwrap_err().to_string();
    assert_eq!(
        refused,
        "studio's relay is one this release can't read, so it can't be turned on or off here; it is dialed as it was \
         until studio tells another"
    );

    // It tells its relay: that one is kept, said in the notes.
    assert!(read.machine_relay_is(&studio, Ok(relay("other.example.org"))).unwrap());
    let kept = read.machine(&studio).unwrap().known_relay().cloned();
    assert_eq!(kept, Some(MachineRelay { at: relay("other.example.org"), on: false, other: OtherKeys::default() }));
    assert_eq!(read.notes, ["studio's relay was one this release can't read: replaced by the one it tells now"]);
}

#[test]
fn a_machines_relay_follows_what_it_tells_and_its_toggle_what_its_owner_chose() {
    let mut trust = Trust::default();
    let studio = key();
    trust.add_machine(studio, "studio", &["studio.example".into()], Gives::Owner, 1).unwrap();
    let refused = trust.dial_through_relay(&studio, true).unwrap_err().to_string();
    assert!(refused.contains("studio has told this home of no relay"), "{refused}");
    assert!(!trust.dial_through_relay(&studio, false).unwrap(), "off is how it is dialed: nothing changes");

    assert!(trust.machine_relay_is(&studio, Ok(relay("relay.example.org"))).unwrap());
    assert_eq!(trust.machine(&studio).unwrap().known_relay().map(|r| r.on), Some(false), "off from the LAN");
    assert!(!trust.machine_relay_is(&studio, Ok(relay("relay.example.org"))).unwrap());
    assert!(trust.dial_through_relay(&studio, true).unwrap());
    assert!(!trust.dial_through_relay(&studio, true).unwrap());

    // It moved to another relay: still dialed through its relay.
    assert!(trust.machine_relay_is(&studio, Ok(relay("other.example.org"))).unwrap());
    let kept = trust.machine(&studio).unwrap().known_relay().cloned().unwrap();
    assert_eq!(kept, MachineRelay { at: relay("other.example.org"), on: true, other: OtherKeys::default() });
    assert!(trust.machine_relay_is(&studio, Err(None)).unwrap());
    assert_eq!(trust.machine(&studio).unwrap().relay, None);
    assert!(trust.machine_relay_is(&key(), Err(None)).is_err(), "a machine this home doesn't dial");
}
