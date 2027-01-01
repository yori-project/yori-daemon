//! Resolution of sandbox trust collisions (host grants and conflicting dialed
//! machines) once the user cleans up `trust.json`.

use super::SandboxRuntime;
use crate::Daemon;
use yori_net::PublicKey;
use yori_sandbox::SandboxPhase;

impl Daemon {
    /// Clear resolved host device/member grant conflicts and allow adoption to retry.
    pub(super) fn clear_resolved_host_grant_conflict(&self) {
        let keys = self.sandbox.state.lock().unwrap().host_grant_warning_keys.clone();
        if keys.is_empty() {
            return;
        }
        let still_conflicting: Vec<_> = keys
            .into_iter()
            .filter(|k| self.store(|t| t.device(k).is_some() || t.member(k).is_some()).unwrap_or(true))
            .collect();
        let mut s = self.sandbox.state.lock().unwrap();
        let prev_probs = s.migration_problems.len();
        s.host_grant_warning_keys = still_conflicting.clone();
        s.migration_problems.retain(|p| {
            !p.contains("host device or session-member")
                || still_conflicting.iter().any(|k| p.contains(&k.fingerprint().hex()))
        });
        let mut changed = s.migration_problems.len() != prev_probs;
        let active_still_conflicting = match failed_endpoint_key(s.auth_failed_endpoint.as_deref()) {
            Some(ep_key) => still_conflicting.iter().any(|k| k.to_string() == ep_key),
            None => !still_conflicting.is_empty(),
        };
        if !active_still_conflicting
            && s.auth_failure
                .as_ref()
                .is_some_and(|(_, m)| m.contains("collides with an existing trusted device or member"))
        {
            (s.auth_failure, s.auth_failed_endpoint, s.auth_retry_after) = (None, None, None);
            if s.live.phase == SandboxPhase::IdentityMismatch {
                s.live.phase = SandboxPhase::Authenticating;
            }
            changed = true;
        }
        if changed {
            s.bump_rev();
        }
    }

    /// Clear a cached host-key adoption error once `device.key` becomes usable again.
    pub(super) fn clear_resolved_host_key_error(&self) {
        let is_key_err = self
            .sandbox
            .state
            .lock()
            .unwrap()
            .auth_failure
            .as_ref()
            .is_some_and(|(p, m)| *p == SandboxPhase::Error && m.starts_with("host device key unavailable"));
        if !is_key_err || self.identity.device_key().is_err() {
            return;
        }
        let mut s = self.sandbox.state.lock().unwrap();
        (s.auth_failure, s.auth_failed_endpoint, s.auth_retry_after) = (None, None, None);
        if s.live.phase == SandboxPhase::Error {
            s.live.phase = SandboxPhase::Authenticating;
        }
        s.bump_rev();
    }

    pub(super) fn record_auth_failure(&self, phase: SandboxPhase, detail: String) {
        self.record_auth_failure_for(phase, detail, None);
    }

    pub(super) fn record_auth_failure_for(&self, phase: SandboxPhase, detail: String, ep_key: Option<String>) {
        let mut s = self.sandbox.state.lock().unwrap();
        (s.authenticated, s.last_live_verified, s.verified) = (None, None, None);
        s.auth_failure = Some((phase.clone(), detail.clone()));
        if let Some(k) = ep_key {
            s.auth_failed_endpoint = Some(k);
        }
        if let Some(ep) = s.live.endpoint.as_ref() {
            s.live_policy = Some(yori_sandbox::SandboxLivePolicy::from_endpoint(ep));
        }
        (s.live.phase, s.live.detail, s.live.endpoint) = (phase, Some(detail), None);
        s.bump_lifecycle();
        drop(s);
        self.sandbox.tell();
    }

    pub(super) fn invalidate_sandbox_auth(&self) {
        let mut s = self.sandbox.state.lock().unwrap();
        (s.authenticated, s.last_live_verified) = (None, None);
        s.bump_lifecycle();
    }
}

pub(super) fn is_permanent_identity_conflict(msg: &str) -> bool {
    [
        "guest key changed",
        "invalid Ed25519 key",
        "failed key proof-of-possession",
        "refused this host key",
        "instead of Owner",
        "collides with",
        "host's own device key",
        "corrupt sandbox identity",
        "without a verified identity.json",
        "reset is pending",
    ]
    .iter()
    .any(|m| msg.contains(m))
}

impl Daemon {
    /// Clear cached auth and machine-collision failures after `yori machines rm`
    /// removes a conflicting machine entry, then wake the observer to retry adoption.
    pub(super) fn clear_sandbox_auth_and_machine_collision(&self, key: &PublicKey) {
        let (hex, key_str) = (key.fingerprint().hex(), key.to_string());
        let notify = {
            let mut s = self.sandbox.state.lock().unwrap();
            let mut changed = false;
            if s.authenticated.as_ref().is_some_and(|a| &a.public_key == key) {
                (s.authenticated, changed) = (None, true);
                s.bump_lifecycle();
            }
            let prev_len = s.migration_problems.len();
            s.migration_problems.retain(|p| !(p.contains(&hex) && p.contains("non-loopback addresses")));
            if s.migration_problems.len() != prev_len {
                changed = true;
                s.bump_rev();
            }
            changed |= clear_matching_machine_collision_state(&mut s, key, &key_str);
            changed
        };
        if notify {
            self.sandbox.tell();
            self.ensure_supervisor_observer();
        }
    }

    pub(super) async fn maybe_revalidate_live_guest(&self) {
        let Some((auth, rev, prev_verified)) = self.claim_live_reverify() else { return };
        let _guard = ReverifyGuard(&self.sandbox.state);
        let res = match self.identity.device_key() {
            Ok(host_key) if host_key.public() == auth.host_key => {
                Some(super::trust::verify_guest_quic_once(host_key, &auth.udp_addr, auth.public_key).await)
            }
            Ok(_) => {
                self.invalidate_all_sandbox_auth();
                None
            }
            Err(_) => None,
        };
        self.finish_live_reverify(&auth, rev, prev_verified, res);
    }

    pub(super) fn claim_live_reverify(
        &self,
    ) -> Option<(super::AuthenticatedEndpoint, u64, Option<std::time::Instant>)> {
        let mut s = self.sandbox.state.lock().unwrap();
        let stale = s.last_live_verified.is_none_or(|t| t.elapsed() >= LIVE_REVERIFY_INTERVAL);
        if s.reverify_in_flight || s.busy || s.live.phase != SandboxPhase::Running || !stale {
            return None;
        }
        let auth = s.authenticated.clone()?;
        s.reverify_in_flight = true;
        Some((auth, s.lifecycle_rev, s.last_live_verified))
    }

    pub(super) fn finish_live_reverify(
        &self,
        expected: &super::AuthenticatedEndpoint,
        rev: u64,
        prev_verified: Option<std::time::Instant>,
        res: Option<anyhow::Result<()>>,
    ) {
        let changed = {
            let mut s = self.sandbox.state.lock().unwrap();
            s.reverify_in_flight = false;
            let same = s.authenticated.as_ref() == Some(expected)
                && s.lifecycle_rev == rev
                && s.last_live_verified == prev_verified;
            match (same, res) {
                (true, Some(Ok(()))) => {
                    s.last_live_verified = Some(std::time::Instant::now());
                    false
                }
                (true, Some(Err(err))) => {
                    (s.authenticated, s.last_live_verified, s.verified) = (None, None, None);
                    (s.live.phase, s.live.detail) =
                        (SandboxPhase::Authenticating, Some(format!("sandbox guest re-verification failed: {err:#}")));
                    s.bump_lifecycle();
                    true
                }
                _ => false,
            }
        };
        if changed {
            self.sandbox.tell();
        }
    }

    pub(super) fn invalidate_stale_guest_auth(&self, expected: &super::AuthenticatedEndpoint, err: &anyhow::Error) {
        let changed = {
            let mut s = self.sandbox.state.lock().unwrap();
            if s.authenticated.as_ref() != Some(expected) {
                false
            } else {
                (s.authenticated, s.last_live_verified, s.verified) = (None, None, None);
                (s.live.phase, s.live.detail) =
                    (SandboxPhase::Authenticating, Some(format!("sandbox guest re-verification failed: {err:#}")));
                s.bump_lifecycle();
                true
            }
        };
        if changed {
            self.sandbox.tell();
        }
    }
}

const LIVE_REVERIFY_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15);

struct ReverifyGuard<'a>(&'a std::sync::Mutex<SandboxRuntime>);
impl Drop for ReverifyGuard<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap().reverify_in_flight = false;
    }
}

fn failed_endpoint_key(ep: Option<&str>) -> Option<&str> {
    let (_, key) = ep?.rsplit_once(':')?;
    (!key.is_empty()).then_some(key)
}

fn clear_matching_machine_collision_state(s: &mut SandboxRuntime, key: &PublicKey, key_str: &str) -> bool {
    let matches_collision =
        s.auth_failure.as_ref().is_some_and(|(_, m)| m.contains("collides with an existing dialed machine"))
            && (s.legacy_sandbox_key.as_ref() == Some(key)
                || s.auth_failed_endpoint.as_deref().is_some_and(|ep| ep.ends_with(&format!(":{key_str}")))
                || s.active.enrolled_public_key.as_deref() == Some(key_str));
    if !matches_collision {
        return false;
    }
    (s.auth_failure, s.auth_failed_endpoint, s.auth_retry_after) = (None, None, None);
    if s.live.phase == SandboxPhase::IdentityMismatch {
        s.live.phase = SandboxPhase::Authenticating;
        s.live.detail = Some("conflicting machine entry removed; retrying sandbox verification".into());
    }
    s.bump_lifecycle();
    true
}
