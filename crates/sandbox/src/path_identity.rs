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
    pub missing_tail: Vec<OsString>,
    pub has_missing_tail: bool,
}

impl PathAnchor {
    /// Resolve an existing canonical directory and capture its full ancestor identity chain.
    pub(crate) fn for_existing(canonical: &Path) -> Result<Self, SandboxError> {
        let anchor_id = DirId::of(canonical)?;
        let ancestors = collect_ancestors(canonical)?;
        Ok(Self {
            resolved: canonical.to_path_buf(),
            anchor_id,
            ancestors,
            missing_tail: Vec::new(),
            has_missing_tail: false,
        })
    }

    /// Resolve a potentially non-existent protected path to its deepest existing
    /// ancestor plus missing tail, failing closed on any error other than `NotFound`.
    pub(crate) fn for_protected(path: &Path) -> Result<Self, SandboxError> {
        let (base, mut tail_rev) = resolve_anchor_and_tail(path)?;
        let anchor_id = DirId::of(&base)?;
        let ancestors = collect_ancestors(&base)?;
        tail_rev.reverse();
        let mut resolved = base;
        let has_missing_tail = !tail_rev.is_empty();
        for comp in &tail_rev {
            resolved.push(comp);
        }
        Ok(Self { resolved, anchor_id, ancestors, missing_tail: tail_rev, has_missing_tail })
    }

    /// True when `self` and `other` identify the exact same path, including across
    /// macOS firmlinks or bind mounts (even if a shared trailing subpath is missing).
    pub(crate) fn same_path(&self, other: &Self) -> bool {
        self.resolved == other.resolved
            || (self.anchor_id == other.anchor_id && self.missing_tail == other.missing_tail)
    }

    /// True when `self` (an existing candidate directory) refers to the same
    /// directory as `other` (which must exist without a missing tail).
    pub(crate) fn same_dir(&self, other: &Self) -> bool {
        !self.has_missing_tail
            && !other.has_missing_tail
            && (self.anchor_id == other.anchor_id || self.resolved == other.resolved)
    }

    /// True when `self` equals, sits inside, or contains `protected` (including
    /// across firmlinks/bind mounts or when either path has missing trailing
    /// components).
    pub(crate) fn overlaps_protected(&self, protected: &Self) -> bool {
        if self.resolved.starts_with(&protected.resolved) || protected.resolved.starts_with(&self.resolved) {
            return true;
        }
        if self.anchor_id == protected.anchor_id {
            return !self.has_missing_tail
                || !protected.has_missing_tail
                || self.missing_tail.starts_with(&protected.missing_tail)
                || protected.missing_tail.starts_with(&self.missing_tail);
        }
        (!self.has_missing_tail && protected.ancestors.contains(&self.anchor_id))
            || (!protected.has_missing_tail && self.ancestors.contains(&protected.anchor_id))
    }
}

/// True when `a` and `b` resolve to the same filesystem path (by `(dev, ino)`
/// plus any missing trailing components), handling macOS firmlinks and aliases.
pub fn paths_same_by_identity(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    matches!((PathAnchor::for_protected(a), PathAnchor::for_protected(b)), (Ok(pa), Ok(pb)) if pa.same_path(&pb))
}

/// True when `candidate` equals, sits inside, or contains `protected` by
/// filesystem identity (failing closed on inspection errors other than `NotFound`).
pub fn paths_overlap_by_identity(candidate: &Path, protected: &Path) -> bool {
    let Ok(cand) = PathAnchor::for_protected(candidate) else { return true };
    let Ok(prot) = PathAnchor::for_protected(protected) else { return true };
    cand.overlaps_protected(&prot)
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
    fn mk_anchor(path: &str, ino: u64, ancestor_inos: &[u64], tail: &[&str]) -> PathAnchor {
        PathAnchor {
            resolved: PathBuf::from(path),
            anchor_id: DirId::Unix { dev: 1, ino },
            ancestors: ancestor_inos.iter().map(|&i| DirId::Unix { dev: 1, ino: i }).collect(),
            missing_tail: tail.iter().map(OsString::from).collect(),
            has_missing_tail: !tail.is_empty(),
        }
    }

    #[cfg(unix)]
    #[test]
    fn identity_checks_catch_firmlink_style_aliases_and_missing_protected_children() {
        let home_real = mk_anchor("/Users/alice", 100, &[], &[]);
        let home_firmlink = mk_anchor("/System/Volumes/Data/Users/alice", 100, &[], &[]);
        assert!(home_firmlink.same_dir(&home_real), "firmlink alias of $HOME must match by identity");
        assert!(home_firmlink.same_path(&home_real));

        let protected_yori = mk_anchor("/Users/alice/.yori", 150, &[100], &[]);
        let keys_via_firmlink = mk_anchor("/System/Volumes/Data/Users/alice/.yori/keys", 151, &[150, 100], &[]);
        assert!(keys_via_firmlink.overlaps_protected(&protected_yori), "descendant via firmlink must be rejected");

        let missing_cfg_yori = mk_anchor("/Users/alice/.config/yori", 200, &[100], &["yori"]);
        let cfg_via_firmlink = mk_anchor("/System/Volumes/Data/Users/alice/.config", 200, &[100], &[]);
        let missing_sibling = mk_anchor("/System/Volumes/Data/Users/alice/.config/other", 200, &[100], &["other"]);
        assert!(cfg_via_firmlink.overlaps_protected(&missing_cfg_yori), "parent of missing protected dir via firmlink");
        assert!(!missing_sibling.overlaps_protected(&missing_cfg_yori));

        let safe_proj = mk_anchor("/System/Volumes/Data/Users/alice/work/proj", 300, &[100], &[]);
        assert!(!safe_proj.same_dir(&home_real));
        assert!(!safe_proj.overlaps_protected(&protected_yori));
        assert!(!safe_proj.overlaps_protected(&missing_cfg_yori));
    }
}
