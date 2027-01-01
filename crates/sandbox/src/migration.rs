//! Backward-compatible v0.2.x legacy sandbox migration, scratch-home isolation
//! checks, and retryable legacy config import.

use crate::config::{MountSpec, SandboxConfig, SandboxPaths};
use crate::identity::{IdentityLoad, load_persisted_identity_at, parse_public_key};
use crate::instance::{ActiveState, InstanceFormat, has_existing_disk, try_find_existing_generations};
use crate::legacy_config::import_legacy_config_with_pinned;
pub use crate::legacy_config::{has_pending_legacy_config, pending_legacy_config_problem};
use crate::provider::SandboxError;
use std::fs;
use std::path::{Path, PathBuf};

/// Read-only inspection of durable instance state (or detected legacy v0.2.x
/// instance) without writing `active.json` or importing `sandbox.toml`.
pub fn inspect_active_state(
    paths: &SandboxPaths,
    is_legacy_live: impl Fn(&Path) -> bool,
) -> Result<ActiveState, SandboxError> {
    crate::reset_fs::ensure_unredirected_native_root(paths)?;
    let active_path = paths.active_state_file();
    if let Some(existing) = ActiveState::load(&active_path)? {
        validate_persisted_instance_dirs(&existing, paths)?;
        return Ok(existing);
    }
    check_no_orphaned_generations(paths, &is_legacy_live)?;
    // Keep read-only inspection independent of unreadable legacy config dirs.
    let pending = has_pending_legacy_config(paths).unwrap_or(true);
    Ok(match detect_legacy_instance(paths, is_legacy_live)? {
        Some(dir) => legacy_active_state(dir, pending),
        None => ActiveState { legacy_config_pending: pending, ..ActiveState::default() },
    })
}

/// Idempotently adopt or import a legacy v0.2.x sandbox into `YORI_HOME/sandbox/`.
pub fn ensure_migrated_state(
    paths: &SandboxPaths,
    is_legacy_live: impl Fn(&Path) -> bool,
) -> Result<ActiveState, SandboxError> {
    ensure_migrated_state_with_pinned_mounts(paths, is_legacy_live, None)
}

pub(crate) fn ensure_migrated_state_with_pinned_mounts(
    paths: &SandboxPaths,
    is_legacy_live: impl Fn(&Path) -> bool,
    prevalidated_mounts: Option<&[MountSpec]>,
) -> Result<ActiveState, SandboxError> {
    crate::reset_fs::ensure_unredirected_native_root(paths)?;
    let active_path = paths.active_state_file();
    if let Some(existing) = ActiveState::load(&active_path)? {
        return finish_existing_migrated_state(existing, paths, &active_path, prevalidated_mounts);
    }
    check_no_orphaned_generations(paths, &is_legacy_live)?;
    let legacy_dir = detect_legacy_instance(paths, is_legacy_live)?;
    let imported_cfg = import_legacy_config_with_pinned(paths, legacy_dir.is_some(), prevalidated_mounts)?;
    adopt_or_create_fresh_state(paths, legacy_dir, imported_cfg, &active_path)
}

fn finish_existing_migrated_state(
    mut existing: ActiveState,
    paths: &SandboxPaths,
    active_path: &Path,
    prevalidated_mounts: Option<&[MountSpec]>,
) -> Result<ActiveState, SandboxError> {
    validate_persisted_instance_dirs(&existing, paths)?;
    if existing.legacy_config_pending {
        let has_disk = existing.legacy_dir.is_some() || has_existing_disk(paths, Some(&existing));
        let _ = import_legacy_config_with_pinned(paths, has_disk, prevalidated_mounts)?;
        existing.legacy_config_pending = false;
        existing.save(active_path)?;
    }
    Ok(existing)
}

fn adopt_or_create_fresh_state(
    paths: &SandboxPaths,
    legacy_dir: Option<PathBuf>,
    imported_cfg: bool,
    active_path: &Path,
) -> Result<ActiveState, SandboxError> {
    if let Some(dir) = legacy_dir {
        return adopt_legacy_instance(paths, dir, active_path);
    }
    let state = ActiveState::default();
    if imported_cfg {
        state.save(active_path)?;
    }
    Ok(state)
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
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return Err(SandboxError::Config(format!(
            "refusing to use symlinked or non-directory {label} {}",
            path.display()
        )));
    }
    Ok(true)
}
fn validate_persisted_instance_dirs(state: &ActiveState, paths: &SandboxPaths) -> Result<(), SandboxError> {
    validate_persisted_legacy_dir(state, paths)?;
    if state.legacy_dir.is_none()
        && let Some(gen_id) = state.active_generation
    {
        let _ = crate::reset_fs::ensure_unredirected_native_gen_dir(&paths.generation_dir(gen_id))?;
    }
    Ok(())
}
/// Ensure persisted `legacy_dir` belongs to this home and never leaks into real Yori.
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

#[cfg(test)]
#[path = "migration_tests.rs"]
mod tests;
