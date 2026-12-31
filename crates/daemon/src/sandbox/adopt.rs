//! Background authentication of an adopted running sandbox supervisor.
//!
//! Runs QUIC proof-of-possession without holding `worker_lock` so explicit
//! user recovery actions (`Stop`, `Restart`, `ResetDisk`) can preempt slow
//! unreachable-guest retries immediately, acquiring `worker_lock` only to
//! revalidate and commit enrollment.

use super::trust::{EnrollRequest, check_existing_disk_identity, persisted_key};
use crate::Daemon;
use std::sync::Arc;
use std::time::{Duration, Instant};
use yori_sandbox::{LifecycleIntent, SandboxEndpoint, SandboxPhase};

const ADOPTED_AUTH_RETRY_BACKOFF: Duration = Duration::from_secs(5);

impl Daemon {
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
        if self.ensure_sandbox_unsealed().is_err() || !self.still_needs_adopted_auth(generation, &ep_key) {
            return;
        }
        self.run_adopted_auth(generation, endpoint, ep_key).await;
    }

    fn still_needs_adopted_auth(&self, generation: u64, ep_key: &str) -> bool {
        let s = self.sandbox.state.lock().unwrap();
        let current_ep =
            s.live.endpoint.as_ref().is_some_and(|ep| super::observer::endpoint_auth_key(generation, ep) == ep_key);
        !s.busy
            && current_ep
            && s.live.phase == SandboxPhase::Authenticating
            && s.authenticated.is_none()
            && s.auth_failed_endpoint.as_deref() != Some(ep_key)
    }

    async fn run_adopted_auth(&self, generation: u64, endpoint: SandboxEndpoint, ep_key: String) {
        let Some(ctx) = self.prepare_adopted_auth(generation, &ep_key) else { return };
        let target = AdoptedTarget { generation, ep_key: &ep_key, expected_rev: ctx.lifecycle_rev };
        let req = EnrollRequest {
            cfg: &ctx.cfg,
            host_key: &ctx.host_key,
            endpoint: &endpoint,
            expected_existing: ctx.expected_existing,
            generation,
            allow_legacy_adoption: ctx.allow_legacy,
        };
        let candidate = match self.verify_candidate_key(req).await {
            Ok(c) => c,
            Err(err) => {
                self.handle_adopted_auth_error(target, err).await;
                return;
            }
        };
        self.commit_adopted_auth(&ctx.mgr, req, candidate, target).await;
    }

    fn prepare_adopted_auth(&self, generation: u64, ep_key: &str) -> Option<AdoptedAuthContext> {
        let mgr = self.sandbox_manager().ok()?;
        let (cfg, lifecycle_rev) = {
            let s = self.sandbox.state.lock().unwrap();
            (s.config.clone(), s.lifecycle_rev)
        };
        let active = mgr.inspect_active_state().ok()?;
        if active.active_generation.unwrap_or(1) != generation
            || matches!(active.intent, Some(LifecycleIntent::Resetting { .. }))
        {
            return None;
        }
        let target = AdoptedTarget { generation, ep_key, expected_rev: lifecycle_rev };
        if let Err(why) = check_existing_disk_identity(&active, mgr.paths()) {
            self.record_adopted_auth_failure(target, SandboxPhase::IdentityMismatch, why.to_string());
            return None;
        }
        let host_key = self.identity.device_key().ok()?;
        let expected_existing = match persisted_key(&active, mgr.paths()) {
            Ok(k) => k,
            Err(why) => {
                self.record_adopted_auth_failure(target, SandboxPhase::IdentityMismatch, why.to_string());
                return None;
            }
        };
        Some(AdoptedAuthContext {
            mgr,
            cfg,
            host_key,
            expected_existing,
            allow_legacy: active.legacy_dir.is_some(),
            lifecycle_rev,
        })
    }

    async fn commit_adopted_auth(
        &self,
        mgr: &Arc<yori_sandbox::SandboxManager>,
        req: EnrollRequest<'_>,
        candidate: yori_net::PublicKey,
        target: AdoptedTarget<'_>,
    ) {
        let _guard = self.sandbox.worker_lock.lock().await;
        if self.ensure_sandbox_unsealed().is_err() || !self.adopted_auth_still_current(target) {
            return;
        }
        if let Err(err) = self.enroll_verified_candidate(mgr, req, candidate).await {
            self.apply_adopted_auth_error_locked(target, err);
        } else {
            self.sandbox.state.lock().unwrap().auth_retry_after = None;
            let _ = self.refresh_sandbox_snapshot(mgr).await;
            self.sandbox.tell();
        }
    }

    fn adopted_auth_still_current(&self, target: AdoptedTarget<'_>) -> bool {
        let s = self.sandbox.state.lock().unwrap();
        let current_ep = s
            .live
            .endpoint
            .as_ref()
            .is_some_and(|ep| super::observer::endpoint_auth_key(target.generation, ep) == target.ep_key);
        !s.busy
            && s.lifecycle_rev == target.expected_rev
            && current_ep
            && s.live.phase == SandboxPhase::Authenticating
            && s.authenticated.is_none()
            && s.auth_failed_endpoint.as_deref() != Some(target.ep_key)
    }

    async fn handle_adopted_auth_error(&self, target: AdoptedTarget<'_>, err: anyhow::Error) {
        let _guard = self.sandbox.worker_lock.lock().await;
        if self.ensure_sandbox_unsealed().is_err() {
            return;
        }
        self.apply_adopted_auth_error_locked(target, err);
    }

    fn apply_adopted_auth_error_locked(&self, target: AdoptedTarget<'_>, err: anyhow::Error) {
        if !self.adopted_auth_still_current(target) {
            return;
        }
        let msg = format!("{err:#}");
        if is_permanent_identity_conflict(&msg) {
            self.record_adopted_auth_failure(target, SandboxPhase::IdentityMismatch, msg);
        } else {
            let mut s = self.sandbox.state.lock().unwrap();
            s.auth_retry_after = Some(Instant::now() + ADOPTED_AUTH_RETRY_BACKOFF);
            s.live.detail = Some(format!("retrying sandbox verification: {msg}"));
            drop(s);
            self.sandbox.tell();
        }
    }

    fn record_adopted_auth_failure(&self, target: AdoptedTarget<'_>, phase: SandboxPhase, detail: String) {
        if !self.adopted_auth_still_current(target) {
            return;
        }
        self.sandbox.state.lock().unwrap().auth_failed_endpoint = Some(target.ep_key.to_string());
        self.record_auth_failure(phase, detail);
    }

    pub(super) fn authenticated_clone_target(
        &self,
    ) -> anyhow::Result<(super::AuthenticatedEndpoint, yori_sandbox::CloneTarget)> {
        let live_host_key =
            self.identity.device_key().map_err(|why| anyhow::anyhow!("host key unavailable: {why}"))?.public();
        let s = self.sandbox.state.lock().unwrap();
        if s.busy {
            anyhow::bail!("cannot clone while a sandbox lifecycle operation is in progress");
        }
        let auth = s.authenticated.as_ref().ok_or_else(|| {
            anyhow::anyhow!("sandbox identity is not authenticated yet; start sandbox before cloning")
        })?;
        if auth.host_key != live_host_key {
            anyhow::bail!("host device key changed since sandbox authentication; restart sandbox before cloning");
        }
        let target = yori_sandbox::CloneTarget {
            generation: auth.generation,
            public_key: auth.public_key.to_string(),
            udp_addr: auth.udp_addr.clone(),
        };
        Ok((auth.clone(), target))
    }

    pub(super) fn start_detached_clone(&self, conn: &crate::conn::Conn, id: u64, ask: CloneAsk) -> anyhow::Result<()> {
        self.not_handing_over()?;
        self.ensure_sandbox_unsealed()?;
        let guard = self
            .sandbox
            .worker_lock
            .clone()
            .try_lock_owned()
            .map_err(|_| anyhow::anyhow!("a sandbox operation is already in progress"))?;
        let initial = self.authenticated_clone_target()?;
        if ask.expected_generation.is_some_and(|g| g != initial.1.generation)
            || ask.expected_verified_key.as_deref().filter(|k| !k.is_empty()).is_some_and(|k| k != initial.1.public_key)
        {
            anyhow::bail!("sandbox instance changed since clone was requested; refresh and retry");
        }
        let mgr = self.sandbox_manager()?;
        let daemon = self.me.upgrade().ok_or_else(|| anyhow::anyhow!("daemon stopped"))?;
        {
            let mut s = self.sandbox.state.lock().unwrap();
            s.busy = true;
            s.lifecycle_rev += 1;
        }
        self.sandbox.tell();
        let conn = conn.clone();
        let job = DetachedCloneJob { guard, mgr, initial, host_path: ask.host_path, project_name: ask.project_name };
        tokio::spawn(async move {
            let reply = daemon.run_detached_clone(job).await;
            let msg = match reply {
                Ok(out) => yori_proto::ServerMsg::Sandbox {
                    id,
                    reply: yori_proto::sandbox::Reply::Cloned { guest_path: out.guest_path, method: out.method },
                },
                Err(err) => conn.refused(Some(id), &err),
            };
            let _ = conn.out.send((0, msg)).await;
        });
        Ok(())
    }

    pub(super) async fn run_detached_clone(&self, job: DetachedCloneJob) -> anyhow::Result<yori_sandbox::CloneOutcome> {
        let _guard = job.guard;
        let _busy = CloneBusyGuard { daemon: self };
        let (auth_expected, target) = self.revalidate_clone_target_while_busy(&job.initial).await?;
        let me = self.me.clone();
        tokio::task::spawn_blocking(move || {
            let verify_and_handoff = move |handoff: &mut dyn FnMut() -> Result<(), yori_sandbox::SandboxError>| {
                verify_clone_host_auth(&me, &auth_expected, handoff)
            };
            verify_and_handoff(&mut || Ok(())).map_err(anyhow::Error::from)?;
            job.mgr
                .clone_project_checked(
                    std::path::Path::new(&job.host_path),
                    job.project_name.as_deref(),
                    &target,
                    &verify_and_handoff,
                )
                .map_err(anyhow::Error::from)
        })
        .await?
    }

    async fn revalidate_clone_target_while_busy(
        &self,
        initial: &(super::AuthenticatedEndpoint, yori_sandbox::CloneTarget),
    ) -> anyhow::Result<(super::AuthenticatedEndpoint, yori_sandbox::CloneTarget)> {
        self.not_handing_over()?;
        self.ensure_sandbox_unsealed()?;
        let live_host_key =
            self.identity.device_key().map_err(|why| anyhow::anyhow!("host key unavailable: {why}"))?.public();
        let current = {
            let s = self.sandbox.state.lock().unwrap();
            let auth = s.authenticated.as_ref().ok_or_else(|| {
                anyhow::anyhow!("sandbox identity is not authenticated yet; start sandbox before cloning")
            })?;
            if auth.host_key != live_host_key {
                anyhow::bail!("host device key changed since sandbox authentication; restart sandbox before cloning");
            }
            let target = yori_sandbox::CloneTarget {
                generation: auth.generation,
                public_key: auth.public_key.to_string(),
                udp_addr: auth.udp_addr.clone(),
            };
            (auth.clone(), target)
        };
        if current != *initial {
            anyhow::bail!("sandbox endpoint changed while waiting to clone; retry");
        }
        let host_key = self.identity.device_key().map_err(|why| anyhow::anyhow!("host key unavailable: {why}"))?;
        if let Err(err) =
            super::trust::verify_guest_quic_once(host_key, &current.1.udp_addr, current.0.public_key).await
        {
            self.invalidate_stale_guest_auth(&current.0, &err);
            return Err(err);
        }
        self.sandbox.state.lock().unwrap().last_live_verified = Some(Instant::now());
        Ok(current)
    }
}

struct CloneBusyGuard<'a> {
    daemon: &'a Daemon,
}
impl Drop for CloneBusyGuard<'_> {
    fn drop(&mut self) {
        let mut s = self.daemon.sandbox.state.lock().unwrap();
        s.busy = false;
        s.lifecycle_rev += 1;
        drop(s);
        self.daemon.sandbox.tell();
        self.daemon.ensure_supervisor_observer();
    }
}

pub(super) struct CloneAsk {
    pub host_path: String,
    pub project_name: Option<String>,
    pub expected_generation: Option<u64>,
    pub expected_verified_key: Option<String>,
}

pub(super) struct DetachedCloneJob {
    pub guard: tokio::sync::OwnedMutexGuard<()>,
    pub mgr: Arc<yori_sandbox::SandboxManager>,
    pub initial: (super::AuthenticatedEndpoint, yori_sandbox::CloneTarget),
    pub host_path: String,
    pub project_name: Option<String>,
}

pub(super) fn verify_clone_host_auth(
    me: &std::sync::Weak<Daemon>,
    expected: &super::AuthenticatedEndpoint,
    handoff: &mut dyn FnMut() -> std::result::Result<(), yori_sandbox::SandboxError>,
) -> std::result::Result<(), yori_sandbox::SandboxError> {
    let Some(d) = me.upgrade() else {
        return Err(yori_sandbox::SandboxError::HelperFailed("daemon stopped".into()));
    };
    let live_key = check_host_key_and_auth(&d, expected)?;
    // Re-prove live guest key possession and Owner admission, then hold
    // `trust.changing` across the final authorization check AND transfer handoff
    // so concurrent `yori key --new` cannot race in between.
    let rt = tokio::runtime::Handle::current();
    if let Err(err) =
        rt.block_on(super::trust::verify_guest_quic_once(live_key, &expected.udp_addr, expected.public_key))
    {
        d.invalidate_stale_guest_auth(expected, &err);
        return Err(yori_sandbox::SandboxError::Config(format!("sandbox guest failed live re-verification: {err:#}")));
    }
    let _trust_guard = rt.block_on(d.trust.changing.lock());
    check_host_key_and_auth(&d, expected)?;
    handoff()
}

fn check_host_key_and_auth(
    d: &Daemon,
    expected: &super::AuthenticatedEndpoint,
) -> std::result::Result<yori_net::DeviceKey, yori_sandbox::SandboxError> {
    if d.sandbox.is_sealed() {
        return Err(yori_sandbox::SandboxError::HelperFailed("the daemon is restarting; try again in a moment".into()));
    }
    let live_key = d
        .identity
        .device_key()
        .map_err(|e| yori_sandbox::SandboxError::Config(format!("host key unavailable: {e}")))?;
    let still_authed = d.sandbox.state.lock().unwrap().authenticated.as_ref() == Some(expected);
    if live_key.public() != expected.host_key || !still_authed {
        return Err(yori_sandbox::SandboxError::Config(
            "host device key or sandbox authentication changed before transfer; aborting clone".into(),
        ));
    }
    Ok(live_key)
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

#[derive(Clone, Copy)]
struct AdoptedTarget<'a> {
    generation: u64,
    ep_key: &'a str,
    expected_rev: u64,
}

struct AdoptedAuthContext {
    mgr: Arc<yori_sandbox::SandboxManager>,
    cfg: yori_sandbox::SandboxConfig,
    host_key: yori_net::DeviceKey,
    expected_existing: Option<yori_net::PublicKey>,
    allow_legacy: bool,
    lifecycle_rev: u64,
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
