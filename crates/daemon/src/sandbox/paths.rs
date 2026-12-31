//! Daemon sandbox path resolution with strict scratch-home isolation so
//! test/scratch daemons never inherit or adopt the real desktop Yori sandbox.

use crate::Daemon;
use crate::config::Launch;
use std::path::{Path, PathBuf};
use yori_sandbox::SandboxPaths;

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
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn legacy_app_overlaps_real(candidate: &Path, real_app_home: &Path) -> bool {
    const RELS: &[&str] = &[
        "",
        "sandbox",
        "sandbox/default",
        "sandbox/default/disk.img",
        "sandbox/default/seed",
        "sandbox/default/staging",
        "sandbox/images/debian-arm64",
    ];
    RELS.iter().any(|rel| path_inside_or_same(&candidate.join(rel), real_app_home))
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
    let (mut tail, mut cur) = (Vec::new(), path);
    while let Some(name) = cur.file_name() {
        tail.push(name.to_os_string());
        let Some(parent) = cur.parent() else { break };
        if let Ok(mut resolved) = std::fs::canonicalize(parent) {
            tail.into_iter().rev().for_each(|p| resolved.push(p));
            return resolved;
        }
        cur = parent;
    }
    path.to_path_buf()
}
