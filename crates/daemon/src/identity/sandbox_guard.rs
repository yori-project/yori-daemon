//! In-memory sandbox-key grant guard enforced inside [`super::Identity::change`].

use anyhow::{Result, bail};
use std::collections::{BTreeMap, BTreeSet};
use yori_net::trust::TrustRole;
use yori_net::{PublicKey, Trust};

/// Snapshot of grants and outbound machine routes currently held by a sandbox key
/// before a trust mutation.
#[derive(Clone)]
pub(super) struct SandboxGrantShape {
    has_device: bool,
    device_lets_in: bool,
    has_member: bool,
    sessions: BTreeMap<u64, u8>,
    has_non_sandbox_machine: bool,
    non_loopback_addrs: BTreeSet<String>,
    relay: Option<String>,
}

impl SandboxGrantShape {
    pub(super) fn capture(trust: &Trust, key: &PublicKey) -> Self {
        let machine = trust.machine(key);
        let device = trust.device(key);
        let mut sessions: BTreeMap<u64, u8> = BTreeMap::new();
        if let Some(member) = trust.member(key) {
            for grant in &member.sessions {
                let rank = match grant.role.known() {
                    None => 0,
                    Some(TrustRole::Viewer) => 1,
                    Some(TrustRole::Editor) => 2,
                };
                sessions.entry(grant.session).and_modify(|r| *r = (*r).max(rank)).or_insert(rank);
            }
        }
        let non_loopback_addrs = machine
            .map(|m| {
                m.addresses.iter().chain(m.told.iter()).filter(|a| !a.starts_with("127.0.0.1:")).cloned().collect()
            })
            .unwrap_or_default();
        let relay = machine.and_then(|m| m.relay.as_ref().map(|r| format!("{r:?}")));
        Self {
            has_device: device.is_some(),
            device_lets_in: device.is_some_and(|d| d.lets_in()),
            has_member: trust.member(key).is_some(),
            sessions,
            has_non_sandbox_machine: machine.is_some_and(|m| !m.is_sandbox),
            non_loopback_addrs,
            relay,
        }
    }

    pub(super) fn reject_additions(&self, trust: &Trust, key: &PublicKey) -> Result<()> {
        let now = Self::capture(trust, key);
        if self.added_host_grant(&now) {
            bail!("sandbox machine keys cannot be trusted as host devices or session members");
        }
        if self.added_disallowed_machine_route(&now) {
            bail!("sandbox machine keys cannot be added as ordinary machines or given non-loopback or relay routes");
        }
        Ok(())
    }

    fn added_host_grant(&self, now: &Self) -> bool {
        (now.has_device && !self.has_device)
            || (now.device_lets_in && !self.device_lets_in)
            || (now.has_member && !self.has_member)
            || now.sessions.iter().any(|(sid, &rank)| self.sessions.get(sid).is_none_or(|&prev| rank > prev))
    }

    fn added_disallowed_machine_route(&self, now: &Self) -> bool {
        (now.has_non_sandbox_machine && !self.has_non_sandbox_machine)
            || now.non_loopback_addrs.iter().any(|a| !self.non_loopback_addrs.contains(a))
            || (now.relay.is_some() && now.relay != self.relay)
    }
}

impl super::Identity {
    /// Block a classified sandbox key from inbound host admission in memory
    /// (`None` clears the in-memory block list, used by tests).
    pub(crate) fn block_sandbox_key(&self, key: Option<PublicKey>) {
        let mut guard = self.blocked_sandbox_keys.lock().unwrap();
        match key {
            Some(k) if !guard.contains(&k) => guard.push(k),
            Some(_) => {}
            None => guard.clear(),
        }
    }

    /// Block multiple persisted sandbox keys (e.g. legacy + orphaned generations).
    pub(crate) fn block_sandbox_keys(&self, keys: impl IntoIterator<Item = PublicKey>) {
        let mut guard = self.blocked_sandbox_keys.lock().unwrap();
        for k in keys {
            if !guard.contains(&k) {
                guard.push(k);
            }
        }
    }

    /// Whether `key` is in the in-memory blocked sandbox set (lock-free with
    /// respect to the trust store, safe to call while holding `self.store`).
    pub(crate) fn is_in_memory_blocked_sandbox_key(&self, key: &PublicKey) -> bool {
        self.blocked_sandbox_keys.lock().unwrap().contains(key)
    }

    /// Whether `key` is blocked from host authorization as a managed sandbox
    /// key (either persisted as `is_sandbox` in `trust.json` or blocked in memory).
    pub fn is_blocked_sandbox_key(&self, key: &PublicKey) -> bool {
        if self.is_in_memory_blocked_sandbox_key(key) {
            return true;
        }
        self.read(|t| t.machine(key).is_some_and(|m| m.is_sandbox)).unwrap_or(false)
    }

    /// Who the trust store effectively gives a role in `session`, excluding
    /// any key blocked as a managed sandbox (persisted or in memory).
    pub fn effective_roles_in(&self, session: u64) -> Option<yori_net::trust::RolesIn> {
        let blocked = self.blocked_sandbox_keys.lock().unwrap().clone();
        self.read(|t| {
            let mut roles = t.roles_in(session)?;
            let allowed = |k: &PublicKey| !blocked.contains(k) && !t.machine(k).is_some_and(|m| m.is_sandbox);
            roles.owners.retain(allowed);
            roles.members.retain(|(k, _)| allowed(k));
            Some(roles)
        })
        .flatten()
    }

    /// Sessions shared with at least one non-owner member who is not blocked
    /// as a managed sandbox key (persisted or in memory).
    pub fn effective_sessions_with_members(&self) -> Option<BTreeSet<u64>> {
        let blocked = self.blocked_sandbox_keys.lock().unwrap().clone();
        self.read(|t| {
            let is_owner = |k: &PublicKey| t.device(k).is_some_and(|d| d.lets_in());
            let is_sandbox = |k: &PublicKey| blocked.contains(k) || t.machine(k).is_some_and(|m| m.is_sandbox);
            t.members
                .iter()
                .filter(|m| !is_owner(&m.key) && !is_sandbox(&m.key))
                .flat_map(|m| m.sessions.iter().map(|g| g.session))
                .collect()
        })
    }
}
