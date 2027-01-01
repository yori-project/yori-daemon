//! Project folder mount validation and clone name derivation.
//!
//! Prevents mounting `/`, `$HOME`, or any directory overlapping Yori's own
//! private keys, state, or configuration folders into the sandbox VM.

use crate::config::{MountSpec, SandboxPaths};
use crate::provider::SandboxError;
use std::fs;
use std::path::Path;

/// Validate a single persisted mount, requiring `mount.host_path` to still
/// resolve to the exact canonical directory originally approved.
pub fn validate_pinned_mount(mount: &MountSpec, paths: &SandboxPaths) -> Result<std::path::PathBuf, SandboxError> {
    let canonical = validate_mount(mount, paths)?;
    if canonical != mount.host_path {
        return Err(SandboxError::Config(format!(
            "mount '{}' now resolves to '{}'; remove and re-add the mount to confirm",
            mount.host_path.display(),
            canonical.display()
        )));
    }
    Ok(canonical)
}

/// Validate every mount in `mounts`, requiring each persisted `host_path` to
/// still resolve to the exact canonical directory originally approved (rejecting
/// symlink redirections and duplicate targets).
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
/// silently re-canonicalize any previously persisted mount whose target changed.
pub fn pin_mounts_against(
    mounts: &mut [MountSpec],
    existing: &[MountSpec],
    paths: &SandboxPaths,
) -> Result<(), SandboxError> {
    for mount in mounts.iter_mut() {
        let canonical = validate_mount(mount, paths)?;
        let already_persisted = existing.iter().any(|e| e.host_path == mount.host_path);
        if already_persisted && canonical != mount.host_path {
            return Err(SandboxError::Config(format!(
                "mount '{}' now resolves to '{}'; remove and re-add the mount to confirm",
                mount.host_path.display(),
                canonical.display()
            )));
        }
        mount.host_path = canonical;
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
    if let Some(home) = &paths.user_home {
        let resolved_home = resolve_path_preserving_missing(home)?;
        if canonical == resolved_home {
            return Err(SandboxError::Config(
                "refusing to mount entire home directory; select a specific project folder".into(),
            ));
        }
    }
    for sensitive in collect_sensitive_dirs(paths) {
        let resolved = resolve_path_preserving_missing(&sensitive)?;
        if canonical.starts_with(&resolved) || resolved.starts_with(canonical) {
            return Err(SandboxError::Config(
                "refusing to mount a folder overlapping Yori's private keys or state".into(),
            ));
        }
    }
    Ok(())
}

/// Canonicalize `path`, or its nearest existing ancestor plus any not-yet-created
/// trailing components, failing closed on any error other than `NotFound`.
fn resolve_path_preserving_missing(path: &Path) -> Result<std::path::PathBuf, SandboxError> {
    let mut missing_tail = Vec::new();
    let mut cur = path;
    loop {
        match fs::canonicalize(cur) {
            Ok(mut base) => {
                for comp in missing_tail.into_iter().rev() {
                    base.push(comp);
                }
                return Ok(base);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let Some(name) = cur.file_name() else {
                    return Ok(path.to_path_buf());
                };
                missing_tail.push(name.to_os_string());
                let Some(parent) = cur.parent() else {
                    return Ok(path.to_path_buf());
                };
                cur = parent;
            }
            Err(e) => {
                return Err(SandboxError::Config(format!(
                    "cannot inspect protected Yori path '{}': {e}",
                    path.display()
                )));
            }
        }
    }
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

/// Derive a safe guest folder name from a host directory path.
pub(crate) fn derive_safe_name(path: &Path) -> Result<String, SandboxError> {
    let raw = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| SandboxError::Config("could not derive project folder name".into()))?;
    let cleaned: String =
        raw.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '-' }).collect();
    let trimmed = cleaned.trim_matches('.');
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(SandboxError::Config(format!("folder name '{raw}' cannot be used in sandbox")));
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
        assert!(validate_mount(&MountSpec { host_path: real_yori.clone(), guest_name: "dot".into() }, &paths).is_err());
        assert!(validate_clone_source(&real_yori, &paths, None).is_err());
        assert!(validate_mount(&MountSpec { host_path: cfg_parent, guest_name: "cfg".into() }, &paths).is_err());
        assert!(validate_mount(&MountSpec { host_path: ok_proj, guest_name: "project".into() }, &paths).is_ok());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn unique_guest_name_keeps_64_byte_collisions_within_limit() {
        let long = "a".repeat(64);
        let existing = vec![MountSpec { host_path: std::path::PathBuf::from("/tmp/a"), guest_name: long.clone() }];
        let next = unique_guest_name(&long, &existing);
        assert!(next.len() <= 64, "got {} bytes: {next}", next.len());
        assert!(is_safe_guest_name(&next), "must remain a valid guest name: {next}");
        assert_ne!(next, long);
    }
}
