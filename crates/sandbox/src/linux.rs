//! Linux sandbox recipe placeholder (KVM / microVM milestone to follow).

use crate::config::{SandboxConfig, SandboxPaths};
use crate::provider::{
    CloneOutcome, CloneTarget, HostIdentity, RecipeKind, SandboxError, SandboxProvider, SandboxStatus,
};
use std::path::Path;

/// Linux KVM sandbox recipe stub implementing [`SandboxProvider`].
pub struct LinuxSandboxProvider {
    _paths: SandboxPaths,
}

impl LinuxSandboxProvider {
    pub fn new(paths: SandboxPaths) -> Self {
        Self { _paths: paths }
    }
}

impl SandboxProvider for LinuxSandboxProvider {
    fn recipe(&self) -> RecipeKind {
        RecipeKind::LinuxKvm
    }

    fn is_supported(&self) -> bool {
        false
    }

    fn status(&self) -> SandboxStatus {
        SandboxStatus::unsupported("Linux KVM sandbox recipe is planned for a follow-up milestone")
    }

    fn start(&self, _config: &SandboxConfig, _host: &HostIdentity) -> Result<SandboxStatus, SandboxError> {
        Err(SandboxError::UnsupportedPlatform("Linux KVM sandbox recipe is not yet implemented".into()))
    }

    fn stop(&self) -> Result<SandboxStatus, SandboxError> {
        Ok(self.status())
    }

    fn reset(&self) -> Result<SandboxStatus, SandboxError> {
        Err(SandboxError::UnsupportedPlatform("Linux KVM sandbox recipe is not yet implemented".into()))
    }

    fn clone_project(
        &self,
        _host_folder: &Path,
        _project_name: &str,
        _target: &CloneTarget,
    ) -> Result<CloneOutcome, SandboxError> {
        Err(SandboxError::UnsupportedPlatform("Linux KVM sandbox recipe is not yet implemented".into()))
    }
}

/// Fallback provider used on unsupported host architectures or operating systems.
pub struct UnsupportedProvider {
    kind: RecipeKind,
}

impl UnsupportedProvider {
    pub fn new(kind: RecipeKind) -> Self {
        Self { kind }
    }
}

impl SandboxProvider for UnsupportedProvider {
    fn recipe(&self) -> RecipeKind {
        self.kind
    }

    fn is_supported(&self) -> bool {
        false
    }

    fn status(&self) -> SandboxStatus {
        SandboxStatus::unsupported(self.kind.label())
    }

    fn start(&self, _config: &SandboxConfig, _host: &HostIdentity) -> Result<SandboxStatus, SandboxError> {
        Err(SandboxError::UnsupportedPlatform(self.kind.label().into()))
    }

    fn stop(&self) -> Result<SandboxStatus, SandboxError> {
        Ok(self.status())
    }

    fn reset(&self) -> Result<SandboxStatus, SandboxError> {
        Err(SandboxError::UnsupportedPlatform(self.kind.label().into()))
    }

    fn clone_project(
        &self,
        _host_folder: &Path,
        _project_name: &str,
        _target: &CloneTarget,
    ) -> Result<CloneOutcome, SandboxError> {
        Err(SandboxError::UnsupportedPlatform(self.kind.label().into()))
    }
}
