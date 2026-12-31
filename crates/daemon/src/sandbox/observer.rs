//! Live sandbox state refresh, watcher streaming, and background supervisor
//! crash observation while watchers are attached.

use super::SandboxRuntime;
use crate::Daemon;
use crate::conn::Conn;
use crate::task_guard::TaskGuard;
use std::sync::Arc;
use std::time::Duration;
use yori_proto::ServerMsg;
use yori_proto::sandbox::Reply;
use yori_sandbox::{
    ActiveState, IdentityLoad, LifecycleIntent, SandboxConfig, SandboxEndpoint, SandboxManager, SandboxPhase,
    SandboxStatus,
};

const SUPERVISOR_WATCH_INTERVAL: Duration = Duration::from_secs(3);
const LIVE_REVERIFY_INTERVAL: Duration = Duration::from_secs(15);

impl Daemon {
    pub(super) fn watch_sandbox(&self, conn: &Conn) {
        self.sandbox.watchers.lock().unwrap().entry(conn.id).or_insert_with(|| {
            let mut changed = self.sandbox.changed.subscribe();
            let (me, out) = (self.me.clone(), conn.out.clone());
            TaskGuard::spawn(async move {
                while changed.changed().await.is_ok() {
                    let Ok(room) = out.reserve().await else { break };
                    changed.mark_unchanged();
                    let Some(daemon) = me.upgrade() else { break };
                    let snapshot = Box::new(daemon.sandbox_snapshot());
                    room.send((0, ServerMsg::Sandbox { id: 0, reply: Reply::State(snapshot) }));
                }
            })
        });
    }

    /// Poll supervisor health off async threads while watchers are active OR
    /// startup adoption/authentication is still completing, so crashes and
    /// delayed boot adoption are tracked without requiring an attached UI.
    pub(super) fn ensure_supervisor_observer(&self) {
        let mut slot = self.sandbox.observer.lock().unwrap();
        if slot.1.is_some() || !self.observer_should_run() {
            return;
        }
        slot.0 = slot.0.saturating_add(1);
        let my_id = slot.0;
        let me = self.me.clone();
        slot.1 = Some((my_id, TaskGuard::spawn(run_supervisor_observer_loop(me, my_id))));
    }

    fn observer_should_run(&self) -> bool {
        let has_watchers = !self.sandbox.watchers.lock().unwrap().is_empty();
        self.sandbox.state.lock().unwrap().supported && (has_watchers || self.needs_background_adoption())
    }

    fn needs_background_adoption(&self) -> bool {
        needs_background_adoption_state(&self.sandbox.state.lock().unwrap())
    }

    async fn poll_supervisor_once(&self) {
        if self.should_poll_supervisor()
            && let Ok(mgr) = self.sandbox_manager()
        {
            let before = self.sandbox_snapshot();
            self.refresh_sandbox_from(&mgr).await;
            if !super::same_snapshot(&before, &self.sandbox_snapshot()) {
                self.sandbox.tell();
            }
        }
    }

    fn should_poll_supervisor(&self) -> bool {
        let s = self.sandbox.state.lock().unwrap();
        !s.busy
            && matches!(
                s.live.phase,
                SandboxPhase::Running
                    | SandboxPhase::Starting
                    | SandboxPhase::Authenticating
                    | SandboxPhase::Stopping
                    | SandboxPhase::SupervisorUnreachable
            )
    }

    pub(super) async fn refresh_sandbox_from(&self, mgr: &Arc<SandboxManager>) {
        if let Some((generation, ep)) = self.refresh_sandbox_snapshot(mgr).await
            && let Some(me) = self.me.upgrade()
        {
            let ep_key = endpoint_auth_key(generation, &ep);
            let should_spawn = {
                let mut s = self.sandbox.state.lock().unwrap();
                let backing_off = s.auth_retry_after.is_some_and(|until| std::time::Instant::now() < until);
                if backing_off
                    || s.auth_in_flight.as_deref() == Some(ep_key.as_str())
                    || s.auth_failed_endpoint.as_deref() == Some(ep_key.as_str())
                {
                    false
                } else {
                    s.auth_in_flight = Some(ep_key.clone());
                    true
                }
            };
            if should_spawn {
                tokio::spawn(me.authenticate_adopted_running(generation, ep, ep_key));
            }
        } else {
            self.maybe_revalidate_live_guest().await;
        }
    }

    async fn maybe_revalidate_live_guest(&self) {
        let candidate = {
            let s = self.sandbox.state.lock().unwrap();
            let stale = s.last_live_verified.is_none_or(|t| t.elapsed() >= LIVE_REVERIFY_INTERVAL);
            if !s.busy && s.live.phase == SandboxPhase::Running && stale { s.authenticated.clone() } else { None }
        };
        let Some(auth) = candidate else { return };
        let Ok(host_key) = self.identity.device_key() else { return };
        if host_key.public() != auth.host_key {
            self.invalidate_all_sandbox_auth();
            return;
        }
        match super::trust::verify_guest_quic_once(host_key, &auth.udp_addr, auth.public_key).await {
            Ok(()) => self.sandbox.state.lock().unwrap().last_live_verified = Some(std::time::Instant::now()),
            Err(err) => self.invalidate_stale_guest_auth(&auth, &err),
        }
    }

    pub(super) fn invalidate_stale_guest_auth(&self, expected: &super::AuthenticatedEndpoint, err: &anyhow::Error) {
        let changed = {
            let mut s = self.sandbox.state.lock().unwrap();
            if s.authenticated.as_ref() != Some(expected) {
                false
            } else {
                s.authenticated = None;
                s.last_live_verified = None;
                s.verified = None;
                s.live.phase = SandboxPhase::Authenticating;
                s.live.detail = Some(format!("sandbox guest re-verification failed: {err:#}"));
                s.lifecycle_rev += 1;
                true
            }
        };
        if changed {
            self.sandbox.tell();
        }
    }

    pub(super) async fn refresh_sandbox_snapshot(&self, mgr: &Arc<SandboxManager>) -> Option<(u64, SandboxEndpoint)> {
        let (config_rev, lifecycle_rev) = {
            let s = self.sandbox.state.lock().unwrap();
            (s.config_rev, s.lifecycle_rev)
        };
        let m = mgr.clone();
        let loaded = tokio::task::spawn_blocking(move || {
            let (active, recovery_err) = match m.active_state() {
                Ok(a) => (a, None),
                Err(yori_sandbox::SandboxError::RecoveryRequired(why)) => (ActiveState::default(), Some(why)),
                Err(_) => (ActiveState::default(), None),
            };
            let (config, problems) = m.load_config_fast();
            let mut live = m.status();
            if let Some(why) = recovery_err {
                live.phase = SandboxPhase::RecoveryRequired;
                live.detail = Some(why);
                live.endpoint = None;
            }
            let identity = active.load_identity(m.paths());
            LoadedSandboxState { config_rev, lifecycle_rev, active, config, problems, live, identity }
        })
        .await;
        let Ok(loaded) = loaded else { return None };
        let auth_check = self.sandbox.state.lock().unwrap().authenticated.clone();
        let current_host_key = self.identity.device_key().ok().map(|k| k.public());
        let trust_matches_key = auth_check
            .filter(|a| {
                current_host_key == Some(a.host_key)
                    && self.store(|t| t.machine(&a.public_key).is_some_and(|m| m.is_sandbox)).unwrap_or(false)
            })
            .map(|a| a.public_key);
        let has_mounts = !loaded.config.mounts.is_empty();
        let adopt = self.apply_refreshed_state(loaded, current_host_key, trust_matches_key);
        let legacy_key = self.sandbox.state.lock().unwrap().legacy_sandbox_key;
        if legacy_key.is_some_and(|k| self.store(|t| t.device(&k).is_none() && t.member(&k).is_none()).unwrap_or(false))
        {
            self.sandbox
                .state
                .lock()
                .unwrap()
                .migration_problems
                .retain(|p| !p.contains("host device or session-member"));
        }
        if has_mounts {
            self.spawn_mount_diagnostics_probe(mgr.clone());
        }
        adopt
    }

    fn apply_refreshed_state(
        &self,
        loaded: LoadedSandboxState,
        current_host_key: Option<yori_net::PublicKey>,
        trust_matches_key: Option<yori_net::PublicKey>,
    ) -> Option<(u64, SandboxEndpoint)> {
        let LoadedSandboxState { config_rev, lifecycle_rev, active, config, problems, mut live, identity } = loaded;
        let mut s = self.sandbox.state.lock().unwrap();
        if s.config_rev != config_rev || s.lifecycle_rev != lifecycle_rev {
            return None;
        }
        if s.mount_problems_mounts != config.mounts {
            s.mount_problems.clear();
            s.mount_problems_mounts = config.mounts.clone();
        }
        s.config = config;
        s.problems = problems;
        let last_op = active.last_operation.clone().or_else(|| s.active.last_operation.clone());
        let active_gen = active.active_generation.unwrap_or(1);
        s.active = active;
        if s.active.last_operation.is_none() {
            s.active.last_operation = last_op;
        }
        let op_floor = s.active.last_operation.as_ref().map_or(1, |o| o.id + 1).max(s.active.next_operation_id);
        s.next_op_id = s.next_op_id.max(op_floor);

        let trust_matches = s
            .authenticated
            .as_ref()
            .is_some_and(|a| current_host_key == Some(a.host_key) && trust_matches_key == Some(a.public_key));
        if !trust_matches {
            s.authenticated = None;
        }
        let adopt = reconcile_live_phase(&mut s, &mut live, active_gen);
        let persisted = match identity {
            IdentityLoad::Valid(id) => Some(id),
            IdentityLoad::Missing | IdentityLoad::Corrupt(_) => None,
        };
        s.verified = if live.phase == SandboxPhase::Running {
            s.authenticated.as_ref().map(|a| (a.public_key.to_string(), a.public_key.fingerprint().hex()))
        } else if live.phase == SandboxPhase::IdentityMismatch {
            None
        } else {
            persisted.map(|id| (id.public_key, id.fingerprint))
        };
        s.live = live;
        adopt
    }

    pub(crate) fn sandbox_tracks_legacy_key(&self, key: &yori_net::PublicKey) -> bool {
        self.sandbox.state.lock().unwrap().legacy_sandbox_key.as_ref() == Some(key)
    }

    pub(crate) fn sandbox_tracks_key(&self, key: &yori_net::PublicKey) -> bool {
        let s = self.sandbox.state.lock().unwrap();
        let key_str = key.to_string();
        if s.authenticated.as_ref().is_some_and(|a| &a.public_key == key)
            || s.active.enrolled_public_key.as_deref() == Some(key_str.as_str())
            || s.verified.as_ref().is_some_and(|(pk, _)| pk == &key_str)
        {
            return true;
        }
        s.manager.as_ref().is_some_and(
            |mgr| matches!(s.active.load_identity(mgr.paths()), IdentityLoad::Valid(id) if id.public_key == key_str),
        )
    }

    pub(crate) fn invalidate_sandbox_auth_for_key(&self, key: &yori_net::PublicKey) {
        let mut s = self.sandbox.state.lock().unwrap();
        if s.authenticated.as_ref().is_some_and(|a| &a.public_key == key) {
            s.authenticated = None;
            s.lifecycle_rev += 1;
        }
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

async fn run_supervisor_observer_loop(me: std::sync::Weak<Daemon>, my_id: u64) {
    let mut tick = tokio::time::interval(SUPERVISOR_WATCH_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        let Some(daemon) = me.upgrade() else { break };
        {
            let mut slot = daemon.sandbox.observer.lock().unwrap();
            if daemon.sandbox.is_sealed() || !daemon.observer_should_run() {
                if slot.1.as_ref().is_some_and(|(id, _)| *id == my_id) {
                    slot.1 = None;
                }
                break;
            }
        }
        daemon.poll_supervisor_once().await;
    }
}

struct LoadedSandboxState {
    config_rev: u64,
    lifecycle_rev: u64,
    active: ActiveState,
    config: SandboxConfig,
    problems: Vec<String>,
    live: SandboxStatus,
    identity: IdentityLoad,
}

fn reconcile_live_phase(
    s: &mut SandboxRuntime,
    live: &mut SandboxStatus,
    active_gen: u64,
) -> Option<(u64, SandboxEndpoint)> {
    if matches!(s.active.intent, Some(LifecycleIntent::Resetting { .. })) {
        s.authenticated = None;
        live.phase = SandboxPhase::RecoveryRequired;
        live.detail = Some("previous sandbox reset did not complete; run Reset disk again".into());
        live.endpoint = None;
        return None;
    }
    if live.phase != SandboxPhase::Running {
        reconcile_non_running_phase(s, live);
        return None;
    }
    let ep = live.endpoint.clone()?;
    let ep_key = endpoint_auth_key(active_gen, &ep);
    let is_authed = s.authenticated.as_ref().is_some_and(|a| {
        a.generation == active_gen && a.public_key.to_string() == ep.public_key && a.udp_addr == ep.udp_addr
    });
    if is_authed {
        return None;
    }
    // Clear any stale authentication from a previously replaced supervisor so
    // the newly scheduled verification for this endpoint can run.
    s.authenticated = None;
    if apply_failed_endpoint_status(s, live, &ep_key) {
        return None;
    }
    live.phase = SandboxPhase::Authenticating;
    live.detail = Some("verifying sandbox identity over QUIC".into());
    Some((active_gen, ep))
}

fn reconcile_non_running_phase(s: &mut SandboxRuntime, live: &mut SandboxStatus) {
    s.authenticated = None;
    s.auth_failed_endpoint = None;
    if live.phase == SandboxPhase::Off
        && let Some((SandboxPhase::IdentityMismatch, why)) = &s.auth_failure
    {
        live.phase = SandboxPhase::IdentityMismatch;
        live.detail = Some(why.clone());
    }
}

fn apply_failed_endpoint_status(s: &mut SandboxRuntime, live: &mut SandboxStatus, ep_key: &str) -> bool {
    if s.auth_failed_endpoint.as_deref() == Some(ep_key)
        && let Some((fail_phase, why)) = &s.auth_failure
    {
        (live.phase, live.detail, live.endpoint) = (fail_phase.clone(), Some(why.clone()), None);
        return true;
    }
    if s.auth_failed_endpoint.as_deref() != Some(ep_key) {
        (s.auth_failure, s.auth_failed_endpoint) = (None, None);
    }
    false
}

pub(super) fn needs_background_adoption_state(s: &SandboxRuntime) -> bool {
    s.supported
        && !s.busy
        && s.authenticated.is_none()
        && s.auth_failed_endpoint.is_none()
        && matches!(
            s.live.phase,
            SandboxPhase::Starting | SandboxPhase::Authenticating | SandboxPhase::SupervisorUnreachable
        )
}

pub(super) fn endpoint_auth_key(generation: u64, ep: &SandboxEndpoint) -> String {
    format!("{generation}:{}:{}", ep.udp_addr, ep.public_key)
}
