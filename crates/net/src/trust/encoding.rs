//! `trust.json`'s bytes: decoded and checked when read, encoded when
//! written.

use super::{Decoded, FORMAT, KIND, MAX_INVITES, MAX_MACHINES, MAX_TRUST_FILE, MAX_TRUSTED, Ssh, Trust, aside};
use crate::key::PublicKey;
use crate::name::{unique_name, usable_name};
use anyhow::{Context as _, Result, bail};
use serde::Serialize;
use serde_json::Value;
use yori_proto::LeftAlone;
use yori_proto::keeping::{FileKind, Lies, NotRead, read_json};

/// The features of `trust.json` this release knows: a file requiring any
/// other is left alone. None yet: a change that a release of format 1
/// must not ignore comes with one.
const KNOWS: &[&str] = &[];

/// `trust.json` as it lies on disk, its format under `format`.
pub fn file_kind() -> FileKind {
    FileKind {
        kind: KIND.into(),
        reads: FORMAT..=FORMAT,
        first_major: FORMAT,
        knows: KNOWS.iter().map(|feature| feature.to_string()).collect(),
        lies: Lies::Text { at: super::trust_file, key: FORMAT_KEY },
    }
}

/// The key of `trust.json`'s format.
const FORMAT_KEY: &str = "format";

/// The file's own keys, beside the store's: taken out before the store is
/// read, so they aren't kept as keys it doesn't know.
const FILE_KEYS: [&str; 3] = [FORMAT_KEY, "required", "aside"];

/// How `trust.json` is written: its format and the features it requires
/// first, then the store with what it keeps of a later release's.
#[derive(Serialize)]
struct Written<'a> {
    format: u32,
    required: &'a [&'a str],
    #[serde(flatten)]
    trust: &'a Trust,
    /// This build wrote it ([`aside`]): a released build drops it.
    aside: u32,
}

impl Trust {
    /// `trust.json`'s bytes: never panics, whatever they are. Its format
    /// is read first and then the features it requires, so a file this
    /// release can't read is left alone, never taken for a damaged one.
    pub fn decode(bytes: &[u8]) -> Result<Decoded> {
        if bytes.len() as u64 > MAX_TRUST_FILE {
            bail!("it is more than the {MAX_TRUST_FILE} bytes read");
        }
        let value: Value = serde_json::from_slice(bytes).map_err(|e| anyhow::anyhow!("it isn't JSON: {e}"))?;
        if let Some(newer) = newer_format(&value)? {
            return Ok(Decoded::LeftAlone(LeftAlone::NewerMajor(newer)));
        }
        let text = std::str::from_utf8(bytes).context("it isn't UTF-8")?;
        let mut value: Value = match read_json(text, KNOWS) {
            Ok(value) => value,
            Err(NotRead::NeedsFeatures(needs)) => return Ok(Decoded::LeftAlone(LeftAlone::Lacks(needs.lacking))),
            Err(malformed) => bail!("{malformed}"),
        };
        if let Some(fields) = value.as_object_mut() {
            for key in FILE_KEYS {
                fields.remove(key);
            }
        }
        let mut trust: Trust = serde_json::from_value(value).map_err(|e| anyhow::anyhow!("{e}"))?;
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
    /// would be more than a daemon reads. It requires no feature: this
    /// release writes nothing a release of format 1 must not ignore.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let written = Written { format: FORMAT, required: &[], trust: self, aside: aside::MARKED };
        let mut bytes = serde_json::to_vec_pretty(&written).context("encoding the trust store")?;
        bytes.push(b'\n');
        if bytes.len() as u64 > MAX_TRUST_FILE {
            bail!("the trust store would be more than the {MAX_TRUST_FILE} bytes a daemon reads");
        }
        Ok(bytes)
    }
}

/// The format `store` is in, if it is newer than this release reads;
/// refused if it is in none this release reads.
fn newer_format(store: &Value) -> Result<Option<u32>> {
    let format = store.get(FORMAT_KEY).and_then(|f| f.as_u64()).context("it has no format")?;
    let no_build = || anyhow::anyhow!("it is in format {format}, which no build wrote");
    let format = u32::try_from(format).map_err(|_| no_build())?;
    if format > FORMAT {
        return Ok(Some(format));
    }
    if format != FORMAT {
        return Err(no_build());
    }
    Ok(None)
}

#[cfg(test)]
mod tests;
