//! Startup sandbox intent recovery and adopted live-supervisor authentication.

use super::trust::{EnrollRequest, check_existing_disk_identity, persisted_key};
use crate::Daemon;
use crate::config::Launch;
use crate::log::log;
use anyhow::{Result, bail};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use yori_sandbox::{
    ActiveState, LifecycleIntent, OperationOutcome, SandboxEndpoint, SandboxManager, SandboxPaths, SandboxPhase,
};

const ADOPTED_AUTH_RETRY_BACKOFF: Duration = Duration::from_secs(5);

impl Daemon {
    /// Resolve daemon sandbox paths, ensuring scratch `YORI_HOME` daemons
    /// never inherit or adopt the real desktop app/config sandbox installation.
    pub(super) fn sandbox_paths(&self, home: &Path) -> SandboxPaths {
        let is_process = matches!(self.config.launch, Launch::Process { .. });
        let is_default_home = is_process && home == self.config.places.home.join(".yori");
        let user_home = Some(self.config.places.home.clone());
        let updater_dir = self.config.updater.as_deref().and_then(Path::parent).map(Path::to_path_buf);
        let real_app_home =
            cfg!(target_os = "macos").then(|| self.config.places.home.join("Library/Application Support/Yori"));
        let real_cfg_home = env_path("XDG_CONFIG_HOME")
            .map(|d| d.join("yori"))
            .unwrap_or_else(|| self.config.places.home.join(".config/yori"));

        let legacy_app_home = env_path("YORI_APP_HOME")
            .filter(|p| is_default_home || !real_app_home.as_deref().is_some_and(|r| same_path(p, r)))
            .or_else(|| is_default_home.then_some(real_app_home).flatten());
        let legacy_config_home = env_path("YORI_CONFIG_HOME")
            .filter(|p| is_default_home || !same_path(p, &real_cfg_home))
            .or_else(|| is_default_home.then_some(real_cfg_home));
        SandboxPaths::for_daemon(home.to_path_buf(), legacy_app_home, legacy_config_home, user_home, updater_dir)
    }

    /// Seal sandbox workers, cancel in-flight downloads/launches, and wait
    /// briefly for any active blocking worker to unwind before normal daemon exit.
    /// Acquires `worker_lock` before `config_lock` to match `worker.rs`.
    pub async fn shutdown_sandbox(&self) {
        self.sandbox.seal();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let _work = self.sandbox.worker_lock.lock().await;
            let _cfg = self.sandbox.config_lock.lock().await;
        })
        .await;
    }

    /// Non-mutating preflight check for `yori restart --check` / `yori update`.
    pub(crate) fn check_sandbox_idle_for_handover(&self) -> Result<()> {
        let Ok(_cfg) = self.sandbox.config_lock.try_lock() else {
            bail!("a sandbox configuration update is in progress; retry handover once it finishes");
        };
        let Ok(_work) = self.sandbox.worker_lock.try_lock() else {
            bail!("a sandbox operation is in progress; retry handover once it finishes");
        };
        if self.sandbox.state.lock().unwrap().busy {
            bail!("a sandbox operation is in progress; retry handover once it finishes");
        }
        Ok(())
    }

    /// Atomically confirm no sandbox config update or worker is active, then
    /// seal while holding both locks in `worker_lock` -> `config_lock` order so
    /// a refused handover can never deadlock or suppress an active worker's
    /// durable outcome persistence.
    pub(crate) async fn drain_sandbox_for_handover(&self) -> Result<()> {
        let Ok(_work) = self.sandbox.worker_lock.try_lock() else {
            bail!("a sandbox operation is in progress; retry handover once it finishes");
        };
        let _cfg = self.sandbox.config_lock.lock().await;
        if self.sandbox.state.lock().unwrap().busy {
            bail!("a sandbox operation is in progress; retry handover once it finishes");
        }
        self.sandbox.seal();
        Ok(())
    }

    pub(crate) fn resume_sandbox_observer_if_watched(&self) {
        self.ensure_supervisor_observer();
    }

    /// Recover any interrupted operation or durable `LifecycleIntent` left
    /// behind by a crash or handover before this daemon started.
    pub(super) async fn recover_sandbox_intent(&self, mgr: &Arc<SandboxManager>) {
        let mut active = match mgr.active_state() {
            Ok(a) => a,
            Err(e) => {
                log!(self.config.log, "yori: sandbox state could not be read: {e}");
                return;
            }
        };
        if let Some((op_id, action)) = active.active_operation.take() {
            active.next_operation_id = active.next_operation_id.max(op_id + 1);
            active.last_operation = Some(OperationOutcome {
                id: op_id,
                action,
                ok: false,
                error: Some("daemon restarted while sandbox operation was in progress".into()),
            });
            let _ = mgr.save_active_state(&active);
        }
        let Some(intent) = active.intent.clone() else { return };
        match intent {
            LifecycleIntent::Resetting { generation, public_key, extra_public_keys } => {
                if !mgr.is_supported() {
                    log!(self.config.log, "yori: deferring pending sandbox reset recovery on unsupported host");
                    return;
                }
                self.finish_reset_intent(
                    mgr,
                    ResetRecovery { active, generation, public_key, extra_keys: extra_public_keys },
                )
                .await;
            }
            LifecycleIntent::Starting { generation, fresh_generation } => {
                self.finish_start_intent(mgr, active, generation, fresh_generation).await;
            }
        }
    }

    /// Reconcile `trust.json`'s `is_sandbox` flag on startup for an already-paired
    /// legacy v0.2.x loopback sandbox machine without granting any new pairing.
    pub(super) async fn reconcile_legacy_sandbox_classification(&self, mgr: &Arc<SandboxManager>) {
        let Ok(active) = mgr.active_state() else { return };
        if active.legacy_dir.is_none() {
            return;
        }
        let Ok(Some(key)) = persisted_key(&active, mgr.paths()) else { return };
        let _one = self.trust.changing.lock().await;
        let needs_flag = self
            .store(|t| t.machine(&key).is_some_and(|m| !m.is_sandbox && super::trust::is_loopback_only(&m.addresses)))
            .unwrap_or(false);
        if needs_flag {
            let _ = self.write_trust(move |t| t.set_machine_sandbox(&key, true)).await;
        }
    }

    async fn finish_reset_intent(&self, mgr: &Arc<SandboxManager>, reset: ResetRecovery) {
        let ResetRecovery { active, generation, public_key: key, extra_keys } = reset;
        let is_legacy = active.legacy_dir.is_some();
        if active.active_generation == Some(generation) {
            let m = mgr.clone();
            let stopped = tokio::task::spawn_blocking(move || m.stop())
                .await
                .map_err(anyhow::Error::from)
                .and_then(|r| r.map_err(anyhow::Error::from));
            if let Err(e) = stopped {
                log!(self.config.log, "yori: sandbox reset recovery could not stop supervisor: {e:#}");
                self.record_auth_failure(
                    SandboxPhase::RecoveryRequired,
                    format!("previous sandbox reset could not stop VM ({e:#}); run Reset disk again"),
                );
                return;
            }
        }
        let mut all_keys = std::collections::BTreeSet::new();
        for k in key
            .into_iter()
            .chain(extra_keys)
            .chain(active.enrolled_public_key.clone())
            .chain(mgr.orphaned_generation_keys())
        {
            all_keys.insert(k);
        }
        for key_str in all_keys {
            if let Ok(parsed) = yori_sandbox::parse_public_key(&key_str)
                && let Err(e) = self.forget_sandbox_machine(parsed, is_legacy).await
            {
                log!(self.config.log, "yori: sandbox reset trust cleanup failed: {e:#}");
                return;
            }
        }
        if let Err(e) = self.patch_sandbox_enabled(mgr, false).await {
            log!(self.config.log, "yori: sandbox reset recovery could not save enabled=false: {e:#}");
        }
        let m = mgr.clone();
        if let Err(e) = tokio::task::spawn_blocking(move || m.wipe_stopped_generation(Some(generation)))
            .await
            .map_err(anyhow::Error::from)
            .and_then(|r| r.map_err(anyhow::Error::from))
        {
            log!(self.config.log, "yori: sandbox reset recovery failed: {e:#}");
        }
    }

    /// Never commit `trust.json` without live QUIC proof-of-possession.
    /// Preserve `fresh_generation: true` while first-boot identity has not been
    /// written yet so adopted live-VM authentication or a subsequent Start can
    /// finish first enrollment without weakening checks on existing disks.
    async fn finish_start_intent(
        &self,
        mgr: &Arc<SandboxManager>,
        mut active: ActiveState,
        generation: u64,
        fresh_generation: bool,
    ) {
        if active.active_generation != Some(generation) {
            return;
        }
        if fresh_generation
            && active.enrolled_public_key.is_none()
            && matches!(active.load_identity(mgr.paths()), yori_sandbox::IdentityLoad::Missing)
        {
            return;
        }
        active.intent = None;
        let _ = mgr.save_active_state(&active);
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

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn same_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

struct ResetRecovery {
    active: ActiveState,
    generation: u64,
    public_key: Option<String>,
    extra_keys: Vec<String>,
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

pub(super) fn record_reset_intent(mgr: &SandboxManager) -> Result<(Option<u64>, bool, Vec<yori_net::PublicKey>)> {
    let mut active = match mgr.active_state() {
        Ok(a) => a,
        Err(yori_sandbox::SandboxError::RecoveryRequired(_)) => {
            let keys = dedup_parsed_keys(mgr.orphaned_generation_keys());
            return Ok((None, false, keys));
        }
        Err(err) => return Err(anyhow::Error::from(err)),
    };
    let generation = active.active_generation;
    let is_legacy = active.legacy_dir.is_some();
    let old_key = persisted_key(&active, mgr.paths())
        .ok()
        .flatten()
        .or_else(|| active.enrolled_public_key.as_deref().and_then(|k| yori_sandbox::parse_public_key(k).ok()));
    let primary_str = old_key.map(|k| k.to_string());
    let mut extra_set = std::collections::BTreeSet::new();
    if let Some(LifecycleIntent::Resetting { public_key, extra_public_keys, .. }) = &active.intent {
        for k in public_key.iter().chain(extra_public_keys.iter()) {
            extra_set.insert(k.clone());
        }
    }
    for k in mgr.orphaned_generation_keys() {
        extra_set.insert(k);
    }
    if let Some(ref p) = primary_str {
        extra_set.remove(p);
    }
    let extra_public_keys: Vec<String> = extra_set.into_iter().collect();
    if let Some(gen_id) = generation {
        active.intent = Some(LifecycleIntent::Resetting {
            generation: gen_id,
            public_key: primary_str.clone(),
            extra_public_keys: extra_public_keys.clone(),
        });
        mgr.save_active_state(&active).map_err(anyhow::Error::from)?;
    }
    let all = dedup_parsed_keys(primary_str.into_iter().chain(extra_public_keys));
    Ok((generation, is_legacy, all))
}

fn dedup_parsed_keys(keys: impl IntoIterator<Item = String>) -> Vec<yori_net::PublicKey> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for k in keys {
        if seen.insert(k.clone())
            && let Ok(parsed) = yori_sandbox::parse_public_key(&k)
        {
            out.push(parsed);
        }
    }
    out
}
