//! Sandbox VM supervision in major one.

use super::areas::{Area, Taken};
use crate::sandbox::{
    ActiveOperation, Ask, Config, ConfigPatch, Format, MAX_MOUNTS, MAX_PROBLEMS, Mount, NetworkMode, OperationKind,
    OperationOutcome, Phase, Progress, ProgressStage, Recipe, Reply, ResourceMode, State,
};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, ServerMsg};
use anyhow::{Context as _, Result, bail, ensure};
use wire::{from_daemon::Message as FromDaemon, to_daemon::Message as ToDaemon};

pub(super) const AREA: Area = Area {
    asked,
    ask,
    told,
    tell,
    #[cfg(test)]
    carries: super::areas::Carries { requests: &["Sandbox"], to_clients: &["Sandbox"] },
    ..Area::BARE
};

fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    let ask = match case {
        ToDaemon::WatchSandbox(_) => Ok(Ask::Watch),
        ToDaemon::SandboxSaveConfig(s) => {
            s.config.context("missing sandbox config").and_then(config_of).map(Ask::SaveConfig)
        }
        ToDaemon::SandboxPatchConfig(p) => Ok(Ask::PatchConfig(patch_of(p))),
        ToDaemon::SandboxAction(a) => {
            req_op_kind(a.kind).map(|kind| Ask::Action { kind, expected_generation: a.expected_generation })
        }
        ToDaemon::SandboxAddMount(m) => {
            Ok(Ask::AddMount { host_path: m.host_path, expected_generation: m.expected_generation })
        }
        ToDaemon::SandboxRemoveMount(m) => {
            Ok(Ask::RemoveMount { guest_name: m.guest_name, expected_host_path: m.expected_host_path })
        }
        ToDaemon::SandboxCloneProject(c) => Ok(Ask::CloneProject {
            host_path: c.host_path,
            project_name: c.project_name,
            expected_generation: c.expected_generation,
            expected_verified_key: c.expected_verified_key,
        }),
        other => return Taken::Not(other),
    };
    Taken::Mine(ask.map(|ask| ClientMsg::Sandbox { id, ask }))
}

fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    let ClientMsg::Sandbox { ask, .. } = msg else { return None };
    Some(match ask {
        Ask::Watch => ToDaemon::WatchSandbox(wire::WatchSandbox {}),
        Ask::SaveConfig(cfg) => ToDaemon::SandboxSaveConfig(wire::SandboxSaveConfig { config: Some(wire_config(cfg)) }),
        Ask::PatchConfig(patch) => ToDaemon::SandboxPatchConfig(wire_patch(patch)),
        Ask::Action { kind, expected_generation } => ToDaemon::SandboxAction(wire::SandboxAction {
            kind: wire_op_kind(*kind).into(),
            expected_generation: *expected_generation,
        }),
        Ask::AddMount { host_path, expected_generation } => ToDaemon::SandboxAddMount(wire::SandboxAddMount {
            host_path: host_path.clone(),
            expected_generation: *expected_generation,
        }),
        Ask::RemoveMount { guest_name, expected_host_path } => ToDaemon::SandboxRemoveMount(wire::SandboxRemoveMount {
            guest_name: guest_name.clone(),
            expected_host_path: expected_host_path.clone(),
        }),
        Ask::CloneProject { host_path, project_name, expected_generation, expected_verified_key } => {
            ToDaemon::SandboxCloneProject(wire::SandboxCloneProject {
                host_path: host_path.clone(),
                project_name: project_name.clone(),
                expected_generation: *expected_generation,
                expected_verified_key: expected_verified_key.clone(),
            })
        }
    })
}

fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    let reply = match case {
        FromDaemon::SandboxState(s) => state_of(s).map(|s| Reply::State(Box::new(s))),
        FromDaemon::SandboxAccepted(a) => Ok(Reply::Accepted { operation_id: a.operation_id }),
        FromDaemon::SandboxCloned(c) => Ok(Reply::Cloned { guest_path: c.guest_path, method: c.method }),
        other => return Taken::Not(other),
    };
    Taken::Mine(reply.map(|reply| ServerMsg::Sandbox { id, reply }))
}

fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    let ServerMsg::Sandbox { reply, .. } = msg else { return None };
    Some(match reply {
        Reply::State(s) => FromDaemon::SandboxState(wire_state(s)),
        Reply::Accepted { operation_id } => {
            FromDaemon::SandboxAccepted(wire::SandboxAccepted { operation_id: *operation_id })
        }
        Reply::Cloned { guest_path, method } => {
            FromDaemon::SandboxCloned(wire::SandboxCloned { guest_path: guest_path.clone(), method: method.clone() })
        }
    })
}

fn config_of(c: wire::SandboxConfig) -> Result<Config> {
    ensure!(c.mounts.len() <= MAX_MOUNTS, "more than {MAX_MOUNTS} sandbox mounts");
    Ok(Config {
        enabled: c.enabled,
        name: c.name,
        network: net_mode_of(c.network),
        resource_mode: resource_mode_of(c.resource_mode),
        cpus: c.cpus,
        memory_mib: c.memory_mib,
        disk_gib: c.disk_gib,
        rosetta: c.rosetta,
        mounts: c.mounts.into_iter().map(|m| Mount { host_path: m.host_path, guest_name: m.guest_name }).collect(),
    })
}

fn wire_config(c: &Config) -> wire::SandboxConfig {
    wire::SandboxConfig {
        enabled: c.enabled,
        name: c.name.clone(),
        network: wire_net_mode(c.network).into(),
        resource_mode: wire_resource_mode(c.resource_mode).into(),
        cpus: c.cpus,
        memory_mib: c.memory_mib,
        disk_gib: c.disk_gib,
        rosetta: c.rosetta,
        mounts: c
            .mounts
            .iter()
            .map(|m| wire::SandboxMount { host_path: m.host_path.clone(), guest_name: m.guest_name.clone() })
            .collect(),
    }
}

fn patch_of(p: wire::SandboxPatchConfig) -> ConfigPatch {
    ConfigPatch {
        enabled: p.enabled,
        name: p.name,
        network: p.network.map(net_mode_of),
        resource_mode: p.resource_mode.map(resource_mode_of),
        cpus: p.cpus,
        memory_mib: p.memory_mib,
        disk_gib: p.disk_gib,
        rosetta: p.rosetta,
    }
}

fn wire_patch(p: &ConfigPatch) -> wire::SandboxPatchConfig {
    wire::SandboxPatchConfig {
        enabled: p.enabled,
        name: p.name.clone(),
        network: p.network.map(|n| wire_net_mode(n).into()),
        resource_mode: p.resource_mode.map(|m| wire_resource_mode(m).into()),
        cpus: p.cpus,
        memory_mib: p.memory_mib,
        disk_gib: p.disk_gib,
        rosetta: p.rosetta,
    }
}

fn state_of(s: wire::SandboxState) -> Result<State> {
    ensure!(s.problems.len() <= MAX_PROBLEMS, "more than {MAX_PROBLEMS} sandbox problems");
    Ok(State {
        recipe: recipe_of(s.recipe),
        supported: s.supported,
        unsupported_reason: s.unsupported_reason,
        phase: phase_of(s.phase),
        format: format_of(s.format),
        generation: s.generation,
        config: s.config.map(config_of).transpose()?.unwrap_or_default(),
        effective_network: s.effective_network.map(net_mode_of),
        restart_needed: s.restart_needed,
        verified_public_key: s.verified_public_key,
        verified_fingerprint: s.verified_fingerprint,
        udp_addr: s.udp_addr,
        busy: s.busy,
        progress: s.progress.map(progress_of),
        last_operation: s.last_operation.map(outcome_of),
        detail: s.detail,
        problems: s.problems,
        effective_cpus: s.effective_cpus,
        effective_memory_mib: s.effective_memory_mib,
        target_memory_mib: s.target_memory_mib,
        state_rev: s.state_rev,
        active_operation: s.active_operation.map(active_op_of),
    })
}

fn wire_state(s: &State) -> wire::SandboxState {
    wire::SandboxState {
        recipe: wire_recipe(s.recipe).into(),
        supported: s.supported,
        unsupported_reason: s.unsupported_reason.clone(),
        phase: wire_phase(s.phase).into(),
        format: wire_format(s.format).into(),
        generation: s.generation,
        config: Some(wire_config(&s.config)),
        effective_network: s.effective_network.map(|n| wire_net_mode(n).into()),
        restart_needed: s.restart_needed,
        verified_public_key: s.verified_public_key.clone(),
        verified_fingerprint: s.verified_fingerprint.clone(),
        udp_addr: s.udp_addr.clone(),
        busy: s.busy,
        progress: s.progress.as_ref().map(wire_progress),
        last_operation: s.last_operation.as_ref().map(wire_outcome),
        detail: s.detail.clone(),
        problems: s.problems.clone(),
        effective_cpus: s.effective_cpus,
        effective_memory_mib: s.effective_memory_mib,
        target_memory_mib: s.target_memory_mib,
        state_rev: s.state_rev,
        active_operation: s.active_operation.map(wire_active_op),
    }
}

fn active_op_of(a: wire::SandboxActiveOperation) -> ActiveOperation {
    ActiveOperation { id: a.id, kind: op_kind_of(a.kind) }
}

fn wire_active_op(a: ActiveOperation) -> wire::SandboxActiveOperation {
    wire::SandboxActiveOperation { id: a.id, kind: wire_op_kind(a.kind).into() }
}

fn progress_of(p: wire::SandboxProgress) -> Progress {
    Progress {
        stage: stage_of(p.stage),
        label: p.label,
        downloaded_bytes: p.downloaded_bytes,
        total_bytes: p.total_bytes,
    }
}

fn wire_progress(p: &Progress) -> wire::SandboxProgress {
    wire::SandboxProgress {
        stage: wire_stage(p.stage).into(),
        label: p.label.clone(),
        downloaded_bytes: p.downloaded_bytes,
        total_bytes: p.total_bytes,
    }
}

fn outcome_of(o: wire::SandboxOperationOutcome) -> OperationOutcome {
    OperationOutcome { id: o.id, kind: op_kind_of(o.kind), ok: o.ok, error: o.error }
}

fn wire_outcome(o: &OperationOutcome) -> wire::SandboxOperationOutcome {
    wire::SandboxOperationOutcome { id: o.id, kind: wire_op_kind(o.kind).into(), ok: o.ok, error: o.error.clone() }
}

fn req_op_kind(raw: i32) -> Result<OperationKind> {
    match op_kind_of(raw) {
        OperationKind::Unknown => bail!("unknown sandbox action {raw}"),
        known => Ok(known),
    }
}

fn op_kind_of(raw: i32) -> OperationKind {
    match wire::SandboxOperationKind::try_from(raw) {
        Ok(wire::SandboxOperationKind::Start) => OperationKind::Start,
        Ok(wire::SandboxOperationKind::Stop) => OperationKind::Stop,
        Ok(wire::SandboxOperationKind::Restart) => OperationKind::Restart,
        Ok(wire::SandboxOperationKind::ResetDisk) => OperationKind::ResetDisk,
        Ok(wire::SandboxOperationKind::RepairImage) => OperationKind::RepairImage,
        Ok(wire::SandboxOperationKind::Unspecified) | Err(_) => OperationKind::Unknown,
    }
}

fn wire_op_kind(k: OperationKind) -> wire::SandboxOperationKind {
    match k {
        OperationKind::Start => wire::SandboxOperationKind::Start,
        OperationKind::Stop => wire::SandboxOperationKind::Stop,
        OperationKind::Restart => wire::SandboxOperationKind::Restart,
        OperationKind::ResetDisk => wire::SandboxOperationKind::ResetDisk,
        OperationKind::RepairImage => wire::SandboxOperationKind::RepairImage,
        OperationKind::Unknown => wire::SandboxOperationKind::Unspecified,
    }
}

fn recipe_of(raw: i32) -> Recipe {
    match wire::SandboxRecipe::try_from(raw) {
        Ok(wire::SandboxRecipe::MacosVirtualization) => Recipe::MacOsVirtualization,
        Ok(wire::SandboxRecipe::LinuxKvm) => Recipe::LinuxKvm,
        Ok(wire::SandboxRecipe::WindowsWsl) => Recipe::WindowsWsl,
        Ok(wire::SandboxRecipe::Unsupported) => Recipe::Unsupported,
        Ok(wire::SandboxRecipe::Unspecified) | Err(_) => Recipe::Unknown,
    }
}

fn wire_recipe(r: Recipe) -> wire::SandboxRecipe {
    match r {
        Recipe::MacOsVirtualization => wire::SandboxRecipe::MacosVirtualization,
        Recipe::LinuxKvm => wire::SandboxRecipe::LinuxKvm,
        Recipe::WindowsWsl => wire::SandboxRecipe::WindowsWsl,
        Recipe::Unsupported => wire::SandboxRecipe::Unsupported,
        Recipe::Unknown => wire::SandboxRecipe::Unspecified,
    }
}

fn format_of(raw: i32) -> Format {
    match wire::SandboxFormat::try_from(raw) {
        Ok(wire::SandboxFormat::LegacyDirectBoot) => Format::LegacyDirectBoot,
        Ok(wire::SandboxFormat::UefiCloud) => Format::UefiCloud,
        Ok(wire::SandboxFormat::Unspecified) | Err(_) => Format::Unknown,
    }
}

fn wire_format(f: Format) -> wire::SandboxFormat {
    match f {
        Format::LegacyDirectBoot => wire::SandboxFormat::LegacyDirectBoot,
        Format::UefiCloud => wire::SandboxFormat::UefiCloud,
        Format::Unknown => wire::SandboxFormat::Unspecified,
    }
}

fn net_mode_of(raw: i32) -> NetworkMode {
    match wire::SandboxNetworkMode::try_from(raw) {
        Ok(wire::SandboxNetworkMode::Internet) => NetworkMode::Internet,
        Ok(wire::SandboxNetworkMode::Offline) => NetworkMode::Offline,
        Ok(wire::SandboxNetworkMode::Full) => NetworkMode::Full,
        Ok(wire::SandboxNetworkMode::Unspecified) | Err(_) => NetworkMode::Unknown,
    }
}

fn wire_net_mode(n: NetworkMode) -> wire::SandboxNetworkMode {
    match n {
        NetworkMode::Internet => wire::SandboxNetworkMode::Internet,
        NetworkMode::Offline => wire::SandboxNetworkMode::Offline,
        NetworkMode::Full => wire::SandboxNetworkMode::Full,
        NetworkMode::Unknown => wire::SandboxNetworkMode::Unspecified,
    }
}

fn resource_mode_of(raw: i32) -> ResourceMode {
    match wire::SandboxResourceMode::try_from(raw) {
        Ok(wire::SandboxResourceMode::Auto) => ResourceMode::Auto,
        Ok(wire::SandboxResourceMode::Manual) => ResourceMode::Manual,
        Ok(wire::SandboxResourceMode::Unspecified) | Err(_) => ResourceMode::Unknown,
    }
}

fn wire_resource_mode(m: ResourceMode) -> wire::SandboxResourceMode {
    match m {
        ResourceMode::Auto => wire::SandboxResourceMode::Auto,
        ResourceMode::Manual => wire::SandboxResourceMode::Manual,
        ResourceMode::Unknown => wire::SandboxResourceMode::Unspecified,
    }
}

const PHASES: &[(wire::SandboxPhase, Phase)] = &[
    (wire::SandboxPhase::Off, Phase::Off),
    (wire::SandboxPhase::Starting, Phase::Starting),
    (wire::SandboxPhase::Authenticating, Phase::Authenticating),
    (wire::SandboxPhase::Running, Phase::Running),
    (wire::SandboxPhase::Stopping, Phase::Stopping),
    (wire::SandboxPhase::ImageMissing, Phase::ImageMissing),
    (wire::SandboxPhase::Unsupported, Phase::Unsupported),
    (wire::SandboxPhase::IdentityMismatch, Phase::IdentityMismatch),
    (wire::SandboxPhase::SupervisorUnreachable, Phase::SupervisorUnreachable),
    (wire::SandboxPhase::RecoveryRequired, Phase::RecoveryRequired),
    (wire::SandboxPhase::Error, Phase::Error),
];

const STAGES: &[(wire::SandboxProgressStage, ProgressStage)] = &[
    (wire::SandboxProgressStage::Working, ProgressStage::Working),
    (wire::SandboxProgressStage::Checking, ProgressStage::Checking),
    (wire::SandboxProgressStage::DownloadingImage, ProgressStage::DownloadingImage),
    (wire::SandboxProgressStage::VerifyingImage, ProgressStage::VerifyingImage),
    (wire::SandboxProgressStage::PreparingDisk, ProgressStage::PreparingDisk),
    (wire::SandboxProgressStage::Booting, ProgressStage::Booting),
    (wire::SandboxProgressStage::Authenticating, ProgressStage::Authenticating),
    (wire::SandboxProgressStage::Stopping, ProgressStage::Stopping),
    (wire::SandboxProgressStage::Resetting, ProgressStage::Resetting),
    (wire::SandboxProgressStage::Cloning, ProgressStage::Cloning),
];

fn phase_of(raw: i32) -> Phase {
    let Ok(w) = wire::SandboxPhase::try_from(raw) else { return Phase::Unknown };
    PHASES.iter().find(|(k, _)| *k == w).map_or(Phase::Unknown, |(_, v)| *v)
}

fn wire_phase(p: Phase) -> wire::SandboxPhase {
    PHASES.iter().find(|(_, v)| *v == p).map_or(wire::SandboxPhase::Unspecified, |(k, _)| *k)
}

fn stage_of(raw: i32) -> ProgressStage {
    let Ok(w) = wire::SandboxProgressStage::try_from(raw) else { return ProgressStage::Unknown };
    STAGES.iter().find(|(k, _)| *k == w).map_or(ProgressStage::Unknown, |(_, v)| *v)
}

fn wire_stage(s: ProgressStage) -> wire::SandboxProgressStage {
    STAGES.iter().find(|(_, v)| *v == s).map_or(wire::SandboxProgressStage::Unspecified, |(k, _)| *k)
}

#[test]
fn unknown_sandbox_wire_enums_decode_as_unknown() {
    let future = wire::SandboxState { phase: 99, recipe: 99, format: 99, ..Default::default() };
    let decoded = state_of(future).unwrap();
    assert_eq!((decoded.phase, decoded.recipe, decoded.format), (Phase::Unknown, Recipe::Unknown, Format::Unknown));
    assert!(req_op_kind(99).is_err());
}
