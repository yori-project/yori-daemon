//! In-memory sandbox-key grant guard enforced inside [`super::Identity::change`].

use anyhow::{Result, bail};
use yori_net::{PublicKey, Trust};

/// Snapshot of grants and outbound machine routes currently held by a sandbox key
/// before a trust mutation.
#[derive(Clone, Copy)]
pub(super) struct SandboxGrantShape {
    has_device: bool,
    has_member: bool,
    sessions: usize,
    has_non_sandbox_machine: bool,
    has_non_loopback_addr: bool,
    has_relay: bool,
}

impl SandboxGrantShape {
    pub(super) fn capture(trust: &Trust, key: &PublicKey) -> Self {
        let machine = trust.machine(key);
        Self {
            has_device: trust.device(key).is_some(),
            has_member: trust.member(key).is_some(),
            sessions: trust.member(key).map_or(0, |m| m.sessions.len()),
            has_non_sandbox_machine: machine.is_some_and(|m| !m.is_sandbox),
            has_non_loopback_addr: machine.is_some_and(|m| m.addresses.iter().any(|a| !a.starts_with("127.0.0.1:"))),
            has_relay: machine.is_some_and(|m| m.known_relay().is_some()),
        }
    }

    pub(super) fn reject_additions(self, trust: &Trust, key: &PublicKey) -> Result<()> {
        let now = Self::capture(trust, key);
        if self.added_host_grant(now) {
            bail!("sandbox machine keys cannot be trusted as host devices or session members");
        }
        if self.added_disallowed_machine_route(now) {
            bail!("sandbox machine keys cannot be added as ordinary machines or given non-loopback or relay routes");
        }
        Ok(())
    }

    fn added_host_grant(self, now: Self) -> bool {
        (now.has_device && !self.has_device) || (now.has_member && !self.has_member) || now.sessions > self.sessions
    }

    fn added_disallowed_machine_route(self, now: Self) -> bool {
        (now.has_non_sandbox_machine && !self.has_non_sandbox_machine)
            || (now.has_non_loopback_addr && !self.has_non_loopback_addr)
            || (now.has_relay && !self.has_relay)
    }
}
