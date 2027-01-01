//! Conversions between `yori_sandbox` domain types and `yori_proto::sandbox`
//! wire types.

use anyhow::{Result, bail};
use std::path::PathBuf;
use yori_proto::sandbox as proto;
use yori_sandbox::{
    ActiveState, InstanceFormat, MountSpec, NetworkMode, OperationKind, OperationOutcome, ProgressStage, RecipeKind,
    ResourceMode, SandboxConfig, SandboxLivePolicy, SandboxPhase, SandboxProgress, SandboxStatus,
    detect_host_resources, resolve_resources,
};

fn proto_mounts(mounts: &[MountSpec]) -> Vec<proto::Mount> {
    mounts
        .iter()
        .map(|m| proto::Mount {
            host_path: m.host_path.to_string_lossy().into_owned(),
            guest_name: m.guest_name.clone(),
        })
        .collect()
}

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
        mounts: proto_mounts(&cfg.mounts),
    }
}

pub(super) fn apply_config_patch(existing: &SandboxConfig, patch: proto::ConfigPatch) -> Result<SandboxConfig> {
    let mut next = existing.clone();
    next.enabled = patch.enabled.unwrap_or(next.enabled);
    next.name = patch.name.unwrap_or(next.name);
    if let Some(net) = patch.network {
        next.network = parse_network_mode(net)?;
    }
    if let Some(mode) = patch.resource_mode {
        next.resource_mode = parse_resource_mode(mode)?;
    }
    next.cpus = patch.cpus.unwrap_or(next.cpus);
    next.memory_mib = patch.memory_mib.unwrap_or(next.memory_mib);
    next.disk_gib = patch.disk_gib.unwrap_or(next.disk_gib);
    next.rosetta = patch.rosetta.unwrap_or(next.rosetta);
    Ok(next)
}

fn parse_network_mode(net: proto::NetworkMode) -> Result<NetworkMode> {
    match net {
        proto::NetworkMode::Internet => Ok(NetworkMode::Internet),
        proto::NetworkMode::Offline => Ok(NetworkMode::Offline),
        proto::NetworkMode::Full => Ok(NetworkMode::Full),
        proto::NetworkMode::Unknown => bail!("unknown sandbox network mode"),
    }
}

fn parse_resource_mode(mode: proto::ResourceMode) -> Result<ResourceMode> {
    match mode {
        proto::ResourceMode::Auto => Ok(ResourceMode::Auto),
        proto::ResourceMode::Manual => Ok(ResourceMode::Manual),
        proto::ResourceMode::Unknown => bail!("unknown sandbox resource mode"),
    }
}

pub(super) fn sandbox_config(cfg: proto::Config, existing: &SandboxConfig) -> Result<SandboxConfig> {
    let network = parse_network_mode(cfg.network)?;
    let resource_mode = parse_resource_mode(cfg.resource_mode)?;
    let mounts = cfg.mounts.into_iter().map(|m| MountSpec::new(PathBuf::from(m.host_path), m.guest_name)).collect();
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
    pub live_policy: Option<&'a SandboxLivePolicy>,
    pub verified: Option<&'a (String, String)>,
    pub authenticated: bool,
    pub busy: bool,
    pub progress: Option<&'a SandboxProgress>,
    pub problems: &'a [String],
    pub state_rev: u64,
}

struct EffectiveLive {
    network: Option<proto::NetworkMode>,
    cpus: u32,
    memory_mib: u64,
    target_memory_mib: Option<u64>,
    mounts: Option<Vec<proto::Mount>>,
    rosetta: Option<bool>,
}

fn effective_live(policy: Option<&SandboxLivePolicy>, config: &SandboxConfig, is_stopped: bool) -> EffectiveLive {
    match policy {
        Some(p) => EffectiveLive {
            network: p.network.map(proto_network),
            cpus: p.effective_cpus.unwrap_or(0),
            memory_mib: p.effective_memory_mib.unwrap_or(0),
            target_memory_mib: p.target_memory_mib,
            mounts: p.effective_mounts.as_deref().map(proto_mounts),
            rosetta: p.effective_rosetta,
        },
        None if is_stopped => {
            let eff = resolve_resources(config, detect_host_resources());
            EffectiveLive {
                network: None,
                cpus: eff.cpus,
                memory_mib: eff.memory_mib,
                target_memory_mib: None,
                mounts: None,
                rosetta: None,
            }
        }
        None => EffectiveLive {
            network: None,
            cpus: 0,
            memory_mib: 0,
            target_memory_mib: None,
            mounts: None,
            rosetta: None,
        },
    }
}

pub(super) fn proto_state(input: SnapshotInput<'_>) -> proto::State {
    let (recipe, unsupported_reason) = proto_recipe(input.recipe);
    let (verified_public_key, verified_fingerprint) =
        input.verified.map(|(k, fp)| (k.clone(), fp.clone())).unwrap_or_default();
    let is_stopped =
        matches!(input.live.phase, SandboxPhase::Off | SandboxPhase::ImageMissing | SandboxPhase::Unsupported);
    let udp_addr = (input.authenticated && input.live.phase == SandboxPhase::Running)
        .then(|| input.live.endpoint.as_ref().map(|ep| ep.udp_addr.clone()))
        .flatten()
        .unwrap_or_default();
    let ep_policy = input.live.endpoint.as_ref().map(SandboxLivePolicy::from_endpoint);
    let policy = ep_policy
        .as_ref()
        .or(input.live.live_policy.as_ref())
        .or_else(|| (!is_stopped).then_some(input.live_policy).flatten());
    // Report measured live resources and policy whenever the VM is live, and planned next-boot resources only when stopped.
    let eff = effective_live(policy, input.config, is_stopped);
    let unsupported_reason =
        if input.supported { String::new() } else { input.live.detail.clone().unwrap_or(unsupported_reason) };
    let problems = effective_problems(&input, policy, is_stopped);
    proto::State {
        recipe,
        supported: input.supported,
        unsupported_reason,
        phase: proto_phase(&input.live.phase),
        format: proto_format(input.active.format),
        generation: input.active.active_generation,
        config: proto_config(input.config),
        effective_network: eff.network,
        restart_needed: input.live.restart_needed,
        verified_public_key,
        verified_fingerprint,
        udp_addr,
        busy: input.busy,
        progress: input.progress.map(proto_progress),
        last_operation: input.active.last_operation.as_ref().map(proto_outcome),
        detail: input.live.detail.clone().unwrap_or_default(),
        problems,
        effective_cpus: eff.cpus,
        effective_memory_mib: eff.memory_mib,
        target_memory_mib: eff.target_memory_mib,
        state_rev: input.state_rev,
        active_operation: input
            .active
            .active_operation
            .map(|(id, kind)| proto::ActiveOperation { id, kind: proto_operation(kind) }),
        effective_mounts: eff.mounts,
        effective_rosetta: eff.rosetta,
    }
}

fn effective_problems(input: &SnapshotInput<'_>, policy: Option<&SandboxLivePolicy>, is_stopped: bool) -> Vec<String> {
    let mut problems: Vec<String> = input.problems.iter().take(proto::MAX_PROBLEMS).cloned().collect();
    if is_stopped {
        return problems;
    }
    if let Some(msg) = policy.and_then(|p| p.network_warning.as_deref()) {
        push_unique_problem(&mut problems, msg);
    }
    if input.config.rosetta {
        let rosetta_problem = policy.and_then(|p| p.rosetta_warning.as_deref()).or_else(|| {
            (!input.live.restart_needed && policy.and_then(|p| p.effective_rosetta) == Some(false))
                .then_some("Rosetta is enabled in sandbox config, but unavailable in the running VM")
        });
        if let Some(msg) = rosetta_problem {
            push_unique_problem(&mut problems, msg);
        }
    }
    problems
}

fn push_unique_problem(problems: &mut Vec<String>, msg: &str) {
    if !problems.iter().any(|p| p == msg) && problems.len() < proto::MAX_PROBLEMS {
        problems.push(msg.to_string());
    }
}

pub(super) fn same_snapshot(a: &proto::State, b: &proto::State) -> bool {
    let (mut a_cmp, mut b_cmp) = (a.clone(), b.clone());
    (a_cmp.state_rev, b_cmp.state_rev) = (0, 0);
    a_cmp == b_cmp
}
