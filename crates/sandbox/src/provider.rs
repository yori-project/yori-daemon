//! Platform-agnostic [`SandboxProvider`] trait, status types, and errors.

use crate::config::{NetworkMode, SandboxConfig};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::Path;

/// Which platform VM recipe backs the sandbox provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecipeKind {
    MacOsVirtualization,
    LinuxKvm,
    WindowsWsl,
    Unsupported(&'static str),
}

impl RecipeKind {
    /// Stable human-readable label for diagnostics and logs.
    pub fn label(self) -> &'static str {
        match self {
            Self::MacOsVirtualization => "Apple Virtualization.framework",
            Self::LinuxKvm => "Linux KVM (planned)",
            Self::WindowsWsl => "Windows WSL2 (planned)",
            Self::Unsupported(why) => why,
        }
    }
}

/// Host Yori identity passed to the sandbox during bootstrap (public key only;
/// the host private key never enters the VM).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostIdentity {
    /// Host Ed25519 public key in Yori's `yori-key-...` / parsed text format.
    pub public_key: String,
    /// Host machine's display name recorded in the sandbox's `trust.json`.
    pub host_name: String,
    /// Optional path to a static `yori-linux-aarch64` daemon binary to stage
    /// into the sandbox seed folder.
    pub linux_daemon_bin: Option<std::path::PathBuf>,
}

/// Live connection details for a running sandbox VM's `yori-daemon`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxEndpoint {
    /// Sandbox `yori-daemon` Ed25519 public key (as printed by `yori key`).
    pub public_key: String,
    /// 16-hex-digit fingerprint identifying the sandbox machine in Yori.
    pub fingerprint: String,
    /// Host loopback UDP address (`127.0.0.1:<port>`) bridged via VirtioVsock.
    pub udp_addr: String,
    /// Active network policy the running VM was booted with, if reported by the supervisor.
    #[serde(default)]
    pub network: Option<NetworkMode>,
    /// Supervisor process ID on the host.
    pub pid: u32,
    /// Booted vCPU ceiling reported by the supervisor, if available.
    #[serde(default)]
    pub effective_cpus: Option<u32>,
    /// Booted RAM ceiling in MiB reported by the supervisor, if available.
    #[serde(default)]
    pub effective_memory_mib: Option<u64>,
    /// Current dynamic memory balloon target in MiB, if active.
    #[serde(default)]
    pub target_memory_mib: Option<u64>,
    /// Live VirtioFS mounts active in the running VM, if reported by the supervisor.
    #[serde(default)]
    pub effective_mounts: Option<Vec<crate::config::MountSpec>>,
    #[serde(default)]
    pub effective_rosetta: Option<bool>,
    #[serde(default)]
    pub rosetta_warning: Option<String>,
    #[serde(default)]
    pub network_warning: Option<String>,
}

/// Structured progress stage for long-running sandbox operations (D27: daemon
/// emits structured facts, clients choose wording).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgressStage {
    #[default]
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

/// Live progress update reported during long-running sandbox operations
/// (image download, verification, disk setup, VM boot, or repair).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxProgress {
    /// Structured operation stage.
    #[serde(default)]
    pub stage: ProgressStage,
    /// Optional fallback description of the active step.
    pub label: String,
    /// Completed bytes in the active transfer, if determinate.
    pub downloaded_bytes: Option<u64>,
    /// Total expected bytes in the active transfer, if determinate.
    pub total_bytes: Option<u64>,
}

impl SandboxProgress {
    /// Indeterminate progress step (shows an animated spinner and sweeping bar).
    pub fn indeterminate(label: impl Into<String>) -> Self {
        Self::with_stage(ProgressStage::Working, label)
    }

    /// Indeterminate progress step with an explicit structured stage.
    pub fn with_stage(stage: ProgressStage, label: impl Into<String>) -> Self {
        Self { stage, label: label.into(), downloaded_bytes: None, total_bytes: None }
    }

    /// Determinate transfer step with byte counts.
    pub fn transfer(label: impl Into<String>, downloaded_bytes: u64, total_bytes: Option<u64>) -> Self {
        Self {
            stage: ProgressStage::DownloadingImage,
            label: label.into(),
            downloaded_bytes: Some(downloaded_bytes),
            total_bytes,
        }
    }

    /// Format a transfer progress label and byte counts for an image download.
    pub fn download_step(label: &str, done: u64, total: Option<u64>) -> Self {
        let text = match total.filter(|&t| t > 0) {
            Some(t) => {
                let pct = ((done as f64 / t as f64) * 100.0).clamp(0.0, 100.0).round() as u32;
                format!("Downloading {label} ({} / {} · {pct}%)…", format_bytes(done), format_bytes(t))
            }
            None if done > 0 => format!("Downloading {label} ({})…", format_bytes(done)),
            None => format!("Downloading {label}…"),
        };
        Self::transfer(text, done, total)
    }

    /// Fraction in `0.0..=1.0` when `total_bytes` is known and non-zero.
    pub fn fraction(&self) -> Option<f32> {
        let done = self.downloaded_bytes?;
        let total = self.total_bytes.filter(|&t| t > 0)?;
        Some((done as f64 / total as f64).clamp(0.0, 1.0) as f32)
    }
}

fn format_bytes(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * MIB;
    if bytes as f64 >= GIB { format!("{:.2} GB", bytes as f64 / GIB) } else { format!("{:.0} MB", bytes as f64 / MIB) }
}

/// Lifecycle phase of the local sandbox VM.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SandboxPhase {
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

/// Snapshot of the sandbox's live state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxStatus {
    pub phase: SandboxPhase,
    pub endpoint: Option<SandboxEndpoint>,
    /// Live supervisor-reported policy and telemetry preserved across non-ready phases.
    #[serde(default)]
    pub live_policy: Option<crate::protocol::SandboxLivePolicy>,
    pub detail: Option<String>,
    /// True when `sandbox.toml` changed a boot-time option (mounts, network,
    /// CPU/RAM) that will apply on next restart.
    pub restart_needed: bool,
    /// True only when `start_with_progress` spawned a fresh supervisor process
    /// rather than reconnecting to an already-running one.
    #[serde(default, skip_serializing)]
    pub spawned_new: bool,
}

impl SandboxStatus {
    pub fn off() -> Self {
        Self { detail: None, ..Self::with_phase(SandboxPhase::Off, "") }
    }
    pub fn starting(detail: impl Into<String>) -> Self {
        Self::with_phase(SandboxPhase::Starting, detail)
    }
    pub fn running(endpoint: SandboxEndpoint, restart_needed: bool) -> Self {
        let live_policy = Some(crate::protocol::SandboxLivePolicy::from_endpoint(&endpoint));
        Self {
            phase: SandboxPhase::Running,
            endpoint: Some(endpoint),
            live_policy,
            detail: None,
            restart_needed,
            spawned_new: false,
        }
    }
    pub fn image_missing(detail: impl Into<String>) -> Self {
        Self::with_phase(SandboxPhase::ImageMissing, detail)
    }
    pub fn unsupported(detail: impl Into<String>) -> Self {
        Self::with_phase(SandboxPhase::Unsupported, detail)
    }
    pub fn error(detail: impl Into<String>) -> Self {
        Self::with_phase(SandboxPhase::Error, detail)
    }
    pub fn with_phase(phase: SandboxPhase, detail: impl Into<String>) -> Self {
        Self {
            phase,
            endpoint: None,
            live_policy: None,
            detail: Some(detail.into()),
            restart_needed: false,
            spawned_new: false,
        }
    }
}

/// Result of cloning a host project folder into the VM's isolated disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloneOutcome {
    pub guest_path: String,
    pub method: String,
}

/// Authenticated live sandbox endpoint verified by the daemon before cloning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloneTarget {
    pub generation: u64,
    pub public_key: String,
    pub udp_addr: String,
}

/// Parameters for [`SandboxProvider::start_prepared_with_progress`], allowing
/// a pre-verified base image layout to be reused without hashing the rootfs twice.
#[derive(Debug, Clone, Copy)]
pub struct StartRequest<'a> {
    pub config: &'a SandboxConfig,
    pub host: &'a HostIdentity,
    pub base_image: Option<&'a crate::image::BaseImageLayout>,
}

/// Callback serializing host authorization and clone transfer handoff.
pub type CloneTransferCheck = dyn Fn(&mut dyn FnMut() -> Result<(), SandboxError>) -> Result<(), SandboxError> + Sync;

/// Validated clone request passed to [`SandboxProvider::clone_project_checked`].
#[derive(Debug, Clone, Copy)]
pub struct CloneRequest<'a> {
    pub host_folder: &'a Path,
    pub project_name: &'a str,
    pub target: &'a CloneTarget,
}

/// Typed sandbox failures surfaced to callers and UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxError {
    UnsupportedPlatform(String),
    Config(String),
    ImageMissing(String),
    ImageCorrupt(String),
    HelperMissing(String),
    HelperFailed(String),
    NotRunning(String),
    RecoveryRequired(String),
    Io(String),
}

impl fmt::Display for SandboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedPlatform(m)
            | Self::Config(m)
            | Self::ImageMissing(m)
            | Self::ImageCorrupt(m)
            | Self::HelperMissing(m)
            | Self::HelperFailed(m)
            | Self::NotRunning(m)
            | Self::RecoveryRequired(m)
            | Self::Io(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for SandboxError {}

/// Single cross-platform contract implemented by each OS recipe.
pub trait SandboxProvider: Send + Sync {
    /// Which OS recipe backs this provider.
    fn recipe(&self) -> RecipeKind;
    /// Whether this provider can actually start sandboxes on the current OS.
    fn is_supported(&self) -> bool;
    /// Inspect live VM status without launching anything.
    fn status(&self) -> SandboxStatus;
    /// True when an active supervisor is already running or holding `vm.lock`
    /// so starting can reconnect offline without resolving the base image.
    fn has_live_supervisor(&self) -> bool {
        false
    }
    /// Fast local prerequisite check run before downloading a multi-GB base image.
    fn preflight_start(&self, _config: &SandboxConfig) -> Result<(), SandboxError> {
        Ok(())
    }

    /// Ensure the signed base image is present and verified locally before launching.
    fn ensure_base_image_with_progress(
        &self,
        _on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<Option<crate::image::BaseImageLayout>, SandboxError> {
        Ok(None)
    }

    /// Ensure a signed base image compatible with `config` (e.g. Manual vs Auto telemetry) is verified locally.
    fn ensure_base_image_for_config(
        &self,
        _config: &SandboxConfig,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<Option<crate::image::BaseImageLayout>, SandboxError> {
        self.ensure_base_image_with_progress(on_progress)
    }

    /// Boot the sandbox (or reconnect to an already-running supervisor).
    fn start(&self, config: &SandboxConfig, host: &HostIdentity) -> Result<SandboxStatus, SandboxError>;

    /// Boot the sandbox while streaming live progress updates.
    fn start_with_progress(
        &self,
        config: &SandboxConfig,
        host: &HostIdentity,
        _on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<SandboxStatus, SandboxError> {
        self.start(config, host)
    }

    /// Boot the sandbox using an optional pre-verified base image layout.
    fn start_prepared_with_progress(
        &self,
        req: StartRequest<'_>,
        on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<SandboxStatus, SandboxError> {
        self.start_with_progress(req.config, req.host, on_progress)
    }

    /// Gracefully shut down the sandbox VM.
    fn stop(&self) -> Result<SandboxStatus, SandboxError>;
    /// Stop only supervisors in a verified reset scope (no fall-back sweep).
    fn stop_state_for_reset(&self, _state: &crate::instance::ActiveState) -> Result<SandboxStatus, SandboxError> {
        self.stop()
    }
    /// Stop the VM and replace its mutable disk with a fresh CoW base clone.
    fn reset(&self) -> Result<SandboxStatus, SandboxError>;
    /// Re-download and verify the signed base image without touching `disk.img`.
    fn repair_base_image(&self) -> Result<SandboxStatus, SandboxError> {
        Err(SandboxError::UnsupportedPlatform("base image download is not supported on this host".into()))
    }
    /// Re-download and verify the signed base image while streaming progress.
    fn repair_base_image_with_progress(
        &self,
        _on_progress: &mut dyn FnMut(SandboxProgress),
    ) -> Result<SandboxStatus, SandboxError> {
        self.repair_base_image()
    }
    /// Clone a host project folder into `/home/yori/projects/<project_name>`.
    fn clone_project(
        &self,
        host_folder: &Path,
        project_name: &str,
        target: &CloneTarget,
    ) -> Result<CloneOutcome, SandboxError>;

    /// Clone a host project folder, serializing `before_transfer` with transfer.
    fn clone_project_checked(
        &self,
        req: CloneRequest<'_>,
        before_transfer: &CloneTransferCheck,
    ) -> Result<CloneOutcome, SandboxError> {
        let mut out = None;
        before_transfer(&mut || {
            out = Some(self.clone_project(req.host_folder, req.project_name, req.target));
            Ok(())
        })?;
        out.expect("handoff executed")
    }
}
