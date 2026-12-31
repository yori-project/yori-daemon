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
use yori_proto::keeping::{OrUnknown, OtherKeys};
use yori_proto::relay::{JoinedAt, NoRelay};

/// A machine's home relay, as the home that dials it keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineRelay {
    /// Where the machine listens when it is at a relay.
    pub at: RelayAddress,
    /// It is dialed through that relay as well as at its addresses.
    pub on: bool,
    #[serde(flatten)]
    pub other: OtherKeys,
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

impl Trust {
    /// Someone is let in who reaches this machine through its home
    /// relay, or a live invite is for someone outside its networks: the
    /// daemon is to be at its relay. An entry that lets nobody in counts
    /// for nothing.
    pub fn wants_relay(&self, now: u64) -> bool {
        self.devices.iter().any(|device| device.through_relay && device.lets_in())
            || self.members.iter().any(|member| member.through_relay && member.roles().next().is_some())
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
        if machine.is_sandbox {
            let changed = machine.relay.take().is_some() | machine.no_relay.take().is_some();
            return Ok(changed);
        }
        if !machine.gives_owner() {
            bail!("only a home that is an owner of {} keeps the relay it tells", machine.name);
        }
        if at.is_err() && machine.reached_only_through_relay() {
            return Ok(false);
        }
        let (now, why) = match at {
            Ok(at) => (Some(OrUnknown::Known(relay_at(machine.relay.as_ref(), at))), None),
            Err(why) => (None, why.map(OrUnknown::Known)),
        };
        let was =
            (std::mem::replace(&mut machine.relay, now.clone()), std::mem::replace(&mut machine.no_relay, why.clone()));
        if was.0.as_ref().is_some_and(|relay| relay.known().is_none()) {
            let note =
                format!("{}'s relay was one this release can't read: replaced by the one it tells now", machine.name);
            self.notes.push(note);
        }
        Ok(was != (now, why))
    }

    /// Dial machine `key` through its home relay from now on, or with
    /// `on` false only at its addresses. On is refused for a machine that
    /// has told this home of no relay (off is how it is dialed already),
    /// and off for one with no address, which its relay alone reaches.
    /// Whether that changed what is kept.
    pub fn dial_through_relay(&mut self, key: &PublicKey, on: bool) -> Result<bool> {
        let machine = self.dialed_machine(key)?;
        if machine.is_sandbox {
            if on {
                bail!("{} is a local sandbox and can't be dialed through a relay", machine.name);
            }
            return Ok(false);
        }
        let name = machine.name.clone();
        if !on && machine.reached_only_through_relay() {
            bail!("{name} has no address to be dialed at: only its relay reaches it, so it stays on");
        }
        let why = machine.no_relay.as_ref().and_then(OrUnknown::known).copied();
        match &mut machine.relay {
            Some(OrUnknown::Known(relay)) => Ok(std::mem::replace(&mut relay.on, on) != on),
            Some(OrUnknown::Unknown(_)) => {
                bail!(
                    "{name}'s relay is one this release can't read, so it can't be turned on or off here; it is dialed \
                     as it was until {name} tells another"
                )
            }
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
        if let Some(existing) = self.machine(&key)
            && existing.is_sandbox
        {
            bail!("{} is a local sandbox and can't be dialed through a relay", existing.name);
        }
        if joined_at == JoinedAt::Addresses && addresses.is_empty() {
            bail!("a machine joined at an address needs that address");
        }
        self.add_machine(key, name, addresses, gives, now)?;
        let kept = self.dialed_machine(&key)?;
        let on = joined_at == JoinedAt::Relay;
        kept.relay = Some(OrUnknown::Known(MachineRelay { at: relay, on, other: OtherKeys::default() }));
        Ok(kept)
    }

    pub(super) fn dialed_machine(&mut self, key: &PublicKey) -> Result<&mut Machine> {
        match self.machines.iter_mut().find(|m| m.key == *key) {
            Some(machine) => Ok(machine),
            None => bail!("this home doesn't dial {}", key.fingerprint().short()),
        }
    }
}

/// A machine's relay at `at` now, where `was` is the relay kept before:
/// dialed through it as that one was (off for a relay first heard of),
/// with what a later release kept of that one only while it is the same
/// relay.
fn relay_at(was: Option<&OrUnknown<MachineRelay>>, at: RelayAddress) -> MachineRelay {
    let was = was.and_then(OrUnknown::known);
    let on = was.is_some_and(|was| was.on);
    let other = was.filter(|was| was.at == at).map(|was| was.other.clone()).unwrap_or_default();
    MachineRelay { at, on, other }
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
pub(super) mod tests;
