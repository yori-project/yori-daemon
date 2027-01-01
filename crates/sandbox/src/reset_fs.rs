//! Locked, identity-verified filesystem wiping for native generation and
//! legacy v0.2.x sandbox directories.

use crate::identity::IdentityLoad;
use crate::provider::SandboxError;
use std::fs;
use std::path::Path;

/// Acquire `vm.lock` non-blockingly and delete generation files.
pub(crate) fn remove_generation_files(dir: &Path, is_legacy: bool) -> Result<(), SandboxError> {
    let _vm_lock = crate::macos_locks::acquire_vm_lock_nonblocking_in(dir)?;
    clear_generation_dir(dir, is_legacy)
}

/// Policy governing identity verification under `vm.lock` before deleting files.
pub(crate) enum WipeIdentityPolicy<'a> {
    /// Target's on-disk identity was confirmed before reset: reject both a
    /// changed valid identity and a vanished/unreadable one while disk data remains.
    ConfirmedOnDisk { expected_gen: Option<u64>, expected_key: Option<&'a str> },
    /// Target's on-disk identity was already missing/corrupt when explicit reset
    /// began: still reject any valid identity that disagrees with `expected_key`.
    AllowMissingOnDisk { expected_gen: Option<u64>, expected_key: Option<&'a str> },
}

/// Acquire `vm.lock`, revalidate persisted identity against `policy`, and only
/// then delete generation files.
pub(crate) fn remove_verified_generation_files(
    dir: &Path,
    is_legacy: bool,
    policy: WipeIdentityPolicy<'_>,
) -> Result<(), SandboxError> {
    let _vm_lock = crate::macos_locks::acquire_vm_lock_nonblocking_in(dir)?;
    verify_wipe_target_identity(dir, is_legacy, policy)?;
    clear_generation_dir(dir, is_legacy)
}

fn verify_wipe_target_identity(
    dir: &Path,
    is_legacy: bool,
    policy: WipeIdentityPolicy<'_>,
) -> Result<(), SandboxError> {
    let (expected_gen, expected_key, require_on_disk) = match policy {
        WipeIdentityPolicy::ConfirmedOnDisk { expected_gen, expected_key } => (expected_gen, expected_key, true),
        WipeIdentityPolicy::AllowMissingOnDisk { expected_gen, expected_key } => (expected_gen, expected_key, false),
    };
    let loaded = if is_legacy {
        crate::identity::load_legacy_dir_identity_for_reset(dir)
    } else {
        crate::identity::load_persisted_identity_at(&dir.join("identity.json"))
    };
    match loaded {
        IdentityLoad::Valid(id) => {
            if !is_legacy && expected_gen.is_some_and(|g| id.generation != g) {
                return Err(SandboxError::RecoveryRequired(
                    "sandbox disk identity generation changed before wipe; refresh and retry Reset disk".into(),
                ));
            }
            if expected_key != Some(id.public_key.as_str()) {
                return Err(SandboxError::RecoveryRequired(
                    "sandbox disk identity changed before wipe; refresh and retry Reset disk".into(),
                ));
            }
            Ok(())
        }
        IdentityLoad::Corrupt(why) if why.contains("disagrees") || why.contains("declares generation") => {
            Err(SandboxError::RecoveryRequired(format!("{why}; inspect identity files before resetting")))
        }
        IdentityLoad::Missing | IdentityLoad::Corrupt(_) => {
            if require_on_disk && expected_key.is_some() && dir_has_disk_image(dir) {
                return Err(SandboxError::RecoveryRequired(
                    "sandbox disk identity is missing or unreadable while disk data still exists; refresh and retry Reset disk"
                        .into(),
                ));
            }
            Ok(())
        }
    }
}

fn dir_has_disk_image(dir: &Path) -> bool {
    ["disk.img", "rootfs.img"]
        .iter()
        .any(|name| !matches!(fs::symlink_metadata(dir.join(name)), Err(e) if e.kind() == std::io::ErrorKind::NotFound))
}

/// Remove all persisted files for `dir` (deleting `gen-<N>` or legacy files).
pub(crate) fn clear_generation_dir(dir: &Path, is_legacy: bool) -> Result<(), SandboxError> {
    if !is_legacy {
        return remove_native_generation_dir(dir);
    }
    if !crate::migration::ensure_unredirected_legacy_dir(dir)? {
        return Ok(());
    }
    for rel in ["disk.img", "state.json", "identity.json", "vm.sock"] {
        let p = dir.join(rel);
        match fs::remove_file(&p) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(SandboxError::Io(format!("remove legacy sandbox file {}: {e}", p.display()))),
        }
    }
    clean_legacy_seed_dir(&dir.join("seed"))?;
    remove_path_if_present(&dir.join("staging"))
}

fn remove_native_generation_dir(dir: &Path) -> Result<(), SandboxError> {
    let meta = match fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(SandboxError::Io(format!("inspect sandbox generation {}: {e}", dir.display()))),
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return Err(SandboxError::Config(format!(
            "refusing to wipe symlinked or non-directory sandbox generation {}",
            dir.display()
        )));
    }
    fs::remove_dir_all(dir).map_err(|e| SandboxError::Io(format!("remove sandbox generation {}: {e}", dir.display())))
}

fn clean_legacy_seed_dir(seed_dir: &Path) -> Result<(), SandboxError> {
    let meta = match fs::symlink_metadata(seed_dir) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(SandboxError::Io(format!("inspect legacy seed {}: {e}", seed_dir.display()))),
    };
    if meta.file_type().is_symlink() {
        // Unlink the redirected symlink itself without traversing into its target.
        return fs::remove_file(seed_dir)
            .map_err(|e| SandboxError::Io(format!("remove legacy seed symlink {}: {e}", seed_dir.display())));
    }
    if meta.file_type().is_dir() {
        let bin = seed_dir.join("yori-linux-aarch64");
        match fs::remove_file(&bin) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(SandboxError::Io(format!("remove legacy sandbox file {}: {e}", bin.display()))),
        }
    }
    Ok(())
}

fn remove_path_if_present(path: &Path) -> Result<(), SandboxError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(SandboxError::Io(format!("inspect legacy sandbox path {}: {e}", path.display()))),
    };
    let res = if meta.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
    res.map_err(|e| SandboxError::Io(format!("remove legacy sandbox path {}: {e}", path.display())))
}

/// Generations besides `active_dir` to stop: while a `Resetting` intent is
/// active, stop only its explicitly confirmed `sweep_generations`; otherwise
/// enumerate every non-active generation directory on disk for an explicit Stop.
pub fn stop_extra_generations(
    state: &crate::instance::ActiveState,
    paths: &crate::config::SandboxPaths,
) -> Result<Vec<u64>, SandboxError> {
    match &state.intent {
        Some(crate::instance::LifecycleIntent::Resetting { sweep_generations, .. }) => Ok(sweep_generations.clone()),
        _ => {
            let active_native = state.legacy_dir.is_none().then_some(state.active_generation).flatten();
            Ok(crate::instance::try_find_existing_generations(&paths.instance_root())?
                .into_iter()
                .filter(|&g| active_native != Some(g))
                .collect())
        }
    }
}

pub(crate) fn sweep_expected_key<'a>(
    gen_id: u64,
    intent_gen: u64,
    orphan_only: bool,
    primary: &'a Option<String>,
    identities: &'a [(u64, String)],
) -> Option<&'a str> {
    if !identities.is_empty() {
        identities.iter().find(|(id, _)| *id == gen_id).map(|(_, k)| k.as_str())
    } else if orphan_only && gen_id == intent_gen {
        primary.as_deref()
    } else {
        None
    }
}
