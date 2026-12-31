//! Conversions between `yori_sandbox` domain types and `yori_proto::sandbox`
//! wire types.

use anyhow::{Result, bail};
use std::path::PathBuf;
use yori_proto::sandbox as proto;
use yori_sandbox::{
    ActiveState, InstanceFormat, MountSpec, NetworkMode, OperationKind, OperationOutcome, ProgressStage, RecipeKind,
    ResourceMode, SandboxConfig, SandboxPhase, SandboxProgress, SandboxStatus, detect_host_resources,
    resolve_resources,
};

pub(super) fn proto_config(cfg: &SandboxConfig) -> proto::Config {
    proto::Config {
        enabled: cfg.enabled,
        name: cfg.name.clone(),
        network: proto_network(cfg.network),
        resource_mode: proto_resource_mode(cfg.resource_mode),
        cpus: cfg.cpus,
        memory_mib: cfg.memory_mib,
        disk_gib: cfg.disk_gib,
        rosetta: cfg.rosetta,
        mounts: cfg
            .mounts
            .iter()
            .map(|m| proto::Mount {
                host_path: m.host_path.to_string_lossy().into_owned(),
                guest_name: m.guest_name.clone(),
            })
            .collect(),
    }
}

pub(super) fn sandbox_config(cfg: proto::Config, existing: &SandboxConfig) -> Result<SandboxConfig> {
    let network = match cfg.network {
        proto::NetworkMode::Internet => NetworkMode::Internet,
        proto::NetworkMode::Offline => NetworkMode::Offline,
        proto::NetworkMode::Full => NetworkMode::Full,
        proto::NetworkMode::Unknown => bail!("unknown sandbox network mode"),
    };
    let resource_mode = match cfg.resource_mode {
        proto::ResourceMode::Auto => ResourceMode::Auto,
        proto::ResourceMode::Manual => ResourceMode::Manual,
        proto::ResourceMode::Unknown => bail!("unknown sandbox resource mode"),
    };
    let mounts = cfg
        .mounts
        .into_iter()
        .map(|m| MountSpec { host_path: PathBuf::from(m.host_path), guest_name: m.guest_name })
        .collect();
    Ok(SandboxConfig {
        enabled: cfg.enabled,
        name: cfg.name,
        visibility: existing.visibility,
        network,
        resource_mode,
        cpus: cfg.cpus,
        memory_mib: cfg.memory_mib,
        disk_gib: cfg.disk_gib,
        rosetta: cfg.rosetta,
        mounts,
    })
}

fn proto_resource_mode(mode: ResourceMode) -> proto::ResourceMode {
    match mode {
        ResourceMode::Auto => proto::ResourceMode::Auto,
        ResourceMode::Manual => proto::ResourceMode::Manual,
    }
}

pub(super) fn sandbox_operation(op: proto::OperationKind) -> Result<OperationKind> {
    match op {
        proto::OperationKind::Start => Ok(OperationKind::Start),
        proto::OperationKind::Stop => Ok(OperationKind::Stop),
        proto::OperationKind::Restart => Ok(OperationKind::Restart),
        proto::OperationKind::ResetDisk => Ok(OperationKind::ResetDisk),
        proto::OperationKind::RepairImage => Ok(OperationKind::RepairImage),
        proto::OperationKind::Unknown => bail!("unknown sandbox operation"),
    }
}

pub(super) fn proto_operation(op: OperationKind) -> proto::OperationKind {
    match op {
        OperationKind::Start => proto::OperationKind::Start,
        OperationKind::Stop => proto::OperationKind::Stop,
        OperationKind::Restart => proto::OperationKind::Restart,
        OperationKind::ResetDisk => proto::OperationKind::ResetDisk,
        OperationKind::RepairImage => proto::OperationKind::RepairImage,
    }
}

pub(super) fn proto_recipe(recipe: RecipeKind) -> (proto::Recipe, String) {
    match recipe {
        RecipeKind::MacOsVirtualization => (proto::Recipe::MacOsVirtualization, String::new()),
        RecipeKind::LinuxKvm => (proto::Recipe::LinuxKvm, "Linux KVM sandbox support is planned".into()),
        RecipeKind::WindowsWsl => (proto::Recipe::WindowsWsl, "Windows WSL2 sandbox support is planned".into()),
        RecipeKind::Unsupported(why) => (proto::Recipe::Unsupported, why.into()),
    }
}

pub(super) fn proto_format(format: InstanceFormat) -> proto::Format {
    match format {
        InstanceFormat::LegacyDirectBoot => proto::Format::LegacyDirectBoot,
        InstanceFormat::UefiCloud => proto::Format::UefiCloud,
    }
}

pub(super) fn proto_network(network: NetworkMode) -> proto::NetworkMode {
    match network {
        NetworkMode::Internet => proto::NetworkMode::Internet,
        NetworkMode::Offline => proto::NetworkMode::Offline,
        NetworkMode::Full => proto::NetworkMode::Full,
    }
}

const PHASES: &[(SandboxPhase, proto::Phase)] = &[
    (SandboxPhase::Off, proto::Phase::Off),
    (SandboxPhase::Starting, proto::Phase::Starting),
    (SandboxPhase::Authenticating, proto::Phase::Authenticating),
    (SandboxPhase::Running, proto::Phase::Running),
    (SandboxPhase::Stopping, proto::Phase::Stopping),
    (SandboxPhase::ImageMissing, proto::Phase::ImageMissing),
    (SandboxPhase::Unsupported, proto::Phase::Unsupported),
    (SandboxPhase::IdentityMismatch, proto::Phase::IdentityMismatch),
    (SandboxPhase::SupervisorUnreachable, proto::Phase::SupervisorUnreachable),
    (SandboxPhase::RecoveryRequired, proto::Phase::RecoveryRequired),
    (SandboxPhase::Error, proto::Phase::Error),
];

pub(super) fn proto_phase(phase: &SandboxPhase) -> proto::Phase {
    PHASES.iter().find(|(k, _)| k == phase).map_or(proto::Phase::Unknown, |(_, v)| *v)
}

pub(super) fn proto_progress(progress: &SandboxProgress) -> proto::Progress {
    let stage = match progress.stage {
        ProgressStage::Working => proto::ProgressStage::Working,
        ProgressStage::Checking => proto::ProgressStage::Checking,
        ProgressStage::DownloadingImage => proto::ProgressStage::DownloadingImage,
        ProgressStage::VerifyingImage => proto::ProgressStage::VerifyingImage,
        ProgressStage::PreparingDisk => proto::ProgressStage::PreparingDisk,
        ProgressStage::Booting => proto::ProgressStage::Booting,
        ProgressStage::Authenticating => proto::ProgressStage::Authenticating,
        ProgressStage::Stopping => proto::ProgressStage::Stopping,
        ProgressStage::Resetting => proto::ProgressStage::Resetting,
        ProgressStage::Cloning => proto::ProgressStage::Cloning,
    };
    proto::Progress {
        stage,
        label: progress.label.clone(),
        downloaded_bytes: progress.downloaded_bytes,
        total_bytes: progress.total_bytes,
    }
}

pub(super) fn proto_outcome(outcome: &OperationOutcome) -> proto::OperationOutcome {
    proto::OperationOutcome {
        id: outcome.id,
        kind: proto_operation(outcome.action),
        ok: outcome.ok,
        error: outcome.error.clone(),
    }
}

pub(super) struct SnapshotInput<'a> {
    pub recipe: RecipeKind,
    pub supported: bool,
    pub active: &'a ActiveState,
    pub config: &'a SandboxConfig,
    pub live: &'a SandboxStatus,
    pub verified: Option<&'a (String, String)>,
    pub busy: bool,
    pub progress: Option<&'a SandboxProgress>,
    pub problems: &'a [String],
}

pub(super) fn proto_state(input: SnapshotInput<'_>) -> proto::State {
    let (recipe, unsupported_reason) = proto_recipe(input.recipe);
    let (verified_public_key, verified_fingerprint) =
        input.verified.map(|(k, fp)| (k.clone(), fp.clone())).unwrap_or_default();
    let eff = resolve_resources(input.config, detect_host_resources());
    let (effective_network, udp_addr, effective_cpus, effective_memory_mib, target_memory_mib) =
        match &input.live.endpoint {
            Some(ep) => (
                Some(proto_network(ep.network)),
                ep.udp_addr.clone(),
                ep.effective_cpus.unwrap_or(eff.cpus),
                ep.effective_memory_mib.unwrap_or(eff.memory_mib),
                ep.target_memory_mib,
            ),
            None => (None, String::new(), eff.cpus, eff.memory_mib, None),
        };
    let unsupported_reason =
        if input.supported { String::new() } else { input.live.detail.clone().unwrap_or(unsupported_reason) };
    proto::State {
        recipe,
        supported: input.supported,
        unsupported_reason,
        phase: proto_phase(&input.live.phase),
        format: proto_format(input.active.format),
        generation: input.active.active_generation,
        config: proto_config(input.config),
        effective_network,
        restart_needed: input.live.restart_needed,
        verified_public_key,
        verified_fingerprint,
        udp_addr,
        busy: input.busy,
        progress: input.progress.map(proto_progress),
        last_operation: input.active.last_operation.as_ref().map(proto_outcome),
        detail: input.live.detail.clone().unwrap_or_default(),
        problems: input.problems.iter().take(proto::MAX_PROBLEMS).cloned().collect(),
        effective_cpus,
        effective_memory_mib,
        target_memory_mib,
    }
}
