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

    /// Poll supervisor health off async threads only while watchers are active
    /// and a VM is running or starting, so crashes are pushed without a manual
    /// refresh.
    pub(super) fn ensure_supervisor_observer(&self) {
        let mut slot = self.sandbox.observer.lock().unwrap();
        if slot.is_some() || !self.sandbox.state.lock().unwrap().supported {
            return;
        }
        let me = self.me.clone();
        *slot = Some(TaskGuard::spawn(async move {
            let mut tick = tokio::time::interval(SUPERVISOR_WATCH_INTERVAL);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tick.tick().await;
                let Some(daemon) = me.upgrade() else { break };
                if daemon.sandbox.is_sealed() || daemon.sandbox.watchers.lock().unwrap().is_empty() {
                    break;
                }
                if daemon.should_poll_supervisor()
                    && let Ok(mgr) = daemon.sandbox_manager()
                {
                    let before = daemon.sandbox_snapshot();
                    daemon.refresh_sandbox_from(&mgr).await;
                    if daemon.sandbox_snapshot() != before {
                        daemon.sandbox.tell();
                    }
                }
            }
        }));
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
            tokio::spawn(me.authenticate_adopted_running(generation, ep));
        }
    }

    pub(super) async fn refresh_sandbox_snapshot(&self, mgr: &Arc<SandboxManager>) -> Option<(u64, SandboxEndpoint)> {
        let (config_rev, lifecycle_rev) = {
            let s = self.sandbox.state.lock().unwrap();
            (s.config_rev, s.lifecycle_rev)
        };
        let m = mgr.clone();
        let loaded = tokio::task::spawn_blocking(move || {
            let active = m.active_state().unwrap_or_default();
            let (config, problems) = m.load_config();
            let live = m.status();
            let identity = active.load_identity(m.paths());
            LoadedSandboxState { config_rev, lifecycle_rev, active, config, problems, live, identity }
        })
        .await;
        let Ok(loaded) = loaded else { return None };
        self.apply_refreshed_state(loaded)
    }

    fn apply_refreshed_state(&self, loaded: LoadedSandboxState) -> Option<(u64, SandboxEndpoint)> {
        let LoadedSandboxState { config_rev, lifecycle_rev, active, config, problems, mut live, identity } = loaded;
        let mut s = self.sandbox.state.lock().unwrap();
        if s.config_rev == config_rev {
            s.config = config;
            s.problems = problems;
        }
        if s.lifecycle_rev != lifecycle_rev {
            return None;
        }
        let last_op = active.last_operation.clone().or_else(|| s.active.last_operation.clone());
        let active_gen = active.active_generation.unwrap_or(1);
        s.active = active;
        if s.active.last_operation.is_none() {
            s.active.last_operation = last_op;
        }
        let op_floor = s.active.last_operation.as_ref().map_or(1, |o| o.id + 1).max(s.active.next_operation_id);
        s.next_op_id = s.next_op_id.max(op_floor);

        let adopt = reconcile_live_phase(&mut s, &mut live, active_gen);
        let persisted = match identity {
            IdentityLoad::Valid(id) => Some(id),
            IdentityLoad::Missing | IdentityLoad::Corrupt(_) => None,
        };
        s.verified = if live.phase == SandboxPhase::Running {
            s.authenticated.as_ref().map(|a| (a.public_key.to_string(), a.public_key.fingerprint().hex()))
        } else {
            persisted.map(|id| (id.public_key, id.fingerprint))
        };
        s.live = live;
        adopt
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
        s.authenticated = None;
        return None;
    }
    let is_authed = live.endpoint.as_ref().is_some_and(|ep| {
        s.authenticated.as_ref().is_some_and(|a| {
            a.generation == active_gen && a.public_key.to_string() == ep.public_key && a.udp_addr == ep.udp_addr
        })
    });
    if is_authed {
        return None;
    }
    if let Some((fail_phase, why)) = &s.auth_failure {
        live.phase = fail_phase.clone();
        live.detail = Some(why.clone());
        live.endpoint = None;
        return None;
    }
    let ep = live.endpoint.clone()?;
    live.phase = SandboxPhase::Authenticating;
    live.detail = Some("verifying sandbox identity over QUIC".into());
    Some((active_gen, ep))
}
