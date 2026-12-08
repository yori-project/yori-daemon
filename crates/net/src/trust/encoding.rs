//! `trust.json`'s bytes: decoded and checked when read, encoded when
//! written.

use super::{
    Decoded, Device, FORMAT, Invite, MAX_INVITES, MAX_MACHINES, MAX_TRUST_FILE, MAX_TRUSTED, Machine, Member, Ssh,
    Trust, aside, relay,
};
use crate::key::PublicKey;
use crate::name::{unique_name, usable_name};
use crate::secret::Secret;
use anyhow::{Context as _, Result, bail};
use serde::Serialize;

/// How `trust.json` is written: its format first.
#[derive(Serialize)]
struct Written<'a> {
    format: u32,
    devices: &'a [Device],
    members: &'a [Member],
    machines: &'a [Machine],
    invites: &'a [Invite],
    #[serde(skip_serializing_if = "Option::is_none")]
    decoys: &'a Option<Secret<String>>,
    /// This build wrote it ([`aside`]): a released build drops it.
    aside: u32,
}

impl Trust {
    /// `trust.json`'s bytes: never panics, whatever they are.
    pub fn decode(bytes: &[u8]) -> Result<Decoded> {
        if bytes.len() as u64 > MAX_TRUST_FILE {
            bail!("it is more than the {MAX_TRUST_FILE} bytes read");
        }
        let mut value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|e| anyhow::anyhow!("it isn't JSON: {e}"))?;
        let format = value.get("format").and_then(|f| f.as_u64()).context("it has no format")?;
        if format > u64::from(FORMAT) {
            return Ok(Decoded::TooNew(u32::try_from(format).unwrap_or(u32::MAX)));
        }
        if format != u64::from(FORMAT) {
            bail!("it is in format {format}, which no build wrote");
        }
        let dropped = relay::drop_unreadable_relays(&mut value);
        let mut trust: Trust = serde_json::from_value(value).map_err(|e| anyhow::anyhow!("{e}"))?;
        trust.notes.extend(dropped);
        trust.check()?;
        Ok(Decoded::Trust(trust))
    }

    /// Within its limits, each key once per list, and every name a name,
    /// unique among those who may connect.
    fn check(&mut self) -> Result<()> {
        if self.devices.len() + self.members.len() > MAX_TRUSTED {
            bail!("it holds more than {MAX_TRUSTED} devices and members");
        }
        if self.invites.len() > MAX_INVITES {
            bail!("it holds more than {MAX_INVITES} invites");
        }
        if self.machines.len() > MAX_MACHINES {
            bail!("it holds more than {MAX_MACHINES} machines");
        }
        // As adding one allows.
        for m in &self.machines {
            if m.addresses.len() > crate::address::MAX_ADDRESSES {
                bail!("the machine {} has more than {} addresses", m.name, crate::address::MAX_ADDRESSES);
            }
            if m.addresses.iter().any(|a| a.len() > crate::address::MAX_ADDRESS) {
                bail!("the machine {} has an address longer than {} characters", m.name, crate::address::MAX_ADDRESS);
            }
        }
        fn once<T>(list: &[T], key: impl Fn(&T) -> PublicKey, what: &str) -> Result<()> {
            let mut seen = std::collections::BTreeSet::new();
            for e in list {
                if !seen.insert(key(e)) {
                    bail!("a key is among its {what} twice");
                }
            }
            Ok(())
        }
        once(&self.devices, |d| d.key, "devices")?;
        once(&self.members, |m| m.key, "members")?;
        once(&self.machines, |m| m.key, "machines")?;
        self.unshadow();
        self.drop_bad_ssh();
        self.drop_bad_told();
        let names = self
            .devices
            .iter()
            .map(|d| (d.key, &d.name))
            .chain(self.members.iter().map(|m| (m.key, &m.name)))
            .chain(self.machines.iter().map(|m| (m.key, &m.name)));
        for (key, name) in names {
            if usable_name(name).as_deref() != Some(name.as_str()) {
                bail!("{} has a name that can't be one: {name:?}", key.fingerprint().short());
            }
        }
        let mut by_name = std::collections::BTreeMap::new();
        for (key, name) in self.people() {
            if *by_name.entry(name.to_string()).or_insert(key) != key {
                bail!("two keys are called {name:?}");
            }
        }
        let mut machine_names = std::collections::BTreeSet::new();
        if !self.machines.iter().all(|m| machine_names.insert(&m.name)) {
            bail!("two machines have the same name");
        }
        Ok(())
    }

    /// A name that reads as a fingerprint or a key (one written before such
    /// names were refused, or by hand) is replaced by `unnamed` (made
    /// unique) and noted: one name never costs every entry in the file.
    /// An SSH address that can't be one (written by hand, or by a build
    /// whose rule was looser) is dropped from its machine,
    /// with a note, rather than costing the whole store; the rest of the
    /// entry stays, and the next write leaves it out.
    fn drop_bad_ssh(&mut self) {
        for m in &mut self.machines {
            if let Some(why) = m.ssh.as_ref().and_then(Ssh::problem) {
                m.ssh = None;
                self.notes.push(format!(
                    "the machine {} had an SSH address that can't be one ({why}): it has none now",
                    m.name
                ));
            }
        }
    }

    fn unshadow(&mut self) {
        let shadowing: Vec<PublicKey> = {
            let mut keys: Vec<PublicKey> =
                self.people().filter(|(_, n)| crate::name::looks_like_a_key(n)).map(|(k, _)| k).collect();
            keys.dedup();
            keys
        };
        for key in shadowing {
            let old = self.name_of(&key).unwrap_or_default().to_string();
            let new = unique_name("unnamed", |n| self.taken(n, &key));
            for d in self.devices.iter_mut().filter(|d| d.key == key) {
                d.name = new.clone();
            }
            for m in self.members.iter_mut().filter(|m| m.key == key) {
                m.name = new.clone();
            }
            self.notes.push(format!(
                "{} was called {old:?}, which reads as a fingerprint or a key: it is called {new} now",
                key.fingerprint()
            ));
        }
        let machines: Vec<usize> =
            (0..self.machines.len()).filter(|i| crate::name::looks_like_a_key(&self.machines[*i].name)).collect();
        for i in machines {
            let old = self.machines[i].name.clone();
            let new = unique_name("unnamed", |n| self.machines.iter().any(|m| m.name == n));
            self.machines[i].name = new.clone();
            self.notes.push(format!(
                "the machine {} was called {old:?}, which reads as a fingerprint or a key: it is called {new} now",
                self.machines[i].key.fingerprint()
            ));
        }
    }

    /// As `trust.json` holds it: JSON, its format first. Refused if it
    /// would be more than a daemon reads.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let written = Written {
            format: FORMAT,
            devices: &self.devices,
            members: &self.members,
            machines: &self.machines,
            invites: &self.invites,
            decoys: &self.decoys,
            aside: aside::MARKED,
        };
        let mut bytes = serde_json::to_vec_pretty(&written).context("encoding the trust store")?;
        bytes.push(b'\n');
        if bytes.len() as u64 > MAX_TRUST_FILE {
            bail!("the trust store would be more than the {MAX_TRUST_FILE} bytes a daemon reads");
        }
        Ok(bytes)
    }
}
