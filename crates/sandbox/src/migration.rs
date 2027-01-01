//! Backward-compatible v0.2.x legacy sandbox migration, scratch-home isolation
//! checks, and retryable legacy config import.

use crate::config::{SandboxConfig, SandboxPaths};
use crate::identity::{IdentityLoad, load_persisted_identity_at, parse_public_key};
use crate::instance::{ActiveState, InstanceFormat, try_find_existing_generations};
use crate::provider::SandboxError;
use std::fs;
use std::path::{Path, PathBuf};

/// Read-only inspection of durable instance state (or detected legacy v0.2.x
/// instance) without writing `active.json` or importing `sandbox.toml`.
/// Safe for passive snapshots, status queries, and stopping a live legacy VM
/// even while a malformed legacy `sandbox.toml` blocks config import.
pub fn inspect_active_state(
    paths: &SandboxPaths,
    is_legacy_live: impl Fn(&Path) -> bool,
) -> Result<ActiveState, SandboxError> {
    crate::reset_fs::ensure_unredirected_native_root(paths)?;
    let active_path = paths.active_state_file();
    if let Some(existing) = ActiveState::load(&active_path)? {
        validate_persisted_legacy_dir(&existing, paths)?;
        return Ok(existing);
    }
    check_no_orphaned_generations(paths, &is_legacy_live)?;
    // Keep read-only inspection and live legacy VM shutdown independent of
    // unreadable legacy config directories; `pending_legacy_config_problem`
    // surfaces the error and `ensure_migrated_state` still fails closed.
    let pending = has_pending_legacy_config(paths).unwrap_or(true);
    Ok(match detect_legacy_instance(paths, is_legacy_live)? {
        Some(dir) => legacy_active_state(dir, pending),
        None => ActiveState { legacy_config_pending: pending, ..ActiveState::default() },
    })
}

/// Read-only diagnostic when a legacy `sandbox.toml` is still pending import
/// and fails validation/parsing. Never triggers after migration completes.
pub fn pending_legacy_config_problem(paths: &SandboxPaths) -> Option<String> {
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
        Ok(false) => return None,
        Ok(true) => {}
        Err(err) => {
            return Some(format!("legacy sandbox config {} could not be inspected: {err}", legacy_cfg.display()));
        }
    }
    let loaded = SandboxConfig::load_detailed(&legacy_cfg);
    (!loaded.problems.is_empty()).then(|| {
        format!("legacy sandbox config {} could not be imported: {}", legacy_cfg.display(), loaded.problems.join("; "))
    })
}

/// Idempotently adopt or import a legacy v0.2.x sandbox into `YORI_HOME/sandbox/`.
pub fn ensure_migrated_state(
    paths: &SandboxPaths,
    is_legacy_live: impl Fn(&Path) -> bool,
) -> Result<ActiveState, SandboxError> {
    crate::reset_fs::ensure_unredirected_native_root(paths)?;
    let active_path = paths.active_state_file();
    if let Some(mut existing) = ActiveState::load(&active_path)? {
        validate_persisted_legacy_dir(&existing, paths)?;
        if existing.legacy_config_pending {
            let _ = import_legacy_config_if_needed(paths, existing.legacy_dir.is_some())?;
            existing.legacy_config_pending = false;
            existing.save(&active_path)?;
        }
        return Ok(existing);
    }
    check_no_orphaned_generations(paths, &is_legacy_live)?;
    let legacy_dir = detect_legacy_instance(paths, is_legacy_live)?;
    let imported_cfg = import_legacy_config_if_needed(paths, legacy_dir.is_some())?;
    match legacy_dir {
        Some(dir) => adopt_legacy_instance(paths, dir, &active_path),
        None => {
            let state = ActiveState::default();
            if imported_cfg {
                state.save(&active_path)?;
            }
            Ok(state)
        }
    }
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

fn legacy_active_state(legacy_dir: PathBuf, legacy_config_pending: bool) -> ActiveState {
    ActiveState {
        format: InstanceFormat::LegacyDirectBoot,
        active_generation: Some(1),
        next_generation: 2,
        legacy_dir: Some(legacy_dir),
        legacy_config_pending,
        ..ActiveState::default()
    }
}

/// Detect an unredirected legacy v0.2.x sandbox instance directory under
/// `YORI_APP_HOME/sandbox/default` (either running or holding persisted files).
pub fn detect_legacy_instance(
    paths: &SandboxPaths,
    is_legacy_live: impl Fn(&Path) -> bool,
) -> Result<Option<PathBuf>, SandboxError> {
    let Some(dir) = inspect_non_active_legacy_dir(paths)? else { return Ok(None) };
    Ok((is_legacy_live(&dir) || has_legacy_files(&dir)?).then_some(dir))
}

/// Return an existing, unredirected, scratch-safe legacy instance directory if
/// present, or `Err` if the path is redirected, unreadable, or leaks into the
/// real user home from a scratch daemon home.
pub(crate) fn inspect_non_active_legacy_dir(paths: &SandboxPaths) -> Result<Option<PathBuf>, SandboxError> {
    let Some(dir) = paths.legacy_instance_dir() else { return Ok(None) };
    if !ensure_unredirected_legacy_dir(&dir)? {
        return Ok(None);
    }
    reject_scratch_pointing_at_real_legacy(&dir, paths)?;
    Ok(Some(dir))
}

/// Detect an unredirected legacy v0.2.x sandbox instance using `vm.lock` probing.
pub fn detect_legacy_instance_with_lock(paths: &SandboxPaths) -> Result<Option<PathBuf>, SandboxError> {
    detect_legacy_instance(paths, crate::macos_locks::is_vm_lock_held_in)
}

/// Verify that a legacy instance directory (and its immediate `sandbox` parent)
/// is not a symlink or non-directory. Returns `Ok(false)` when absent.
pub(crate) fn ensure_unredirected_legacy_dir(legacy_dir: &Path) -> Result<bool, SandboxError> {
    if let Some(parent) = legacy_dir.parent()
        && !check_unredirected_dir(parent, "legacy sandbox parent")?
    {
        return Ok(false);
    }
    check_unredirected_dir(legacy_dir, "legacy sandbox directory")
}

fn check_unredirected_dir(path: &Path, label: &str) -> Result<bool, SandboxError> {
    let meta = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(SandboxError::Io(format!("inspect {label} {}: {e}", path.display()))),
        Ok(m) => m,
    };
    if meta.file_type().is_symlink() {
        return Err(SandboxError::Config(format!("refusing to use symlinked {label} {}", path.display())));
    }
    if !meta.file_type().is_dir() {
        return Err(SandboxError::Config(format!("{label} {} is not a directory", path.display())));
    }
    Ok(true)
}

/// Ensure a persisted `legacy_dir` belongs to this daemon home, is not a
/// symlinked directory, and (for scratch homes) never points into the real
/// user's desktop Yori sandbox installation.
pub fn validate_persisted_legacy_dir(state: &ActiveState, paths: &SandboxPaths) -> Result<(), SandboxError> {
    let Some(legacy) = state.legacy_dir.as_deref() else { return Ok(()) };
    if !paths.legacy_instance_dir().as_deref().is_some_and(|allowed| same_or_canonical(legacy, allowed)) {
        return Err(SandboxError::Config(
            "persisted legacy sandbox path does not belong to this home; restore YORI_APP_HOME or inspect active.json before resetting".into(),
        ));
    }
    let _ = ensure_unredirected_legacy_dir(legacy)?;
    reject_scratch_pointing_at_real_legacy(legacy, paths)
}

/// Read EVERY valid persisted legacy sandbox identity key from both
/// `identity.json` and `state.json` independently so corrupt or conflicting
/// files never leave a legacy key unblocked from host admission.
pub fn discover_legacy_identity_keys(paths: &SandboxPaths) -> Vec<yori_net::PublicKey> {
    let Some(dir) = paths.legacy_instance_dir() else { return Vec::new() };
    if !ensure_unredirected_legacy_dir(&dir).ok().unwrap_or(false)
        || reject_scratch_pointing_at_real_legacy(&dir, paths).is_err()
    {
        return Vec::new();
    }
    let mut keys = Vec::new();
    for name in ["identity.json", "state.json"] {
        if let IdentityLoad::Valid(id) = load_persisted_identity_at(&dir.join(name))
            && let Ok(pk) = parse_public_key(&id.public_key)
            && !keys.contains(&pk)
        {
            keys.push(pk);
        }
    }
    keys
}

/// Read the unambiguous persisted legacy sandbox identity key directly from
/// `legacy_dir`, returning `None` if `identity.json` is corrupt or disagrees
/// with `state.json`.
pub fn discover_legacy_identity_key(paths: &SandboxPaths) -> Option<yori_net::PublicKey> {
    let dir = paths.legacy_instance_dir()?;
    if !ensure_unredirected_legacy_dir(&dir).ok().unwrap_or(false)
        || reject_scratch_pointing_at_real_legacy(&dir, paths).is_err()
    {
        return None;
    }
    let primary = load_persisted_identity_at(&dir.join("identity.json"));
    let legacy = load_persisted_identity_at(&dir.join("state.json"));
    match (primary, legacy) {
        (IdentityLoad::Valid(a), IdentityLoad::Valid(b)) if a.public_key != b.public_key => None,
        (IdentityLoad::Valid(id), _) | (IdentityLoad::Missing, IdentityLoad::Valid(id)) => {
            parse_public_key(&id.public_key).ok()
        }
        _ => None,
    }
}

fn has_legacy_files(dir: &Path) -> Result<bool, SandboxError> {
    Ok(inspect_path_kind(&dir.join("disk.img"), false)?
        || inspect_path_kind(&dir.join("state.json"), false)?
        || inspect_path_kind(&dir.join("identity.json"), false)?)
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

fn inspect_path_kind(path: &Path, want_dir: bool) -> Result<bool, SandboxError> {
    match fs::metadata(path) {
        Ok(meta) => Ok(if want_dir { meta.is_dir() } else { meta.is_file() }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(SandboxError::Io(format!("inspect {}: {e}", path.display()))),
    }
}

fn reject_scratch_pointing_at_real_legacy(legacy_dir: &Path, paths: &SandboxPaths) -> Result<(), SandboxError> {
    let Some(user_home) = paths.user_home.as_deref() else { return Ok(()) };
    if same_or_canonical(&paths.yori_home, &user_home.join(".yori")) {
        return Ok(());
    }
    let real_app = user_home.join("Library/Application Support/Yori");
    let probes = [
        legacy_dir.to_path_buf(),
        legacy_dir.join("disk.img"),
        legacy_dir.join("state.json"),
        legacy_dir.join("identity.json"),
        legacy_dir.join("seed"),
        legacy_dir.join("seed/host.pub"),
        legacy_dir.join("seed/retired-hosts.pub"),
        legacy_dir.join("seed/sandbox-config.json"),
        legacy_dir.join("seed/yori-linux-aarch64"),
        legacy_dir.join("boot"),
        legacy_dir.join("boot/vmlinux"),
        legacy_dir.join("boot/initrd.img"),
        legacy_dir.join("staging"),
        legacy_dir.join("vm.lock"),
        legacy_dir.join("vm.sock"),
        legacy_dir.join("launch.json"),
        legacy_dir.join("console.log"),
        legacy_dir.join("startup.err"),
    ];
    if crate::path_identity::paths_overlap_by_identity(legacy_dir, &real_app) {
        return Err(SandboxError::Config(
            "refusing to adopt legacy sandbox resolving into the real user Yori folder from a scratch YORI_HOME".into(),
        ));
    }
    for probe in probes.into_iter().skip(1) {
        if probe_overlaps_real_legacy(&probe, legacy_dir, &real_app)? {
            return Err(SandboxError::Config(
                "refusing to adopt legacy sandbox resolving into the real user Yori folder from a scratch YORI_HOME"
                    .into(),
            ));
        }
    }
    Ok(())
}

fn probe_overlaps_real_legacy(probe: &Path, legacy_dir: &Path, real_app: &Path) -> Result<bool, SandboxError> {
    let meta = match fs::symlink_metadata(probe) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(SandboxError::Io(format!("inspect {}: {e}", probe.display()))),
    };
    let target = if meta.file_type().is_symlink() {
        let link = fs::read_link(probe).map_err(|e| SandboxError::Io(format!("readlink {}: {e}", probe.display())))?;
        if link.is_absolute() { link } else { probe.parent().unwrap_or(legacy_dir).join(link) }
    } else {
        probe.to_path_buf()
    };
    Ok(crate::path_identity::paths_overlap_by_identity(probe, real_app)
        || crate::path_identity::paths_overlap_by_identity(&target, real_app))
}

fn same_or_canonical(a: &Path, b: &Path) -> bool {
    crate::path_identity::paths_same_by_identity(a, b)
}

fn check_no_orphaned_generations(
    paths: &SandboxPaths,
    is_legacy_live: &impl Fn(&Path) -> bool,
) -> Result<(), SandboxError> {
    let gens = try_find_existing_generations(&paths.instance_root())?;
    let Some(&max_gen) = gens.last() else { return Ok(()) };
    if detect_legacy_instance(paths, is_legacy_live)?.is_some() {
        return Err(SandboxError::RecoveryRequired(format!(
            "sandbox metadata (active.json) is missing while both generation gen-{max_gen} and a legacy sandbox exist on disk; run Reset disk with --all-generations to recover"
        )));
    }
    Err(SandboxError::RecoveryRequired(format!(
        "sandbox metadata (active.json) is missing while generation gen-{max_gen} exists on disk; run Reset disk to recover"
    )))
}

fn adopt_legacy_instance(
    paths: &SandboxPaths,
    legacy_dir: PathBuf,
    active_path: &Path,
) -> Result<ActiveState, SandboxError> {
    reject_scratch_pointing_at_real_legacy(&legacy_dir, paths)?;
    if !paths.config_file().is_file() {
        SandboxConfig { network: crate::config::NetworkMode::Offline, ..SandboxConfig::default() }
            .save(&paths.config_file())?;
    }
    let state = legacy_active_state(legacy_dir, false);
    state.save(active_path)?;
    Ok(state)
}

fn import_legacy_config_if_needed(paths: &SandboxPaths, has_legacy_instance: bool) -> Result<bool, SandboxError> {
    let dst = paths.config_file();
    if inspect_config_entry(&dst)? {
        return Ok(false);
    }
    let Some(legacy_cfg) = paths.legacy_config_file() else { return Ok(false) };
    if !inspect_config_entry(&legacy_cfg)? {
        return Ok(false);
    }
    let cfg = load_legacy_config_strict(&legacy_cfg, has_legacy_instance)?;
    cfg.save(&dst)?;
    Ok(true)
}

fn load_legacy_config_strict(legacy_cfg: &Path, has_legacy_instance: bool) -> Result<SandboxConfig, SandboxError> {
    let loaded = SandboxConfig::load_detailed(legacy_cfg);
    if !loaded.problems.is_empty() {
        return Err(SandboxError::Config(format!(
            "legacy sandbox config {} could not be imported: {}",
            legacy_cfg.display(),
            loaded.problems.join("; ")
        )));
    }
    let mut cfg = loaded.config;
    if !loaded.has_network && has_legacy_instance {
        cfg.network = crate::config::NetworkMode::Offline;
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

#[cfg(test)]
#[path = "migration_tests.rs"]
mod tests;
