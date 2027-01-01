//! In-memory sandbox-key grant guard enforced inside [`super::Identity::change`].

use anyhow::{Result, bail};
use yori_net::{PublicKey, Trust};

/// Snapshot of host-side grants currently held by a sandbox key before a trust mutation.
#[derive(Clone, Copy)]
pub(super) struct SandboxGrantShape {
    has_device: bool,
    has_member: bool,
    sessions: usize,
}

impl SandboxGrantShape {
    pub(super) fn capture(trust: &Trust, key: &PublicKey) -> Self {
        Self {
            has_device: trust.device(key).is_some(),
            has_member: trust.member(key).is_some(),
            sessions: trust.member(key).map_or(0, |m| m.sessions.len()),
        }
    }

    pub(super) fn reject_additions(self, trust: &Trust, key: &PublicKey) -> Result<()> {
        let now = Self::capture(trust, key);
        if (now.has_device && !self.has_device) || (now.has_member && !self.has_member) || now.sessions > self.sessions
        {
            bail!("sandbox machine keys cannot be trusted as host devices or session members");
        }
        Ok(())
    }
}
