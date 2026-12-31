//! The machines this home dials: added, found, renamed and removed, and
//! what a client of this home last found reaching each.

use super::{GivenSession, Gives, MAX_MACHINES, MAX_TRUSTED, Machine, Refused, Ssh, Trust};
use crate::key::PublicKey;
use crate::name::{unique_name, usable_name};
use anyhow::{Context as _, Result, bail};
use yori_proto::keeping::{OrUnknown, OtherKeys};

impl Trust {
    pub fn machine(&self, key: &PublicKey) -> Option<&Machine> {
        self.machines.iter().find(|m| m.key == *key)
    }

    /// Dial `key` as a machine called (about) `name`, made unique among the
    /// machines (`studio`, `studio-2`), at `addresses`, giving this home
    /// `gives`. A machine known already keeps its name, and gets the new
    /// addresses first and what it gives now. Refused past
    /// [`MAX_MACHINES`]. `addresses` may be none (one reached through its
    /// relay, or that said none): a caller for which that isn't so asks
    /// [`needs_an_address`] first.
    pub fn add_machine(
        &mut self,
        key: PublicKey,
        name: &str,
        addresses: &[String],
        gives: Gives,
        now: u64,
    ) -> Result<&Machine> {
        let mut fresh = Vec::new();
        for a in addresses {
            let a = a.trim().to_string();
            crate::address::parse(&a, crate::quic::PORT).with_context(|| format!("{a:?}"))?;
            if !fresh.contains(&a) {
                fresh.push(a);
            }
        }
        if let Some(i) = self.machines.iter().position(|m| m.key == key) {
            return self.update_existing_machine(i, fresh, gives);
        }
        if self.machines.len() >= MAX_MACHINES {
            bail!("this home already dials {MAX_MACHINES} machines: remove one first");
        }
        fresh.truncate(crate::address::MAX_ADDRESSES);
        let wanted = usable_name(name).unwrap_or_else(|| "unnamed".to_string());
        let name = unique_name(&wanted, |n| self.machines.iter().any(|m| m.name == n));
        self.machines.push(Machine {
            key,
            name,
            addresses: fresh,
            gives: OrUnknown::Known(gives),
            since: now,
            refused: None,
            ssh: None,
            last_seen: None,
            let_in: Vec::new(),
            relay: None,
            no_relay: None,
            told: Vec::new(),
            is_sandbox: false,
            other: OtherKeys::default(),
        });
        Ok(self.machines.last().expect("just pushed"))
    }

    fn update_existing_machine(&mut self, i: usize, fresh: Vec<String>, gives: Gives) -> Result<&Machine> {
        let m = &mut self.machines[i];
        if m.is_sandbox {
            bail!("{} is a local sandbox managed by this daemon; its addresses cannot be changed manually", m.name);
        }
        let old = std::mem::take(&mut m.addresses);
        m.addresses = fresh.into_iter().chain(old).collect();
        m.addresses.dedup();
        let mut seen = std::collections::BTreeSet::new();
        m.addresses.retain(|a| seen.insert(a.clone()));
        m.addresses.truncate(crate::address::MAX_ADDRESSES);
        if replaces_unread(&m.gives, &gives) {
            let note =
                format!("{} had given this home access this release can't read: replaced by what it gives now", m.name);
            self.notes.push(note);
        }
        m.gives = OrUnknown::Known(merged(&m.gives, gives));
        // Recorded again (paired, joined or added again): it may trust
        // this home now, so it is dialed again.
        m.refused = None;
        Ok(&self.machines[i])
    }

    /// Whether `key` could be recorded as a machine this home dials (and,
    /// with `device`, as a device too): known already, or room left. A
    /// pairing asks before its exchange, so a full store refuses up front,
    /// never after the other side has recorded it.
    pub fn has_room_for(&self, key: &PublicKey, device: bool) -> Result<()> {
        if let Some(sb) = self.machine(key).filter(|m| m.is_sandbox) {
            bail!("{} is a local sandbox managed by this daemon and cannot be paired manually", sb.name);
        }
        if self.machine(key).is_none() && self.machines.len() >= MAX_MACHINES {
            bail!("this home already dials {MAX_MACHINES} machines: remove one first");
        }
        let trusted = self.device(key).is_some() || self.member(key).is_some();
        if device && !trusted && self.devices.len() + self.members.len() >= MAX_TRUSTED {
            bail!("this machine already trusts {MAX_TRUSTED} devices and members: remove one first");
        }
        Ok(())
    }

    /// Dial `key`, which paired with this machine both ways,
    /// as a machine giving this home Owner of it, at those of `addresses`
    /// that can be dialed, which may be none (it said none where it can be
    /// dialed): as [`Trust::add_machine`] otherwise.
    pub fn add_paired_machine(
        &mut self,
        key: PublicKey,
        name: &str,
        addresses: &[String],
        now: u64,
    ) -> Result<&Machine> {
        let usable: Vec<String> = addresses
            .iter()
            .map(|a| a.trim().to_string())
            .filter(|a| crate::address::parse(a, crate::quic::PORT).is_ok())
            .collect();
        self.add_machine(key, name, &usable, Gives::Owner, now)
    }

    /// The machine `who` names: its name, its key, or a unique prefix of at
    /// least 8 hex digits of its fingerprint. An ambiguous prefix is
    /// refused, listing what it matches.
    pub fn find_machine(&self, who: &str) -> Result<PublicKey> {
        if let Some(m) = self.machines.iter().find(|m| m.name == who) {
            return Ok(m.key);
        }
        if let Ok(key) = PublicKey::parse(who)
            && self.machine(&key).is_some()
        {
            return Ok(key);
        }
        let digits: String = who.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
        let is_hex = digits.len() >= 8 && digits.len() <= 16 && digits.chars().all(|c| c.is_ascii_hexdigit());
        let known = || {
            let names: Vec<&str> = self.machines.iter().map(|m| m.name.as_str()).collect();
            match names.as_slice() {
                [] => "this home dials no machines yet".to_string(),
                names => format!("the machines this home dials: {}", names.join(", ")),
            }
        };
        if !is_hex {
            bail!("no machine is called {who:?} ({})", known());
        }
        let found: Vec<&Machine> =
            self.machines.iter().filter(|m| m.key.fingerprint().hex().starts_with(&digits)).collect();
        match found.as_slice() {
            [] => bail!("no machine has a fingerprint starting {digits} ({})", known()),
            [m] => Ok(m.key),
            many => {
                let listed: Vec<String> =
                    many.iter().map(|m| format!("{} ({})", m.name, m.key.fingerprint().short())).collect();
                bail!("{digits} is the start of more than one fingerprint: {}; give more digits", listed.join(", "))
            }
        }
    }

    /// Dial `key` no more.
    pub fn remove_machine(&mut self, key: &PublicKey) -> Result<Machine> {
        let Some(i) = self.machines.iter().position(|m| m.key == *key) else {
            bail!("this home doesn't dial {}", key.fingerprint().short())
        };
        Ok(self.machines.remove(i))
    }

    /// Mark or unmark a dialed machine as a daemon-hosted sandbox VM.
    pub fn set_machine_sandbox(&mut self, key: &PublicKey, is_sandbox: bool) -> Result<()> {
        let Some(m) = self.machines.iter_mut().find(|m| m.key == *key) else {
            bail!("this home doesn't dial {}", key.fingerprint().short())
        };
        m.is_sandbox = is_sandbox;
        if is_sandbox {
            m.told.clear();
            m.relay = None;
            m.no_relay = None;
        }
        Ok(())
    }

    /// Add or update a daemon-hosted sandbox machine at a single current
    /// loopback `address`, replacing stale ephemeral ports and clearing any
    /// previously learned non-loopback `told` or relay routes.
    pub fn set_sandbox_machine(&mut self, key: PublicKey, name: &str, address: &str, now: u64) -> Result<&Machine> {
        let address = address.trim().to_string();
        if !is_loopback_address(&address) {
            bail!("sandbox machine address must be a loopback IP and port: {address:?}");
        }
        if let Some(i) = self.machines.iter().position(|m| m.key == key) {
            let m = &mut self.machines[i];
            m.addresses = vec![address];
            m.gives = OrUnknown::Known(Gives::Owner);
            m.refused = None;
            m.told.clear();
            m.relay = None;
            m.no_relay = None;
            m.is_sandbox = true;
            return Ok(&self.machines[i]);
        }
        self.add_machine(key, name, &[address], Gives::Owner, now)?;
        self.set_machine_sandbox(&key, true)?;
        Ok(self.machine(&key).expect("just added"))
    }

    /// Whether `key` is already claimed as a trusted device, session member,
    /// or dialed machine in this store.
    pub fn has_key_anywhere(&self, key: &PublicKey) -> bool {
        self.device(key).is_some() || self.member(key).is_some() || self.machine(key).is_some()
    }

    /// What a client of this home was told when it last dialed machine
    /// `key`: `Some(why)`, it refused
    /// this home's key saying `why` (kept as peer text); `None`, it let this
    /// home in. Whether that changed what is kept: a refusal keeps when the
    /// first one came.
    pub fn reached_machine(&mut self, key: &PublicKey, refused: Option<&str>, now: u64) -> Result<bool> {
        let Some(m) = self.machines.iter_mut().find(|m| m.key == *key) else {
            bail!("this home doesn't dial {}", key.fingerprint().short())
        };
        let kept = match (refused, &m.refused) {
            (None, _) => None,
            (Some(why), Some(was)) => Some(refused_again(was, crate::name::peer_text(why))),
            (Some(why), None) => {
                Some(Refused { why: crate::name::peer_text(why), since: now, other: OtherKeys::default() })
            }
        };
        if m.refused == kept {
            return Ok(false);
        }
        m.refused = kept;
        Ok(true)
    }

    /// A client of this home reached machine `key` (said hello there) at
    /// `now`: kept as when it was last
    /// reached, unless the time kept is less than
    /// [`yori_proto::MACHINE_SEEN_EVERY`] seconds from it, so a store is
    /// written for it at most that often per machine however often clients
    /// say it. A clock moved back by more than that is followed. Whether
    /// that changed what is kept.
    pub fn seen_machine(&mut self, key: &PublicKey, now: u64) -> Result<bool> {
        let Some(m) = self.machines.iter_mut().find(|m| m.key == *key) else {
            bail!("this home doesn't dial {}", key.fingerprint().short())
        };
        if m.last_seen.is_some_and(|at| at.abs_diff(now) < yori_proto::MACHINE_SEEN_EVERY) {
            return Ok(false);
        }
        m.last_seen = Some(now);
        Ok(true)
    }

    /// Give machine `key` the SSH address `ssh`, or with `None` take it
    /// away. One that can't be an address is refused,
    /// changing nothing. Whether that changed what is kept.
    pub fn set_machine_ssh(&mut self, key: &PublicKey, ssh: Option<Ssh>) -> Result<bool> {
        if let Some(why) = ssh.as_ref().and_then(Ssh::problem) {
            bail!("{why}");
        }
        let Some(m) = self.machines.iter_mut().find(|m| m.key == *key) else {
            bail!("this home doesn't dial {}", key.fingerprint().short())
        };
        if m.ssh == ssh {
            return Ok(false);
        }
        m.ssh = ssh;
        Ok(true)
    }

    /// Call machine `key` `name` here: refused if another machine has it.
    pub fn rename_machine(&mut self, key: &PublicKey, name: &str) -> Result<()> {
        let Some(name) = crate::name::clean_name(name) else { bail!("a name can't be blank") };
        if crate::name::looks_like_a_key(&name) {
            bail!("a name can't read as a fingerprint or a key: {name:?} could stand for another machine");
        }
        if self.machines.iter().any(|m| m.name == name && m.key != *key) {
            bail!("another machine is already called {name:?}");
        }
        match self.machines.iter_mut().find(|m| m.key == *key) {
            Some(m) => m.name = name,
            None => bail!("this home doesn't dial {}", key.fingerprint().short()),
        }
        Ok(())
    }
}

/// Whether `address` parses to a literal loopback IP and non-zero port.
pub(super) fn is_loopback_address(address: &str) -> bool {
    crate::address::parse(address, crate::quic::PORT)
        .is_ok_and(|(host, port)| port > 0 && host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback()))
}

/// What a machine gives once it gave `old` and now gives `new` too: Owner
/// of it stays so; roles in sessions add up, the newest role in a session
/// replacing the one before (a join). What a later release recorded that
/// this one can't read is replaced by `new`, the newest word on it.
fn merged(old: &OrUnknown<Gives>, new: Gives) -> Gives {
    match (old.known(), new) {
        (Some(Gives::Owner), _) | (_, Gives::Owner) => Gives::Owner,
        (None, new) => new,
        (Some(Gives::Sessions(had)), Gives::Sessions(more)) => {
            let mut had = had.clone();
            for s in more {
                had.retain(|h| h.session != s.session);
                had.push(s);
            }
            Gives::Sessions(had)
        }
    }
}

/// A machine that refused this home before, refusing it again saying
/// `why`: since the first refusal, with what a later release kept of
/// that one only while it says the same.
fn refused_again(was: &Refused, why: String) -> Refused {
    let other = if was.why == why { was.other.clone() } else { OtherKeys::default() };
    Refused { why, since: was.since, other }
}

/// Whether [`merged`] replaces what this release can't read of `old`: all
/// of it, or a role in a session `new` gives again.
fn replaces_unread(old: &OrUnknown<Gives>, new: &Gives) -> bool {
    let unread = |given: &&GivenSession| given.role.known().is_none();
    match (old.known(), new) {
        (None, _) => true,
        (Some(Gives::Owner), _) => false,
        (Some(Gives::Sessions(had)), Gives::Owner) => had.iter().any(|given| unread(&given)),
        (Some(Gives::Sessions(had)), Gives::Sessions(more)) => {
            had.iter().filter(unread).any(|given| more.iter().any(|again| again.session == given.session))
        }
    }
}
