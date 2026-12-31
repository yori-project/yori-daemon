//! Daemon-owned sandbox VM supervision (`m1/sandbox.proto`, capability
//! `sandbox`).
//!
//! Owns `YORI_HOME/sandbox/` config, monotonic instance generations, durable
//! intents, handover fencing, and verified `trust.json` enrollment. In Phase 1
//! all sandbox RPCs are local-owner-only (`!conn.peer.is_network()`).

mod config_rpc;
mod convert;
mod observer;
mod recovery;
#[cfg(test)]
mod tests;
mod trust;
mod worker;

use crate::Daemon;
use crate::conn::Conn;
use crate::task_guard::TaskGuard;
use anyhow::{Result, bail};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;
use yori_net::PublicKey;
use yori_proto::sandbox::{Ask, Reply, State as ProtoState};
use yori_proto::{Refusal, ServerMsg, capability};
use yori_sandbox::{
    ActiveState, RecipeKind, SandboxConfig, SandboxManager, SandboxPhase, SandboxProgress, SandboxStatus,
};

pub(crate) struct Sandbox {
    state: Mutex<SandboxRuntime>,
    changed: watch::Sender<u64>,
    watchers: Mutex<BTreeMap<u64, TaskGuard>>,
    observer: Mutex<Option<TaskGuard>>,
    config_lock: Arc<tokio::sync::Mutex<()>>,
    worker_lock: Arc<tokio::sync::Mutex<()>>,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct AuthenticatedEndpoint {
    pub generation: u64,
    pub host_key: PublicKey,
    pub public_key: PublicKey,
    pub udp_addr: String,
}

pub(super) struct SandboxRuntime {
    manager: Option<Arc<SandboxManager>>,
    recipe: RecipeKind,
    supported: bool,
    config: SandboxConfig,
    config_rev: u64,
    lifecycle_rev: u64,
    problems: Vec<String>,
    active: ActiveState,
    live: SandboxStatus,
    verified: Option<(String, String)>,
    authenticated: Option<AuthenticatedEndpoint>,
    auth_failure: Option<(SandboxPhase, String)>,
    auth_in_flight: Option<String>,
    auth_failed_endpoint: Option<String>,
    auth_retry_after: Option<std::time::Instant>,
    busy: bool,
    progress: Option<SandboxProgress>,
    next_op_id: u64,
    sealed: bool,
}

impl Default for Sandbox {
    fn default() -> Self {
        let recipe = yori_sandbox::host_recipe();
        let supported = cfg!(all(target_os = "macos", target_arch = "aarch64"));
        Self {
            state: Mutex::new(SandboxRuntime {
                manager: None,
                recipe,
                supported,
                config: SandboxConfig::default(),
                config_rev: 0,
                lifecycle_rev: 0,
                problems: Vec::new(),
                active: ActiveState::default(),
                live: SandboxStatus::off(),
                verified: None,
                authenticated: None,
                auth_failure: None,
                auth_in_flight: None,
                auth_failed_endpoint: None,
                auth_retry_after: None,
                busy: false,
                progress: None,
                next_op_id: 1,
                sealed: false,
            }),
            changed: watch::channel(1).0,
            watchers: Mutex::new(BTreeMap::new()),
            observer: Mutex::new(None),
            config_lock: Arc::new(tokio::sync::Mutex::new(())),
            worker_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }
}

impl Sandbox {
    pub(crate) fn forget(&self, conn: u64) {
        let mut obs = self.observer.lock().unwrap();
        let empty = {
            let mut w = self.watchers.lock().unwrap();
            w.remove(&conn);
            w.is_empty()
        };
        if empty {
            *obs = None;
        }
    }

    /// Fence all durable sandbox mutations and late worker commits during handover or shutdown.
    pub(crate) fn seal(&self) {
        let mgr = {
            let mut s = self.state.lock().unwrap();
            s.sealed = true;
            s.manager.clone()
        };
        if let Some(m) = mgr {
            m.cancel_in_flight();
        }
        *self.observer.lock().unwrap() = None;
    }

    /// Resume sandbox mutations if a handover failed after sealing.
    pub(crate) fn unseal(&self) {
        let mgr = {
            let mut s = self.state.lock().unwrap();
            s.sealed = false;
            s.manager.clone()
        };
        if let Some(m) = mgr {
            m.reset_cancellation();
        }
    }

    pub(crate) fn is_sealed(&self) -> bool {
        self.state.lock().unwrap().sealed
    }

    fn tell(&self) {
        self.changed.send_modify(|n| *n += 1);
    }
}

impl Daemon {
    /// Initialize daemon-owned sandbox state under `home`, adopt/migrate any
    /// legacy v0.2.x instance, and recover any unfinished durable intent.
    pub(crate) async fn start_sandbox(&self, home: &Path) -> Result<()> {
        let paths = self.sandbox_paths(home);
        let mgr = Arc::new(SandboxManager::for_host(paths));
        {
            let mut s = self.sandbox.state.lock().unwrap();
            s.recipe = mgr.recipe();
            s.supported = mgr.is_supported();
            s.manager = Some(mgr.clone());
        }
        self.recover_sandbox_intent(&mgr).await;
        self.reconcile_legacy_sandbox_classification(&mgr).await;
        self.refresh_sandbox_from(&mgr).await;
        Ok(())
    }

    pub(crate) async fn sandbox_request(&self, conn: &Conn, id: u64, ask: Ask) -> Result<ServerMsg> {
        if !conn.grant.owns_machine() || !conn.listed(capability::SANDBOX) || conn.peer.is_network() {
            return Ok(ServerMsg::Refused { id, refusal: Refusal::NotAllowed });
        }
        match ask {
            Ask::Watch => self.handle_watch_sandbox(conn, id).await,
            Ask::SaveConfig(cfg) => self.handle_save_config(id, cfg).await,
            Ask::PatchConfig(patch) => self.handle_patch_config(id, patch).await,
            Ask::AddMount { host_path } => self.handle_add_mount(id, host_path).await,
            Ask::RemoveMount { guest_name } => self.handle_remove_mount(id, guest_name).await,
            Ask::Action { kind, expected_generation } => {
                self.handle_sandbox_action(id, kind, expected_generation).await
            }
            Ask::CloneProject { host_path, project_name } => {
                self.handle_clone_project(id, host_path, project_name).await
            }
        }
    }

    async fn handle_watch_sandbox(&self, conn: &Conn, id: u64) -> Result<ServerMsg> {
        if !self.sandbox.state.lock().unwrap().busy
            && let Ok(mgr) = self.sandbox_manager()
        {
            let before = self.sandbox_snapshot();
            self.refresh_sandbox_from(&mgr).await;
            if !same_snapshot(&before, &self.sandbox_snapshot()) {
                self.sandbox.tell();
            }
        }
        self.watch_sandbox(conn);
        self.ensure_supervisor_observer();
        Ok(ServerMsg::Sandbox { id, reply: Reply::State(Box::new(self.sandbox_snapshot())) })
    }

    async fn handle_sandbox_action(
        &self,
        id: u64,
        op: yori_proto::sandbox::OperationKind,
        expected_generation: Option<u64>,
    ) -> Result<ServerMsg> {
        self.not_handing_over()?;
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        let kind = convert::sandbox_operation(op)?;
        let guard = match self.sandbox.worker_lock.clone().try_lock_owned() {
            Ok(g) => g,
            Err(_) => return self.duplicate_or_busy_action(id, kind, expected_generation),
        };
        self.not_handing_over()?;
        self.ensure_sandbox_unsealed()?;
        let op_id = self.spawn_sandbox_action(mgr, guard, kind, expected_generation).await?;
        Ok(ServerMsg::Sandbox { id, reply: Reply::Accepted { operation_id: op_id } })
    }

    fn duplicate_or_busy_action(
        &self,
        id: u64,
        kind: yori_sandbox::OperationKind,
        expected_generation: Option<u64>,
    ) -> Result<ServerMsg> {
        let s = self.sandbox.state.lock().unwrap();
        if let Some((active_id, active_kind)) = s.active.active_operation
            && active_kind == kind
        {
            if let Some(want) = expected_generation
                && s.active.active_generation != Some(want)
            {
                bail!("sandbox generation changed; refresh and retry Reset disk");
            }
            return Ok(ServerMsg::Sandbox { id, reply: Reply::Accepted { operation_id: active_id } });
        }
        bail!("a sandbox operation is already in progress")
    }

    async fn spawn_sandbox_action(
        &self,
        mgr: Arc<SandboxManager>,
        guard: tokio::sync::OwnedMutexGuard<()>,
        kind: yori_sandbox::OperationKind,
        expected_generation: Option<u64>,
    ) -> Result<u64> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let me = self.me.upgrade().expect("a daemon answering is alive");
        tokio::spawn(async move {
            match me.reserve_and_persist_operation(&mgr, kind, expected_generation).await {
                Ok(op_id) => {
                    me.sandbox.tell();
                    let _ = tx.send(Ok(op_id));
                    me.run_sandbox_action(guard, op_id, kind, expected_generation).await;
                }
                Err(err) => {
                    let _ = tx.send(Err(err));
                }
            }
        });
        rx.await.map_err(|_| anyhow::anyhow!("sandbox operation worker exited unexpectedly"))?
    }

    async fn handle_clone_project(
        &self,
        id: u64,
        host_path: String,
        project_name: Option<String>,
    ) -> Result<ServerMsg> {
        let _guard = self.sandbox.worker_lock.lock().await;
        self.not_handing_over()?;
        self.ensure_sandbox_unsealed()?;
        let (auth_expected, target) = self.authenticated_clone_target()?;
        let mgr = self.sandbox_manager()?;
        let me = self.me.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            let verify_host = move || verify_clone_host_auth(&me, &auth_expected);
            verify_host().map_err(anyhow::Error::from)?;
            mgr.clone_project_checked(Path::new(&host_path), project_name.as_deref(), &target, &verify_host)
                .map_err(anyhow::Error::from)
        })
        .await??;
        Ok(ServerMsg::Sandbox { id, reply: Reply::Cloned { guest_path: outcome.guest_path, method: outcome.method } })
    }

    fn authenticated_clone_target(&self) -> Result<(AuthenticatedEndpoint, yori_sandbox::CloneTarget)> {
        let live_host_key =
            self.identity.device_key().map_err(|why| anyhow::anyhow!("host key unavailable: {why}"))?.public();
        let s = self.sandbox.state.lock().unwrap();
        let auth = s.authenticated.as_ref().ok_or_else(|| {
            anyhow::anyhow!("sandbox identity is not authenticated yet; start sandbox before cloning")
        })?;
        if auth.host_key != live_host_key {
            bail!("host device key changed since sandbox authentication; restart sandbox before cloning");
        }
        let target = yori_sandbox::CloneTarget {
            generation: auth.generation,
            public_key: auth.public_key.to_string(),
            udp_addr: auth.udp_addr.clone(),
        };
        Ok((auth.clone(), target))
    }

    pub(super) fn sandbox_snapshot(&self) -> ProtoState {
        let state_rev = *self.sandbox.changed.borrow();
        let s = self.sandbox.state.lock().unwrap();
        convert::proto_state(convert::SnapshotInput {
            recipe: s.recipe,
            supported: s.supported,
            active: &s.active,
            config: &s.config,
            live: &s.live,
            verified: s.verified.as_ref(),
            busy: s.busy,
            progress: s.progress.as_ref(),
            problems: &s.problems,
            state_rev,
        })
    }

    pub(super) fn sandbox_manager(&self) -> Result<Arc<SandboxManager>> {
        self.sandbox
            .state
            .lock()
            .unwrap()
            .manager
            .clone()
            .ok_or_else(|| anyhow::anyhow!("sandbox requires a daemon with a home directory"))
    }

    pub(super) fn ensure_sandbox_unsealed(&self) -> Result<()> {
        if self.sandbox.is_sealed() {
            bail!("the daemon is restarting; try again in a moment");
        }
        Ok(())
    }
}

fn verify_clone_host_auth(
    me: &std::sync::Weak<Daemon>,
    expected: &AuthenticatedEndpoint,
) -> std::result::Result<(), yori_sandbox::SandboxError> {
    let Some(d) = me.upgrade() else {
        return Err(yori_sandbox::SandboxError::HelperFailed("daemon stopped".into()));
    };
    if d.sandbox.is_sealed() {
        return Err(yori_sandbox::SandboxError::HelperFailed("the daemon is restarting; try again in a moment".into()));
    }
    let current_key = d
        .identity
        .device_key()
        .map_err(|e| yori_sandbox::SandboxError::Config(format!("host key unavailable: {e}")))?
        .public();
    let still_authed = d.sandbox.state.lock().unwrap().authenticated.as_ref() == Some(expected);
    if current_key != expected.host_key || !still_authed {
        return Err(yori_sandbox::SandboxError::Config(
            "host device key or sandbox authentication changed during packaging; aborting clone".into(),
        ));
    }
    Ok(())
}

pub(super) fn same_snapshot(a: &ProtoState, b: &ProtoState) -> bool {
    let mut a_cmp = a.clone();
    let mut b_cmp = b.clone();
    a_cmp.state_rev = 0;
    b_cmp.state_rev = 0;
    a_cmp == b_cmp
}
