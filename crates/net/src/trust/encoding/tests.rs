//! `trust.json` as a later release of format 1 may write it: what this
//! release can't read kept and written back, an entry holding it granting
//! nothing, and a store requiring a feature this release lacks left alone.
//! And this release's store held to golden bytes (`golden/0.1.2/trust/`),
//! with what it keeps of a later release's: written as its golden file
//! (`release_writes_*`, which goes once the writer stops being 0.1.2's),
//! and the golden file read to the store (`reads_*_of_0_1_2`, which lasts
//! while format 1 does). With `YORI_GOLDEN=write` the golden file is
//! written instead.

use super::super::relay::MachineRelay;
use super::super::{
    Added, Decoded, Device, GivenSession, Gives, Invite, Machine, Member, Refused, RolesIn, SessionRole, Ssh,
    TRUST_FILE, Trust, TrustLoad, TrustRole, letters::KeptLetter, load, trust_file,
};
use crate::fs::tests::Scratch;
use crate::key::PublicKey;
use crate::relay::RelayAddress;
use crate::secret::Secret;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use yori_golden::GoldenFolder;
use yori_proto::LeftAlone;
use yori_proto::keeping::{OrUnknown, OtherKeys};
use yori_proto::letter::Covers;

const LAPTOP: &str = "zf5zmbc4nxbynyuujcr5zqj4lhjzqk73zgi7rwuuwsgjqmxami7q";
const DESK: &str = "5g657z2i3ijyicq55kbpenl5fzf4oy7xxvhapen6ltkdscssri2q";
const KAI: &str = "fc6su576taivfnbvbqqzbietp2ikqcg6z3c2mbgkmpvggehsb3iq";
const STUDIO: &str = "xscikr2a67egtyd7dedxjmu55wfzugchofcalnxfvgv62o735gda";
const LAB: &str = "c5krvmn2r3px5jxrl7gge7tgthy6oetqfjjy4iadba5dtcfuyiuq";

/// A session the store gives roles in.
const SESSION: u64 = 0x40f0_cef5_f46e_bf9d;

/// The trust store's golden file, in each release's golden files.
const GOLDEN_FILE: &str = "trust/trust.json";

fn golden() -> GoldenFolder {
    GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.2"))
}

#[test]
fn release_writes_the_trust_store_with_what_it_keeps() {
    golden().check(GOLDEN_FILE, &later_store().encode().unwrap());
}

#[test]
fn reads_the_trust_store_of_0_1_2() {
    let Decoded::Trust(read) = Trust::decode(&golden().read(GOLDEN_FILE)).unwrap() else { panic!("left alone") };
    assert_eq!(read, later_store(), "this release's trust store is read otherwise");
}

#[test]
fn a_store_a_later_release_wrote_is_written_back_with_what_this_release_cannot_read() {
    let written = later_json();
    let mut read = decoded(&written);
    read.rename(&key(LAPTOP), "work").unwrap();
    let again: Value = serde_json::from_slice(&read.encode().unwrap()).unwrap();
    let mut expected = written;
    expected["devices"][0]["name"] = json!("work");
    expected["aside"] = json!(1);
    assert_eq!(again, expected);
}

#[test]
fn an_entry_holding_what_this_release_cannot_read_grants_nothing() {
    let mut read = decoded(&later_json());
    let (laptop, desk) = (read.device(&key(LAPTOP)).unwrap(), read.device(&key(DESK)).unwrap());
    assert_eq!((laptop.lets_in(), desk.lets_in()), (true, false), "a device added in a way it can't read");
    assert_eq!(read.member(&key(KAI)).unwrap().roles().collect::<Vec<_>>(), [(7, TrustRole::Editor)]);
    assert_eq!(read.live_invites(0).count(), 0, "an invite granting a role it can't read");
    assert!(read.use_invite(1, key(DESK), "joiner", 0).is_err());
    assert!(read.take_a_join(1, 0).is_err());
    let (studio, lab) = (read.machine(&key(STUDIO)).unwrap(), read.machine(&key(LAB)).unwrap());
    assert_eq!((studio.gives_owner(), lab.gives_owner()), (true, false), "a grant it can't read is no owner's");
    let letters: Vec<_> = studio.let_in.iter().filter_map(KeptLetter::letter).collect();
    assert_eq!(letters.len(), 1, "a letter covering sessions it can't read is never shown");
    assert_eq!(lab.told_relay(), None, "a relay and a reason it can't read are nothing told");
    let at = RelayAddress::parse("relay.example.org").unwrap();
    assert!(read.machine_relay_is(&key(LAB), Ok(at)).is_err(), "kept only by an owner's home");
    // Paired again here, the device lets its key in, keeping its name.
    read.add_device(key(DESK), "another", Added::Pair, 9).unwrap();
    let desk = read.device(&key(DESK)).unwrap();
    assert!(desk.lets_in() && desk.name == "desk");
}

#[test]
fn nobodys_role_in_a_session_is_known_while_an_entry_that_may_give_one_cant_be_read() {
    let mut read = decoded(&later_json());
    assert_eq!(read.roles_in(7), None, "a device added in a way it can't read may be an owner anywhere");
    read.devices.retain(Device::lets_in);
    assert_eq!(read.roles_in(8), None, "kai's role there can't be read");
    let roles = RolesIn { owners: vec![key(LAPTOP)], members: vec![(key(KAI), TrustRole::Editor)] };
    assert_eq!(read.roles_in(7), Some(roles));
    assert_eq!(read.roles_in(9), Some(RolesIn { owners: vec![key(LAPTOP)], members: vec![] }));
}

#[test]
fn a_session_a_member_has_an_entry_in_is_shared_whether_its_role_can_be_read_or_not() {
    let mut read = decoded(&later_json());
    assert_eq!(read.sessions_with_members(), BTreeSet::from([7, 8]));
    read.give(key(DESK), "desk", 9, TrustRole::Viewer, None, 9).unwrap();
    read.give(key(LAPTOP), "laptop", 10, TrustRole::Viewer, None, 9).unwrap();
    let shared = BTreeSet::from([7, 8, 9]);
    assert_eq!(read.sessions_with_members(), shared, "a device that lets its key in is an owner, not a member");
}

#[test]
fn an_entry_that_lets_nobody_in_wants_no_relay() {
    let mut read = decoded(&later_json());
    read.devices[1].through_relay = true;
    read.members[0].sessions.retain(|given| given.role.known().is_none());
    read.members[0].through_relay = true;
    read.invites[0].anywhere = true;
    assert!(!read.wants_relay(0), "a device, a member and an invite this release can't read");
    read.devices[0].through_relay = true;
    assert!(read.wants_relay(0));
}

#[test]
fn what_a_later_release_kept_of_a_value_stays_only_while_the_value_does() {
    let mut read = later_store();
    let studio = key(STUDIO);
    // Only an owner's home keeps the relay a machine tells.
    read.machines[0].gives = OrUnknown::Known(Gives::Owner);
    let relay = |read: &Trust| read.machine(&studio).unwrap().known_relay().unwrap().other.clone();
    read.machine_relay_is(&studio, Ok(RelayAddress::parse("relay.example.org").unwrap())).unwrap();
    assert_eq!(relay(&read), other(json!({ "via": "quic" })), "the same relay told again");
    read.machine_relay_is(&studio, Ok(RelayAddress::parse("other.example.org").unwrap())).unwrap();
    assert_eq!(relay(&read), none(), "another relay");

    let refused = |read: &Trust| read.machine(&studio).unwrap().refused.clone().unwrap();
    read.reached_machine(&studio, Some("no"), 20).unwrap();
    assert_eq!(refused(&read), Refused { why: "no".into(), since: 8, other: other(json!({ "code": 3 })) });
    read.reached_machine(&studio, Some("not this home"), 21).unwrap();
    assert_eq!(refused(&read), Refused { why: "not this home".into(), since: 8, other: none() });
}

#[test]
fn a_value_this_release_cant_read_replaced_is_said_in_the_notes() {
    let mut read = decoded(&later_json());
    read.add_device(key(DESK), "desk", Added::Pair, 9).unwrap();
    read.set_role(&key(KAI), 8, TrustRole::Viewer).unwrap();
    read.add_machine(key(LAB), "lab", &[], Gives::Owner, 9).unwrap();
    let mut joined = decoded(&later_json());
    joined.give(key(KAI), "kai", 8, TrustRole::Editor, Some(1), 9).unwrap();
    read.notes.append(&mut joined.notes);
    let said = [
        "desk had been added in a way this release can't read: added again now, and let in",
        "kai's role in session #0000000000000008 was one this release can't read: it is viewer now",
        "lab had given this home access this release can't read: replaced by what it gives now",
        "kai's role in session #0000000000000008 was one this release can't read: it is editor now",
    ];
    assert_eq!(read.notes, said);

    // Replacing what it reads says nothing.
    let mut read = decoded(&later_json());
    read.add_device(key(LAPTOP), "laptop", Added::Pair, 9).unwrap();
    read.set_role(&key(KAI), 7, TrustRole::Viewer).unwrap();
    read.give(key(KAI), "kai", 7, TrustRole::Editor, Some(1), 9).unwrap();
    read.add_machine(key(STUDIO), "studio", &[], Gives::Owner, 9).unwrap();
    assert_eq!(read.notes, Vec::<String>::new());
}

#[test]
fn a_store_requiring_a_feature_this_release_lacks_is_left_alone_before_the_rest_is_read() {
    for (written, why) in [
        (
            r#"{"format": 1, "required": ["expiring-devices"], "devices": 7}"#,
            LeftAlone::Lacks(vec!["expiring-devices".into()]),
        ),
        (r#"{"format": 2, "required": 7}"#, LeftAlone::NewerMajor(2)),
    ] {
        assert_eq!(Trust::decode(written.as_bytes()).unwrap(), Decoded::LeftAlone(why.clone()));
        let home = Scratch::new("trust-required");
        std::fs::write(trust_file(&home.0), written).unwrap();
        assert!(matches!(load(&home.0), TrustLoad::LeftAlone(said) if said == why), "{written}");
        assert_eq!(home.names(), [TRUST_FILE], "never moved aside");
        assert_eq!(std::fs::read_to_string(trust_file(&home.0)).unwrap(), written, "never written");
    }
}

/// `trust.json` as a later release wrote it: keys this release doesn't
/// know in every kind of entry and at the top, numbers within the rule
/// for text files, and enum values it can't read, a known one that is
/// malformed among them.
fn later_json() -> Value {
    json!({
        "format": 1,
        "required": [],
        "devices": [
            { "key": LAPTOP, "name": "laptop", "added": "pair", "since": 1, "last_seen": null, "expires": 99 },
            { "key": DESK, "name": "desk", "added": "relay", "since": 2, "last_seen": 3 }
        ],
        "members": [{
            "key": KAI, "name": "kai", "since": 4, "color": "teal",
            "sessions": [
                { "session": "0000000000000007", "role": "editor", "invite": null, "since": 5, "note": "pair" },
                { "session": "0000000000000008", "role": "commenter", "invite": null, "since": 6 }
            ]
        }],
        "machines": [
            {
                "key": STUDIO, "name": "studio", "addresses": ["studio.example:4710"], "gives": "owner", "since": 7,
                "let_in": [
                    { "device": LAPTOP, "covers": "Every", "machine_itself": false, "seen": 2 },
                    { "device": STUDIO, "covers": { "Folder": "docs" }, "machine_itself": true }
                ],
                "relay": { "at": "relay.example.org", "on": true, "via": "quic" }
            },
            {
                "key": LAB, "name": "lab", "addresses": ["lab.example:4710"], "gives": { "sessions": 5 }, "since": 8,
                "relay": { "at": "yori+quic://relay.example.org", "on": true }, "no_relay": "busy"
            }
        ],
        "invites": [{
            "id": "0000000000000001", "session": "0000000000000007", "role": "commenter", "expires": 600,
            "uses": 1, "code": "da".repeat(32), "salt": "9b".repeat(16), "tag": 7, "failures": 0
        }],
        "groups": { "ratio": 1.0715660391465826e-75, "most": u64::MAX, "least": i64::MIN }
    })
}

fn decoded(written: &Value) -> Trust {
    match Trust::decode(written.to_string().as_bytes()).unwrap() {
        Decoded::Trust(read) => read,
        Decoded::LeftAlone(why) => panic!("left alone: {why:?}"),
    }
}

fn key(text: &str) -> PublicKey {
    PublicKey::parse(text).unwrap()
}

/// The keys of `value`, an object, as a struct keeps those it doesn't know.
fn other(value: Value) -> OtherKeys {
    serde_json::from_value(value).unwrap()
}

fn none() -> OtherKeys {
    OtherKeys::default()
}

/// A store as this release holds one it read from a later release: in
/// every kind of entry, and at the top, keys it doesn't know; and each
/// enum once as a value it can't read.
fn later_store() -> Trust {
    Trust {
        devices: vec![device(LAPTOP, OrUnknown::Known(Added::Pair)), device(DESK, OrUnknown::Unknown(json!("relay")))],
        members: vec![Member {
            key: key(KAI),
            name: "kai".into(),
            since: 4,
            sessions: vec![
                session_role(SESSION, OrUnknown::Known(TrustRole::Viewer), other(json!({ "note": "pair" }))),
                session_role(7, OrUnknown::Unknown(json!("commenter")), none()),
            ],
            through_relay: true,
            other: other(json!({ "color": "teal" })),
        }],
        machines: vec![studio(), lab()],
        invites: vec![invite()],
        decoys: Some(Secret::new("ce".repeat(32))),
        other: other(json!({ "groups": [{ "name": "team", "ratio": 0.1, "most": u64::MAX, "least": i64::MIN }] })),
        ..Trust::default()
    }
}

fn device(text: &str, added: OrUnknown<Added>) -> Device {
    let name = if text == LAPTOP { "laptop" } else { "desk" };
    let other = other(json!({ "expires": 1_767_000_000 }));
    Device { key: key(text), name: name.into(), added, since: 1, last_seen: Some(2), through_relay: false, other }
}

fn session_role(session: u64, role: OrUnknown<TrustRole>, other: OtherKeys) -> SessionRole {
    SessionRole { session, role, invite: Some(0x8262_c1a3_ba38_4f28), since: 5, other }
}

/// A machine with keys this release doesn't know in each of its parts.
fn studio() -> Machine {
    let given = |session, name: &str, role, other| GivenSession { session, name: name.into(), role, other };
    let gives = Gives::Sessions(vec![
        given(SESSION, "pair", OrUnknown::Known(TrustRole::Editor), other(json!({ "pinned": true }))),
        given(7, "docs", OrUnknown::Unknown(json!("commenter")), none()),
    ]);
    let letter = |covers, other| KeptLetter { device: key(LAPTOP), covers, machine_itself: false, other };
    Machine {
        key: key(STUDIO),
        name: "studio".into(),
        addresses: vec!["studio.example:4710".into()],
        gives: OrUnknown::Known(gives),
        since: 7,
        refused: Some(Refused { why: "no".into(), since: 8, other: other(json!({ "code": 3 })) }),
        ssh: Some(Ssh { address: "alice@studio.example".into(), port: None, other: other(json!({ "jump": "gate" })) }),
        last_seen: Some(9),
        let_in: vec![
            letter(OrUnknown::Known(Covers::Every), other(json!({ "seen": 2 }))),
            letter(OrUnknown::Unknown(json!({ "Folder": "docs" })), none()),
        ],
        relay: Some(OrUnknown::Known(MachineRelay {
            at: RelayAddress::parse("relay.example.org").unwrap(),
            on: true,
            other: other(json!({ "via": "quic" })),
        })),
        no_relay: None,
        told: vec!["192.0.2.7:4710".into()],
        is_sandbox: false,
        other: other(json!({ "color": "amber" })),
    }
}

/// A machine whose grant, relay and reason for having no relay this
/// release can't read.
fn lab() -> Machine {
    Machine {
        key: key(LAB),
        name: "lab".into(),
        addresses: vec!["lab.example:4710".into()],
        gives: OrUnknown::Unknown(json!({ "shared": { "until": 9 } })),
        since: 10,
        refused: None,
        ssh: None,
        last_seen: None,
        let_in: Vec::new(),
        relay: Some(OrUnknown::Unknown(json!({ "at": "yori+quic://relay.example.org", "on": true }))),
        no_relay: Some(OrUnknown::Unknown(json!("busy"))),
        told: Vec::new(),
        is_sandbox: false,
        other: none(),
    }
}

fn invite() -> Invite {
    Invite {
        id: 1,
        session: SESSION,
        role: OrUnknown::Unknown(json!("commenter")),
        expires: 4_102_444_800,
        uses: 1,
        code: Secret::new("da".repeat(32)),
        salt: "9b".repeat(16),
        tag: 7,
        failures: 0,
        anywhere: true,
        other: other(json!({ "note": "for the docs team" })),
    }
}
