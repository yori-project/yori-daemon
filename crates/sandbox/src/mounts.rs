//! Project folder mount validation and clone name derivation.
//!
//! Prevents mounting `/`, `$HOME`, or any directory overlapping Yori's own
//! private keys, state, or configuration folders into the sandbox VM.

use crate::config::{MountSpec, SandboxPaths};
use crate::path_identity::PathAnchor;
use crate::provider::SandboxError;
use std::fs;
use std::path::Path;

/// Capture the stable filesystem identity `(st_dev, st_ino)` for a canonical
/// existing directory so a later directory swap at the same path is detected.
pub(crate) fn dir_identity(canonical: &Path) -> Result<(u64, u64), SandboxError> {
    let meta = fs::symlink_metadata(canonical)
        .map_err(|e| SandboxError::Config(format!("mount folder '{}' is not accessible: {e}", canonical.display())))?;
    if !meta.is_dir() {
        return Err(SandboxError::Config(format!("'{}' is not a directory", canonical.display())));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // On macOS `st_dev` is signed 32-bit `dev_t`; mask to low 32 bits so
        // Rust and Swift (`UInt32(bitPattern: st.st_dev)`) agree identically
        // and values always fit in signed TOML `i64`.
        let dev = if cfg!(target_os = "macos") { meta.dev() & 0xffff_ffff } else { meta.dev() };
        Ok((dev, meta.ino()))
    }
    #[cfg(not(unix))]
    {
        Ok((0, 0))
    }
}

/// Parse one `[[mounts]]` TOML table entry including optional filesystem pin.
pub(crate) fn parse_mount_entry(item: &toml::Value, mounts: &mut Vec<MountSpec>, problems: &mut Vec<String>) {
    let Some(table) = item.as_table() else {
        return problems.push("sandbox.toml: mount entry must be a table".into());
    };
    let (Some(host_path), Some(guest_name)) =
        (table.get("host_path").and_then(toml::Value::as_str), table.get("guest_name").and_then(toml::Value::as_str))
    else {
        return problems.push("sandbox.toml: mount entry missing host_path or guest_name".into());
    };
    if !is_safe_guest_name(guest_name) {
        return problems.push(format!("sandbox.toml: ignoring unsafe mount guest_name '{guest_name}'"));
    }
    let host_dev = parse_opt_u64(table, "host_dev", problems);
    let host_ino = parse_opt_u64(table, "host_ino", problems);
    mounts.push(MountSpec {
        host_path: std::path::PathBuf::from(host_path),
        guest_name: guest_name.into(),
        host_dev,
        host_ino,
    });
}

fn parse_opt_u64(table: &toml::Table, key: &str, problems: &mut Vec<String>) -> Option<u64> {
    let raw = table.get(key)?;
    match raw.as_integer().and_then(|v| u64::try_from(v).ok()) {
        Some(v) => Some(v),
        None => {
            problems.push(format!("sandbox.toml: mount {key} must be a non-negative integer"));
            None
        }
    }
}

/// Validate a single persisted mount, requiring `mount.host_path` to still
/// resolve to the exact canonical directory and filesystem identity originally approved.
pub fn validate_pinned_mount(mount: &MountSpec, paths: &SandboxPaths) -> Result<std::path::PathBuf, SandboxError> {
    let canonical = validate_mount(mount, paths)?;
    if canonical != mount.host_path {
        return Err(SandboxError::Config(format!(
            "mount '{}' now resolves to '{}'; remove and re-add the mount to confirm",
            mount.host_path.display(),
            canonical.display()
        )));
    }
    #[cfg(unix)]
    {
        let (Some(want_dev), Some(want_ino)) = (mount.host_dev, mount.host_ino) else {
            return Err(SandboxError::Config(format!(
                "mount '{}' is missing its approved directory identity; remove and re-add the mount to confirm",
                mount.host_path.display()
            )));
        };
        let (actual_dev, actual_ino) = dir_identity(&canonical)?;
        if (actual_dev, actual_ino) != (want_dev, want_ino) {
            return Err(SandboxError::Config(format!(
                "mount '{}' now points to a different directory than originally approved; remove and re-add the mount to confirm",
                mount.host_path.display()
            )));
        }
    }
    Ok(canonical)
}

/// Validate every mount in `mounts`, requiring each persisted `host_path` to
/// still resolve to the exact canonical directory and filesystem identity
/// originally approved (rejecting symlink redirections, swapped dirs, and duplicates).
pub fn validate_pinned_mounts(mounts: &[MountSpec], paths: &SandboxPaths) -> Result<(), SandboxError> {
    let mut seen_paths = std::collections::BTreeSet::new();
    for mount in mounts {
        let canonical = validate_pinned_mount(mount, paths)?;
        if !seen_paths.insert(canonical) {
            return Err(SandboxError::Config(format!("duplicate mount folder '{}'", mount.host_path.display())));
        }
    }
    Ok(())
}

/// Validate and pin newly supplied mounts against `existing`, refusing to
/// silently re-canonicalize or re-pin any previously persisted mount whose target changed.
pub fn pin_mounts_against(
    mounts: &mut [MountSpec],
    existing: &[MountSpec],
    paths: &SandboxPaths,
) -> Result<(), SandboxError> {
    for mount in mounts.iter_mut() {
        let canonical = validate_mount(mount, paths)?;
        if let Some(prev) = existing.iter().find(|e| e.host_path == mount.host_path) {
            if canonical != mount.host_path {
                return Err(SandboxError::Config(format!(
                    "mount '{}' now resolves to '{}'; remove and re-add the mount to confirm",
                    mount.host_path.display(),
                    canonical.display()
                )));
            }
            mount.host_dev = prev.host_dev;
            mount.host_ino = prev.host_ino;
        } else {
            let (dev, ino) = dir_identity(&canonical)?;
            mount.host_path = canonical;
            (mount.host_dev, mount.host_ino) = (Some(dev), Some(ino));
        }
    }
    validate_pinned_mounts(mounts, paths)
}

/// Validate one mount against host security boundaries (never `/`, `$HOME`, or
/// Yori's private key/state/config folders), returning its canonical host path.
pub fn validate_mount(mount: &MountSpec, paths: &SandboxPaths) -> Result<std::path::PathBuf, SandboxError> {
    if !is_safe_guest_name(&mount.guest_name) {
        return Err(SandboxError::Config(format!("invalid mount guest name '{}'", mount.guest_name)));
    }
    if !mount.host_path.is_absolute() {
        return Err(SandboxError::Config("mount path must be absolute".into()));
    }
    let canonical = fs::canonicalize(&mount.host_path).map_err(|e| {
        SandboxError::Config(format!("mount folder '{}' is not accessible: {e}", mount.host_path.display()))
    })?;
    if !canonical.is_dir() {
        return Err(SandboxError::Config(format!("'{}' is not a directory", canonical.display())));
    }
    if canonical.parent().is_none() {
        return Err(SandboxError::Config("refusing to mount filesystem root '/'".into()));
    }
    reject_sensitive_paths(&canonical, paths)?;
    Ok(canonical)
}

fn reject_sensitive_paths(canonical: &Path, paths: &SandboxPaths) -> Result<(), SandboxError> {
    let candidate = PathAnchor::for_existing(canonical)?;
    if let Some(home) = &paths.user_home {
        let resolved_home = PathAnchor::for_protected(home)?;
        if candidate.same_dir(&resolved_home) {
            return Err(SandboxError::Config(
                "refusing to mount entire home directory; select a specific project folder".into(),
            ));
        }
    }
    for sensitive in collect_sensitive_dirs(paths) {
        let resolved = PathAnchor::for_protected(&sensitive)?;
        if candidate.overlaps_protected(&resolved) {
            return Err(SandboxError::Config(
                "refusing to mount a folder overlapping Yori's private keys or state".into(),
            ));
        }
    }
    Ok(())
}

fn collect_sensitive_dirs(paths: &SandboxPaths) -> Vec<std::path::PathBuf> {
    let mut dirs = vec![paths.yori_home.clone()];
    if let Some(app) = &paths.legacy_app_home {
        dirs.push(app.clone());
    }
    if let Some(cfg) = &paths.legacy_config_home {
        dirs.push(cfg.clone());
    }
    if let Some(home) = &paths.user_home {
        dirs.push(home.join(".yori"));
        dirs.push(home.join(".config/yori"));
        dirs.push(home.join("Library/Application Support/Yori"));
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        dirs.push(std::path::PathBuf::from(xdg).join("yori"));
    }
    dirs
}

/// Validate a host folder for cloning into the VM (rejecting `/`, `$HOME`,
/// and any folder overlapping Yori's private keys or state) and derive its
/// safe guest project name.
pub fn validate_clone_source(
    host_folder: &Path,
    paths: &SandboxPaths,
    explicit: Option<&str>,
) -> Result<(std::path::PathBuf, String), SandboxError> {
    if !host_folder.is_absolute() {
        return Err(SandboxError::Config(format!(
            "clone source '{}' must be an absolute directory",
            host_folder.display()
        )));
    }
    let canonical = fs::canonicalize(host_folder).map_err(|e| {
        SandboxError::Config(format!("clone source '{}' is not accessible: {e}", host_folder.display()))
    })?;
    if !canonical.is_dir() {
        return Err(SandboxError::Config(format!("'{}' is not a directory", canonical.display())));
    }
    if canonical.parent().is_none() {
        return Err(SandboxError::Config("refusing to clone filesystem root '/'".into()));
    }
    reject_sensitive_paths(&canonical, paths)?;
    let name = match explicit {
        Some(name) if is_safe_guest_name(name) => name.to_string(),
        Some(bad) => return Err(SandboxError::Config(format!("invalid project name '{bad}'"))),
        None => derive_safe_name(&canonical)?,
    };
    Ok((canonical, name))
}

/// Derive a safe guest folder name from a host directory path that never
/// begins with `-` (so it is always usable as a positional CLI argument).
pub(crate) fn derive_safe_name(path: &Path) -> Result<String, SandboxError> {
    let raw = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| SandboxError::Config("could not derive project folder name".into()))?;
    let cleaned: String =
        raw.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '-' }).collect();
    let trimmed = cleaned.trim_matches('.').trim_start_matches('-').trim_matches('.');
    if trimmed.len() > 64 {
        return Err(SandboxError::Config(format!("folder name '{raw}' cannot be used in sandbox")));
    }
    if trimmed.is_empty() {
        return Ok("project".into());
    }
    Ok(trimmed.to_string())
}

/// Pick a unique guest mount name within the 64-byte limit, appending `-2`, `-3`, … on collision.
pub(crate) fn unique_guest_name(base: &str, existing: &[MountSpec]) -> String {
    if !existing.iter().any(|m| m.guest_name == base) {
        return base.to_string();
    }
    let with_suffix = |suffix: &str| {
        let max_base = 64usize.saturating_sub(suffix.len());
        let stem = base[..base.len().min(max_base)].trim_end_matches('.');
        format!("{}{suffix}", if stem.is_empty() { "mount" } else { stem })
    };
    for suffix in 2..=99 {
        let candidate = with_suffix(&format!("-{suffix}"));
        if !existing.iter().any(|m| m.guest_name == candidate) {
            return candidate;
        }
    }
    with_suffix("-mount")
}

/// Check whether a guest folder name is a single safe path segment.
pub fn is_safe_guest_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name != "."
        && name != ".."
        && !name.starts_with('.')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scratch_daemon_home_still_protects_real_user_yori_state() {
        let root = std::env::temp_dir().join(format!("yori-sb-mounts-home-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let sim_home = root.join("home");
        let real_yori = sim_home.join(".yori");
        let cfg_parent = sim_home.join(".config");
        let scratch_yori = root.join("scratch-yori");
        let ok_proj = sim_home.join("work/project");
        // Deliberately leave `~/.config/yori` uncreated to verify mounting `~/.config`
        // is still refused before `~/.config/yori` exists.
        for d in [&real_yori, &cfg_parent, &scratch_yori, &ok_proj] {
            fs::create_dir_all(d).unwrap();
        }
        // Scratch daemon with legacy dirs cleared (like a dev/test YORI_HOME).
        let paths = SandboxPaths::for_daemon(scratch_yori, None, None, Some(sim_home), None);
        assert!(validate_mount(&MountSpec::new(real_yori.clone(), "dot".into()), &paths).is_err());
        assert!(validate_clone_source(&real_yori, &paths, None).is_err());
        assert!(validate_mount(&MountSpec::new(cfg_parent, "cfg".into()), &paths).is_err());
        assert!(validate_mount(&MountSpec::new(ok_proj, "project".into()), &paths).is_ok());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn unique_guest_name_keeps_64_byte_collisions_within_limit() {
        let long = "a".repeat(64);
        let existing = vec![MountSpec::new(std::path::PathBuf::from("/tmp/a"), long.clone())];
        let next = unique_guest_name(&long, &existing);
        assert!(next.len() <= 64, "got {} bytes: {next}", next.len());
        assert!(is_safe_guest_name(&next), "must remain a valid guest name: {next}");
        assert_ne!(next, long);
    }

    #[test]
    fn swapped_directory_at_same_path_is_rejected_by_filesystem_identity_pin() {
        let root = std::env::temp_dir().join(format!("yori-sb-mount-inode-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (proj, backup, impostor) = (root.join("proj"), root.join("proj-orig"), root.join("impostor"));
        for d in [&proj, &impostor] {
            fs::create_dir_all(d).unwrap();
        }
        let paths = SandboxPaths::for_daemon(root.join("yori"), None, None, Some(root.clone()), None);
        let mut cfg = crate::config::SandboxConfig::default();
        let added = cfg.add_mount(proj.clone(), &paths).unwrap();
        assert!(added.host_dev.is_some() && added.host_ino.is_some());
        let cfg_file = root.join("config.toml");
        cfg.save(&cfg_file).unwrap();
        let (reloaded, problems) = crate::config::SandboxConfig::load(&cfg_file);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(reloaded.validate_pinned_mounts(&paths).is_ok());

        // Rename approved directory away and move a different directory into the exact same path.
        fs::rename(&proj, &backup).unwrap();
        fs::rename(&impostor, &proj).unwrap();
        let err = reloaded.validate_pinned_mounts(&paths).unwrap_err().to_string();
        assert!(err.contains("different directory"), "unexpected error: {err}");

        // Full config save carrying the same host_path must NOT silently re-pin the impostor.
        let mut resave = crate::config::SandboxConfig {
            mounts: vec![MountSpec::new(reloaded.mounts[0].host_path.clone(), "proj".into())],
            ..Default::default()
        };
        assert!(resave.pin_mounts_against(&reloaded.mounts, &paths).is_err());

        // Re-approving the replaced directory at the same path changes boot_config_hash so restart_needed triggers.
        let mut reapproved = crate::config::SandboxConfig::default();
        reapproved.add_mount(proj.clone(), &paths).unwrap();
        assert_ne!(
            crate::image::boot_config_hash(&reloaded),
            crate::image::boot_config_hash(&reapproved),
            "re-approving a replaced directory inode must change boot_config_hash"
        );

        // Missing identity pin on a persisted mount must fail closed.
        let unpinned = crate::config::SandboxConfig {
            mounts: vec![MountSpec::new(reloaded.mounts[0].host_path.clone(), "proj".into())],
            ..Default::default()
        };
        assert!(unpinned.validate_pinned_mounts(&paths).is_err());
        let _ = fs::remove_dir_all(&root);
    }
}
