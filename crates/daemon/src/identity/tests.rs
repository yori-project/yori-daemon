//! The identity's tests: the machine's name, what a key is admitted as, and
//! the device key and trust store when they can't be written, are newer,
//! damaged, missing or changed under the daemon.

use super::*;
use yori_net::trust::{Added, TrustRole};

struct Home(PathBuf);

impl Home {
    fn new(what: &str) -> Home {
        use std::os::unix::fs::DirBuilderExt as _;
        let dir = std::env::temp_dir().join(format!("yori-identity-{what}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        Home(dir)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn key() -> PublicKey {
    DeviceKey::generate().unwrap().public()
}

#[test]
fn the_name_is_the_host_names_unless_the_settings_say() {
    let home = Home::new("name");
    let (id, _) = Identity::load(Some(&home.0));
    assert_eq!(id.name(), yori_net::name::machine_name(&host_name()));
    std::fs::write(home.0.join("config.toml"), "name = \"studio\"\n").unwrap();
    let (id, said) = Identity::load(Some(&home.0));
    assert_eq!(id.name(), "studio");
    assert!(said[0].starts_with("this machine is studio ("), "{said:?}");
}

#[test]
fn a_home_others_may_read_is_said_and_left_as_it_is() {
    use std::os::unix::fs::PermissionsExt as _;
    let home = Home::new("open");
    std::fs::set_permissions(&home.0, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (id, said) = Identity::load(Some(&home.0));
    assert!(said.iter().any(|s| s.contains("is 755, not 700")), "{said:?}");
    assert!(id.problems().iter().any(|s| s.contains("not 700")));
    assert_eq!(std::fs::metadata(&home.0).unwrap().permissions().mode() & 0o777, 0o755, "never changed");
}

#[test]
fn a_key_is_admitted_as_exactly_what_its_entries_give() {
    let (id, _) = Identity::load(None);
    let (laptop, kai, both, stranger) = (key(), key(), key(), key());
    id.change(|t| {
        t.add_device(laptop, "laptop", Added::Pair, 0)?;
        t.give(kai, "kai", 7, TrustRole::Editor, None, 0)?;
        t.give(kai, "kai", 8, TrustRole::Viewer, None, 0)?;
        t.add_device(both, "desk", Added::Pair, 0)?;
        t.give(both, "desk", 7, TrustRole::Viewer, None, 0)
    })
    .unwrap();
    assert_eq!(id.admit(&laptop).unwrap(), Trusted { name: "laptop".into(), owner: true, sessions: [].into() });
    let k = id.admit(&kai).unwrap();
    assert_eq!((k.owner, k.sessions), (false, [(7, Role::Editor), (8, Role::Viewer)].into()));
    assert!(id.admit(&both).unwrap().owner, "a device that is also a member is Owner of the machine");
    let refused = id.admit(&stranger).unwrap_err().to_string();
    assert_eq!(refused, format!("this machine doesn't trust your key {}", stranger.fingerprint().short()));
}

#[test]
fn a_change_that_cant_be_written_changes_nothing() {
    let home = Home::new("unwritten");
    let (id, _) = Identity::load(Some(&home.0));
    let laptop = key();
    id.change(|t| t.add_device(laptop, "laptop", Added::Ssh, 0).map(|_| ())).unwrap();
    assert!(trust::trust_file(&home.0).exists());
    // The home goes: the write fails, and memory keeps what it had.
    std::fs::remove_dir_all(&home.0).unwrap();
    let other = key();
    assert!(id.change(|t| t.add_device(other, "other", Added::Ssh, 0).map(|_| ())).is_err());
    assert!(id.trusted(&other).is_none());
    assert!(id.trusted(&laptop).is_some());
    // A change refused by the store itself changes nothing either.
    assert!(id.change(|t| t.untrust(&other, None)).is_err());
}

#[test]
fn a_trust_store_changed_under_the_daemon_is_said_and_written_over() {
    let home = Home::new("edited");
    let (id, _) = Identity::load(Some(&home.0));
    id.change(|t| t.add_device(key(), "laptop", Added::Ssh, 0).map(|_| ())).unwrap();
    id.change(|t| t.add_device(key(), "desk", Added::Ssh, 0).map(|_| ())).unwrap();
    assert!(id.notes().is_empty(), "its own writes are no change under it");
    let mut edited = std::fs::read_to_string(trust::trust_file(&home.0)).unwrap();
    edited = edited.replace("\"desk\"", "\"by-hand\"");
    std::fs::write(trust::trust_file(&home.0), edited).unwrap();
    id.change(|t| t.add_device(key(), "studio", Added::Ssh, 0).map(|_| ())).unwrap();
    let notes = id.notes();
    assert!(notes.iter().any(|n| n.contains("was changed while the daemon ran")), "{notes:?}");
    let now = std::fs::read_to_string(trust::trust_file(&home.0)).unwrap();
    assert!(now.contains("\"desk\"") && !now.contains("by-hand"), "{now}");
    assert!(id.notes().is_empty(), "said once");
}

#[test]
fn a_trust_store_this_release_cant_read_is_left_alone_and_lets_nobody_in() {
    let device = key();
    let requiring = format!(
        r#"{{"format": 1, "required": ["expiring-devices"], "devices": [{{"key": "{device}", "name": "laptop", "added": "pair", "since": 0}}]}}"#
    );
    for (what, written, why) in [
        ("newer", "{\"format\": 2}".to_string(), "it is in format 2, newer than this release reads"),
        ("requiring", requiring, "it needs features this release lacks: expiring-devices"),
    ] {
        let home = Home::new(what);
        std::fs::write(trust::trust_file(&home.0), &written).unwrap();
        let (id, said) = Identity::load(Some(&home.0));
        let off = format!("trust.json is left as it is, and nobody is let in over the network: {why}");
        assert!(said.contains(&off), "{what}: {said:?}");
        assert_eq!(id.networking_off(), Some(off), "{what}");
        assert!(id.admit(&device).unwrap_err().to_string().contains("lets nobody in over the network now"), "{what}");
        assert!(id.change(|t| t.add_device(key(), "x", Added::Ssh, 0).map(|_| ())).is_err(), "{what}");
        assert_eq!(std::fs::read_to_string(trust::trust_file(&home.0)).unwrap(), written, "{what}: never written");
    }
}

/// A key whose only entries hold what a later release wrote that this one
/// can't read isn't let in; what this release can read of an entry still
/// gives what it gives; and a change written keeps what it can't read.
#[test]
fn a_key_behind_an_entry_this_release_cant_read_isnt_let_in() {
    let home = Home::new("unread-entries");
    let (relayed, laptop, commenter, kai) = (key(), key(), key(), key());
    let written = format!(
        r#"{{"format": 1, "required": [],
            "devices": [
                {{"key": "{relayed}", "name": "relayed", "added": "relay", "since": 0}},
                {{"key": "{laptop}", "name": "laptop", "added": "pair", "since": 0}}],
            "members": [
                {{"key": "{commenter}", "name": "commenter", "since": 0, "sessions": [
                    {{"session": "0000000000000007", "role": "commenter", "since": 0}}]}},
                {{"key": "{kai}", "name": "kai", "since": 0, "sessions": [
                    {{"session": "0000000000000007", "role": "commenter", "since": 0}},
                    {{"session": "0000000000000008", "role": "viewer", "since": 0}}]}}]}}"#
    );
    std::fs::write(trust::trust_file(&home.0), written).unwrap();
    let (id, _) = Identity::load(Some(&home.0));
    assert!(id.networking_off().is_none(), "the store is read");
    for unread in [relayed, commenter] {
        assert!(id.admit(&unread).unwrap_err().to_string().contains("doesn't trust your key"));
    }
    assert!(id.admit(&laptop).unwrap().owner);
    assert_eq!(id.admit(&kai).unwrap().sessions, [(8, Role::Viewer)].into(), "only the role it can read");
    id.change(|t| t.add_device(key(), "desk", Added::Ssh, 0).map(|_| ())).unwrap();
    let now = std::fs::read_to_string(trust::trust_file(&home.0)).unwrap();
    assert!(now.contains("\"relay\"") && now.contains("\"commenter\""), "kept: {now}");
}

/// Only entries this release can't read: nobody to let in, so no reason
/// to listen. A change that replaces one of them is said in the log, once
/// it is kept.
#[test]
fn entries_this_release_cant_read_are_nobody_to_let_in_and_replacing_one_is_said() {
    let home = Home::new("nobody-to-let-in");
    let (relayed, commenter) = (key(), key());
    let written = format!(
        r#"{{"format": 1, "required": [],
            "devices": [{{"key": "{relayed}", "name": "relayed", "added": "relay", "since": 0}}],
            "members": [{{"key": "{commenter}", "name": "commenter", "since": 0, "sessions": [
                {{"session": "0000000000000007", "role": "commenter", "since": 0}}]}}],
            "invites": [{{"id": "0000000000000001", "session": "0000000000000007", "role": "commenter",
                "expires": 4102444800, "uses": 1, "code": "{code}", "salt": "{salt}", "tag": 7, "failures": 0}}]}}"#,
        code = "da".repeat(32),
        salt = "9b".repeat(16),
    );
    std::fs::write(trust::trust_file(&home.0), written).unwrap();
    let (id, _) = Identity::load(Some(&home.0));
    assert!(!id.has_someone_to_let_in());
    assert!(id.change(|t| t.add_device(relayed, "relayed", Added::Pair, 0).map(|_| ())).is_ok());
    assert!(id.has_someone_to_let_in(), "paired again here");
    let said = "trust.json: relayed had been added in a way this release can't read: added again now, and let in";
    assert_eq!(id.notes(), [said]);
}

#[test]
fn a_damaged_trust_store_is_moved_aside_and_writing_one_again_clears_it() {
    let home = Home::new("damaged");
    // A home that has its key already.
    drop(Identity::load(Some(&home.0)));
    std::fs::write(trust::trust_file(&home.0), "{").unwrap();
    let (id, said) = Identity::load(Some(&home.0));
    assert!(said.iter().any(|s| s.contains("trust.json couldn't be read")), "{said:?}");
    assert!(id.networking_off().is_none(), "nobody is trusted, but the store works");
    assert!(id.problems().iter().any(|p| p.starts_with("trust.json")));
    id.change(|t| t.add_device(key(), "laptop", Added::Ssh, 0).map(|_| ())).unwrap();
    assert!(id.problems().is_empty(), "{:?}", id.problems());
    let aside = std::fs::read_dir(&home.0).unwrap().filter_map(|e| e.ok());
    assert_eq!(aside.filter(|e| e.file_name().to_string_lossy().starts_with("trust.json.corrupt-")).count(), 1);
}

#[test]
fn a_missing_key_is_made_again_and_says_who_must_pair_again() {
    let home = Home::new("lost");
    let (first, _) = Identity::load(Some(&home.0));
    let old = first.key_info().unwrap();
    first.change(|t| t.add_device(key(), "laptop", Added::Pair, 0).map(|_| ())).unwrap();
    std::fs::remove_file(key::key_file(&home.0)).unwrap();
    let (again, said) = Identity::load(Some(&home.0));
    assert_ne!(again.key_info().unwrap().key, old.key);
    assert!(said.iter().any(|s| s.contains("must pair again")), "{said:?}");
    assert!(again.networking_off().is_none());
    assert_eq!(again.read(|t| t.devices.len()), Some(1), "who may connect here is unaffected");
}

#[test]
fn a_damaged_key_turns_networking_off_until_a_new_one_is_made() {
    let home = Home::new("badkey");
    std::fs::write(key::key_file(&home.0), "not a key").unwrap();
    let (id, said) = Identity::load(Some(&home.0));
    assert!(said.iter().any(|s| s.contains("device.key can't be used")), "{said:?}");
    assert!(id.key_info().unwrap_err().to_string().contains("yori key --new"));
    // The peer is told only that: never why, which is the owner's to read.
    let refused = id.admit(&key()).unwrap_err().to_string();
    assert_eq!(refused, "this machine lets nobody in over the network now");
    assert_eq!(std::fs::read_to_string(key::key_file(&home.0)).unwrap(), "not a key", "left for the owner");
    let new = id.info(&id.new_key().unwrap().public());
    assert_eq!(id.key_info().unwrap(), new);
    assert!(id.networking_off().is_none() && id.problems().is_empty(), "{:?}", id.problems());
    let (read, _) = Identity::load(Some(&home.0));
    assert_eq!(read.key_info().unwrap(), new, "and it is the key from then on");
}

#[test]
fn an_invite_whose_joins_were_all_taken_goes_as_the_daemon_starts() {
    let home = Home::new("joins-taken");
    let mut t = Trust::default();
    let spent = t.add_invite(7, yori_net::trust::TrustRole::Viewer, u64::MAX / 2).unwrap().0.id;
    let left = t.add_invite(7, yori_net::trust::TrustRole::Viewer, u64::MAX / 2).unwrap().0.id;
    for _ in 0..3 {
        t.take_a_join(spent, 0).unwrap();
    }
    t.take_a_join(left, 0).unwrap();
    trust::save(&home.0, &t).unwrap();
    let (id, said) = Identity::load(Some(&home.0));
    assert_eq!(id.read(|t| t.invites.iter().map(|i| i.id).collect::<Vec<_>>()), Some(vec![left]));
    assert!(said.iter().any(|s| s.contains("was revoked after 3 failed joins")), "{said:?}");
    let trust::TrustLoad::Read(kept) = trust::load(&home.0) else { panic!("no store") };
    assert!(kept.invite(spent).is_none(), "written down too");
}
