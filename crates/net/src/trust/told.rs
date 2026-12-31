//! What a machine told a client of this home of where it may be dialed
//! straight, inside a connection through its relay (reopened; a list of its
//! own): kept by a home that is an owner of it only, within bounds, and dialed
//! as well as its own addresses. Where to try, never who answers there.

use super::{Machine, Trust};
use crate::key::PublicKey;
use anyhow::{Result, bail};
use yori_proto::keeping::OrUnknown;

/// The most addresses kept of what a machine told ([`Trust::machine_told`]).
const MOST_TOLD: usize = 8;

/// Whether `address`, as a client of this home was told it, is an
/// address and a port the machine may be dialed at: one going direct
/// would use ([`crate::relay::direct::probed::usable`]). A loopback or
/// link-local one passes too: a client tells one only where the machine
/// was reached straight there, on the same host or link.
fn may_be_told(address: &str) -> bool {
    address.parse().is_ok_and(crate::relay::direct::probed::usable)
}

impl Machine {
    /// Whether only its relay reaches it from this home: it has no
    /// address of its own here (it was added by its `y1:` address), what
    /// it told aside. Its relay then stays on, and is kept whatever it
    /// says of another (clients are told this too).
    pub fn reached_only_through_relay(&self) -> bool {
        self.addresses.is_empty()
    }

    /// Its home relay, or why it has none when it said: what a home
    /// lists of it. `None` while it has told nothing, or what it told is
    /// a reason a later release kept that this one can't read.
    pub fn told_relay(&self) -> Option<Result<&super::relay::MachineRelay, yori_proto::relay::NoRelay>> {
        match (self.known_relay(), self.no_relay.as_ref().and_then(OrUnknown::known)) {
            (Some(relay), _) => Some(Ok(relay)),
            (None, Some(why)) => Some(Err(*why)),
            (None, None) => None,
        }
    }

    /// Its home relay, where this release can read it.
    pub fn known_relay(&self) -> Option<&super::relay::MachineRelay> {
        if self.is_sandbox {
            return None;
        }
        self.relay.as_ref().and_then(OrUnknown::known)
    }

    /// Where it is dialed: its addresses, and those it told last (managed
    /// sandboxes stay restricted to literal loopback bridge addresses).
    pub fn dialed_at(&self) -> Vec<String> {
        if self.is_sandbox {
            return self.addresses.iter().filter(|a| super::machines::is_loopback_address(a)).cloned().collect();
        }
        let told = self.told.iter().filter(|address| !self.addresses.contains(address));
        self.addresses.iter().chain(told).cloned().collect()
    }
}

impl Trust {
    /// Machine `key` told a client of this home `addresses` inside a
    /// connection through its relay: kept in place of those it told
    /// before, for a machine this home is an owner of only. Whether that
    /// changed what is kept.
    pub fn machine_told(&mut self, key: &PublicKey, addresses: &[String]) -> Result<bool> {
        let machine = self.dialed_machine(key)?;
        if machine.is_sandbox {
            let had_told = !machine.told.is_empty();
            machine.told.clear();
            return Ok(had_told);
        }
        if !machine.gives_owner() {
            bail!("only a home that is an owner of {} keeps the addresses it tells", machine.name);
        }
        let told: Vec<String> = addresses.iter().take(MOST_TOLD).cloned().collect();
        if let Some(bad) = told.iter().find(|address| !may_be_told(address)) {
            bail!("{bad} isn't an address and a port a machine may be dialed at");
        }
        Ok(std::mem::replace(&mut machine.told, told.clone()) != told)
    }

    /// Keep in each machine's entry only what it may have told: at most
    /// [`MOST_TOLD`], each an address and a port a machine may be dialed at
    /// ([`Trust::machine_told`]), the rest dropped with a note.
    pub(super) fn drop_bad_told(&mut self) {
        for m in &mut self.machines {
            if m.is_sandbox {
                let kept_addrs: Vec<String> =
                    m.addresses.iter().filter(|a| super::machines::is_loopback_address(a)).cloned().collect();
                let had_remote = kept_addrs.len() != m.addresses.len()
                    || !m.told.is_empty()
                    || m.relay.is_some()
                    || m.no_relay.is_some();
                if had_remote {
                    self.notes.push(format!("the sandbox {} had non-local routes that can't be kept: dropped", m.name));
                    m.addresses = kept_addrs;
                    m.told.clear();
                    m.relay = None;
                    m.no_relay = None;
                }
                continue;
            }
            let kept: Vec<String> = m.told.iter().filter(|a| may_be_told(a)).take(MOST_TOLD).cloned().collect();
            if kept.len() != m.told.len() {
                self.notes.push(format!("the machine {} had addresses it told that can't be kept: dropped", m.name));
                m.told = kept;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::relay::tests::{key, relay, reread};
    use super::super::{GivenSession, Gives, NewMachine, TrustRole};
    use super::*;
    use yori_proto::keeping::OtherKeys;

    #[test]
    fn the_addresses_a_machine_told_are_kept_by_an_owner_s_home_dialed_too_and_replaced_when_it_tells_again() {
        let mut trust = Trust::default();
        let (studio, shared) = (key(), key());
        let new = NewMachine { key: studio, name: "studio", addresses: &[], gives: Gives::Owner };
        trust.add_machine_at_relay(new, relay("relay.example.org"), yori_proto::relay::JoinedAt::Relay, 5).unwrap();
        let told = ["192.0.2.7:4710".to_string(), "198.51.100.3:61000".to_string()];
        assert!(trust.machine_told(&studio, &told).unwrap());
        assert!(!trust.machine_told(&studio, &told).unwrap(), "the same again changes nothing");
        let kept = reread(&trust);
        assert_eq!(kept.machine(&studio).unwrap().dialed_at(), told);
        assert!(kept.machine(&studio).unwrap().addresses.is_empty(), "what a person gave stays apart");
        // It moved: what it tells now replaces what it told.
        assert!(trust.machine_told(&studio, &told[1..]).unwrap());
        assert_eq!(trust.machine(&studio).unwrap().dialed_at(), told[1..]);

        for bad in ["studio.example", "240.0.0.9:4710", "0.0.0.0:4710", "224.0.0.1:4710", "192.0.2.7:0"] {
            let refused = trust.machine_told(&studio, &[bad.to_string()]).unwrap_err().to_string();
            assert_eq!(refused, format!("{bad} isn't an address and a port a machine may be dialed at"));
        }
        let sessions = Gives::Sessions(vec![GivenSession {
            session: 1,
            name: "api".into(),
            role: OrUnknown::Known(TrustRole::Editor),
            other: OtherKeys::default(),
        }]);
        trust.add_machine(shared, "shared", &["shared.example".into()], sessions, 1).unwrap();
        let refused = trust.machine_told(&shared, &told).unwrap_err().to_string();
        assert_eq!(refused, "only a home that is an owner of shared keeps the addresses it tells");
        assert_eq!(trust.machine(&shared).unwrap().dialed_at(), ["shared.example"]);
    }

    #[test]
    fn what_a_machine_told_that_cant_be_kept_is_dropped_as_the_store_is_read_with_a_note() {
        let mut trust = Trust::default();
        let studio = key();
        let new = NewMachine { key: studio, name: "studio", addresses: &[], gives: Gives::Owner };
        trust.add_machine_at_relay(new, relay("relay.example.org"), yori_proto::relay::JoinedAt::Relay, 5).unwrap();
        let good: Vec<String> = (1..=9).map(|n| format!("192.0.2.{n}:4710")).collect();
        trust.machines[0].told = [vec!["240.0.0.9:4710".to_string(), "nowhere".to_string()], good.clone()].concat();
        let kept = reread(&trust);
        assert_eq!(kept.machine(&studio).unwrap().told, good[..MOST_TOLD]);
        assert_eq!(kept.notes, ["the machine studio had addresses it told that can't be kept: dropped"]);
    }

    #[test]
    fn sandbox_enrollment_clears_and_blocks_remote_told_and_relay_routes() {
        let mut trust = Trust::default();
        let sb = key();
        let new = NewMachine { key: sb, name: "sandbox", addresses: &["192.0.2.5:4710".into()], gives: Gives::Owner };
        trust.add_machine_at_relay(new, relay("relay.example.org"), yori_proto::relay::JoinedAt::Addresses, 1).unwrap();
        assert!(trust.machine_told(&sb, &["198.51.100.9:4710".into()]).unwrap());
        trust.set_sandbox_machine(sb, "Mac Sandbox", "127.0.0.1:41234", 2).unwrap();

        let m = trust.machine(&sb).unwrap();
        assert!(m.is_sandbox);
        assert_eq!(m.dialed_at(), ["127.0.0.1:41234"]);
        assert!(m.told.is_empty());
        assert!(m.known_relay().is_none());
        assert!(m.told_relay().is_none());

        // Subsequent remote route updates, manual address changes, and reverse host trust are rejected.
        assert!(!trust.machine_told(&sb, &["198.51.100.10:4710".into()]).unwrap());
        assert!(!trust.machine_relay_is(&sb, Ok(relay("relay.example.org"))).unwrap());
        assert!(trust.dial_through_relay(&sb, true).is_err());
        assert!(!trust.dial_through_relay(&sb, false).unwrap());
        let again = NewMachine { key: sb, name: "sandbox", addresses: &[], gives: Gives::Owner };
        assert!(
            trust
                .add_machine_at_relay(again, relay("relay.example.org"), yori_proto::relay::JoinedAt::Relay, 3)
                .is_err()
        );
        assert!(trust.add_machine(sb, "sandbox", &["192.0.2.99:4710".into()], Gives::Owner, 4).is_err());
        assert!(trust.set_sandbox_machine(sb, "Mac Sandbox", "192.0.2.99:4710", 5).is_err());
        assert!(trust.add_device(sb, "sandbox", super::super::Added::Pair, 6).is_err());
        assert!(trust.give(sb, "sandbox", 1, TrustRole::Viewer, None, 7).is_err());
        assert!(trust.has_room_for(&sb, true).is_err());
        assert_eq!(trust.machine(&sb).unwrap().dialed_at(), ["127.0.0.1:41234"]);

        // Persisted non-loopback addresses on a sandbox entry (e.g. written by an older daemon)
        // are never exposed by `dialed_at` and are stripped on trust decode.
        trust.machines[0].addresses.insert(0, "192.0.2.88:4710".into());
        assert_eq!(trust.machine(&sb).unwrap().dialed_at(), ["127.0.0.1:41234"]);
        let reloaded = reread(&trust);
        assert_eq!(reloaded.machine(&sb).unwrap().addresses, ["127.0.0.1:41234"]);
        assert_eq!(reloaded.machine(&sb).unwrap().dialed_at(), ["127.0.0.1:41234"]);
    }
}
