//! Filesystem-identity path overlap checks so directory aliases (macOS
//! firmlinks, bind mounts, symlinks, case-insensitive volumes) cannot bypass
//! sensitive-folder exclusions, while still protecting not-yet-created paths.

use crate::provider::SandboxError;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

/// Platform directory identity: `(dev, ino)` on Unix, lowercase canonical path elsewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DirId {
    #[cfg(unix)]
    Unix { dev: u64, ino: u64 },
    #[cfg(not(unix))]
    Path(String),
}

impl DirId {
    pub(crate) fn of(path: &Path) -> Result<Self, SandboxError> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            let meta = fs::metadata(path)
                .map_err(|e| SandboxError::Config(format!("cannot inspect '{}': {e}", path.display())))?;
            Ok(Self::Unix { dev: meta.dev(), ino: meta.ino() })
        }
        #[cfg(not(unix))]
        {
            let canon = fs::canonicalize(path)
                .map_err(|e| SandboxError::Config(format!("cannot inspect '{}': {e}", path.display())))?;
            Ok(Self::Path(canon.to_string_lossy().to_ascii_lowercase()))
        }
    }
}

/// Deepest existing directory plus its ancestor chain and any missing trailing
/// path components below it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PathAnchor {
    pub resolved: PathBuf,
    pub anchor_id: DirId,
    pub ancestors: Vec<DirId>,
    pub has_missing_tail: bool,
}

impl PathAnchor {
    /// Resolve an existing canonical directory and capture its full ancestor identity chain.
    pub(crate) fn for_existing(canonical: &Path) -> Result<Self, SandboxError> {
        let anchor_id = DirId::of(canonical)?;
        let ancestors = collect_ancestors(canonical)?;
        Ok(Self { resolved: canonical.to_path_buf(), anchor_id, ancestors, has_missing_tail: false })
    }

    /// Resolve a potentially non-existent protected path to its deepest existing
    /// ancestor plus missing tail, failing closed on any error other than `NotFound`.
    pub(crate) fn for_protected(path: &Path) -> Result<Self, SandboxError> {
        let (base, missing_tail) = resolve_anchor_and_tail(path)?;
        let anchor_id = DirId::of(&base)?;
        let ancestors = collect_ancestors(&base)?;
        let mut resolved = base;
        let has_missing_tail = !missing_tail.is_empty();
        for comp in missing_tail.into_iter().rev() {
            resolved.push(comp);
        }
        Ok(Self { resolved, anchor_id, ancestors, has_missing_tail })
    }

    /// True when `self` (an existing candidate directory) refers to the same
    /// directory as `other` (which must exist without a missing tail).
    pub(crate) fn same_dir(&self, other: &Self) -> bool {
        !other.has_missing_tail && (self.anchor_id == other.anchor_id || self.resolved == other.resolved)
    }

    /// True when `self` (an existing candidate directory) equals, sits inside,
    /// or contains `protected` (including across firmlinks or when `protected`
    /// has not been created yet).
    pub(crate) fn overlaps_protected(&self, protected: &Self) -> bool {
        if self.resolved.starts_with(&protected.resolved) || protected.resolved.starts_with(&self.resolved) {
            return true;
        }
        if self.anchor_id == protected.anchor_id || protected.ancestors.contains(&self.anchor_id) {
            return true;
        }
        !protected.has_missing_tail && self.ancestors.contains(&protected.anchor_id)
    }
}

fn collect_ancestors(dir: &Path) -> Result<Vec<DirId>, SandboxError> {
    let mut out = Vec::new();
    for anc in dir.ancestors().skip(1) {
        if let Ok(id) = DirId::of(anc) {
            out.push(id);
        }
    }
    Ok(out)
}

fn resolve_anchor_and_tail(path: &Path) -> Result<(PathBuf, Vec<OsString>), SandboxError> {
    let mut missing_tail = Vec::new();
    let mut cur = path;
    loop {
        match fs::canonicalize(cur) {
            Ok(base) => return Ok((base, missing_tail)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let Some(name) = cur.file_name() else {
                    return Err(SandboxError::Config(format!(
                        "cannot inspect protected Yori path '{}': {e}",
                        path.display()
                    )));
                };
                missing_tail.push(name.to_os_string());
                let Some(parent) = cur.parent() else {
                    return Err(SandboxError::Config(format!(
                        "cannot inspect protected Yori path '{}': {e}",
                        path.display()
                    )));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn identity_checks_catch_firmlink_style_aliases_and_missing_protected_children() {
        let home_id = DirId::Unix { dev: 1, ino: 100 };
        let yori_id = DirId::Unix { dev: 1, ino: 150 };
        let cfg_id = DirId::Unix { dev: 1, ino: 200 };
        let keys_id = DirId::Unix { dev: 1, ino: 151 };
        let proj_id = DirId::Unix { dev: 1, ino: 300 };

        let home_real = PathAnchor {
            resolved: PathBuf::from("/Users/alice"),
            anchor_id: home_id.clone(),
            ancestors: vec![],
            has_missing_tail: false,
        };
        let home_firmlink = PathAnchor {
            resolved: PathBuf::from("/System/Volumes/Data/Users/alice"),
            anchor_id: home_id.clone(),
            ancestors: vec![],
            has_missing_tail: false,
        };
        assert!(home_firmlink.same_dir(&home_real), "firmlink alias of $HOME must match by identity");

        let protected_yori = PathAnchor {
            resolved: PathBuf::from("/Users/alice/.yori"),
            anchor_id: yori_id.clone(),
            ancestors: vec![home_id.clone()],
            has_missing_tail: false,
        };
        let keys_via_firmlink = PathAnchor {
            resolved: PathBuf::from("/System/Volumes/Data/Users/alice/.yori/keys"),
            anchor_id: keys_id,
            ancestors: vec![yori_id, home_id.clone()],
            has_missing_tail: false,
        };
        assert!(keys_via_firmlink.overlaps_protected(&protected_yori), "descendant via firmlink must be rejected");

        let missing_cfg_yori = PathAnchor {
            resolved: PathBuf::from("/Users/alice/.config/yori"),
            anchor_id: cfg_id.clone(),
            ancestors: vec![home_id.clone()],
            has_missing_tail: true,
        };
        let cfg_via_firmlink = PathAnchor {
            resolved: PathBuf::from("/System/Volumes/Data/Users/alice/.config"),
            anchor_id: cfg_id,
            ancestors: vec![home_id.clone()],
            has_missing_tail: false,
        };
        assert!(cfg_via_firmlink.overlaps_protected(&missing_cfg_yori), "parent of missing protected dir via firmlink");

        let safe_proj = PathAnchor {
            resolved: PathBuf::from("/System/Volumes/Data/Users/alice/work/proj"),
            anchor_id: proj_id,
            ancestors: vec![home_id],
            has_missing_tail: false,
        };
        assert!(!safe_proj.same_dir(&home_real));
        assert!(!safe_proj.overlaps_protected(&protected_yori));
        assert!(!safe_proj.overlaps_protected(&missing_cfg_yori));
    }
}
