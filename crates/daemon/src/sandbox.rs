//! Daemon-owned sandbox VM supervision (`m1/sandbox.proto`, capability
//! `sandbox`). Owns `YORI_HOME/sandbox/` config, monotonic instance
//! generations, durable intents, handover fencing, and verified `trust.json`
//! enrollment (local-owner-only in Phase 1).

mod adopt;
mod config_rpc;
mod conflict;
mod convert;
mod mount_probe;
mod observer;
mod op_state;
mod paths;
mod recovery;
#[cfg(test)]
mod recovery_tests;
mod reset_legacy;
mod reset_state;
#[cfg(test)]
mod reset_state_tests;
mod restart;
#[cfg(test)]
mod restart_tests;
mod runtime;
mod startup_migration;
#[cfg(test)]
mod tests;
mod trust;
mod worker;

use crate::Daemon;
use crate::conn::Conn;
use crate::task_guard::TaskGuard;
use anyhow::{Result, bail};
use runtime::SandboxRuntime;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;
use yori_net::PublicKey;
use yori_proto::sandbox::{Ask, Reply, State as ProtoState};
use yori_proto::{Refusal, ServerMsg, capability};
use yori_sandbox::SandboxManager;

pub(crate) struct Sandbox {
    state: Mutex<SandboxRuntime>,
    changed: watch::Sender<u64>,
    initialized: watch::Sender<bool>,
    mount_probe_done: watch::Sender<u64>,
    watchers: Mutex<BTreeMap<u64, TaskGuard>>,
    observer: Mutex<(u64, Option<(u64, TaskGuard)>)>,
    disk_commit_lock: Mutex<()>,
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

impl Default for Sandbox {
    fn default() -> Self {
        let recipe = yori_sandbox::host_recipe();
        let supported = yori_sandbox::is_host_supported();
        Self {
            state: Mutex::new(SandboxRuntime::new(recipe, supported)),
            changed: watch::channel(1).0,
            initialized: watch::channel(true).0,
            mount_probe_done: watch::channel(0).0,
            watchers: Mutex::new(BTreeMap::new()),
            observer: Mutex::new((0, None)),
            disk_commit_lock: Mutex::new(()),
            config_lock: Arc::new(tokio::sync::Mutex::new(())),
            worker_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }
}

impl Sandbox {
    pub(crate) fn forget(&self, conn: u64) {
        let (mut obs, mut w) = (self.observer.lock().unwrap(), self.watchers.lock().unwrap());
        w.remove(&conn);
        let empty = w.is_empty();
        drop(w);
        if empty && !observer::needs_background_adoption_state(&self.state.lock().unwrap()) {
            obs.1 = None;
        }
    }
    /// Immediately fence new durable commits and cancel in-flight ops without blocking on `disk_commit_lock`.
    pub(crate) fn begin_seal(&self) {
        let mgr = {
            let mut s = self.state.lock().unwrap();
            s.sealed = true;
            s.bump_rev();
            s.manager.clone()
        };
        if let Some(m) = mgr {
            m.cancel_in_flight();
        }
        self.observer.lock().unwrap().1 = None;
        self.tell();
    }
    pub(crate) fn wait_disk_commits(&self) {
        let _commit = self.disk_commit_lock.lock().unwrap();
    }
    pub(crate) fn seal(&self) {
        self.begin_seal();
        self.wait_disk_commits();
    }
    /// Run a local atomic file commit while holding `disk_commit_lock`.
    pub(super) fn commit_disk_if_unsealed<T>(&self, write: impl FnOnce() -> Result<T>) -> Result<T> {
        let _commit = self.disk_commit_lock.lock().unwrap();
        if self.is_sealed() {
            bail!("the daemon is restarting; try again in a moment");
        }
        write()
    }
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
    fn set_state<R>(&self, f: impl FnOnce(&mut SandboxRuntime) -> R) -> R {
        let mut s = self.state.lock().unwrap();
        let out = f(&mut s);
        s.bump_rev();
        out
    }
    fn tell(&self) {
        let rev = self.state.lock().unwrap().state_rev;
        self.changed.send_if_modified(|cur| {
            if *cur < rev {
                *cur = rev;
                true
            } else {
                false
            }
        });
    }
    async fn wait_initialized(&self) {
        let mut rx = self.initialized.subscribe();
        while !*rx.borrow_and_update() && rx.changed().await.is_ok() {}
    }
}

impl Daemon {
    /// Initialize sandbox state under `home`, running blocking mount probes and recovery in the background.
    pub(crate) async fn start_sandbox(&self, home: &Path) -> Result<()> {
        let paths = self.sandbox_paths(home);
        let mgr = Arc::new(SandboxManager::for_host(paths));
        let initial_active = yori_sandbox::ActiveState::load(&mgr.paths().active_state_file())
            .ok()
            .flatten()
            .filter(|a| yori_sandbox::instance::validate_persisted_legacy_dir(a, mgr.paths()).is_ok())
            .unwrap_or_default();
        let initial_verified = match initial_active.load_identity(mgr.paths()) {
            yori_sandbox::IdentityLoad::Valid(id) => Some((id.public_key, id.fingerprint)),
            _ => None,
        };
        {
            let mut s = self.sandbox.state.lock().unwrap();
            (s.recipe, s.supported, s.active, s.verified, s.manager) =
                (mgr.recipe(), mgr.is_supported(), initial_active, initial_verified, Some(mgr.clone()));
            s.bump_rev();
        }
        self.reconcile_legacy_sandbox_classification(&mgr).await;
        if let Some(me) = self.me.upgrade() {
            let init_guard = self.sandbox.worker_lock.clone().lock_owned().await;
            self.sandbox.initialized.send_replace(false);
            tokio::spawn(async move {
                let _lock = init_guard;
                me.recover_sandbox_intent(&mgr).await;
                me.refresh_sandbox_from(&mgr).await;
                me.sandbox.initialized.send_replace(true);
                me.sandbox.tell();
                me.ensure_supervisor_observer();
            });
        } else {
            self.recover_sandbox_intent(&mgr).await;
            self.refresh_sandbox_from(&mgr).await;
            self.ensure_supervisor_observer();
        }
        Ok(())
    }

    pub(crate) async fn sandbox_request(&self, conn: &Conn, id: u64, ask: Ask) -> Result<Option<ServerMsg>> {
        if !conn.grant.owns_machine() || !conn.listed(capability::SANDBOX) || conn.peer.is_network() {
            return Ok(Some(ServerMsg::Refused { id, refusal: Refusal::NotAllowed }));
        }
        self.sandbox.wait_initialized().await;
        self.dispatch_sandbox_ask(conn, id, ask).await
    }

    async fn dispatch_sandbox_ask(&self, conn: &Conn, id: u64, ask: Ask) -> Result<Option<ServerMsg>> {
        match ask {
            Ask::Watch => self.handle_watch_sandbox(conn, id).await.map(Some),
            Ask::Unwatch => Ok(Some(self.unwatch_sandbox(conn.id, id))),
            Ask::SaveConfig(cfg) => self.handle_save_config(id, cfg).await.map(Some),
            Ask::PatchConfig(patch) => self.handle_patch_config(id, patch).await.map(Some),
            Ask::AddMount { host_path, expected_generation } => {
                self.handle_add_mount(id, host_path, expected_generation).await.map(Some)
            }
            Ask::RemoveMount { guest_name, expected_host_path } => {
                self.handle_remove_mount(id, guest_name, expected_host_path).await.map(Some)
            }
            Ask::Action { kind, expected_generation, all_generations } => self
                .handle_sandbox_action(id, kind, op_state::ActionScope { expected_generation, all_generations })
                .await
                .map(Some),
            Ask::CloneProject { host_path, project_name, expected_generation, expected_verified_key } => {
                let ask = adopt::CloneAsk { host_path, project_name, expected_generation, expected_verified_key };
                self.start_detached_clone(conn, id, ask)?;
                Ok(None)
            }
        }
    }

    async fn handle_watch_sandbox(&self, conn: &Conn, id: u64) -> Result<ServerMsg> {
        if !self.sandbox.state.lock().unwrap().busy
            && let Ok(mgr) = self.sandbox_manager()
        {
            let before = self.sandbox_snapshot();
            self.refresh_sandbox_from(&mgr).await;
            if !convert::same_snapshot(&before, &self.sandbox_snapshot()) {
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
        scope: op_state::ActionScope,
    ) -> Result<ServerMsg> {
        self.not_handing_over()?;
        self.ensure_sandbox_unsealed()?;
        let mgr = self.sandbox_manager()?;
        let kind = convert::sandbox_operation(op)?;
        scope.validate_for(kind)?;
        let guard = match self.sandbox.worker_lock.clone().try_lock_owned() {
            Ok(g) => g,
            Err(_) => return self.duplicate_or_busy_action(id, kind, scope),
        };
        self.not_handing_over()?;
        self.ensure_sandbox_unsealed()?;
        let op_id = self.spawn_sandbox_action(mgr, guard, kind, scope).await?;
        Ok(ServerMsg::Sandbox { id, reply: Reply::Accepted { operation_id: op_id } })
    }

    fn duplicate_or_busy_action(
        &self,
        id: u64,
        kind: yori_sandbox::OperationKind,
        scope: op_state::ActionScope,
    ) -> Result<ServerMsg> {
        let s = self.sandbox.state.lock().unwrap();
        let Some((active_id, _)) = s.active.active_operation.filter(|(_, k)| *k == kind) else {
            bail!("a sandbox operation is already in progress");
        };
        if !reset_state::reset_generation_matches(&s.active, scope.expected_generation) {
            bail!("sandbox generation changed; refresh and retry");
        }
        if kind == yori_sandbox::OperationKind::ResetDisk && s.active_reset_scope != Some(scope) {
            bail!("another sandbox reset with a different scope is already in progress");
        }
        Ok(ServerMsg::Sandbox { id, reply: Reply::Accepted { operation_id: active_id } })
    }

    async fn spawn_sandbox_action(
        &self,
        mgr: Arc<SandboxManager>,
        guard: tokio::sync::OwnedMutexGuard<()>,
        kind: yori_sandbox::OperationKind,
        scope: op_state::ActionScope,
    ) -> Result<u64> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let me = self.me.upgrade().expect("a daemon answering is alive");
        tokio::spawn(async move {
            match me.reserve_and_persist_operation(&mgr, kind, scope).await {
                Ok(op_id) => {
                    me.sandbox.tell();
                    let _ = tx.send(Ok(op_id));
                    me.run_sandbox_action(guard, op_id, kind, scope).await;
                }
                Err(err) => _ = tx.send(Err(err)),
            }
        });
        rx.await.map_err(|_| anyhow::anyhow!("sandbox operation worker exited unexpectedly"))?
    }

    pub(super) fn sandbox_snapshot(&self) -> ProtoState {
        let s = self.sandbox.state.lock().unwrap();
        let state_rev = s.state_rev;
        let mut all_problems = s.problems.clone();
        for p in s.migration_problems.iter().chain(s.mount_problems.iter()) {
            if !all_problems.contains(p) {
                all_problems.push(p.clone());
            }
        }
        convert::proto_state(convert::SnapshotInput {
            recipe: s.recipe,
            supported: s.supported,
            active: &s.active,
            config: &s.config,
            live: &s.live,
            live_policy: s.live_policy.as_ref(),
            verified: s.verified.as_ref(),
            authenticated: s.authenticated.is_some(),
            busy: s.busy,
            progress: s.progress.as_ref(),
            problems: &all_problems,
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
        (!self.sandbox.is_sealed())
            .then_some(())
            .ok_or_else(|| anyhow::anyhow!("the daemon is restarting; try again in a moment"))
    }
}
