//! What the trust store keeps of relays, on
//! both sides of a connection:
//!
//! - **A machine this home dials** has its home relay and whether it is
//!   dialed through it ([`MachineRelay`]): on for one added with a `y1:`
//!   address, off for one paired from the LAN until its owner turns it
//!   on. Absent while the machine has told of no relay.
//! - **A key this machine lets in** (a device or a member) may reach it
//!   through this machine's home relay (`through_relay`): it paired or
//!   joined through the relay, or its owner turned the relay on for it.
//!   **An invite** may be for someone outside this machine's networks
//!   (`anywhere`). While any of those is so, this machine is to be at its
//!   home relay ([`Trust::wants_relay`]).
//!
//! Every field is left out of `trust.json` when it says nothing, so the
//! format stays 1.

use super::{Gives, Invite, Machine, Trust, TrustRole};
use crate::code::KeyCode;
use crate::key::PublicKey;
use crate::relay::RelayAddress;
use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use yori_proto::relay::{JoinedAt, NoRelay};

/// A machine's home relay, as the home that dials it keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineRelay {
    /// Where the machine listens when it is at a relay.
    pub at: RelayAddress,
    /// It is dialed through that relay as well as at its addresses.
    pub on: bool,
}

/// A machine to dial, as [`Trust::add_machine`] takes one.
#[derive(Clone, Debug)]
pub struct NewMachine<'a> {
    pub key: PublicKey,
    pub name: &'a str,
    /// May be none: its relay reaches it.
    pub addresses: &'a [String],
    pub gives: Gives,
}

/// An invite to make, as [`Trust::add_invite_for`] takes one.
#[derive(Clone, Copy, Debug)]
pub struct NewInvite {
    pub session: u64,
    pub role: TrustRole,
    /// When it stops working, in seconds since 1970.
    pub expires: u64,
    /// For someone outside this machine's networks.
    pub anywhere: bool,
}

/// Whether a relay flag says nothing, and so isn't written.
pub(super) fn is_off(flag: &bool) -> bool {
    !*flag
}

/// Take out of `store` (`trust.json` as read) each machine's `relay`
/// this build can't read (written by hand, or by a build that writes
/// relays another way), saying so in the notes this returns: as an SSH
/// address that can't be one is dropped, one machine's relay never
/// costs the whole store. The rest of its entry stays; the machine
/// tells its owners' homes its relay again as they connect.
pub(super) fn drop_unreadable_relays(store: &mut serde_json::Value) -> Vec<String> {
    let Some(machines) = store.get_mut("machines").and_then(serde_json::Value::as_array_mut) else {
        return Vec::new();
    };
    let mut notes = Vec::new();
    for entry in machines.iter_mut().filter_map(serde_json::Value::as_object_mut) {
        let Some(Err(why)) = entry.get("relay").map(MachineRelay::deserialize) else { continue };
        entry.remove("relay");
        let name = entry.get("name").and_then(serde_json::Value::as_str).unwrap_or_default();
        notes.push(format!("the machine {name:?} had a relay that can't be read ({why}): it has none now"));
    }
    notes
}

impl Trust {
    /// Someone is let in who reaches this machine through its home
    /// relay, or a live invite is for someone outside its networks: the
    /// daemon is to be at its relay.
    pub fn wants_relay(&self, now: u64) -> bool {
        self.devices.iter().any(|device| device.through_relay)
            || self.members.iter().any(|member| member.through_relay)
            || self.live_invites(now).any(|invite| invite.anywhere)
    }

    /// `key`, a device or a member here, reaches this machine through
    /// its home relay from now on, or with `on` false no longer does.
    /// Whether that changed what is kept.
    pub fn reach_through_relay(&mut self, key: &PublicKey, on: bool) -> Result<bool> {
        let devices = self.devices.iter_mut().filter(|d| d.key == *key).map(|d| &mut d.through_relay);
        let members = self.members.iter_mut().filter(|m| m.key == *key).map(|m| &mut m.through_relay);
        let flags: Vec<&mut bool> = devices.chain(members).collect();
        if flags.is_empty() {
            bail!("{} isn't let in here", key.fingerprint().short());
        }
        let mut changed = false;
        for flag in flags {
            changed |= std::mem::replace(flag, on) != on;
        }
        Ok(changed)
    }

    /// A new invite as [`Trust::add_invite`] makes one, for someone
    /// outside this machine's networks when `new.anywhere`: the invite,
    /// and its code (to show once).
    pub fn add_invite_for(&mut self, new: NewInvite) -> Result<(&Invite, KeyCode)> {
        let (invite, code) = self.add_invite(new.session, new.role, new.expires)?;
        let id = invite.id;
        let invite = self.invites.iter_mut().find(|invite| invite.id == id).context("the invite just made is gone")?;
        invite.anywhere = new.anywhere;
        Ok((invite, code))
    }

    /// Machine `key`'s home relay is `at` now, as it told this home; with
    /// `None`, it has none, unless only its relay reaches it (it has no
    /// address): that relay is kept, never forgotten for good, since this
    /// home could never reach the machine again to hear of another.
    /// Whether it is dialed through its relay stays as it was, and is off
    /// for a relay first heard of. Whether that changed what is kept.
    /// With `Err`, it has none, and why when it said, kept to be told with it.
    /// Refused for a machine this home isn't an owner of: a machine tells
    /// its home relay to its owners alone, so only an owner's home keeps
    /// it current; a member's is kept as
    /// its join recorded it ([`Trust::add_machine_at_relay`]).
    pub fn machine_relay_is(&mut self, key: &PublicKey, at: Result<RelayAddress, Option<NoRelay>>) -> Result<bool> {
        let machine = self.dialed_machine(key)?;
        if machine.gives != Gives::Owner {
            bail!("only a home that is an owner of {} keeps the relay it tells", machine.name);
        }
        if at.is_err() && machine.reached_only_through_relay() {
            return Ok(false);
        }
        let on = machine.relay.as_ref().is_some_and(|relay| relay.on);
        let (now, why) = match at {
            Ok(at) => (Some(MachineRelay { at, on }), None),
            Err(why) => (None, why),
        };
        let was = (std::mem::replace(&mut machine.relay, now.clone()), std::mem::replace(&mut machine.no_relay, why));
        Ok(was != (now, why))
    }

    /// Dial machine `key` through its home relay from now on, or with
    /// `on` false only at its addresses. On is refused for a machine that
    /// has told this home of no relay (off is how it is dialed already),
    /// and off for one with no address, which its relay alone reaches.
    /// Whether that changed what is kept.
    pub fn dial_through_relay(&mut self, key: &PublicKey, on: bool) -> Result<bool> {
        let machine = self.dialed_machine(key)?;
        let name = machine.name.clone();
        if !on && machine.reached_only_through_relay() {
            bail!("{name} has no address to be dialed at: only its relay reaches it, so it stays on");
        }
        let why = machine.no_relay;
        match &mut machine.relay {
            Some(relay) => Ok(std::mem::replace(&mut relay.on, on) != on),
            None if !on => Ok(false),
            None => bail!("{}", no_relay_words(&name, why)),
        }
    }

    /// Dial `machine`, whose home relay is `relay` as the join or pairing
    /// that reached it was told, as where it was `joined_at` says: reached
    /// at its `y1:` address, through that relay from now on, with no
    /// address needed; reached at one of its addresses, there, its relay
    /// kept off for its owner to turn on. As [`Trust::add_machine`]
    /// otherwise.
    pub fn add_machine_at_relay(
        &mut self,
        machine: NewMachine<'_>,
        relay: RelayAddress,
        joined_at: JoinedAt,
        now: u64,
    ) -> Result<&Machine> {
        let NewMachine { key, name, addresses, gives } = machine;
        if joined_at == JoinedAt::Addresses && addresses.is_empty() {
            bail!("a machine joined at an address needs that address");
        }
        self.add_machine(key, name, addresses, gives, now)?;
        let kept = self.dialed_machine(&key)?;
        kept.relay = Some(MachineRelay { at: relay, on: joined_at == JoinedAt::Relay });
        Ok(kept)
    }

    pub(super) fn dialed_machine(&mut self, key: &PublicKey) -> Result<&mut Machine> {
        match self.machines.iter_mut().find(|m| m.key == *key) {
            Some(machine) => Ok(machine),
            None => bail!("this home doesn't dial {}", key.fingerprint().short()),
        }
    }
}

/// Why machine `name` can't be dialed through its relay: it has none, for
/// `why` when it said.
fn no_relay_words(name: &str, why: Option<NoRelay>) -> String {
    match why {
        Some(NoRelay::Off) => format!("{name} uses no relay: `network.relay = \"off\"` in its config.toml"),
        Some(NoRelay::Unnamed) => format!(
            "{name} has no relay yet: Yori's hosted relay has no name yet, so `network.relay` must be set in its \
             config.toml"
        ),
        None => format!("{name} has told this home of no relay: it uses none, or it runs a Yori from before relays"),
    }
}

#[cfg(test)]
pub(super) mod tests {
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
        match Trust::decode(&trust.encode().unwrap()).unwrap() {
            Decoded::Trust(read) => read,
            Decoded::TooNew(format) => panic!("read as format {format}"),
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
        let sessions = Gives::Sessions(vec![GivenSession { session: 1, name: "pair".into(), role: TrustRole::Viewer }]);
        let new = NewMachine { key: studio, name: "studio", addresses: &[], gives: sessions };
        let kept = trust.add_machine_at_relay(new.clone(), relay("relay.example.org"), JoinedAt::Relay, 5).unwrap();
        assert_eq!((kept.name.as_str(), kept.addresses.len()), ("studio", 0));
        assert_eq!(kept.relay, Some(MachineRelay { at: relay("relay.example.org"), on: true }));
        assert_eq!(reread(&trust).machines, trust.machines);

        // Added again, with an address and as its owner now: one entry.
        let addresses = ["studio.example".to_string()];
        let again = NewMachine { addresses: &addresses, gives: Gives::Owner, ..new };
        let kept = trust.add_machine_at_relay(again, relay("other.example.org:8443"), JoinedAt::Relay, 6).unwrap();
        assert_eq!((kept.gives.clone(), kept.addresses.clone()), (Gives::Owner, addresses.to_vec()));
        assert_eq!(kept.relay.as_ref().unwrap().at, relay("other.example.org:8443"));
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
        assert!(trust.machine(&studio).unwrap().relay.as_ref().unwrap().on);
        assert!(!trust.dial_through_relay(&studio, true).unwrap());
    }

    #[test]
    fn a_machine_only_its_relay_reaches_keeps_its_relay_though_it_tells_of_none() {
        let mut trust = Trust::default();
        let studio = key();
        let new = NewMachine { key: studio, name: "studio", addresses: &[], gives: Gives::Owner };
        trust.add_machine_at_relay(new, relay("relay.example.org"), JoinedAt::Relay, 5).unwrap();
        assert!(!trust.machine_relay_is(&studio, Err(None)).unwrap(), "only its relay reaches it");
        let kept = MachineRelay { at: relay("relay.example.org"), on: true };
        assert_eq!(trust.machine(&studio).unwrap().relay, Some(kept));
        // Another relay is kept as it tells it.
        assert!(trust.machine_relay_is(&studio, Ok(relay("other.example.org"))).unwrap());
    }

    #[test]
    fn a_relay_that_cant_be_read_is_dropped_from_its_machine_with_a_note_and_the_store_is_kept() {
        let mut trust = Trust::default();
        let (studio, desk) = (key(), key());
        trust.add_machine(studio, "studio", &["studio.example".into()], Gives::Owner, 1).unwrap();
        trust.add_machine(desk, "desk", &["desk.example".into()], Gives::Owner, 1).unwrap();
        trust.machine_relay_is(&studio, Ok(relay("relay.example.org"))).unwrap();
        trust.machine_relay_is(&desk, Ok(relay("relay.example.org"))).unwrap();
        let written = String::from_utf8(trust.encode().unwrap()).unwrap();
        // Studio's, as a later build might write it.
        let changed = written.replacen("\"at\": \"relay.example.org\"", "\"at\": \"yori+quic://relay.example.org\"", 1);
        assert_ne!(changed, written);

        let Decoded::Trust(read) = Trust::decode(changed.as_bytes()).unwrap() else { panic!("read as too new") };
        let first = &read.machines[0];
        assert_eq!((first.name.as_str(), &first.relay, first.addresses.len()), ("studio", &None, 1));
        assert_eq!(read.machines[1].relay, trust.machines[1].relay, "desk's relay is kept");
        assert_eq!(read.notes.len(), 1, "{:?}", read.notes);
        assert!(
            read.notes[0].starts_with("the machine \"studio\" had a relay that can't be read ("),
            "{}",
            read.notes[0]
        );
        assert!(read.notes[0].ends_with("): it has none now"), "{}", read.notes[0]);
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
        assert_eq!(trust.machine(&studio).unwrap().relay.as_ref().map(|r| r.on), Some(false), "off from the LAN");
        assert!(!trust.machine_relay_is(&studio, Ok(relay("relay.example.org"))).unwrap());
        assert!(trust.dial_through_relay(&studio, true).unwrap());
        assert!(!trust.dial_through_relay(&studio, true).unwrap());

        // It moved to another relay: still dialed through its relay.
        assert!(trust.machine_relay_is(&studio, Ok(relay("other.example.org"))).unwrap());
        let kept = trust.machine(&studio).unwrap().relay.clone().unwrap();
        assert_eq!(kept, MachineRelay { at: relay("other.example.org"), on: true });
        assert!(trust.machine_relay_is(&studio, Err(None)).unwrap());
        assert_eq!(trust.machine(&studio).unwrap().relay, None);
        assert!(trust.machine_relay_is(&key(), Err(None)).is_err(), "a machine this home doesn't dial");
    }
}
