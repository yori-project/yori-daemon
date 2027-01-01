//! Read-only inspection and one-time import of legacy v0.2.x `sandbox.toml`.

use crate::config::{MountSpec, NetworkMode, SandboxConfig, SandboxPaths};
use crate::instance::ActiveState;
use crate::provider::SandboxError;
use std::fs;
use std::path::Path;

/// Policy for handling unpinned v0.2.x legacy mounts during preflight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LegacyMountPreflightMode {
    /// Every legacy mount must be accessible, unaltered, and pinned.
    Strict,
    /// Pin accessible, unaltered legacy mounts and keep broken/stalled ones
    /// unpinned so scalar edits, Stop, or mount removal can still succeed.
    BestEffort,
}

/// Pre-validated legacy mount identities captured outside daemon commit locks.
#[derive(Clone, Debug)]
pub struct PreparedLegacyMounts {
    pub(crate) mounts: Vec<MountSpec>,
    pub(crate) allow_unpinned: bool,
    pub(crate) unpinned_fallback: bool,
}

impl PreparedLegacyMounts {
    /// Empty preflight result when no pending legacy mounts exist.
    pub fn empty(mode: LegacyMountPreflightMode) -> Self {
        Self {
            mounts: Vec::new(),
            allow_unpinned: mode == LegacyMountPreflightMode::BestEffort,
            unpinned_fallback: false,
        }
    }

    /// Fallback when bounded best-effort preflight timed out on a stalled volume:
    /// preserve all legacy mounts unpinned without touching mount paths under locks.
    pub fn unpinned_fallback() -> Self {
        Self { mounts: Vec::new(), allow_unpinned: true, unpinned_fallback: true }
    }
}

/// Read-only diagnostic when a legacy `sandbox.toml` is still pending import
/// and fails validation/parsing. Never triggers after migration completes.
pub fn pending_legacy_config_problem(paths: &SandboxPaths) -> Option<String> {
    inspect_pending_legacy_config(paths, false).and_then(Result::err)
}

/// True when `config.toml` is still absent while a legacy `sandbox.toml`
/// exists and must be imported before using fresh defaults.
pub fn has_pending_legacy_config(paths: &SandboxPaths) -> Result<bool, SandboxError> {
    if inspect_config_entry(&paths.config_file())? {
        return Ok(false);
    }
    let Some(legacy_cfg) = paths.legacy_config_file() else { return Ok(false) };
    inspect_config_entry(&legacy_cfg)
}

/// Read the effective desired sandbox config without mutating disk: if native
/// `config.toml` is absent and a pending legacy `sandbox.toml` exists, apply
/// the same conversion rules as one-time migration so status matches what the
/// next Start or config patch will apply.
pub(crate) fn load_effective_config_readonly(
    paths: &SandboxPaths,
    has_disk_or_unknown: bool,
) -> (SandboxConfig, Vec<String>) {
    if let Some(pending) = inspect_pending_legacy_config(paths, has_disk_or_unknown) {
        return match pending {
            Ok(cfg) => (cfg, Vec::new()),
            Err(legacy_err) => {
                let cfg = SandboxConfig { network: NetworkMode::Offline, ..SandboxConfig::default() };
                let mut problems = vec![legacy_err];
                if has_disk_or_unknown {
                    problems
                        .push("sandbox config.toml is missing for an existing disk; failing closed to offline".into());
                }
                (cfg, problems)
            }
        };
    }
    let cfg_file = paths.config_file();
    let loaded = SandboxConfig::load_detailed(&cfg_file);
    let (mut cfg, mut problems) = (loaded.config, loaded.problems);
    if !loaded.has_network && has_disk_or_unknown {
        cfg.network = NetworkMode::Offline;
        let state = if cfg_file.is_file() { "omits network policy" } else { "is missing" };
        problems.push(format!("sandbox config.toml {state} for an existing disk; failing closed to offline"));
    }
    (cfg, problems)
}

pub(crate) fn has_pending_legacy_mounts(paths: &SandboxPaths) -> bool {
    matches!(inspect_pending_legacy_config(paths, false), Some(Ok(cfg)) if !cfg.mounts.is_empty())
}

impl crate::SandboxManager {
    /// True when a pending legacy `sandbox.toml` still needs mount validation.
    pub fn has_pending_legacy_mounts(&self) -> bool {
        has_pending_legacy_mounts(&self.paths)
    }

    /// Validate and pin pending legacy mounts without mutating disk (intended
    /// to run outside daemon commit locks with a bounded timeout).
    pub fn prepare_pending_legacy_mounts(
        &self,
        mode: LegacyMountPreflightMode,
    ) -> Result<PreparedLegacyMounts, SandboxError> {
        prepare_pending_legacy_mounts(&self.paths, mode)
    }

    /// Like [`Self::active_state`], reusing pre-validated legacy mount pins so
    /// migration never blocks commit locks on disconnected volumes.
    pub fn active_state_with_prepared_legacy_mounts(
        &self,
        prepared: &PreparedLegacyMounts,
    ) -> Result<ActiveState, SandboxError> {
        crate::migration::ensure_migrated_state_with_prepared_mounts(
            &self.paths,
            crate::macos_locks::is_vm_lock_held_in,
            Some(prepared),
        )
    }

    /// Complete any pending legacy migration first, then reload `config.toml`
    /// before a partial patch, failing closed to `Offline` when an existing
    /// disk omits an explicit network policy.
    pub fn load_config_for_mutation(&self) -> Result<SandboxConfig, SandboxError> {
        self.load_config_for_mutation_with(None)
    }

    /// Like [`Self::load_config_for_mutation`], reusing pre-validated legacy
    /// mounts captured outside daemon commit locks.
    pub fn load_config_for_mutation_prepared(
        &self,
        prepared: &PreparedLegacyMounts,
    ) -> Result<SandboxConfig, SandboxError> {
        self.load_config_for_mutation_with(Some(prepared))
    }

    fn load_config_for_mutation_with(
        &self,
        prepared: Option<&PreparedLegacyMounts>,
    ) -> Result<SandboxConfig, SandboxError> {
        crate::reset_fs::ensure_unredirected_native_root(&self.paths)?;
        let active_res = match prepared {
            Some(prep) => self.active_state_with_prepared_legacy_mounts(prep),
            None => self.active_state(),
        };
        let state = match active_res {
            Ok(s) => Some(s),
            Err(err) if self.should_block_mutation_on_state_error(&err) => return Err(err),
            Err(_) => None,
        };
        let (mut cfg, has_network) = SandboxConfig::load_strict_detailed(&self.paths.config_file())?
            .unwrap_or((SandboxConfig::default(), false));
        if !has_network && (state.is_none() || crate::has_existing_disk(&self.paths, state.as_ref())) {
            cfg.network = NetworkMode::Offline;
        }
        Ok(cfg)
    }

    fn should_block_mutation_on_state_error(&self, err: &SandboxError) -> bool {
        if matches!(err, SandboxError::Io(_)) {
            return true;
        }
        if self.paths.config_file().is_file() {
            return false;
        }
        !matches!(err, SandboxError::RecoveryRequired(_)) || has_pending_legacy_config(&self.paths).unwrap_or(true)
    }
}

pub(crate) fn prepare_pending_legacy_mounts(
    paths: &SandboxPaths,
    mode: LegacyMountPreflightMode,
) -> Result<PreparedLegacyMounts, SandboxError> {
    match inspect_pending_legacy_config(paths, false) {
        None => Ok(PreparedLegacyMounts::empty(mode)),
        Some(Err(why)) => Err(SandboxError::Config(why)),
        Some(Ok(mut cfg)) => {
            if mode == LegacyMountPreflightMode::Strict {
                pin_legacy_mounts(&mut cfg, paths)?;
            } else {
                pin_legacy_mounts_best_effort(&mut cfg, paths);
            }
            Ok(PreparedLegacyMounts {
                mounts: cfg.mounts,
                allow_unpinned: mode == LegacyMountPreflightMode::BestEffort,
                unpinned_fallback: false,
            })
        }
    }
}

pub(crate) fn import_legacy_config_with_prepared(
    paths: &SandboxPaths,
    has_existing_disk: bool,
    prepared: Option<&PreparedLegacyMounts>,
) -> Result<bool, SandboxError> {
    let Some(legacy_cfg) = pending_legacy_config_path(paths)? else {
        return Ok(false);
    };
    let mut cfg = parse_legacy_config(&legacy_cfg, has_existing_disk).map_err(SandboxError::Config)?;
    if let Some(prep) = prepared {
        apply_prepared_legacy_mounts(&mut cfg, prep)?;
    } else {
        pin_legacy_mounts(&mut cfg, paths)?;
    }
    cfg.save(&paths.config_file())?;
    Ok(true)
}

fn pending_legacy_config_path(paths: &SandboxPaths) -> Result<Option<std::path::PathBuf>, SandboxError> {
    if inspect_config_entry(&paths.config_file())? {
        return Ok(None);
    }
    let Some(legacy_cfg) = paths.legacy_config_file() else {
        return Ok(None);
    };
    Ok(inspect_config_entry(&legacy_cfg)?.then_some(legacy_cfg))
}

/// Validate a single unpinned mount from a pending v0.2.x `sandbox.toml` using
/// the same strict canonical-path rule as native mounts: reject any redirected
/// leaf or ancestor directory before pinning its identity.
pub(crate) fn validate_pending_legacy_mount(
    mount: &crate::config::MountSpec,
    paths: &SandboxPaths,
) -> Result<(std::path::PathBuf, u64, u64), SandboxError> {
    let canonical = crate::mounts::validate_mount(mount, paths)?;
    if canonical != mount.host_path {
        return Err(SandboxError::Config(format!(
            "legacy mount '{}' now resolves to '{}'; remove and re-add the mount to confirm",
            mount.host_path.display(),
            canonical.display()
        )));
    }
    let (dev, ino) = crate::mounts::dir_identity(&canonical)?;
    Ok((canonical, dev, ino))
}

fn pin_legacy_mounts(cfg: &mut SandboxConfig, paths: &SandboxPaths) -> Result<(), SandboxError> {
    for mount in &mut cfg.mounts {
        if mount.host_dev.is_none() && mount.host_ino.is_none() {
            let (_, dev, ino) = validate_pending_legacy_mount(mount, paths)?;
            (mount.host_dev, mount.host_ino) = (Some(dev), Some(ino));
        }
    }
    crate::mounts::validate_pinned_mounts(&cfg.mounts, paths)
}

fn pin_legacy_mounts_best_effort(cfg: &mut SandboxConfig, paths: &SandboxPaths) {
    for mount in &mut cfg.mounts {
        if mount.host_dev.is_none()
            && mount.host_ino.is_none()
            && let Ok((_, dev, ino)) = validate_pending_legacy_mount(mount, paths)
        {
            (mount.host_dev, mount.host_ino) = (Some(dev), Some(ino));
        }
    }
}

fn apply_prepared_legacy_mounts(cfg: &mut SandboxConfig, prepared: &PreparedLegacyMounts) -> Result<(), SandboxError> {
    if prepared.unpinned_fallback {
        return Ok(());
    }
    if cfg.mounts.len() != prepared.mounts.len() {
        return Err(SandboxError::Config("legacy sandbox.toml mounts changed during migration; retry".into()));
    }
    for (mount, pinned) in cfg.mounts.iter_mut().zip(prepared.mounts.iter()) {
        apply_one_prevalidated_mount(mount, pinned, prepared.allow_unpinned)?;
    }
    Ok(())
}

fn apply_one_prevalidated_mount(
    mount: &mut MountSpec,
    pinned: &MountSpec,
    allow_unpinned: bool,
) -> Result<(), SandboxError> {
    let path_changed = mount.host_path != pinned.host_path || mount.guest_name != pinned.guest_name;
    let id_changed = mount.host_dev.is_some_and(|d| Some(d) != pinned.host_dev)
        || mount.host_ino.is_some_and(|i| Some(i) != pinned.host_ino);
    if path_changed || id_changed {
        return Err(SandboxError::Config("legacy sandbox.toml mounts changed during migration; retry".into()));
    }
    if !allow_unpinned && (pinned.host_dev.is_none() || pinned.host_ino.is_none()) {
        return Err(SandboxError::Config("legacy mount is missing validated directory identity".into()));
    }
    (mount.host_dev, mount.host_ino) = (pinned.host_dev, pinned.host_ino);
    Ok(())
}

fn inspect_pending_legacy_config(
    paths: &SandboxPaths,
    has_existing_disk: bool,
) -> Option<Result<SandboxConfig, String>> {
    if let Ok(Some(existing)) = ActiveState::load(&paths.active_state_file())
        && !existing.legacy_config_pending
    {
        return None;
    }
    if inspect_config_entry(&paths.config_file()).ok().unwrap_or(true) {
        return None;
    }
    let legacy_cfg = paths.legacy_config_file()?;
    match inspect_config_entry(&legacy_cfg) {
        Ok(false) => None,
        Ok(true) => Some(parse_legacy_config(&legacy_cfg, has_existing_disk)),
        Err(err) => Some(Err(format!("legacy sandbox config {} could not be inspected: {err}", legacy_cfg.display()))),
    }
}

fn parse_legacy_config(legacy_cfg: &Path, has_existing_disk: bool) -> Result<SandboxConfig, String> {
    let loaded = SandboxConfig::load_detailed(legacy_cfg);
    if !loaded.problems.is_empty() {
        return Err(format!(
            "legacy sandbox config {} could not be imported: {}",
            legacy_cfg.display(),
            loaded.problems.join("; ")
        ));
    }
    let mut cfg = loaded.config;
    if !loaded.has_network && has_existing_disk {
        cfg.network = NetworkMode::Offline;
    }
    if legacy_uses_manual_resources(legacy_cfg, &cfg) {
        cfg.resource_mode = crate::resources::ResourceMode::Manual;
    }
    Ok(cfg)
}

fn legacy_uses_manual_resources(legacy_cfg: &Path, cfg: &SandboxConfig) -> bool {
    let has_mode = crate::paths::read_regular_text_bounded(legacy_cfg, 64 * 1024)
        .ok()
        .flatten()
        .and_then(|t| t.parse::<toml::Table>().ok())
        .is_some_and(|tbl| tbl.contains_key("resource_mode"));
    !has_mode && (cfg.cpus != crate::config::DEFAULT_CPUS || cfg.memory_mib != crate::config::DEFAULT_MEMORY_MIB)
}

fn inspect_config_entry(path: &Path) -> Result<bool, SandboxError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(SandboxError::Io(format!("inspect {}: {e}", path.display()))),
    };
    if meta.file_type().is_symlink() {
        return match fs::metadata(path) {
            Ok(target) if target.is_file() => Ok(true),
            Ok(_) => {
                Err(SandboxError::Config(format!("sandbox config {} points to a non-regular file", path.display())))
            }
            Err(e) => {
                Err(SandboxError::Config(format!("sandbox config {} is an unresolved symlink: {e}", path.display())))
            }
        };
    }
    if !meta.file_type().is_file() {
        return Err(SandboxError::Config(format!("sandbox config {} is not a regular file", path.display())));
    }
    Ok(true)
}
