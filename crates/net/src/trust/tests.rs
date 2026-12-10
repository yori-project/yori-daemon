use super::people::one_of;
use super::*;
use crate::fs::tests::{Scratch, mode};
use crate::key::DeviceKey;
use yori_proto::keeping::{OrUnknown, OtherKeys};

fn key() -> PublicKey {
    DeviceKey::generate().unwrap().public()
}

/// One of everything the file holds.
fn full() -> Trust {
    let mut t = Trust::default();
    t.add_device(key(), "laptop", Added::Pair, 1_730_800_000).unwrap();
    t.seen(&t.devices[0].key.clone(), 1_730_800_100);
    t.give(key(), "kai", 0x9e37_79b9_7f4a_7c15, TrustRole::Editor, Some(7), 5).unwrap();
    t.machines.push(Machine {
        key: key(),
        name: "studio".into(),
        addresses: vec!["dev".into(), "203.0.113.7:4710".into()],
        gives: OrUnknown::Known(Gives::Sessions(vec![GivenSession {
            session: 1,
            name: "pair".into(),
            role: OrUnknown::Known(TrustRole::Viewer),
            other: OtherKeys::default(),
        }])),
        since: 3,
        refused: Some(Refused {
            why: "this machine doesn't trust your key 4f2c…a91e".into(),
            since: 5,
            other: OtherKeys::default(),
        }),
        ssh: Some(Ssh { address: "alice@studio".into(), port: Some(2222), other: OtherKeys::default() }),
        last_seen: Some(1_730_800_200),
        let_in: Vec::new(),
        relay: Some(OrUnknown::Known(MachineRelay {
            at: crate::relay::RelayAddress::parse("relay.example.org").unwrap(),
            on: true,
            other: OtherKeys::default(),
        })),
        no_relay: None,
        told: Vec::new(),
        other: OtherKeys::default(),
    });
    t.machines.push(Machine {
        key: key(),
        name: "dev".into(),
        addresses: vec![],
        gives: OrUnknown::Known(Gives::Owner),
        since: 4,
        refused: None,
        ssh: Some(Ssh { address: "dev".into(), port: None, other: OtherKeys::default() }),
        last_seen: None,
        let_in: Vec::new(),
        relay: None,
        no_relay: None,
        told: Vec::new(),
        other: OtherKeys::default(),
    });
    t.invites.push(Invite {
        id: u64::MAX,
        session: 0,
        role: OrUnknown::Known(TrustRole::Viewer),
        expires: 600,
        uses: 1,
        code: Secret::new("ab".repeat(32)),
        salt: "cd".repeat(16),
        tag: 7,
        failures: 2,
        anywhere: true,
        other: OtherKeys::default(),
    });
    t
}

#[test]
fn a_members_role_changes_in_one_session_keeping_when_and_how_they_came() {
    let mut t = Trust::default();
    let (kai, laptop, stranger) = (key(), key(), key());
    t.give(kai, "kai", 7, TrustRole::Editor, Some(42), 100).unwrap();
    t.give(kai, "kai", 8, TrustRole::Editor, None, 200).unwrap();
    t.add_device(laptop, "laptop", Added::Pair, 1).unwrap();
    assert!(t.set_role(&kai, 7, TrustRole::Viewer).unwrap());
    assert!(!t.set_role(&kai, 7, TrustRole::Viewer).unwrap(), "nothing changes the second time");
    let m = t.member(&kai).unwrap();
    let viewer = OrUnknown::Known(TrustRole::Viewer);
    let other = OtherKeys::default();
    assert_eq!(m.sessions[0], SessionRole { session: 7, role: viewer, invite: Some(42), since: 100, other });
    assert_eq!(m.sessions[1].role, OrUnknown::Known(TrustRole::Editor), "only that session");
    let no = |r: Result<bool>| r.unwrap_err().to_string();
    assert!(no(t.set_role(&kai, 9, TrustRole::Editor)).contains("kai has no role in that session"));
    assert!(no(t.set_role(&laptop, 7, TrustRole::Editor)).contains("laptop is an owner of this machine"));
    assert!(no(t.set_role(&stranger, 7, TrustRole::Editor)).contains("doesn't trust"));
}

#[test]
fn the_file_round_trips_with_its_format_first() {
    let t = full();
    let bytes = t.encode().unwrap();
    let text = String::from_utf8(bytes.clone()).unwrap();
    assert!(text.starts_with("{\n  \"format\": 1,\n  \"required\": [],\n  \"devices\": ["), "{text}");
    assert!(text.contains("\"last_seen\": 1730800200"), "{text}");
    assert!(text.contains("\"session\": \"9e3779b97f4a7c15\""), "{text}");
    assert!(text.contains("\"role\": \"editor\"") && text.contains("\"added\": \"pair\""), "{text}");
    assert_eq!(Trust::decode(&bytes).unwrap(), Decoded::Trust(t));
    // Lists left out are empty.
}

#[test]
fn a_store_from_before_a_machines_last_reach_reads_with_none_and_keeps_one_in_the_same_format() {
    // What a build from before a machine's last reach was kept wrote: no
    // machine has `last_seen`. Read as never reached, all else as it was.
    let mut t = full();
    for m in &mut t.machines {
        m.last_seen = None;
    }
    let before = String::from_utf8(t.encode().unwrap()).unwrap();
    assert!(!before.contains("last_seen\": 1730800200"), "left out when there is nothing to say: {before}");
    let Decoded::Trust(mut read) = Trust::decode(before.as_bytes()).unwrap() else { panic!("not read") };
    assert_eq!(read, t, "everything as it was");
    assert!(read.machines.iter().all(|m| m.last_seen.is_none()), "never reached, as far as it says");
    // Reached: kept, still format 1, so a build from before it reads the
    // store (it doesn't refuse unknown fields) and lets the same people in.
    let studio = read.machines[0].key;
    assert!(read.seen_machine(&studio, 1_730_900_000).unwrap());
    let after = String::from_utf8(read.encode().unwrap()).unwrap();
    assert!(after.starts_with("{\n  \"format\": 1,") && after.contains("\"last_seen\": 1730900000"), "{after}");
    let Decoded::Trust(back) = Trust::decode(after.as_bytes()).unwrap() else { panic!("not read") };
    assert_eq!(back.machine(&studio).unwrap().last_seen, Some(1_730_900_000));
    // The same with one unknown field on a machine, as this build reads
    // a store a later one wrote: read, the field kept to be written back.
    let later = after.replacen("\"last_seen\": 1730900000", "\"last_seen\": 1730900000, \"later\": true", 1);
    let Decoded::Trust(read_later) = Trust::decode(later.as_bytes()).unwrap() else { panic!("not read") };
    assert_eq!(read_later.machines[0].other, serde_json::from_str(r#"{"later": true}"#).unwrap());
    assert!(String::from_utf8(read_later.encode().unwrap()).unwrap().contains("\"later\": true"));
}

#[test]
fn a_machines_last_reach_is_kept_at_most_once_every_30_seconds() {
    let mut t = Trust::default();
    let build = key();
    t.add_machine(build, "build", &["10.0.0.4:4712".into()], Gives::Owner, 1).unwrap();
    assert_eq!(t.machine(&build).unwrap().last_seen, None, "never reached");
    // Reached: kept at once.
    assert!(t.seen_machine(&build, 1_000).unwrap());
    assert_eq!(t.machine(&build).unwrap().last_seen, Some(1_000));
    // Said again within 30 s (another client, a keepalive's worth):
    // nothing written.
    for now in [1_000, 1_001, 1_029] {
        assert!(!t.seen_machine(&build, now).unwrap(), "{now}");
    }
    assert_eq!(t.machine(&build).unwrap().last_seen, Some(1_000));
    // 30 s on, or a minute: kept.
    assert!(t.seen_machine(&build, 1_030).unwrap());
    assert!(t.seen_machine(&build, 1_090).unwrap());
    assert_eq!(t.machine(&build).unwrap().last_seen, Some(1_090));
    // A clock moved back by less than that changes nothing; by more,
    // it is followed.
    assert!(!t.seen_machine(&build, 1_080).unwrap());
    assert!(t.seen_machine(&build, 500).unwrap());
    assert_eq!(t.machine(&build).unwrap().last_seen, Some(500));
    // A refusal doesn't touch it, nor letting in again.
    assert!(t.reached_machine(&build, Some("no"), 600).unwrap());
    assert!(t.reached_machine(&build, None, 601).unwrap());
    assert_eq!(t.machine(&build).unwrap().last_seen, Some(500));
    // Recorded again (paired, added again): kept.
    t.add_machine(build, "build", &["10.0.0.5:4712".into()], Gives::Owner, 700).unwrap();
    assert_eq!(t.machine(&build).unwrap().last_seen, Some(500));
    assert!(t.seen_machine(&key(), 1).unwrap_err().to_string().contains("doesn't dial"));
}

#[test]
fn a_newer_format_is_told_apart_and_a_wrong_file_is_refused() {
    let newer = Trust::decode(br#"{"format": 2, "anything": [1]}"#).unwrap();
    assert_eq!(newer, Decoded::LeftAlone("it is in format 2, newer than this release reads".into()));
    for bad in [
        &br#"{"devices": []}"#[..],
        br#"{"format": 0}"#,
        br#"{"format": "1"}"#,
        br#"[1]"#,
        b"{",
        br#"{"format": 1, "devices": [{"key": "nope", "name": "x", "added": "pair", "since": 0}]}"#,
        br#"{"format": 1, "members": [{"key": "x"}]}"#,
    ] {
        assert!(Trust::decode(bad).is_err(), "{}", String::from_utf8_lossy(bad));
    }
    // An unknown role, or one an invite can't give, isn't read as another:
    // it is kept as it was, and gives nothing.
    let mut t = full();
    let text = String::from_utf8(t.encode().unwrap()).unwrap().replace("\"editor\"", "\"owner\"");
    let Decoded::Trust(read) = Trust::decode(text.as_bytes()).unwrap() else { panic!("left alone") };
    assert_eq!(read.members[0].sessions[0].role, OrUnknown::Unknown("owner".into()));
    assert_eq!(read.members[0].roles().count(), 0);
    // A key twice in one list, or two keys with one name.
    let d = t.devices[0].clone();
    t.devices.push(d);
    assert!(Trust::decode(&t.encode().unwrap()).unwrap_err().to_string().contains("twice"));
    let mut t = full();
    t.members[0].name = "laptop".into();
    assert!(Trust::decode(&t.encode().unwrap()).unwrap_err().to_string().contains("called \"laptop\""));
}

#[test]
fn a_refusal_is_kept_until_the_machine_lets_this_home_in_or_is_recorded_again() {
    let mut t = Trust::default();
    let kai = key();
    t.add_machine(kai, "kai-box", &["10.0.0.4:4712".into()], Gives::Owner, 1).unwrap();
    // Told: kept with when it first came, its words as peer text.
    assert!(t.reached_machine(&kai, Some("this machine doesn't trust your key\u{1b}[31m"), 10).unwrap());
    let refused = t.machine(&kai).unwrap().refused.clone().unwrap();
    assert_eq!(
        refused,
        Refused { why: "this machine doesn't trust your key [31m".into(), since: 10, other: OtherKeys::default() }
    );
    // Told again: nothing changes, not even when.
    assert!(!t.reached_machine(&kai, Some("this machine doesn't trust your key\u{1b}[31m"), 20).unwrap());
    assert!(t.reached_machine(&kai, Some("other words"), 30).unwrap());
    assert_eq!(t.machine(&kai).unwrap().refused.as_ref().unwrap().since, 10, "since the first refusal");
    // Let in: gone, and the file says nothing of it.
    assert!(t.reached_machine(&kai, None, 40).unwrap());
    assert!(!t.reached_machine(&kai, None, 41).unwrap());
    assert!(!String::from_utf8(t.encode().unwrap()).unwrap().contains("refused"));
    // Recorded again (paired, joined, added): it may trust this home now.
    t.reached_machine(&kai, Some("no"), 50).unwrap();
    t.add_machine(kai, "kai-box", &["10.0.0.4:4712".into()], Gives::Owner, 51).unwrap();
    assert_eq!(t.machine(&kai).unwrap().refused, None);
    t.reached_machine(&kai, Some("no"), 52).unwrap();
    t.add_paired_machine(kai, "kai-box", &[], 53).unwrap();
    assert_eq!(t.machine(&kai).unwrap().refused, None);
    // A machine this home doesn't dial isn't recorded.
    assert!(t.reached_machine(&key(), Some("no"), 60).unwrap_err().to_string().contains("doesn't dial"));
}

#[test]
fn an_ssh_address_is_kept_absent_means_none_and_a_bad_one_changes_nothing() {
    let mut t = Trust::default();
    let build = key();
    t.add_machine(build, "build", &["10.0.0.4".into()], Gives::Owner, 1).unwrap();
    // Written before it: no `ssh` in the file, read as none.
    let before = String::from_utf8(t.encode().unwrap()).unwrap();
    assert!(!before.contains("\"ssh\""), "{before}");
    let Decoded::Trust(read) = Trust::decode(before.as_bytes()).unwrap() else { panic!("left alone") };
    assert_eq!(read.machine(&build).unwrap().ssh, None);
    // Set: kept, and read back; the port only when given.
    let at = Ssh { address: "alice@build".into(), port: None, other: OtherKeys::default() };
    assert!(t.set_machine_ssh(&build, Some(at.clone())).unwrap());
    assert!(!t.set_machine_ssh(&build, Some(at.clone())).unwrap(), "the same again changes nothing");
    let text = String::from_utf8(t.encode().unwrap()).unwrap();
    assert!(text.contains("\"ssh\": {\n        \"address\": \"alice@build\"\n      }"), "{text}");
    let Decoded::Trust(read) = Trust::decode(text.as_bytes()).unwrap() else { panic!("left alone") };
    assert_eq!(read.machine(&build).unwrap().ssh, Some(at.clone()));
    // Recorded again (`yori connect`'s `MachineAdd`, a pairing): kept.
    t.add_machine(build, "build", &["10.0.0.5".into()], Gives::Owner, 2).unwrap();
    t.add_paired_machine(build, "build", &[], 3).unwrap();
    assert_eq!(t.machine(&build).unwrap().ssh, Some(at.clone()));
    // A bad one is refused, nothing changed.
    for bad in [
        Ssh { address: "-oProxyCommand=sh".into(), port: None, other: OtherKeys::default() },
        Ssh { address: "alice@build box".into(), port: None, other: OtherKeys::default() },
        Ssh { address: "h".repeat(256), port: None, other: OtherKeys::default() },
        Ssh { address: "alice@build".into(), port: Some(0), other: OtherKeys::default() },
    ] {
        assert!(t.set_machine_ssh(&build, Some(bad.clone())).is_err(), "{bad:?}");
        assert_eq!(t.machine(&build).unwrap().ssh, Some(at.clone()));
    }
    // A file holding one that can't be loses that address only, said in
    // a note; the machine and the rest of the store stay.
    let wrong = text.replace("\"alice@build\"", "\"-oProxyCommand=sh\"");
    let Decoded::Trust(read) = Trust::decode(wrong.as_bytes()).unwrap() else { panic!("left alone") };
    assert_eq!(read.machine(&build).unwrap().ssh, None);
    assert_eq!(read.machine(&build).unwrap().addresses, ["10.0.0.4"]);
    assert!(read.notes.iter().any(|n| n.contains("build had an SSH address that can't be one")), "{:?}", read.notes);
    // Cleared, and gone from the file; a machine not dialed is refused.
    assert!(t.set_machine_ssh(&build, None).unwrap());
    assert!(!String::from_utf8(t.encode().unwrap()).unwrap().contains("\"ssh\""));
    assert!(t.set_machine_ssh(&key(), Some(at)).unwrap_err().to_string().contains("doesn't dial"));
}

#[test]
fn a_full_store_says_so_before_a_pairing_would_record_anything() {
    let mut t = Trust::default();
    let known = DeviceKey::generate().unwrap().public();
    t.add_machine(known, "known", &["10.0.0.1".into()], Gives::Owner, 1).unwrap();
    for n in 1..MAX_MACHINES {
        let k = DeviceKey::generate().unwrap().public();
        t.machines.push(Machine {
            key: k,
            name: format!("m{n}"),
            addresses: vec![],
            gives: OrUnknown::Known(Gives::Owner),
            since: 1,
            refused: None,
            ssh: None,
            last_seen: None,
            let_in: Vec::new(),
            relay: None,
            no_relay: None,
            told: Vec::new(),
            other: OtherKeys::default(),
        });
    }
    let new = DeviceKey::generate().unwrap().public();
    assert!(t.has_room_for(&new, false).unwrap_err().to_string().contains("already dials"));
    assert!(t.has_room_for(&known, false).is_ok(), "one known already needs no room");
    let mut t = Trust::default();
    for n in 0..MAX_TRUSTED {
        let k = DeviceKey::generate().unwrap().public();
        t.devices.push(Device {
            key: k,
            name: format!("d{n}"),
            added: OrUnknown::Known(Added::Pair),
            since: 1,
            last_seen: None,
            through_relay: false,
            other: OtherKeys::default(),
        });
    }
    assert!(t.has_room_for(&new, false).is_ok());
    assert!(t.has_room_for(&new, true).unwrap_err().to_string().contains("already trusts"));
}

#[test]
fn the_store_holds_at_most_its_limits() {
    let mut t = Trust::default();
    for n in 0..MAX_TRUSTED {
        t.add_device(key(), &format!("d{n}"), Added::Ssh, 0).unwrap();
    }
    let refused = t.add_device(key(), "one-more", Added::Ssh, 0).unwrap_err();
    assert!(refused.to_string().contains("already trusts 1024"), "{refused}");
    assert!(t.give(key(), "kai", 1, TrustRole::Viewer, None, 0).is_err());
    assert_eq!(t.devices.len(), MAX_TRUSTED);
    let mut over = t.clone();
    over.devices.push(Device {
        key: key(),
        name: "x".into(),
        added: OrUnknown::Known(Added::Ssh),
        since: 0,
        last_seen: None,
        through_relay: false,
        other: OtherKeys::default(),
    });
    assert!(Trust::decode(&over.encode().unwrap()).unwrap_err().to_string().contains("more than 1024"));
    let mut invites = Trust::default();
    let one = full().invites[0].clone();
    invites.invites = (0..=MAX_INVITES as u64).map(|id| Invite { id, ..one.clone() }).collect();
    assert!(Trust::decode(&invites.encode().unwrap()).unwrap_err().to_string().contains("256 invites"));
}

#[test]
fn who_is_a_name_or_a_fingerprint_prefix_of_eight_digits_and_never_a_guess() {
    let t = full();
    let (laptop, kai) = (t.devices[0].key, t.members[0].key);
    assert_eq!(t.find("laptop").unwrap(), laptop);
    assert_eq!(t.find("kai").unwrap(), kai);
    let hex = kai.fingerprint().hex();
    assert_eq!(t.find(&hex[..8]).unwrap(), kai);
    assert_eq!(t.find(&kai.fingerprint().to_string()).unwrap(), kai, "as shown, with spaces");
    assert_eq!(t.find(&hex.to_uppercase()).unwrap(), kai);
    assert_eq!(t.find(&kai.to_string()).unwrap(), kai, "the key itself");
    assert!(t.find(&hex[..7]).unwrap_err().to_string().contains("at least 8 hex digits"));
    assert!(t.find("nobody").unwrap_err().to_string().contains("no device or member is called"));
    // A machine this home dials isn't someone who may connect here.
    assert!(t.find("studio").is_err());
    assert!(t.find(&"0".repeat(17)).is_err(), "longer than a fingerprint");
}

#[test]
fn an_ambiguous_prefix_is_refused_listing_the_matches() {
    // Two keys sharing 8 hex digits of fingerprint would take tens of
    // thousands of keys to find: what the prefix matched is given.
    let (a, b) = (key(), key());
    let refused = one_of("4f2c91d0", vec![(a, "kai"), (b, "kai-2")]).unwrap_err().to_string();
    assert!(refused.contains("more than one fingerprint"), "{refused}");
    assert!(refused.contains(&format!("kai ({})", a.fingerprint().short())), "{refused}");
    assert!(refused.contains(&format!("kai-2 ({})", b.fingerprint().short())), "{refused}");
    assert!(one_of("4f2c91d0", vec![]).is_err());
    // One key both a device and a member is one match, with one name.
    let mut t = Trust::default();
    let k = key();
    t.add_device(k, "laptop", Added::Pair, 0).unwrap();
    t.give(k, "ignored", 1, TrustRole::Viewer, None, 0).unwrap();
    assert_eq!(t.members[0].name, "laptop", "one key keeps one name");
    assert_eq!(t.find(&k.fingerprint().hex()[..8]).unwrap(), k);
}

#[test]
fn names_are_made_unique_and_renaming_to_a_taken_one_is_refused() {
    let mut t = Trust::default();
    t.add_device(key(), "studio", Added::Pair, 0).unwrap();
    let second = key();
    assert_eq!(t.add_device(second, "studio", Added::Ssh, 0).unwrap().name, "studio-2");
    let third = key();
    t.give(third, "studio\n", 1, TrustRole::Viewer, None, 0).unwrap();
    assert_eq!(t.members[0].name, "studio-3");
    // A device trusted again keeps what it had.
    assert_eq!(t.add_device(second, "other", Added::Pair, 9).unwrap().name, "studio-2");
    assert_eq!(t.devices.len(), 2);
    assert!(t.rename(&third, "studio").unwrap_err().to_string().contains("already called"));
    t.rename(&third, "kai").unwrap();
    assert_eq!(t.find("kai").unwrap(), third);
    assert!(t.rename(&third, " ").is_err());
    // A name offered blank, or one that reads as a fingerprint, is `unnamed`.
    let k = key();
    t.give(k, "", 2, TrustRole::Viewer, None, 0).unwrap();
    assert_eq!(t.name_of(&k).unwrap(), "unnamed");
    let shadow = key();
    t.give(shadow, &second.fingerprint().hex()[..8], 3, TrustRole::Viewer, None, 0).unwrap();
    assert_eq!(t.name_of(&shadow).unwrap(), "unnamed-2");
    assert!(t.rename(&shadow, &second.fingerprint().hex()[..8]).unwrap_err().to_string().contains("fingerprint"));
    // A reserved name (this machine's own user's) is never taken.
    t.reserved = vec!["matt".into()];
    let m = key();
    t.give(m, "matt", 4, TrustRole::Viewer, None, 0).unwrap();
    assert_eq!(t.name_of(&m).unwrap(), "matt-2");
    assert!(t.rename(&m, "matt").is_err());
}

#[test]
fn a_name_and_a_prefix_naming_different_keys_are_refused() {
    // Only a file written by hand can hold a hex name: built here as one.
    let mut t = Trust::default();
    let (laptop, kai) = (key(), key());
    t.add_device(laptop, "laptop", Added::Pair, 0).unwrap();
    t.give(kai, "kai", 1, TrustRole::Viewer, None, 0).unwrap();
    let prefix = laptop.fingerprint().hex()[..8].to_string();
    t.members[0].name = prefix.clone();
    let refused = t.find(&prefix).unwrap_err().to_string();
    assert!(refused.contains("both a name and the start of another's fingerprint"), "{refused}");
    // Such a file is read with that name given another, and said.
    let Decoded::Trust(read) = Trust::decode(&t.encode().unwrap()).unwrap() else { panic!("not read") };
    assert_eq!(read.member(&kai).unwrap().name, "unnamed");
    assert_eq!(read.device(&laptop).unwrap().name, "laptop", "the rest as it was");
    assert!(read.notes[0].contains("which reads as a fingerprint or a key: it is called unnamed now"));
    assert_eq!(read.find(&prefix).unwrap(), laptop);
}

#[test]
fn a_machine_is_dialed_by_key_at_its_addresses_and_named_uniquely() {
    let mut t = Trust::default();
    let (studio, other) = (key(), key());
    let m = t.add_machine(studio, "studio", &["dev".into(), "127.0.0.1:4711".into()], Gives::Owner, 5).unwrap();
    assert_eq!((m.name.as_str(), m.addresses.len()), ("studio", 2));
    // Another key with the same name is suffixed; a key again keeps its
    // name and puts its new address first.
    assert_eq!(t.add_machine(other, "studio", &["10.0.0.4".into()], Gives::Owner, 6).unwrap().name, "studio-2");
    let again = t.add_machine(studio, "renamed?", &["10.0.0.9".into(), "dev".into()], Gives::Owner, 7).unwrap();
    assert_eq!(again.name, "studio");
    assert_eq!(again.addresses, ["10.0.0.9", "dev", "127.0.0.1:4711"]);
    // Found by name, key or fingerprint prefix; an unknown one lists the known.
    assert_eq!(t.find_machine("studio").unwrap(), studio);
    assert_eq!(t.find_machine(&studio.to_string()).unwrap(), studio);
    assert_eq!(t.find_machine(&studio.fingerprint().hex()[..8]).unwrap(), studio);
    let e = t.find_machine("nope").unwrap_err().to_string();
    assert!(e.contains("no machine is called \"nope\"") && e.contains("studio, studio-2"), "{e}");
    // One that isn't an address is refused, and so is a taken name.
    // No address is the caller's to refuse, for a machine no relay
    // reaches.
    assert!(needs_an_address(&[]).unwrap_err().to_string().contains("needs an address"));
    assert!(t.add_machine(key(), "x", &["a b".into()], Gives::Owner, 0).is_err());
    assert!(t.rename_machine(&other, "studio").is_err());
    assert!(t.rename_machine(&other, "4f2c91d0").is_err());
    t.rename_machine(&other, "desk").unwrap();
    assert_eq!(t.remove_machine(&other).unwrap().name, "desk");
    assert!(t.remove_machine(&other).is_err());
    // What it holds round-trips.
    let Decoded::Trust(read) = Trust::decode(&t.encode().unwrap()).unwrap() else { panic!() };
    assert_eq!(read.machines, t.machines);
    // A file holding more addresses than adding allows, or a longer one, is refused.
    let mut many = t.clone();
    many.machines[0].addresses = (0..17).map(|i| format!("10.0.0.{i}")).collect();
    assert!(Trust::decode(&many.encode().unwrap()).unwrap_err().to_string().contains("more than 16 addresses"));
    let mut long = t.clone();
    long.machines[0].addresses = vec!["a".repeat(256)];
    assert!(Trust::decode(&long.encode().unwrap()).unwrap_err().to_string().contains("longer than 255"));
}

#[test]
fn untrusting_takes_exactly_what_it_says() {
    let mut t = full();
    let kai = t.members[0].key;
    t.give(kai, "kai", 2, TrustRole::Viewer, None, 0).unwrap();
    let one = t.untrust(&kai, Some(2)).unwrap();
    assert_eq!(one, Untrust { entirely: false, sessions: vec![2] });
    assert_eq!(t.member(&kai).unwrap().sessions.len(), 1);
    assert!(t.untrust(&kai, Some(2)).unwrap_err().to_string().contains("no role in that session"));
    // Its last session gone, it is gone.
    let last = t.untrust(&kai, Some(0x9e37_79b9_7f4a_7c15)).unwrap();
    assert_eq!(last, Untrust { entirely: true, sessions: vec![0x9e37_79b9_7f4a_7c15] });
    assert!(t.member(&kai).is_none());
    // A device that is also a member stays a device when its session goes.
    let laptop = t.devices[0].key;
    t.give(laptop, "x", 5, TrustRole::Editor, None, 0).unwrap();
    assert_eq!(t.untrust(&laptop, Some(5)).unwrap(), Untrust { entirely: false, sessions: vec![5] });
    t.give(laptop, "x", 5, TrustRole::Editor, None, 0).unwrap();
    assert_eq!(t.untrust(&laptop, None).unwrap(), Untrust { entirely: true, sessions: vec![5] });
    assert!(t.devices.is_empty() && t.members.is_empty());
    assert!(t.untrust(&laptop, None).is_err());
    assert_eq!(t.machines.len(), 2, "whom this home dials is another list");
}

#[test]
fn an_invite_lets_one_in_until_it_expires_and_keeps_only_a_hash() {
    let mut t = Trust::default();
    let (made, code) = t.add_invite(7, TrustRole::Editor, 1_000).unwrap();
    let (id, salt) = (made.id, made.salt().unwrap());
    assert_ne!(id, 0);
    let text = String::from_utf8(t.encode().unwrap()).unwrap();
    assert!(!text.contains(code.expose()), "the code itself is never kept");
    assert!(text.contains(code.verifier(&salt).to_hex().expose().as_str()), "its salted verifier is");
    assert_eq!(t.invite(id).unwrap().verifier(), Some(code.verifier(&salt)));
    assert_eq!(t.invite_tagged(code.tag(), 400).unwrap().id, id);
    // The decoys' secret is made with the first invite, and kept.
    let decoys = t.decoys.clone().expect("made with the first invite");
    assert_eq!(decoys.expose().len(), 64);
    assert!(t.invite_tagged(code.tag(), 1_000).is_none(), "expired");
    // Each invite has a salt, and a tag, of its own.
    let (other, other_salt, other_code) = {
        let (i, c) = t.add_invite(7, TrustRole::Editor, 1_000).unwrap();
        (i.id, i.salt.clone(), c)
    };
    assert_ne!(other_salt, t.invite(id).unwrap().salt);
    assert_ne!(other_code.tag(), code.tag());
    t.remove_invite(other).unwrap();
    // A file read back keeps them.
    let Decoded::Trust(read) = Trust::decode(&t.encode().unwrap()).unwrap() else { panic!() };
    assert_eq!(read.invites, t.invites);
    assert_eq!(t.live_invites(999).count(), 1);
    assert_eq!(t.live_invites(1_000).count(), 0, "expired at its time");
    // Used once: its member is recorded with where it came from, and
    // the invite is gone (one use).
    let kai = key();
    let used = t.use_invite(id, kai, "kai", 500).unwrap();
    assert_eq!((used.session, used.role), (7, TrustRole::Editor));
    assert_eq!(t.member(&kai).unwrap().sessions[0].invite, Some(id));
    assert!(t.invite(id).is_none());
    assert!(t.use_invite(id, key(), "vera", 500).is_err(), "used up");
    // An expired one is refused, and pruned.
    let late = t.add_invite(7, TrustRole::Viewer, 600).unwrap().0.id;
    assert!(t.use_invite(late, key(), "vera", 600).is_err());
    assert_eq!(t.prune_invites(600), vec![late]);
    assert!(t.invites.is_empty());
}

#[test]
fn an_invite_takes_three_joins_and_its_session_takes_it_away() {
    let mut t = Trust::default();
    let id = t.add_invite(7, TrustRole::Viewer, 1_000).unwrap().0.id;
    assert!(!t.take_a_join(id, 500).unwrap());
    assert!(!t.take_a_join(id, 500).unwrap());
    assert!(t.prune_joins_all_taken().is_empty());
    assert!(t.take_a_join(id, 500).unwrap(), "the third is the last");
    assert!(t.take_a_join(id, 500).is_err());
    // The third may still be let in: nothing takes the invite from it.
    assert!(t.prune_invites(500).is_empty());
    t.clone().use_invite(id, key(), "kai", 500).unwrap();
    assert_eq!(t.prune_joins_all_taken(), vec![id]);
    let late = t.add_invite(7, TrustRole::Viewer, 600).unwrap().0.id;
    assert!(t.take_a_join(late, 600).is_err(), "expired");
    t.remove_invite(late).unwrap();
    // A session removed takes its invites and its members' roles there.
    let other = t.add_invite(8, TrustRole::Viewer, 1_000).unwrap().0.id;
    let mine = t.add_invite(7, TrustRole::Viewer, 1_000).unwrap().0.id;
    let (kai, vera) = (key(), key());
    t.give(kai, "kai", 7, TrustRole::Editor, None, 0).unwrap();
    t.give(kai, "kai", 8, TrustRole::Viewer, None, 0).unwrap();
    t.give(vera, "vera", 7, TrustRole::Viewer, None, 0).unwrap();
    let gone = t.forget_session(7);
    assert_eq!(gone.invites, vec![mine]);
    assert_eq!(gone.members.len(), 2);
    assert_eq!(t.member(&kai).unwrap().sessions.len(), 1, "kai keeps session 8");
    assert!(t.member(&vera).is_none(), "vera had nothing else");
    assert!(t.invite(other).is_some());
    assert!(t.remove_invite(other).is_ok());
    assert!(t.remove_invite(other).unwrap_err().to_string().contains("no invite"));
}

#[test]
fn at_most_256_invites_are_live() {
    let mut t = Trust::default();
    for _ in 0..MAX_INVITES {
        t.add_invite(1, TrustRole::Viewer, 100).unwrap();
    }
    let tags: std::collections::BTreeSet<u16> = t.invites.iter().map(|i| i.tag).collect();
    assert_eq!(tags.len(), MAX_INVITES, "no two live invites share a tag");
    assert!(t.add_invite(1, TrustRole::Viewer, 100).unwrap_err().to_string().contains("256"));
    // Once they have expired and been taken away, they make room.
    assert_eq!(t.prune_invites(100).len(), MAX_INVITES, "making one takes nothing away by itself");
    assert!(t.add_invite(1, TrustRole::Viewer, 200).is_ok());
}

#[test]
fn a_store_is_saved_privately_read_back_and_a_damaged_one_moved_aside() {
    let home = Scratch::new("trust");
    assert!(matches!(load(&home.0), TrustLoad::Read(t) if t == Trust::default()));
    assert!(home.names().is_empty(), "reading makes nothing");
    let t = full();
    save(&home.0, &t).unwrap();
    assert_eq!((mode(&trust_file(&home.0)), mode(&aside::aside_file(&home.0))), (0o600, 0o600));
    assert_eq!(home.names(), [aside::ASIDE_FILE, TRUST_FILE], "what a released build drops, beside it");
    assert!(matches!(load(&home.0), TrustLoad::Read(read) if read == t));
    // A newer build's is left as it is.
    let newer = br#"{"format": 9}"#;
    std::fs::write(trust_file(&home.0), newer).unwrap();
    assert!(matches!(load(&home.0), TrustLoad::LeftAlone(why) if why.contains("format 9")));
    assert_eq!(std::fs::read(trust_file(&home.0)).unwrap(), newer);
    // A damaged one is moved aside.
    std::fs::write(trust_file(&home.0), b"{\"format\": 1, \"devices\": [").unwrap();
    let TrustLoad::Damaged { why, aside } = load(&home.0) else { panic!("expected it damaged") };
    assert!(why.contains("isn't JSON"), "{why}");
    assert!(aside.unwrap().file_name().unwrap().to_string_lossy().starts_with("trust.json.corrupt-"));
    assert!(!trust_file(&home.0).exists());
}
