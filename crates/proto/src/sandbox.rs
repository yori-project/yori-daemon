//! Sandbox VM supervision (`sandbox`, major 1 only). The daemon owns the VM
//! supervisor, durable generations, and pairing; clients subscribe to live
//! state and trigger lifecycle actions.

/// Maximum mounts carried in one sandbox config.
pub const MAX_MOUNTS: usize = 32;
/// Maximum problem diagnostics carried in one snapshot.
pub const MAX_PROBLEMS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// Current sandbox state, and pushed updates on every change.
    Watch,
    /// Stop pushing sandbox state updates on this connection.
    Unwatch,
    /// Validate and persist desired sandbox configuration.
    SaveConfig(Config),
    /// Atomically apply a partial configuration patch under the daemon's lock.
    PatchConfig(ConfigPatch),
    /// Start a long-running lifecycle operation, optionally bound to an
    /// `expected_generation` confirmed by the user. `all_generations` (valid
    /// only on `ResetDisk` without `expected_generation`) explicitly authorizes
    /// sweeping orphaned generations on disk.
    Action { kind: OperationKind, expected_generation: Option<u64>, all_generations: bool },
    /// Validate and add a host project folder mount, optionally bound to an
    /// `expected_generation` (`Some(0)` expects no active generation yet).
    AddMount { host_path: String, expected_generation: Option<u64> },
    /// Remove a mounted host folder by guest name.
    RemoveMount { guest_name: String, expected_host_path: Option<String> },
    /// Clone a host project folder into the running sandbox's isolated disk.
    CloneProject {
        host_path: String,
        project_name: Option<String>,
        expected_generation: Option<u64>,
        expected_verified_key: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// Answered to `Watch` / `SaveConfig` / mount changes, and pushed with
    /// id 0 on every state or progress change.
    State(Box<State>),
    /// Answered to `Action`.
    Accepted { operation_id: u64 },
    /// Answered to `CloneProject`.
    Cloned { guest_path: String, method: String },
    /// Answered to `Unwatch`.
    Unwatched,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub recipe: Recipe,
    pub supported: bool,
    pub unsupported_reason: String,
    pub phase: Phase,
    pub format: Format,
    pub generation: Option<u64>,
    pub config: Config,
    pub effective_network: Option<NetworkMode>,
    pub restart_needed: bool,
    pub verified_public_key: String,
    pub verified_fingerprint: String,
    pub udp_addr: String,
    pub busy: bool,
    pub progress: Option<Progress>,
    pub last_operation: Option<OperationOutcome>,
    pub detail: String,
    pub problems: Vec<String>,
    pub effective_cpus: u32,
    pub effective_memory_mib: u64,
    pub target_memory_mib: Option<u64>,
    pub state_rev: u64,
    pub active_operation: Option<ActiveOperation>,
    /// Live host folder mounts currently active inside a running VM, or `None`
    /// when stopped or when an adopted legacy supervisor cannot report them.
    pub effective_mounts: Option<Vec<Mount>>,
    /// Live Rosetta x86_64 emulation state in the running VM, or `None` when
    /// stopped or not yet reported by the guest/supervisor.
    pub effective_rosetta: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiveOperation {
    pub id: u64,
    pub kind: OperationKind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigPatch {
    pub enabled: Option<bool>,
    pub name: Option<String>,
    pub network: Option<NetworkMode>,
    pub resource_mode: Option<ResourceMode>,
    pub cpus: Option<u32>,
    pub memory_mib: Option<u64>,
    pub disk_gib: Option<u64>,
    pub rosetta: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Config {
    pub enabled: bool,
    pub name: String,
    pub network: NetworkMode,
    pub resource_mode: ResourceMode,
    pub cpus: u32,
    pub memory_mib: u64,
    pub disk_gib: u64,
    pub rosetta: bool,
    pub mounts: Vec<Mount>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ResourceMode {
    #[default]
    Auto,
    Manual,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    pub host_path: String,
    pub guest_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    pub stage: ProgressStage,
    pub label: String,
    pub downloaded_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationOutcome {
    pub id: u64,
    pub kind: OperationKind,
    pub ok: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Recipe {
    #[default]
    Unknown,
    MacOsVirtualization,
    LinuxKvm,
    WindowsWsl,
    Unsupported,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Format {
    #[default]
    Unknown,
    LegacyDirectBoot,
    UefiCloud,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NetworkMode {
    #[default]
    Unknown,
    Internet,
    Offline,
    Full,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Unknown,
    Off,
    Starting,
    Authenticating,
    Running,
    Stopping,
    ImageMissing,
    Unsupported,
    IdentityMismatch,
    SupervisorUnreachable,
    RecoveryRequired,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperationKind {
    Start,
    Stop,
    Restart,
    ResetDisk,
    RepairImage,
    Unknown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ProgressStage {
    #[default]
    Unknown,
    Working,
    Checking,
    DownloadingImage,
    VerifyingImage,
    PreparingDisk,
    Booting,
    Authenticating,
    Stopping,
    Resetting,
    Cloning,
}
