//! In-memory sandbox runtime state and atomic revision helpers.

use super::{AuthenticatedEndpoint, op_state};
use std::sync::Arc;
use yori_net::PublicKey;
use yori_sandbox::{
    ActiveState, RecipeKind, SandboxConfig, SandboxLivePolicy, SandboxManager, SandboxPhase, SandboxProgress,
    SandboxStatus,
};

pub(super) struct SandboxRuntime {
    pub(super) manager: Option<Arc<SandboxManager>>,
    pub(super) recipe: RecipeKind,
    pub(super) supported: bool,
    pub(super) config: SandboxConfig,
    pub(super) state_rev: u64,
    pub(super) config_rev: u64,
    pub(super) lifecycle_rev: u64,
    pub(super) refresh_seq: u64,
    pub(super) applied_refresh_seq: u64,
    pub(super) problems: Vec<String>,
    pub(super) migration_problems: Vec<String>,
    pub(super) mount_problems: Vec<String>,
    pub(super) mount_problems_mounts: Vec<yori_sandbox::MountSpec>,
    pub(super) mount_probe_gen: u64,
    pub(super) mount_probe_active_mounts: Vec<yori_sandbox::MountSpec>,
    pub(super) active_mount_probes: usize,
    pub(super) mount_probe_in_flight: bool,
    pub(super) mount_probe_needs_rerun: bool,
    pub(super) active: ActiveState,
    pub(super) live: SandboxStatus,
    pub(super) live_policy: Option<SandboxLivePolicy>,
    pub(super) verified: Option<(String, String)>,
    pub(super) legacy_sandbox_key: Option<PublicKey>,
    pub(super) host_grant_warning_keys: Vec<PublicKey>,
    pub(super) authenticated: Option<AuthenticatedEndpoint>,
    pub(super) last_live_verified: Option<std::time::Instant>,
    pub(super) reverify_in_flight: bool,
    pub(super) auth_failure: Option<(SandboxPhase, String)>,
    pub(super) persist_failure: Option<String>,
    pub(super) auth_in_flight: Option<String>,
    pub(super) auth_failed_endpoint: Option<String>,
    pub(super) auth_retry_after: Option<std::time::Instant>,
    pub(super) busy: bool,
    pub(super) active_reset_scope: Option<op_state::ActionScope>,
    pub(super) active_reset_reservation: Option<yori_sandbox::ExpectedResetWipe>,
    pub(super) progress: Option<SandboxProgress>,
    pub(super) next_op_id: u64,
    pub(super) sealed: bool,
}

impl SandboxRuntime {
    pub(super) fn new(recipe: RecipeKind, supported: bool) -> Self {
        Self {
            manager: None,
            recipe,
            supported,
            config: SandboxConfig::default(),
            state_rev: 1,
            config_rev: 0,
            lifecycle_rev: 0,
            refresh_seq: 0,
            applied_refresh_seq: 0,
            problems: Vec::new(),
            migration_problems: Vec::new(),
            mount_problems: Vec::new(),
            mount_problems_mounts: Vec::new(),
            mount_probe_gen: 0,
            mount_probe_active_mounts: Vec::new(),
            active_mount_probes: 0,
            mount_probe_in_flight: false,
            mount_probe_needs_rerun: false,
            active: ActiveState::default(),
            live: SandboxStatus::off(),
            live_policy: None,
            verified: None,
            legacy_sandbox_key: None,
            host_grant_warning_keys: Vec::new(),
            authenticated: None,
            last_live_verified: None,
            reverify_in_flight: false,
            auth_failure: None,
            persist_failure: None,
            auth_in_flight: None,
            auth_failed_endpoint: None,
            auth_retry_after: None,
            busy: false,
            active_reset_scope: None,
            active_reset_reservation: None,
            progress: None,
            next_op_id: 1,
            sealed: false,
        }
    }

    pub(super) fn bump_rev(&mut self) {
        self.state_rev = self.state_rev.saturating_add(1);
    }

    pub(super) fn bump_lifecycle(&mut self) {
        self.lifecycle_rev += 1;
        self.bump_rev();
    }

    pub(super) fn push_migration_problem(&mut self, msg: String) {
        if !self.migration_problems.contains(&msg) {
            self.migration_problems.push(msg);
            self.bump_rev();
        }
    }
}
