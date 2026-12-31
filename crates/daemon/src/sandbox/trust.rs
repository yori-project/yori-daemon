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
const ADOPTED_AUTH_RETRY_BACKOFF: Duration = Duration::from_secs(5);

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
        let persisted = PersistedSandboxIdentity {
            generation: req.generation,
            public_key: candidate.to_string(),
            fingerprint: candidate.fingerprint().hex(),
        };
        let _one = self.trust.changing.lock().await;
        self.ensure_sandbox_unsealed()?;
        let active = mgr.active_state().map_err(anyhow::Error::from)?;
        if active.active_generation.unwrap_or(1) != req.generation {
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
        let live_host_key = self.verify_unchanged_host_key(req.host_key)?;
        self.check_key_collision(&candidate, req.expected_existing, req.allow_legacy_adoption)?;
        active.save_identity(mgr.paths(), &persisted).map_err(anyhow::Error::from)?;
        self.commit_sandbox_trust_locked(candidate, &req.cfg.name, &req.endpoint.udp_addr).await?;
        let auth = AuthenticatedEndpoint {
            generation: req.generation,
            host_key: live_host_key,
            public_key: candidate,
            udp_addr: req.endpoint.udp_addr.clone(),
        };
        self.record_enrolled_sandbox(mgr, active, auth)
    }

    fn verify_unchanged_host_key(&self, expected: &DeviceKey) -> Result<PublicKey> {
        let live = self.identity.device_key().map_err(|why| anyhow::anyhow!("host key unavailable: {why}"))?.public();
        if live != expected.public() {
            bail!("host device key rotated during sandbox verification; retry start");
        }
        Ok(live)
    }

    fn record_enrolled_sandbox(
        &self,
        mgr: &Arc<SandboxManager>,
        mut active: ActiveState,
        auth: AuthenticatedEndpoint,
    ) -> Result<()> {
        active.intent = None;
        active.enrolled_public_key = Some(auth.public_key.to_string());
        mgr.save_active_state(&active).map_err(anyhow::Error::from)?;
        let mut s = self.sandbox.state.lock().unwrap();
        s.authenticated = Some(auth);
        s.last_live_verified = Some(Instant::now());
        s.auth_failure = None;
        s.lifecycle_rev += 1;
        Ok(())
    }

    async fn verify_candidate_key(&self, req: EnrollRequest<'_>) -> Result<PublicKey> {
        let candidate = yori_sandbox::parse_public_key(&req.endpoint.public_key)
            .map_err(|e| anyhow::anyhow!("guest reported an invalid Ed25519 key: {e}"))?;
        if req.expected_existing.is_some_and(|expected| candidate != expected) {
            self.record_auth_failure(
                SandboxPhase::IdentityMismatch,
                "sandbox guest key changed from persisted identity; use Reset disk".into(),
            );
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

    pub(super) async fn forget_sandbox_machine(&self, key: PublicKey, allow_legacy_loopback: bool) -> Result<()> {
        let _one = self.trust.changing.lock().await;
        self.ensure_sandbox_unsealed()?;
        let removable = self.store(|t| {
            t.machine(&key).is_some_and(|m| m.is_sandbox || (allow_legacy_loopback && is_loopback_only(&m.addresses)))
        })?;
        if !removable {
            return Ok(());
        }
        self.write_trust(move |t| {
            let _ = t.remove_machine(&key);
            Ok(())
        })
        .await
    }

    /// Authenticate a running supervisor adopted on daemon startup/refresh
    /// before ever publishing `Phase::Running`. Coalesced per endpoint so
    /// periodic observer ticks never pile up duplicate verification attempts.
    pub(super) async fn authenticate_adopted_running(
        self: Arc<Self>,
        generation: u64,
        endpoint: SandboxEndpoint,
        ep_key: String,
    ) {
        let _in_flight = AuthInFlightGuard { daemon: self.clone(), ep_key: ep_key.clone() };
        let _guard = self.sandbox.worker_lock.lock().await;
        if self.ensure_sandbox_unsealed().is_err() || !self.still_needs_adopted_auth(generation, &ep_key) {
            return;
        }
        self.run_adopted_auth_locked(generation, endpoint, ep_key).await;
    }

    fn still_needs_adopted_auth(&self, generation: u64, ep_key: &str) -> bool {
        let s = self.sandbox.state.lock().unwrap();
        let current_ep =
            s.live.endpoint.as_ref().is_some_and(|ep| super::observer::endpoint_auth_key(generation, ep) == ep_key);
        current_ep
            && s.live.phase == SandboxPhase::Authenticating
            && s.authenticated.is_none()
            && s.auth_failed_endpoint.as_deref() != Some(ep_key)
    }

    async fn run_adopted_auth_locked(&self, generation: u64, endpoint: SandboxEndpoint, ep_key: String) {
        let Ok(mgr) = self.sandbox_manager() else { return };
        let cfg = self.sandbox.state.lock().unwrap().config.clone();
        let Ok(active) = mgr.active_state() else { return };
        if active.active_generation.unwrap_or(1) != generation
            || matches!(active.intent, Some(LifecycleIntent::Resetting { .. }))
        {
            return;
        }
        if let Err(why) = check_existing_disk_identity(&active, mgr.paths()) {
            self.record_adopted_auth_failure(ep_key, SandboxPhase::IdentityMismatch, why.to_string());
            return;
        }
        let Ok(host_key) = self.identity.device_key() else { return };
        let expected_existing = match persisted_key(&active, mgr.paths()) {
            Ok(k) => k,
            Err(why) => {
                self.record_adopted_auth_failure(ep_key, SandboxPhase::IdentityMismatch, why.to_string());
                return;
            }
        };
        let req = EnrollRequest {
            cfg: &cfg,
            host_key: &host_key,
            endpoint: &endpoint,
            expected_existing,
            generation,
            allow_legacy_adoption: active.legacy_dir.is_some(),
        };
        if let Err(err) = self.authenticate_and_enroll(&mgr, req).await {
            let msg = format!("{err:#}");
            if is_permanent_identity_conflict(&msg) {
                self.record_adopted_auth_failure(ep_key, SandboxPhase::IdentityMismatch, msg);
            } else {
                let mut s = self.sandbox.state.lock().unwrap();
                s.auth_retry_after = Some(Instant::now() + ADOPTED_AUTH_RETRY_BACKOFF);
                s.live.detail = Some(format!("retrying sandbox verification: {msg}"));
                drop(s);
                self.sandbox.tell();
            }
        } else {
            self.sandbox.state.lock().unwrap().auth_retry_after = None;
            let _ = self.refresh_sandbox_snapshot(&mgr).await;
            self.sandbox.tell();
        }
    }

    fn record_adopted_auth_failure(&self, ep_key: String, phase: SandboxPhase, detail: String) {
        self.sandbox.state.lock().unwrap().auth_failed_endpoint = Some(ep_key);
        self.record_auth_failure(phase, detail);
    }
}

fn is_permanent_identity_conflict(msg: &str) -> bool {
    msg.contains("guest key changed")
        || msg.contains("failed key proof-of-possession")
        || msg.contains("collides with")
        || msg.contains("host's own device key")
        || msg.contains("corrupt sandbox identity")
        || msg.contains("without a verified identity.json")
        || msg.contains("reset is pending")
}

struct AuthInFlightGuard {
    daemon: Arc<Daemon>,
    ep_key: String,
}

impl Drop for AuthInFlightGuard {
    fn drop(&mut self) {
        let mut s = self.daemon.sandbox.state.lock().unwrap();
        if s.auth_in_flight.as_deref() == Some(self.ep_key.as_str()) {
            s.auth_in_flight = None;
        }
    }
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
        if active.enrolled_public_key.is_some() {
            bail!("sandbox disk for enrolled generation is missing; run Reset disk to recreate safely");
        }
        return Ok(());
    }
    let fresh_first_boot = active.enrolled_public_key.is_none()
        && matches!(
            active.intent,
            Some(LifecycleIntent::Starting { generation, fresh_generation: true })
            if active.active_generation == Some(generation)
        );
    if fresh_first_boot {
        return Ok(());
    }
    match active.load_identity(paths) {
        IdentityLoad::Valid(_) => Ok(()),
        IdentityLoad::Missing => {
            bail!("sandbox disk exists without a verified identity.json; use Reset disk to recreate safely")
        }
        IdentityLoad::Corrupt(why) => bail!("corrupt sandbox identity ({why}); use Reset disk"),
    }
}
