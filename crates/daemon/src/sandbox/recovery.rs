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
            LifecycleIntent::Resetting { generation, public_key, extra_public_keys, .. } => {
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
    /// Keeps the classification authoritative in memory even if `trust.json`
    /// cannot be persisted so clients never omit sandbox guardrails.
    pub(super) async fn reconcile_legacy_sandbox_classification(&self, mgr: &Arc<SandboxManager>) {
        let Ok(active) = mgr.active_state() else { return };
        if active.legacy_dir.is_none() {
            return;
        }
        let Ok(Some(key)) = persisted_key(&active, mgr.paths()) else { return };
        let _one = self.trust.changing.lock().await;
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
            self.sandbox.state.lock().unwrap().problems.push(format!(
                "could not persist legacy sandbox classification in trust.json ({err:#}); keeping sandbox guardrails active in memory"
            ));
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
        for k in key.into_iter().chain(extra_keys).chain(active.enrolled_public_key.clone()) {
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

pub(super) fn load_active_for_operation(
    mgr: &SandboxManager,
    kind: yori_sandbox::OperationKind,
) -> Result<ActiveState> {
    match mgr.active_state() {
        Ok(a) => Ok(a),
        Err(yori_sandbox::SandboxError::RecoveryRequired(_))
            if kind == yori_sandbox::OperationKind::ResetDisk && !mgr.paths().active_state_file().exists() =>
        {
            if !mgr.is_supported() {
                bail!("sandbox reset is not supported on this host");
            }
            Ok(synthetic_recovery_reset_state(mgr))
        }
        Err(err) => Err(anyhow::Error::from(err)),
    }
}

pub(super) fn synthetic_recovery_reset_state(mgr: &SandboxManager) -> ActiveState {
    let gens = yori_sandbox::instance::find_existing_generations(&mgr.paths().instance_root());
    let max_gen = gens.last().copied().unwrap_or(0);
    let primary_key = gens.last().copied().and_then(|g| mgr.generation_public_key(g));
    let extra_public_keys: Vec<String> =
        mgr.orphaned_generation_keys().into_iter().filter(|k| primary_key.as_deref() != Some(k.as_str())).collect();
    ActiveState {
        next_generation: max_gen.saturating_add(1).max(1),
        active_generation: gens.last().copied(),
        intent: gens.last().copied().map(|g| LifecycleIntent::Resetting {
            generation: g,
            public_key: primary_key.clone(),
            extra_public_keys,
            sweep_generations: gens,
        }),
        enrolled_public_key: primary_key,
        ..ActiveState::default()
    }
}

pub(super) async fn persist_operation_outcome(
    mgr: &Arc<SandboxManager>,
    me: std::sync::Weak<Daemon>,
    outcome: OperationOutcome,
) -> Result<()> {
    let m = mgr.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        if me.upgrade().is_none_or(|d| d.sandbox.is_sealed()) {
            return Ok(());
        }
        let mut active = m.active_state().map_err(anyhow::Error::from)?;
        active.active_operation = None;
        active.last_operation = Some(outcome);
        m.save_active_state(&active).map_err(anyhow::Error::from)
    })
    .await
    .map_err(anyhow::Error::from)
    .and_then(|r| r)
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

pub(super) fn record_reset_intent(
    mgr: &SandboxManager,
    expected_generation: Option<u64>,
) -> Result<(Option<u64>, bool, Vec<yori_net::PublicKey>)> {
    let mut active = match mgr.active_state() {
        Ok(a) => a,
        Err(yori_sandbox::SandboxError::RecoveryRequired(_)) if !mgr.paths().active_state_file().exists() => {
            if expected_generation.is_some() {
                bail!("sandbox generation changed; refresh and retry Reset disk");
            }
            let keys = dedup_parsed_keys(mgr.orphaned_generation_keys());
            return Ok((None, false, keys));
        }
        Err(err) => return Err(anyhow::Error::from(err)),
    };
    let generation = active.active_generation;
    if let Some(want) = expected_generation
        && generation != Some(want)
    {
        bail!("sandbox generation changed; refresh and retry Reset disk");
    }
    let is_legacy = active.legacy_dir.is_some();
    let old_key = persisted_key(&active, mgr.paths())
        .ok()
        .flatten()
        .or_else(|| active.enrolled_public_key.as_deref().and_then(|k| yori_sandbox::parse_public_key(k).ok()));
    let primary_str = old_key.map(|k| k.to_string());
    let extra_public_keys = collect_extra_reset_keys(&active, primary_str.as_deref());
    let sweep_generations = match &active.intent {
        Some(LifecycleIntent::Resetting { sweep_generations, .. }) => sweep_generations.clone(),
        _ => Vec::new(),
    };
    if let Some(gen_id) = generation {
        active.intent = Some(LifecycleIntent::Resetting {
            generation: gen_id,
            public_key: primary_str.clone(),
            extra_public_keys: extra_public_keys.clone(),
            sweep_generations,
        });
        mgr.save_active_state(&active).map_err(anyhow::Error::from)?;
    }
    let all = dedup_parsed_keys(primary_str.into_iter().chain(extra_public_keys));
    Ok((generation, is_legacy, all))
}

fn collect_extra_reset_keys(active: &ActiveState, primary: Option<&str>) -> Vec<String> {
    let mut extra_set = std::collections::BTreeSet::new();
    if let Some(LifecycleIntent::Resetting { public_key, extra_public_keys, .. }) = &active.intent {
        extra_set.extend(public_key.iter().chain(extra_public_keys.iter()).cloned());
    }
    if let Some(p) = primary {
        extra_set.remove(p);
    }
    extra_set.into_iter().collect()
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
