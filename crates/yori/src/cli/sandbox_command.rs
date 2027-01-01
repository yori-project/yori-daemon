//! `yori sandbox`: inspect and control this machine's daemon-hosted sandbox VM.

use anyhow::Result;
use clap::{Args, Subcommand, ValueEnum};
use std::path::PathBuf;

/// Arguments for `yori sandbox`.
#[derive(Args)]
pub struct SandboxArgs {
    /// Print raw JSON output (supported by `status`).
    #[arg(long, global = true)]
    pub json: bool,
    /// Subcommand to run.
    #[command(subcommand)]
    pub action: SandboxSubcommand,
}

/// Network policy choices for `yori sandbox config --network`.
#[derive(Clone, Copy, ValueEnum)]
pub enum NetworkChoice {
    Internet,
    Offline,
    Full,
}

/// Resource sizing choices for `yori sandbox config --resources`.
#[derive(Clone, Copy, ValueEnum)]
pub enum ResourceChoice {
    Auto,
    Manual,
}

/// Subcommands of `yori sandbox`.
#[derive(Subcommand)]
pub enum SandboxSubcommand {
    /// Show the sandbox's live phase, identity, resources, mounts, and problems.
    Status,
    /// Start the sandbox VM and wait for it to finish authenticating.
    Start,
    /// Gracefully stop the running sandbox VM.
    Stop,
    /// Restart the sandbox VM to apply pending configuration changes.
    Restart,
    /// Wipe the sandbox's mutable disk back to a fresh base image.
    Reset {
        /// Skip the confirmation guard and reset immediately.
        #[arg(long)]
        yes: bool,
        /// Sweep all sandbox generations on disk when recovery metadata is ambiguous.
        #[arg(long)]
        all_generations: bool,
    },
    /// Re-download and verify the signed base Linux image without touching disk.img.
    Repair,
    /// Update sandbox configuration (network policy, resources, name).
    Config {
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        network: Option<NetworkChoice>,
        #[arg(long)]
        resources: Option<ResourceChoice>,
        #[arg(long)]
        cpus: Option<u32>,
        #[arg(long)]
        memory_mib: Option<u64>,
        #[arg(long)]
        disk_gib: Option<u64>,
        #[arg(long)]
        rosetta: Option<bool>,
    },
    /// Manage host project folders mounted into the sandbox.
    Mount {
        #[command(subcommand)]
        action: MountSubcommand,
    },
    /// Clone a host project folder into the running sandbox's isolated disk.
    Clone {
        /// Host directory to package and copy into the VM.
        path: PathBuf,
        /// Optional project folder name inside `/home/yori/projects/`.
        #[arg(long)]
        name: Option<String>,
    },
}

/// Subcommands of `yori sandbox mount`.
#[derive(Subcommand)]
pub enum MountSubcommand {
    /// Mount a host project folder read-write into `/workspace/<name>` (edits modify host files; use `clone` for an isolated copy in `/home/yori/projects/<name>`).
    Add {
        /// Host directory to mount.
        path: PathBuf,
    },
    /// Remove a mounted folder by its guest name.
    Rm {
        /// Guest folder name shown in `yori sandbox status`.
        #[arg(allow_hyphen_values = true)]
        guest_name: String,
    },
}

impl SandboxArgs {
    /// Execute `yori sandbox ...`.
    pub async fn run(self, dials: &yori_client::Dials) -> Result<()> {
        crate::sandbox::run(self, dials).await
    }
}
