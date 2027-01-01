//! Sandbox guest proof-of-possession QUIC verification, persisted identity
//! checks, and collision-checked `trust.json` enrollment and cleanup.

use super::AuthenticatedEndpoint;
use crate::Daemon;
use crate::identity;
use anyhow::{Result, bail};
use bytes::Bytes;
use std::sync::Arc;
use std::time::{Duration, Instant};
use yori_net::quic::{ALPN_1, DialError, Dialer, Ended, Timers};
use yori_net::tls::Expect;
use yori_net::{DeviceKey, PublicKey};
use yori_proto::{self as proto, m1};
use yori_sandbox::{
    ActiveState, IdentityLoad, LifecycleIntent, PersistedSandboxIdentity, SandboxConfig, SandboxEndpoint,
    SandboxManager, SandboxPaths, SandboxPhase,
};

#[derive(Clone, Copy)]
pub(super) struct EnrollRequest<'a> {
    pub cfg: &'a SandboxConfig,
    pub host_key: &'a DeviceKey,
    pub endpoint: &'a SandboxEndpoint,
    pub expected_existing: Option<PublicKey>,
    pub generation: u64,
    pub allow_legacy_adoption: bool,
}

const QUIC_VERIFY_PATIENCE: Duration = Duration::from_secs(4);
const QUIC_VERIFY_ATTEMPTS: usize = 4;
const QUIC_VERIFY_BACKOFF: Duration = Duration::from_millis(400);

/// Single-attempt QUIC proof-of-possession + major-1 `Hello`/`Welcome(Owner)`
/// check used for live guest revalidation before cloning or on periodic health checks.
pub(super) async fn verify_guest_quic_once(host_key: DeviceKey, udp_addr: &str, expected: PublicKey) -> Result<()> {
    let dialer = Dialer::new(host_key, Timers::default()).patience(QUIC_VERIFY_PATIENCE);
    let addr = udp_addr.to_string();
    match dialer.dial("sandbox", std::slice::from_ref(&addr), Expect::Key(expected), ALPN_1).await {
        Ok(conn) => verify_guest_admission(conn).await,
        Err(DialError::WrongKey(why)) => {
            bail!("sandbox guest failed key proof-of-possession ({why}); refusing to enroll");
        }
        Err(err) => bail!("sandbox guest at {udp_addr} did not complete QUIC key verification: {err}"),
    }
}

/// Prove that the running guest daemon listening at `udp_addr` possesses the
/// private key corresponding to `expected` AND admits this host as an Owner
/// by completing a raw-public-key QUIC handshake pinned to `expected` followed
/// by a major-1 `Hello` / `Welcome` exchange.
pub(super) async fn verify_guest_quic_possession(
    host_key: DeviceKey,
    udp_addr: &str,
    expected: PublicKey,
) -> Result<()> {
    let mut last_err = String::new();
    for attempt in 0..QUIC_VERIFY_ATTEMPTS {
        match verify_guest_quic_once(host_key.clone(), udp_addr, expected).await {
            Ok(()) => return Ok(()),
            Err(err) if is_terminal_quic_verify_error(&err) => return Err(err),
            Err(err) => {
                last_err = err.to_string();
                if attempt + 1 < QUIC_VERIFY_ATTEMPTS {
                    tokio::time::sleep(QUIC_VERIFY_BACKOFF).await;
                }
            }
        }
    }
    bail!("{last_err}")
}

fn is_terminal_quic_verify_error(err: &anyhow::Error) -> bool {
    let msg = err.to_string();
    msg.contains("proof-of-possession") || msg.contains("refused this host key") || msg.contains("instead of Owner")
}

async fn verify_guest_admission(conn: yori_net::quic::Connection) -> Result<()> {
    let res = tokio::time::timeout(QUIC_VERIFY_PATIENCE, async {
        let (send, recv) = conn.open_stream().await?;
        let mut wr = proto::writer(send);
        let mut rd = proto::reader(recv);
        let hello = m1::Hello { name: "sandbox-verify".into(), capabilities: Vec::new() };
        proto::send_frame(&mut wr, Bytes::from(m1::encode_hello(&hello))).await?;
        let frame =
            proto::recv_frame(&mut rd).await?.ok_or_else(|| anyhow::anyhow!("sandbox guest closed before greeting"))?;
        match m1::decode_greeting(&frame)? {
            m1::Greeting::Welcome(w) if w.role == proto::Role::Owner => Ok(()),
            m1::Greeting::Welcome(w) => {
                bail!("sandbox guest granted {:?} instead of Owner; restart sandbox to reseed host key", w.role)
            }
            m1::Greeting::Refused(why) => {
                bail!("sandbox guest refused this host key ({why}); restart sandbox to reseed host key")
            }
        }
    })
    .await;
    let ended = conn.ended();
    conn.close();
    match res {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => match ended {
            Some(Ended::Refused(why)) => {
                bail!("sandbox guest refused this host key ({why}); restart sandbox to reseed host key")
            }
            _ => Err(err),
        },
        Err(_) => bail!("sandbox guest timed out waiting for admission greeting"),
    }
}

impl Daemon {
    pub(super) async fn authenticate_and_enroll(
        &self,
        mgr: &Arc<SandboxManager>,
        req: EnrollRequest<'_>,
    ) -> Result<()> {
        let candidate = self.verify_candidate_key(req).await?;
        self.enroll_verified_candidate(mgr, req, candidate).await
    }

    pub(super) async fn enroll_verified_candidate(
        &self,
        mgr: &Arc<SandboxManager>,
        req: EnrollRequest<'_>,
        candidate: PublicKey,
    ) -> Result<()> {
        let persisted = PersistedSandboxIdentity {
            generation: req.generation,
            public_key: candidate.to_string(),
            fingerprint: candidate.fingerprint().hex(),
        };
        let _one = self.trust.changing.lock().await;
        self.ensure_sandbox_unsealed()?;
        let active = self.validate_active_for_enroll(mgr, req.generation, candidate)?;
        let live_host_key = self.verify_unchanged_host_key(req.host_key)?;
        self.check_key_collision(&candidate, req.expected_existing, req.allow_legacy_adoption)?;
        self.identity.block_sandbox_key(Some(candidate));
        self.reshare();
        self.sandbox.state.lock().unwrap().legacy_sandbox_key = Some(candidate);
        self.sandbox
            .commit_disk_if_unsealed(|| active.save_identity(mgr.paths(), &persisted).map_err(anyhow::Error::from))?;
        self.commit_sandbox_trust_locked(candidate, &req.cfg.name, &req.endpoint.udp_addr).await?;
        let auth = AuthenticatedEndpoint {
            generation: req.generation,
            host_key: live_host_key,
            public_key: candidate,
            udp_addr: req.endpoint.udp_addr.clone(),
        };
        self.record_enrolled_sandbox(mgr, active, auth)
    }

    fn validate_active_for_enroll(
        &self,
        mgr: &SandboxManager,
        generation: u64,
        candidate: PublicKey,
    ) -> Result<ActiveState> {
        let active = mgr.inspect_active_state().map_err(anyhow::Error::from)?;
        if active.active_generation.unwrap_or(1) != generation {
            bail!("sandbox generation changed during authentication");
        }
        if matches!(active.intent, Some(LifecycleIntent::Resetting { .. })) {
            bail!("sandbox reset is pending; refusing to enroll");
        }
        check_existing_disk_identity(&active, mgr.paths())?;
        if let Some(existing) = persisted_key(&active, mgr.paths())?
            && existing != candidate
        {
            self.record_auth_failure(
                SandboxPhase::IdentityMismatch,
                "sandbox guest key changed from persisted identity; use Reset disk".into(),
            );
            bail!("sandbox guest key changed from persisted identity; use Reset disk");
        }
        Ok(active)
    }

    fn verify_unchanged_host_key(&self, expected: &DeviceKey) -> Result<PublicKey> {
        let live = self.identity.device_key().map_err(|why| anyhow::anyhow!("host key unavailable: {why}"))?.public();
        if live != expected.public() {
            bail!("host device key rotated during sandbox verification; retry start");
        }
        Ok(live)
    }

    pub(super) fn record_enrolled_sandbox(
        &self,
        mgr: &Arc<SandboxManager>,
        mut active: ActiveState,
        auth: AuthenticatedEndpoint,
    ) -> Result<()> {
        active.intent = None;
        active.enrolled_public_key = Some(auth.public_key.to_string());
        self.sandbox.commit_disk_if_unsealed(|| {
            mgr.save_active_state(&active).map_err(anyhow::Error::from)?;
            self.identity.block_sandbox_key(Some(auth.public_key));
            let mut s = self.sandbox.state.lock().unwrap();
            s.authenticated = Some(auth);
            s.last_live_verified = Some(Instant::now());
            s.auth_failure = None;
            s.lifecycle_rev += 1;
            Ok(())
        })
    }

    pub(super) async fn verify_candidate_key(&self, req: EnrollRequest<'_>) -> Result<PublicKey> {
        let candidate = yori_sandbox::parse_public_key(&req.endpoint.public_key)
            .map_err(|e| anyhow::anyhow!("guest reported an invalid Ed25519 key: {e}"))?;
        if req.expected_existing.is_some_and(|expected| candidate != expected) {
            bail!("sandbox guest key changed from persisted identity; use Reset disk");
        }
        if candidate == req.host_key.public() {
            bail!("refusing to enroll sandbox claiming this host's own device key");
        }
        verify_guest_quic_possession(req.host_key.clone(), &req.endpoint.udp_addr, candidate).await?;
        Ok(candidate)
    }

    pub(super) fn check_key_collision(
        &self,
        candidate: &PublicKey,
        expected_existing: Option<PublicKey>,
        allow_legacy_adoption: bool,
    ) -> Result<()> {
        if self.identity.key_info().is_ok_and(|k| k.key == *candidate.as_bytes()) {
            bail!("sandbox key collides with this host's own device key");
        }
        self.store(|t| {
            if t.device(candidate).is_some() || t.member(candidate).is_some() {
                bail!("sandbox key collides with an existing trusted device or member");
            }
            if let Some(existing) = t.machine(candidate)
                && !machine_key_allowed(
                    existing.is_sandbox,
                    &existing.addresses,
                    expected_existing == Some(*candidate),
                    allow_legacy_adoption,
                )
            {
                bail!("sandbox key collides with an existing dialed machine");
            }
            Ok(())
        })?
    }

    pub(super) async fn commit_sandbox_trust_locked(&self, candidate: PublicKey, name: &str, addr: &str) -> Result<()> {
        let name = name.to_string();
        let addr = addr.to_string();
        self.write_trust(move |t| {
            t.set_sandbox_machine(candidate, &name, &addr, identity::now())?;
            Ok(())
        })
        .await
    }

    pub(super) async fn ensure_no_host_grants_for_reset(&self, keys: &[PublicKey]) -> Result<()> {
        if keys.is_empty() {
            return Ok(());
        }
        let _one = self.trust.changing.lock().await;
        self.ensure_sandbox_unsealed()?;
        self.store(|t| {
            for key in keys {
                check_no_conflicting_host_grant(t, key)?;
                check_no_mixed_legacy_sandbox_entry(t, key, self.sandbox_tracks_legacy_key(key))?;
            }
            Ok(())
        })?
    }

    pub(super) async fn forget_sandbox_machine(&self, key: PublicKey, allow_legacy_loopback: bool) -> Result<()> {
        let _one = self.trust.changing.lock().await;
        self.ensure_sandbox_unsealed()?;
        let legacy_tracked = self.sandbox_tracks_legacy_key(&key);
        let removable = self.store(|t| -> Result<bool> {
            check_no_conflicting_host_grant(t, &key)?;
            check_no_mixed_legacy_sandbox_entry(t, &key, legacy_tracked)?;
            Ok(t.machine(&key)
                .is_some_and(|m| m.is_sandbox || (allow_legacy_loopback && is_loopback_only(&m.addresses))))
        })??;
        if !removable {
            return Ok(());
        }
        self.write_trust(move |t| {
            let _ = t.remove_machine(&key);
            Ok(())
        })
        .await
    }

    pub(crate) fn sandbox_tracks_legacy_key(&self, key: &PublicKey) -> bool {
        self.sandbox.state.lock().unwrap().legacy_sandbox_key.as_ref() == Some(key)
    }

    pub(crate) fn is_managed_sandbox_entry(&self, m: &yori_net::trust::Machine) -> bool {
        m.is_sandbox || (self.sandbox_tracks_legacy_key(&m.key) && is_loopback_only(&m.addresses))
    }

    pub(crate) fn sandbox_tracks_key(&self, key: &PublicKey) -> bool {
        let s = self.sandbox.state.lock().unwrap();
        let key_str = key.to_string();
        if s.authenticated.as_ref().is_some_and(|a| &a.public_key == key)
            || s.active.enrolled_public_key.as_deref() == Some(key_str.as_str())
            || s.verified.as_ref().is_some_and(|(pk, _)| pk == &key_str)
        {
            return true;
        }
        s.manager.as_ref().is_some_and(
            |m| matches!(s.active.load_identity(m.paths()), IdentityLoad::Valid(id) if id.public_key == key_str),
        )
    }

    pub(crate) fn invalidate_sandbox_auth_for_key(&self, key: &PublicKey) {
        self.clear_sandbox_auth_and_machine_collision(key);
    }

    /// Clear cached sandbox authentication immediately on host key rotation (`yori key --new`).
    pub(crate) fn invalidate_all_sandbox_auth(&self) {
        let changed = {
            let mut s = self.sandbox.state.lock().unwrap();
            let had_state = s.authenticated.is_some()
                || s.auth_failed_endpoint.is_some()
                || s.auth_retry_after.is_some()
                || s.live.phase == SandboxPhase::Running;
            (s.authenticated, s.auth_failure, s.auth_failed_endpoint, s.auth_retry_after) = (None, None, None, None);
            if s.live.phase == SandboxPhase::Running {
                s.live.phase = SandboxPhase::Authenticating;
                s.live.detail = Some("host device key changed; restart sandbox to reseed".into());
                s.verified = None;
            }
            if had_state {
                s.lifecycle_rev += 1;
            }
            had_state
        };
        if changed {
            self.sandbox.tell();
        }
    }
}

fn check_no_conflicting_host_grant(t: &yori_net::Trust, key: &PublicKey) -> Result<()> {
    if t.device(key).is_some() || t.member(key).is_some() {
        let hex = key.fingerprint().hex();
        bail!("sandbox key {hex} still has a host grant; remove it first with `yori trust rm {hex}` before resetting");
    }
    Ok(())
}

fn check_no_mixed_legacy_sandbox_entry(t: &yori_net::Trust, key: &PublicKey, legacy_tracked: bool) -> Result<()> {
    let Some(m) = t.machine(key) else { return Ok(()) };
    if !m.is_sandbox
        && !is_loopback_only(&m.addresses)
        && (legacy_tracked || m.addresses.iter().any(|a| a.starts_with("127.0.0.1:")))
    {
        let hex = key.fingerprint().hex();
        bail!(
            "legacy sandbox key {hex} has non-loopback routes; remove it with `yori machines rm {hex}` before resetting"
        );
    }
    Ok(())
}

fn machine_key_allowed(is_sandbox: bool, addresses: &[String], matches_expected: bool, allow_legacy: bool) -> bool {
    matches_expected && (is_sandbox || (allow_legacy && is_loopback_only(addresses)))
}
pub(super) fn is_loopback_only(addresses: &[String]) -> bool {
    !addresses.is_empty() && addresses.iter().all(|a| a.starts_with("127.0.0.1:"))
}
pub(super) fn persisted_key(active: &ActiveState, paths: &SandboxPaths) -> Result<Option<PublicKey>> {
    match active.load_identity(paths) {
        IdentityLoad::Missing => Ok(None),
        IdentityLoad::Valid(id) => Ok(Some(yori_sandbox::parse_public_key(&id.public_key)?)),
        IdentityLoad::Corrupt(why) => bail!("corrupt sandbox identity ({why}); use Reset disk"),
    }
}
pub(super) fn check_existing_disk_identity(active: &ActiveState, paths: &SandboxPaths) -> Result<()> {
    let Some(dir) = active.active_dir(paths) else { return Ok(()) };
    if !SandboxPaths::disk_image_in(&dir).is_file() {
        if active.enrolled_public_key.is_some() || active.legacy_dir.is_some() {
            bail!("sandbox disk for existing generation is missing; run Reset disk to recreate safely");
        }
        return Ok(());
    }
    let fresh = active.enrolled_public_key.is_none()
        && matches!(
            active.intent,
            Some(LifecycleIntent::Starting { generation, fresh_generation: true })
            if active.active_generation == Some(generation)
        );
    if fresh {
        return Ok(());
    }
    match active.load_identity(paths) {
        IdentityLoad::Valid(_) => Ok(()),
        IdentityLoad::Missing => bail!("sandbox disk exists without identity.json; use Reset disk to recreate safely"),
        IdentityLoad::Corrupt(why) => bail!("corrupt sandbox identity ({why}); use Reset disk"),
    }
}
