//! Devices and members: the keys that may connect to this machine, found
//! by name or fingerprint, named, and given or taken a role.

use super::{Added, Device, MAX_TRUSTED, Member, SessionRole, Trust, TrustRole, Untrust, show_id};
use crate::key::PublicKey;
use crate::name::{unique_name, usable_name};
use anyhow::{Result, bail};
use std::collections::BTreeSet;
use yori_proto::keeping::{OrUnknown, OtherKeys};

/// Who the store gives a role in one session ([`Trust::roles_in`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RolesIn {
    /// This machine's devices: an owner in every session.
    pub owners: Vec<PublicKey>,
    /// Each member with a role there, and that role.
    pub members: Vec<(PublicKey, TrustRole)>,
}

impl Trust {
    pub fn device(&self, key: &PublicKey) -> Option<&Device> {
        self.devices.iter().find(|d| d.key == *key)
    }

    pub fn member(&self, key: &PublicKey) -> Option<&Member> {
        self.members.iter().find(|m| m.key == *key)
    }

    /// Who has a role in `session`, as the store gives it. None while an
    /// entry holds what this release can't read that may say otherwise: a
    /// device added in a way it can't read (an owner everywhere, or not),
    /// or a member's role there it can't read. Whether that key has a role
    /// isn't known then, so nobody's is acted on.
    pub fn roles_in(&self, session: u64) -> Option<RolesIn> {
        if !self.devices.iter().all(Device::lets_in) {
            return None;
        }
        let mut members = Vec::new();
        for member in &self.members {
            let Some(given) = member.sessions.iter().find(|given| given.session == session) else { continue };
            members.push((member.key, *given.role.known()?));
        }
        Some(RolesIn { owners: self.devices.iter().map(|device| device.key).collect(), members })
    }

    /// Every session a member has an entry in, whether this release can
    /// read the role there or not, but for members that are also one of
    /// this machine's devices that lets their key in: the sessions shared
    /// with someone other than this machine's owners.
    pub fn sessions_with_members(&self) -> BTreeSet<u64> {
        let owner = |key: &PublicKey| self.device(key).is_some_and(Device::lets_in);
        let members = self.members.iter().filter(|member| !owner(&member.key));
        members.flat_map(|member| member.sessions.iter().map(|given| given.session)).collect()
    }

    /// Its name here, as a device (first) or a member.
    pub fn name_of(&self, key: &PublicKey) -> Option<&str> {
        self.people().find(|(k, _)| k == key).map(|(_, n)| n)
    }

    /// `name` is another key's (among devices and members), or reserved.
    pub(super) fn taken(&self, name: &str, by: &PublicKey) -> bool {
        self.reserved.iter().any(|r| r == name) || self.people().any(|(k, n)| n == name && k != *by)
    }

    /// The key `who` names among devices and members: a name; a unique
    /// prefix of at least 8 hex digits of its fingerprint (spaces allowed,
    /// as fingerprints are shown); or the key itself. An ambiguous prefix is
    /// refused, listing what it matches.
    pub fn find(&self, who: &str) -> Result<PublicKey> {
        let named = self.people().find(|(_, n)| *n == who).map(|(k, _)| k);
        if let Ok(key) = PublicKey::parse(who)
            && self.name_of(&key).is_some()
        {
            return match named {
                Some(other) if other != key => bail!("{who:?} is both a key and the name of another: give a name"),
                _ => Ok(key),
            };
        }
        let digits: String = who.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
        let is_hex = !digits.is_empty() && digits.chars().all(|c| c.is_ascii_hexdigit());
        if !is_hex || digits.len() < 8 || digits.len() > 16 {
            return match (named, is_hex && digits.len() < 8) {
                (Some(key), _) => Ok(key),
                (None, true) => {
                    bail!("no device or member is called {who:?}; a fingerprint needs at least 8 hex digits")
                }
                (None, false) => bail!("no device or member is called {who:?}"),
            };
        }
        let found: Vec<(PublicKey, &str)> =
            self.people().filter(|(k, _)| k.fingerprint().hex().starts_with(&digits)).collect();
        // A name never reads as a fingerprint, but one in a file written by
        // hand might: if a name and a prefix name different keys, neither wins.
        match (named, found.is_empty()) {
            (Some(key), true) => Ok(key),
            (Some(key), false) if found.iter().all(|(k, _)| *k == key) => Ok(key),
            (Some(_), false) => {
                bail!("{who:?} is both a name and the start of another's fingerprint: give more digits")
            }
            (None, _) => one_of(&digits, found),
        }
    }

    /// Trust `key` as a device called (about) `name`, made unique among
    /// those who may connect. One already trusted as a device is left as it
    /// is, unless how it was added is a later release's that this one
    /// can't read: added now, it lets its key in from now on, keeping its
    /// name, said in the notes. Refused past [`MAX_TRUSTED`].
    pub fn add_device(&mut self, key: PublicKey, name: &str, added: Added, now: u64) -> Result<&Device> {
        if let Some(sb) = self.machine(&key).filter(|m| m.is_sandbox) {
            bail!("{} is a local sandbox and cannot be trusted as a device on this host", sb.name);
        }
        if let Some(i) = self.devices.iter().position(|d| d.key == key) {
            let device = &mut self.devices[i];
            if !device.lets_in() {
                let name = device.name.clone();
                *device = new_device(key, name.clone(), added, now);
                self.notes.push(format!(
                    "{name} had been added in a way this release can't read: added again now, and let in"
                ));
            }
            return Ok(&self.devices[i]);
        }
        if self.devices.len() + self.members.len() >= MAX_TRUSTED {
            bail!("this machine already trusts {MAX_TRUSTED} devices and members: remove one first");
        }
        // A member trusted as a device too keeps the name it has.
        let name = match self.member(&key) {
            Some(m) => m.name.clone(),
            None => self.free_name(name, &key),
        };
        self.devices.push(new_device(key, name, added, now));
        Ok(self.devices.last().expect("just pushed"))
    }

    /// Give `key` `role` in `session` (an invite's join),
    /// making it a member called (about) `name` if it isn't one. A role
    /// there this release can't read is replaced, said in the notes.
    pub fn give(
        &mut self,
        key: PublicKey,
        name: &str,
        session: u64,
        role: TrustRole,
        invite: Option<u64>,
        now: u64,
    ) -> Result<()> {
        if let Some(sb) = self.machine(&key).filter(|m| m.is_sandbox) {
            bail!("{} is a local sandbox and cannot be given session access on this host", sb.name);
        }
        let given =
            SessionRole { session, role: OrUnknown::Known(role), invite, since: now, other: OtherKeys::default() };
        if let Some(m) = self.members.iter_mut().find(|m| m.key == key) {
            match m.sessions.iter_mut().find(|s| s.session == session) {
                Some(s) => {
                    let unread = s.role.known().is_none();
                    *s = given;
                    if unread {
                        let note = role_replaced(&m.name, session, role);
                        self.notes.push(note);
                    }
                }
                None => m.sessions.push(given),
            }
            return Ok(());
        }
        if self.devices.len() + self.members.len() >= MAX_TRUSTED {
            bail!("this machine already trusts {MAX_TRUSTED} devices and members: remove one first");
        }
        let name = match self.device(&key) {
            Some(d) => d.name.clone(),
            None => self.free_name(name, &key),
        };
        let other = OtherKeys::default();
        self.members.push(Member { key, name, since: now, sessions: vec![given], through_relay: false, other });
        Ok(())
    }

    /// Member `key` has `role` in `session` from now on, where they have a
    /// role already (one a later release gave that this one can't read
    /// included, which is replaced, said in the notes): when they were let
    /// in, and by which invite, stay as they were. Whether it changed
    /// anything; refused for
    /// a key that isn't a member of that session (a device is an owner of
    /// this machine, and has no role to change).
    pub fn set_role(&mut self, key: &PublicKey, session: u64, role: TrustRole) -> Result<bool> {
        let Some(name) = self.name_of(key).map(str::to_string) else {
            bail!("this machine doesn't trust {}", key.fingerprint().short())
        };
        let device = self.device(key).is_some();
        let given = self
            .members
            .iter_mut()
            .find(|m| m.key == *key)
            .and_then(|m| m.sessions.iter_mut().find(|s| s.session == session));
        match given {
            Some(s) if s.role.known() == Some(&role) => Ok(false),
            Some(s) => {
                if s.role.known().is_none() {
                    self.notes.push(role_replaced(&name, session, role));
                }
                s.role = OrUnknown::Known(role);
                Ok(true)
            }
            None if device => {
                bail!("{name} is an owner of this machine (one of its devices): it has no role to change")
            }
            None => bail!("{name} has no role in that session"),
        }
    }

    /// `name` made fit and unique for `key`: `unnamed` (made unique) if it
    /// can't be a name, or reads as a fingerprint or a key.
    fn free_name(&self, name: &str, key: &PublicKey) -> String {
        let wanted = usable_name(name).unwrap_or_else(|| "unnamed".to_string());
        unique_name(&wanted, |n| self.taken(n, key))
    }

    /// Stop trusting `key`: entirely (as a device and as a member), or only
    /// its role in `session`, a member left with no session going too.
    /// Refused if it has nothing of that here.
    pub fn untrust(&mut self, key: &PublicKey, session: Option<u64>) -> Result<Untrust> {
        let Some(name) = self.name_of(key).map(str::to_string) else {
            bail!("this machine doesn't trust {}", key.fingerprint().short())
        };
        let mut lost = Vec::new();
        match session {
            None => {
                self.devices.retain(|d| d.key != *key);
                if let Some(m) = self.member(key) {
                    lost = m.sessions.iter().map(|s| s.session).collect();
                }
                self.members.retain(|m| m.key != *key);
            }
            Some(id) => {
                let m = self.members.iter_mut().find(|m| m.key == *key);
                let Some(m) = m.filter(|m| m.sessions.iter().any(|s| s.session == id)) else {
                    bail!("{name} has no role in that session");
                };
                m.sessions.retain(|s| s.session != id);
                lost.push(id);
                self.members.retain(|m| !m.sessions.is_empty());
            }
        }
        Ok(Untrust { entirely: self.name_of(key).is_none(), sessions: lost })
    }

    /// Call `key` `name` here. A name another key has is refused.
    pub fn rename(&mut self, key: &PublicKey, name: &str) -> Result<()> {
        let Some(name) = crate::name::clean_name(name) else { bail!("a name can't be blank") };
        if crate::name::looks_like_a_key(&name) {
            bail!("a name can't read as a fingerprint or a key: {name:?} could stand for someone else");
        }
        if self.taken(&name, key) {
            bail!("another device or member is already called {name:?}");
        }
        if self.name_of(key).is_none() {
            bail!("this machine doesn't trust {}", key.fingerprint().short());
        }
        for d in self.devices.iter_mut().filter(|d| d.key == *key) {
            d.name = name.clone();
        }
        for m in self.members.iter_mut().filter(|m| m.key == *key) {
            m.name = name.clone();
        }
        Ok(())
    }

    /// `key` (a device) connected now.
    pub fn seen(&mut self, key: &PublicKey, now: u64) {
        for d in self.devices.iter_mut().filter(|d| d.key == *key) {
            d.last_seen = Some(now);
        }
    }

    /// Every device's and member's key and name.
    pub(super) fn people(&self) -> impl Iterator<Item = (PublicKey, &str)> {
        let devices = self.devices.iter().map(|d| (d.key, d.name.as_str()));
        devices.chain(self.members.iter().map(|m| (m.key, m.name.as_str())))
    }
}

/// A device as this release adds it.
fn new_device(key: PublicKey, name: String, added: Added, now: u64) -> Device {
    let added = OrUnknown::Known(added);
    Device { key, name, added, since: now, last_seen: None, through_relay: false, other: OtherKeys::default() }
}

/// The one key among those a fingerprint prefix `digits` matched (a key
/// both a device and a member counts once), or why not.
pub(super) fn one_of(digits: &str, mut found: Vec<(PublicKey, &str)>) -> Result<PublicKey> {
    found.sort_by_key(|(k, _)| *k);
    found.dedup_by_key(|(k, _)| *k);
    match found.as_slice() {
        [] => bail!("no device or member has a fingerprint starting {digits}"),
        [(key, _)] => Ok(*key),
        many => {
            let listed: Vec<String> = many.iter().map(|(k, n)| format!("{n} ({})", k.fingerprint().short())).collect();
            bail!("{digits} is the start of more than one fingerprint: {}; give more digits", listed.join(", "))
        }
    }
}

/// The note for `name`'s role in `session`, one this release couldn't
/// read, replaced by `role`.
fn role_replaced(name: &str, session: u64, role: TrustRole) -> String {
    let role = format!("{role:?}").to_lowercase();
    format!("{name}'s role in session {} was one this release can't read: it is {role} now", show_id(session))
}
