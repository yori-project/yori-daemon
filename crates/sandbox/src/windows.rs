//! Windows sandbox recipe placeholder (WSL2 / Hyper-V milestone to follow).

use crate::config::{SandboxConfig, SandboxPaths};
use crate::provider::{
    CloneOutcome, CloneTarget, HostIdentity, RecipeKind, SandboxError, SandboxProvider, SandboxStatus,
};
use std::path::Path;

/// Windows WSL2 sandbox recipe stub implementing [`SandboxProvider`].
pub struct WindowsSandboxProvider {
    _paths: SandboxPaths,
}

impl WindowsSandboxProvider {
    pub fn new(paths: SandboxPaths) -> Self {
        Self { _paths: paths }
    }
}

impl SandboxProvider for WindowsSandboxProvider {
    fn recipe(&self) -> RecipeKind {
        RecipeKind::WindowsWsl
    }

    fn is_supported(&self) -> bool {
        false
    }

    fn status(&self) -> SandboxStatus {
        SandboxStatus::unsupported("Windows WSL2 sandbox recipe is planned for a follow-up milestone")
    }

    fn start(&self, _config: &SandboxConfig, _host: &HostIdentity) -> Result<SandboxStatus, SandboxError> {
        Err(SandboxError::UnsupportedPlatform("Windows WSL2 sandbox recipe is not yet implemented".into()))
    }

    fn stop(&self) -> Result<SandboxStatus, SandboxError> {
        Ok(self.status())
    }

    fn reset(&self) -> Result<SandboxStatus, SandboxError> {
        Err(SandboxError::UnsupportedPlatform("Windows WSL2 sandbox recipe is not yet implemented".into()))
    }

    fn clone_project(
        &self,
        _host_folder: &Path,
        _project_name: &str,
        _target: &CloneTarget,
    ) -> Result<CloneOutcome, SandboxError> {
        Err(SandboxError::UnsupportedPlatform("Windows WSL2 sandbox recipe is not yet implemented".into()))
    }
}
