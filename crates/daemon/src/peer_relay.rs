//! What a pairing or a join records of relays: the
//! other side told its home relay in the exchange, and the connection
//! went through a relay or didn't. One that came through this machine's
//! relay reaches it so from then on; a machine reached through its relay
//! is dialed through it from then on, and one reached at an address has
//! its relay kept, off.

use anyhow::{Context as _, Result};
use yori_net::PublicKey;
use yori_net::quic::{Connection, Remote};
use yori_net::relay::RelayAddress;
use yori_net::trust::{Added, Device, Machine, NewMachine, Trust, needs_an_address};
use yori_proto::relay::JoinedAt;

/// The machine that dialed a pairing window, as the window records it.
pub(crate) struct Dialer<'a> {
    pub key: PublicKey,
    /// The name it offered.
    pub name: &'a str,
    /// Where it may be dialed back, when the pairing is both ways.
    pub addresses: &'a [String],
    pub both: bool,
}

/// What the other side of a pairing or a join said and showed of relays.
#[derive(Clone, Debug)]
pub(crate) struct PeerRelay {
    /// The connection with it came through a relay.
    pub relayed: bool,
    /// Its home relay, as it told it.
    pub home: Option<RelayAddress>,
}

impl PeerRelay {
    /// What `conn` shows: it came through a relay or didn't, whichever
    /// way its packets go now.
    pub(crate) fn of(conn: &Connection, home: Option<RelayAddress>) -> PeerRelay {
        PeerRelay { relayed: matches!(conn.remote(), Remote::Relayed { .. }), home }
    }

    /// Both people said yes at the window: `dialer` is a device here,
    /// reaching this machine through its relay if that is how it came;
    /// both ways, it is a machine this home dials too, with the home
    /// relay it told. The device, as it is called here.
    pub(crate) fn record_at_the_window(&self, trust: &mut Trust, dialer: Dialer<'_>, now: u64) -> Result<Device> {
        let device = trust.add_device(dialer.key, dialer.name, Added::Pair, now)?.clone();
        self.let_in(trust, &dialer.key)?;
        if dialer.both {
            trust.add_paired_machine(dialer.key, &device.name, dialer.addresses, now)?;
            trust.machine_relay_is(&dialer.key, self.home.clone().ok_or(None))?;
            self.dial_through_if_it_came_so(trust, &dialer.key)?;
        }
        Ok(device)
    }

    /// Both people said yes and the window recorded this machine: `new`
    /// is a machine this home dials, with the home relay it told
    /// (through it, needing no address, when the pairing went through
    /// it); both ways (`device`: what it is called as one), it is a
    /// device here too. The machine, as this home keeps it.
    pub(crate) fn record_at_the_dialer(
        &self,
        trust: &mut Trust,
        new: NewMachine<'_>,
        device: Option<&str>,
        now: u64,
    ) -> Result<Machine> {
        let key = new.key;
        match (&self.home, self.relayed) {
            (Some(relay), true) => drop(trust.add_machine_at_relay(new, relay.clone(), JoinedAt::Relay, now)?),
            _ => {
                needs_an_address(new.addresses)?;
                trust.add_machine(key, new.name, new.addresses, new.gives, now)?;
                trust.machine_relay_is(&key, self.home.clone().ok_or(None))?;
            }
        }
        if let Some(name) = device {
            trust.add_device(key, name, Added::Pair, now)?;
            self.let_in(trust, &key)?;
        }
        trust.machine(&key).cloned().context("the machine just added is gone")
    }

    /// `key` joins with an invite, `using` it: in the same change, one
    /// that came through this machine's relay reaches it so from now on.
    /// An invite for anywhere may be the last reason to be at the relay,
    /// which a change of its own would leave before the joiner is told it
    /// joined. What `using` gave.
    pub(crate) fn joined<R>(
        &self,
        trust: &mut Trust,
        key: &PublicKey,
        using: impl FnOnce(&mut Trust) -> Result<R>,
    ) -> Result<R> {
        let used = using(trust)?;
        self.let_in(trust, key)?;
        Ok(used)
    }

    /// `key`, just recorded as someone let in here, came through this
    /// machine's relay or didn't: one that did reaches it so from now on.
    pub(crate) fn let_in(&self, trust: &mut Trust, key: &PublicKey) -> Result<()> {
        if self.relayed {
            trust.reach_through_relay(key, true)?;
        }
        Ok(())
    }

    fn dial_through_if_it_came_so(&self, trust: &mut Trust, key: &PublicKey) -> Result<()> {
        if self.relayed && self.home.is_some() {
            trust.dial_through_relay(key, true)?;
        }
        Ok(())
    }
}
