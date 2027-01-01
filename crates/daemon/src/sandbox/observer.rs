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
    ActiveState, IdentityLoad, LifecycleIntent, SandboxConfig, SandboxEndpoint, SandboxLivePolicy, SandboxManager,
    SandboxPhase, SandboxStatus,
};

const SUPERVISOR_WATCH_INTERVAL: Duration = Duration::from_secs(3);
const INACTIVE_WATCH_POLL_STRIDE: u64 = 3;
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

    pub(super) fn unwatch_sandbox(&self, conn_id: u64, id: u64) -> ServerMsg {
        self.sandbox.watchers.lock().unwrap().remove(&conn_id);
        let mut slot = self.sandbox.observer.lock().unwrap();
        if !self.observer_should_run() {
            slot.1 = None;
        }
        ServerMsg::Sandbox { id, reply: Reply::Unwatched }
    }

    /// Poll supervisor health while watchers or startup adoption need it.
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

    async fn poll_supervisor_once(&self, tick_count: u64) {
        if self.should_poll_supervisor(tick_count)
            && let Ok(mgr) = self.sandbox_manager()
        {
            let before = self.sandbox_snapshot();
            self.refresh_sandbox_from(&mgr).await;
            if !super::convert::same_snapshot(&before, &self.sandbox_snapshot()) {
                self.sandbox.tell();
            }
        }
    }

    pub(super) fn should_poll_supervisor(&self, tick_count: u64) -> bool {
        let has_watchers = !self.sandbox.watchers.lock().unwrap().is_empty();
        let s = self.sandbox.state.lock().unwrap();
        if s.busy || !s.supported {
            return false;
        }
        let active_phase = matches!(
            s.live.phase,
            SandboxPhase::Running
                | SandboxPhase::Starting
                | SandboxPhase::Authenticating
                | SandboxPhase::Stopping
                | SandboxPhase::SupervisorUnreachable
        );
        active_phase
            || (s.live.phase == SandboxPhase::IdentityMismatch && !s.host_grant_warning_keys.is_empty())
            || (has_watchers && tick_count.is_multiple_of(INACTIVE_WATCH_POLL_STRIDE))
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
                (s.authenticated, s.last_live_verified, s.verified) = (None, None, None);
                (s.live.phase, s.live.detail) =
                    (SandboxPhase::Authenticating, Some(format!("sandbox guest re-verification failed: {err:#}")));
                s.lifecycle_rev += 1;
                true
            }
        };
        if changed {
            self.sandbox.tell();
        }
    }

    pub(super) async fn refresh_sandbox_snapshot(&self, mgr: &Arc<SandboxManager>) -> Option<(u64, SandboxEndpoint)> {
        self.clear_resolved_host_grant_conflict();
        self.clear_resolved_host_key_error();
        let (config_rev, lifecycle_rev, refresh_seq) = {
            let mut s = self.sandbox.state.lock().unwrap();
            s.refresh_seq += 1;
            (s.config_rev, s.lifecycle_rev, s.refresh_seq)
        };
        let m = mgr.clone();
        let loaded = tokio::task::spawn_blocking(move || {
            let (active, recovery_err) = match m.inspect_active_state() {
                Ok(a) => (a, None),
                Err(yori_sandbox::SandboxError::RecoveryRequired(why)) => (ActiveState::default(), Some(why)),
                Err(_) => (ActiveState::default(), None),
            };
            let (config, problems) = m.load_config_fast();
            let mut live = m.status();
            let live_policy =
                live.live_policy.clone().or_else(|| live.endpoint.as_ref().map(SandboxLivePolicy::from_endpoint));
            if let Some(why) = recovery_err {
                (live.phase, live.detail, live.endpoint) = (SandboxPhase::RecoveryRequired, Some(why), None);
            }
            let identity = active.load_identity(m.paths());
            LoadedSandboxState {
                config_rev,
                lifecycle_rev,
                refresh_seq,
                active,
                config,
                problems,
                live,
                live_policy,
                identity,
            }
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
        if has_mounts {
            self.probe_mount_diagnostics_bounded(mgr.clone()).await;
        }
        adopt
    }

    pub(super) fn apply_refreshed_state(
        &self,
        mut loaded: LoadedSandboxState,
        current_host_key: Option<yori_net::PublicKey>,
        trust_matches_key: Option<yori_net::PublicKey>,
    ) -> Option<(u64, SandboxEndpoint)> {
        let mut s = self.sandbox.state.lock().unwrap();
        if s.config_rev != loaded.config_rev
            || s.lifecycle_rev != loaded.lifecycle_rev
            || loaded.refresh_seq < s.applied_refresh_seq
        {
            return None;
        }
        s.applied_refresh_seq = loaded.refresh_seq;
        if s.mount_problems_mounts != loaded.config.mounts {
            s.mount_problems.clear();
            s.mount_problems_mounts = loaded.config.mounts.clone();
        }
        (s.config, s.problems) = (loaded.config, loaded.problems);
        let active_gen = loaded.active.active_generation.unwrap_or(1);
        merge_refreshed_active(&mut s, loaded.active);

        let trust_matches = s
            .authenticated
            .as_ref()
            .is_some_and(|a| current_host_key == Some(a.host_key) && trust_matches_key == Some(a.public_key));
        if !trust_matches {
            s.authenticated = None;
        }
        let adopt = reconcile_live_phase(&mut s, &mut loaded.live, active_gen);
        let persisted = match loaded.identity {
            IdentityLoad::Valid(id) => Some((id.public_key, id.fingerprint)),
            IdentityLoad::Missing | IdentityLoad::Corrupt(_) => None,
        };
        let auth_key = s.authenticated.as_ref().map(|a| (a.public_key.to_string(), a.public_key.fingerprint().hex()));
        s.verified = match loaded.live.phase {
            SandboxPhase::Running => auth_key,
            SandboxPhase::IdentityMismatch => None,
            _ => persisted,
        };
        s.live_policy = loaded
            .live_policy
            .or_else(|| loaded.live.live_policy.clone())
            .or_else(|| loaded.live.endpoint.as_ref().map(SandboxLivePolicy::from_endpoint));
        s.live = loaded.live;
        adopt
    }
}

async fn run_supervisor_observer_loop(me: std::sync::Weak<Daemon>, my_id: u64) {
    let mut tick = tokio::time::interval(SUPERVISOR_WATCH_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut tick_count: u64 = 0;
    loop {
        tick.tick().await;
        tick_count = tick_count.wrapping_add(1);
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
        daemon.poll_supervisor_once(tick_count).await;
    }
}
pub(super) struct LoadedSandboxState {
    pub(super) config_rev: u64,
    pub(super) lifecycle_rev: u64,
    pub(super) refresh_seq: u64,
    pub(super) active: ActiveState,
    pub(super) config: SandboxConfig,
    pub(super) problems: Vec<String>,
    pub(super) live: SandboxStatus,
    pub(super) live_policy: Option<SandboxLivePolicy>,
    pub(super) identity: IdentityLoad,
}
fn merge_refreshed_active(s: &mut SandboxRuntime, mut active: ActiveState) {
    if s.busy {
        active.active_operation = s.active.active_operation;
        active.last_operation = s.active.last_operation.clone();
    } else {
        merge_idle_operations(s, &mut active);
    }
    s.active = active;
    let op_floor =
        s.active.last_operation.as_ref().map_or(1, |o| o.id.saturating_add(1)).max(s.active.next_operation_id);
    s.next_op_id = s.next_op_id.max(op_floor);
}

fn merge_idle_operations(s: &mut SandboxRuntime, active: &mut ActiveState) {
    let mem_last = s.active.last_operation.clone();
    let disk_caught_up = match (&active.last_operation, &mem_last) {
        (Some(d), Some(m)) => d.id > m.id || (d.id == m.id && s.persist_failure.is_none()),
        (Some(_), None) => true,
        (None, _) => false,
    };
    if disk_caught_up && active.active_operation.is_none() {
        s.persist_failure = None;
    } else if mem_last.is_some() {
        active.last_operation = mem_last;
    }
    if active.active_operation.is_some_and(|(id, _)| active.last_operation.as_ref().is_some_and(|o| o.id >= id)) {
        active.active_operation = None;
    }
}

fn reconcile_live_phase(
    s: &mut SandboxRuntime,
    live: &mut SandboxStatus,
    active_gen: u64,
) -> Option<(u64, SandboxEndpoint)> {
    if let Some(why) = s.persist_failure.clone() {
        (s.authenticated, live.phase, live.detail, live.endpoint) =
            (None, SandboxPhase::RecoveryRequired, Some(why), None);
        return None;
    }
    if matches!(s.active.intent, Some(LifecycleIntent::Resetting { .. })) {
        let detail = "previous sandbox reset did not complete; run Reset disk again".into();
        (s.authenticated, live.phase, live.detail, live.endpoint) =
            (None, SandboxPhase::RecoveryRequired, Some(detail), None);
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
    (s.authenticated, s.auth_failed_endpoint) = (None, None);
    if live.phase == SandboxPhase::Off
        && let Some((SandboxPhase::IdentityMismatch, why)) = &s.auth_failure
    {
        (live.phase, live.detail) = (SandboxPhase::IdentityMismatch, Some(why.clone()));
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
    let recoverable_conflict = s.live.phase == SandboxPhase::IdentityMismatch && !s.host_grant_warning_keys.is_empty();
    s.supported
        && !s.busy
        && s.authenticated.is_none()
        && (recoverable_conflict
            || (s.auth_failed_endpoint.is_none()
                && matches!(
                    s.live.phase,
                    SandboxPhase::Starting | SandboxPhase::Authenticating | SandboxPhase::SupervisorUnreachable
                )))
}

pub(super) fn endpoint_auth_key(generation: u64, ep: &SandboxEndpoint) -> String {
    format!("{generation}:{}:{}", ep.udp_addr, ep.public_key)
}
