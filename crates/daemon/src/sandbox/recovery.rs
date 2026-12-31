//! Startup sandbox intent recovery, handover fencing, and operation state helpers.

use super::trust::persisted_key;
use crate::Daemon;
use crate::config::Launch;
use crate::log::log;
use anyhow::{Result, bail};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use yori_sandbox::{
    ActiveState, LifecycleIntent, OperationOutcome, ProgressStage, SandboxManager, SandboxPaths, SandboxPhase,
    SandboxProgress,
};

const PROGRESS_THROTTLE: Duration = Duration::from_millis(120);

impl Daemon {
    /// Resolve daemon sandbox paths, ensuring scratch `YORI_HOME` daemons
    /// never inherit or adopt the real desktop app/config sandbox installation.
    pub(super) fn sandbox_paths(&self, home: &Path) -> SandboxPaths {
        let user_home = Some(self.config.places.home.clone());
        let updater_dir = self.config.updater.as_deref().and_then(Path::parent).map(Path::to_path_buf);
        if !matches!(self.config.launch, Launch::Process { .. }) {
            // In-process scratch daemons stay strictly isolated under `home`
            // and never inherit desktop or environment legacy sandbox paths.
            return SandboxPaths::for_daemon(home.to_path_buf(), None, None, user_home, updater_dir);
        }
        let is_default_home = home == self.config.places.home.join(".yori");
        let real_app_home =
            cfg!(target_os = "macos").then(|| self.config.places.home.join("Library/Application Support/Yori"));
        let real_cfg_home = env_path("XDG_CONFIG_HOME")
            .map(|d| d.join("yori"))
            .unwrap_or_else(|| self.config.places.home.join(".config/yori"));

        let legacy_app_home = env_path("YORI_APP_HOME")
            .filter(|p| is_default_home || !real_app_home.as_deref().is_some_and(|r| legacy_app_overlaps_real(p, r)))
            .or_else(|| is_default_home.then_some(real_app_home).flatten());
        let legacy_config_home = env_path("YORI_CONFIG_HOME")
            .filter(|p| is_default_home || !legacy_cfg_overlaps_real(p, &real_cfg_home))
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
    /// a blocked config validation or active worker refuses handover immediately.
    pub(crate) async fn drain_sandbox_for_handover(&self) -> Result<()> {
        let Ok(_work) = self.sandbox.worker_lock.try_lock() else {
            bail!("a sandbox operation is in progress; retry handover once it finishes");
        };
        let Ok(_cfg) = self.sandbox.config_lock.try_lock() else {
            bail!("a sandbox configuration update is in progress; retry handover once it finishes");
        };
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
        let reset_op = peek_recoverable_reset_op(&active, mgr.is_supported());
        if reset_op.is_none()
            && let Some((op_id, action)) = active.active_operation.take()
        {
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
            LifecycleIntent::Resetting {
                generation,
                public_key,
                extra_public_keys,
                sweep_generations: _,
                orphan_only,
            } => {
                if !mgr.is_supported() {
                    log!(self.config.log, "yori: deferring pending sandbox reset recovery on unsupported host");
                    return;
                }
                let res = self
                    .finish_reset_intent(
                        mgr,
                        ResetRecovery {
                            active,
                            generation,
                            public_key,
                            extra_keys: extra_public_keys,
                            orphan_only,
                            reset_op,
                        },
                    )
                    .await;
                if let Some((op_id, action)) = reset_op {
                    self.record_recovered_reset_outcome(mgr, op_id, action, res);
                }
            }
            LifecycleIntent::Starting { generation, fresh_generation } => {
                self.finish_start_intent(mgr, active, generation, fresh_generation).await;
            }
        }
    }

    /// Reconcile `trust.json`'s `is_sandbox` flag on startup for an already-paired
    /// legacy v0.2.x loopback sandbox machine without granting any new pairing.
    /// Blocks any persisted sandbox key from inbound host admission regardless
    /// of whether an outbound machine entry is still present.
    pub(super) async fn reconcile_legacy_sandbox_classification(&self, mgr: &Arc<SandboxManager>) {
        let (key, is_legacy) = match mgr.active_state() {
            Ok(active) => (resolve_persisted_sandbox_key(&active, mgr.paths()), active.legacy_dir.is_some()),
            Err(_) => (yori_sandbox::instance::discover_legacy_identity_key(mgr.paths()), true),
        };
        let Some(key) = key else { return };
        let _one = self.trust.changing.lock().await;
        self.identity.block_sandbox_key(Some(key));
        self.warn_if_legacy_sandbox_has_host_grant(&key);
        if !is_legacy {
            return;
        }
        let matches_legacy_loopback = self
            .store(|t| t.machine(&key).is_some_and(|m| m.is_sandbox || super::trust::is_loopback_only(&m.addresses)))
            .unwrap_or(false);
        if !matches_legacy_loopback {
            return;
        }
        self.sandbox.state.lock().unwrap().legacy_sandbox_key = Some(key);
        let needs_flag = self
            .store(|t| t.machine(&key).is_some_and(|m| !m.is_sandbox && super::trust::is_loopback_only(&m.addresses)))
            .unwrap_or(false);
        if needs_flag && let Err(err) = self.write_trust(move |t| t.set_machine_sandbox(&key, true)).await {
            log!(self.config.log, "yori: failed to persist legacy sandbox classification in trust.json: {err:#}");
            self.sandbox.state.lock().unwrap().migration_problems.push(format!(
                "could not persist legacy sandbox classification in trust.json ({err:#}); keeping sandbox guardrails active in memory"
            ));
        }
    }

    fn warn_if_legacy_sandbox_has_host_grant(&self, key: &yori_net::PublicKey) {
        if !self.store(|t| t.device(key).is_some() || t.member(key).is_some()).unwrap_or(false) {
            return;
        }
        let hex = key.fingerprint().hex();
        log!(self.config.log, "yori: sandbox key {hex} also has host trust; blocking inbound admission");
        self.sandbox.state.lock().unwrap().migration_problems.push(format!(
            "sandbox key {hex} also has a host device or session-member grant; inbound host access is blocked — remove that grant with `yori trust rm {hex}`"
        ));
    }

    async fn finish_reset_intent(&self, mgr: &Arc<SandboxManager>, reset: ResetRecovery) -> Result<()> {
        let ResetRecovery { active, generation, public_key: key, extra_keys, orphan_only, reset_op } = reset;
        let is_legacy = active.legacy_dir.is_some();
        let active_matches = active.active_generation == Some(generation);
        let orphan_only_sweep = active.active_generation.is_none() && orphan_only;
        if !active_matches && !orphan_only_sweep {
            let why = format!(
                "stale sandbox reset intent for generation {generation} does not match active generation {:?}; inspect active.json before resetting",
                active.active_generation
            );
            log!(self.config.log, "yori: {why}");
            self.record_auth_failure(SandboxPhase::RecoveryRequired, why.clone());
            bail!(why);
        }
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
            return Err(e);
        }
        let mut all_keys = std::collections::BTreeSet::new();
        for k in key.into_iter().chain(extra_keys).chain(active.enrolled_public_key.clone()) {
            all_keys.insert(k);
        }
        for key_str in all_keys {
            if let Ok(parsed) = yori_sandbox::parse_public_key(&key_str)
                && let Err(e) = self.forget_sandbox_machine(parsed, is_legacy).await
            {
                log!(self.config.log, "yori: sandbox reset trust cleanup failed: {e:#}");
                return Err(e);
            }
        }
        let save_err = self.patch_sandbox_enabled(mgr, false).await.err();
        let completed = reset_op.map(|(op_id, action)| OperationOutcome {
            id: op_id,
            action,
            ok: save_err.is_none(),
            error: save_err
                .as_ref()
                .map(|e| format!("sandbox disk reset completed, but saving enabled=false failed: {e:#}")),
        });
        // `Some(0)` requires `active_generation == None` under `instance_lock`,
        // preventing an orphan-only sweep from deleting a newer active disk.
        let expected = Some(if active_matches { generation } else { 0 });
        let m = mgr.clone();
        if let Err(e) = tokio::task::spawn_blocking(move || m.wipe_stopped_generation_with_outcome(expected, completed))
            .await
            .map_err(anyhow::Error::from)
            .and_then(|r| r.map_err(anyhow::Error::from))
        {
            log!(self.config.log, "yori: sandbox reset recovery failed: {e:#}");
            return Err(e);
        }
        if let Some(err) = save_err {
            log!(self.config.log, "yori: sandbox reset recovery could not save enabled=false: {err:#}");
            bail!("sandbox disk reset completed, but saving enabled=false failed: {err:#}");
        }
        Ok(())
    }

    fn record_recovered_reset_outcome(
        &self,
        mgr: &Arc<SandboxManager>,
        op_id: u64,
        action: yori_sandbox::OperationKind,
        res: Result<()>,
    ) {
        let Ok(mut state) = mgr.active_state() else { return };
        state.active_operation = None;
        state.next_operation_id = state.next_operation_id.max(op_id + 1);
        state.last_operation = Some(match res {
            Ok(()) => OperationOutcome { id: op_id, action, ok: true, error: None },
            Err(err) => OperationOutcome { id: op_id, action, ok: false, error: Some(err.to_string()) },
        });
        let _ = mgr.save_active_state(&state);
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
}

pub(super) struct ProgressRelay {
    me: std::sync::Weak<Daemon>,
    last_push: Instant,
    last_stage: Option<ProgressStage>,
}

impl ProgressRelay {
    pub(super) fn new(me: std::sync::Weak<Daemon>) -> Self {
        Self { me, last_push: Instant::now() - PROGRESS_THROTTLE, last_stage: None }
    }

    pub(super) fn push(&mut self, progress: SandboxProgress) {
        let now = Instant::now();
        if self.last_stage != Some(progress.stage) || now.duration_since(self.last_push) >= PROGRESS_THROTTLE {
            self.last_stage = Some(progress.stage);
            self.last_push = now;
            if let Some(d) = self.me.upgrade() {
                d.set_sandbox_progress(progress);
            }
        }
    }
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn legacy_app_overlaps_real(candidate: &Path, real_app_home: &Path) -> bool {
    let probes = [
        candidate.to_path_buf(),
        candidate.join("sandbox"),
        candidate.join("sandbox/default"),
        candidate.join("sandbox/default/disk.img"),
        candidate.join("sandbox/default/seed"),
        candidate.join("sandbox/default/staging"),
        candidate.join("sandbox/images/debian-arm64"),
    ];
    probes.iter().any(|p| path_inside_or_same(p, real_app_home))
}

fn legacy_cfg_overlaps_real(candidate: &Path, real_cfg_home: &Path) -> bool {
    path_inside_or_same(candidate, real_cfg_home) || path_inside_or_same(&candidate.join("sandbox.toml"), real_cfg_home)
}

fn path_inside_or_same(path: &Path, dir: &Path) -> bool {
    let dir_res = resolve_existing_prefix(dir);
    let path_res = resolve_existing_prefix(path);
    path_res == dir_res || path_res.starts_with(&dir_res)
}

fn resolve_existing_prefix(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    let mut tail = Vec::new();
    let mut cur = path;
    while let Some(name) = cur.file_name() {
        tail.push(name.to_os_string());
        let Some(parent) = cur.parent() else { break };
        if let Ok(mut resolved) = std::fs::canonicalize(parent) {
            for part in tail.into_iter().rev() {
                resolved.push(part);
            }
            return resolved;
        }
        cur = parent;
    }
    path.to_path_buf()
}

struct ResetRecovery {
    active: ActiveState,
    generation: u64,
    public_key: Option<String>,
    extra_keys: Vec<String>,
    orphan_only: bool,
    reset_op: Option<(u64, yori_sandbox::OperationKind)>,
}

fn resolve_persisted_sandbox_key(active: &ActiveState, paths: &SandboxPaths) -> Option<yori_net::PublicKey> {
    persisted_key(active, paths)
        .ok()
        .flatten()
        .or_else(|| active.enrolled_public_key.as_deref().and_then(|s| yori_sandbox::parse_public_key(s).ok()))
}

fn peek_recoverable_reset_op(active: &ActiveState, supported: bool) -> Option<(u64, yori_sandbox::OperationKind)> {
    if !supported || !matches!(active.intent, Some(LifecycleIntent::Resetting { .. })) {
        return None;
    }
    match active.active_operation {
        Some((op_id, yori_sandbox::OperationKind::ResetDisk)) => Some((op_id, yori_sandbox::OperationKind::ResetDisk)),
        _ => None,
    }
}
