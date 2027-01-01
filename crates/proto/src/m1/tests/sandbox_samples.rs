//! Every request and answer about sandbox supervision, each case once.

use crate::sandbox::{
    ActiveOperation, Ask, Config, ConfigPatch, Format, Mount, NetworkMode, OperationKind, OperationOutcome, Phase,
    Progress, ProgressStage, Recipe, Reply, ResourceMode, State,
};
use crate::{ClientMsg, ServerMsg};

pub(super) fn requests() -> Vec<ClientMsg> {
    let config = Config {
        enabled: true,
        name: "Mac Sandbox".into(),
        network: NetworkMode::Internet,
        resource_mode: ResourceMode::Auto,
        cpus: 4,
        memory_mib: 4096,
        disk_gib: 32,
        rosetta: true,
        mounts: vec![Mount { host_path: "/Users/kai/work".into(), guest_name: "work".into() }],
    };
    let mut asks = vec![
        Ask::Watch,
        Ask::Unwatch,
        Ask::SaveConfig(config),
        Ask::PatchConfig(ConfigPatch {
            enabled: Some(true),
            name: Some("Mac Sandbox".into()),
            network: Some(NetworkMode::Offline),
            resource_mode: Some(ResourceMode::Manual),
            cpus: Some(6),
            memory_mib: Some(6144),
            disk_gib: Some(48),
            rosetta: Some(false),
        }),
        Ask::AddMount { host_path: "/Users/kai/work".into(), expected_generation: Some(2) },
        Ask::RemoveMount { guest_name: "work".into(), expected_host_path: Some("/Users/kai/work".into()) },
        Ask::CloneProject {
            host_path: "/Users/kai/work".into(),
            project_name: Some("work".into()),
            expected_generation: Some(2),
            expected_verified_key: Some("ed25519:sandbox-pub".into()),
        },
        Ask::CloneProject {
            host_path: "/Users/kai/work".into(),
            project_name: None,
            expected_generation: None,
            expected_verified_key: None,
        },
    ];
    for op in [
        OperationKind::Start,
        OperationKind::Stop,
        OperationKind::Restart,
        OperationKind::ResetDisk,
        OperationKind::RepairImage,
    ] {
        asks.push(Ask::Action {
            kind: op,
            expected_generation: (op == OperationKind::ResetDisk).then_some(3),
            all_generations: false,
        });
    }
    asks.into_iter().map(|ask| ClientMsg::Sandbox { id: 9, ask }).collect()
}

pub(super) fn told() -> Vec<ServerMsg> {
    let base_config = Config {
        enabled: true,
        name: "Mac Sandbox".into(),
        network: NetworkMode::Offline,
        resource_mode: ResourceMode::Auto,
        cpus: 4,
        memory_mib: 4096,
        disk_gib: 32,
        rosetta: false,
        mounts: vec![Mount { host_path: "/Users/kai/work".into(), guest_name: "work".into() }],
    };
    let phases = [
        Phase::Off,
        Phase::Starting,
        Phase::Authenticating,
        Phase::Running,
        Phase::Stopping,
        Phase::ImageMissing,
        Phase::Unsupported,
        Phase::IdentityMismatch,
        Phase::SupervisorUnreachable,
        Phase::RecoveryRequired,
        Phase::Error,
    ];
    let recipes = [Recipe::MacOsVirtualization, Recipe::LinuxKvm, Recipe::WindowsWsl, Recipe::Unsupported];
    let formats = [Format::LegacyDirectBoot, Format::UefiCloud];
    let networks = [NetworkMode::Internet, NetworkMode::Offline, NetworkMode::Full];
    let stages = [
        ProgressStage::Working,
        ProgressStage::Checking,
        ProgressStage::DownloadingImage,
        ProgressStage::VerifyingImage,
        ProgressStage::PreparingDisk,
        ProgressStage::Booting,
        ProgressStage::Authenticating,
        ProgressStage::Stopping,
        ProgressStage::Resetting,
        ProgressStage::Cloning,
    ];
    let ops = [
        OperationKind::Start,
        OperationKind::Stop,
        OperationKind::Restart,
        OperationKind::ResetDisk,
        OperationKind::RepairImage,
    ];
    let mut replies = Vec::new();
    for (idx, phase) in phases.into_iter().enumerate() {
        let state = State {
            recipe: recipes[idx % recipes.len()],
            supported: idx != 6,
            unsupported_reason: if idx == 6 { "requires Apple silicon".into() } else { String::new() },
            phase,
            format: formats[idx % formats.len()],
            generation: Some((idx as u64) + 1),
            config: Config {
                network: networks[idx % networks.len()],
                resource_mode: if idx % 2 == 0 { ResourceMode::Auto } else { ResourceMode::Manual },
                ..base_config.clone()
            },
            effective_network: Some(networks[(idx + 1) % networks.len()]),
            restart_needed: idx % 2 == 1,
            verified_public_key: "key-abc".into(),
            verified_fingerprint: "abcd-1234".into(),
            udp_addr: "127.0.0.1:43210".into(),
            busy: idx == 1,
            progress: Some(Progress {
                stage: stages[idx % stages.len()],
                label: "Working".into(),
                downloaded_bytes: Some(128),
                total_bytes: Some(256),
            }),
            last_operation: Some(OperationOutcome {
                id: (idx as u64) + 1,
                kind: ops[idx % ops.len()],
                ok: idx % 2 == 0,
                error: (idx % 2 == 1).then(|| "failed".into()),
            }),
            detail: "detail".into(),
            problems: vec!["problem".into()],
            effective_cpus: 8,
            effective_memory_mib: 8192,
            target_memory_mib: (idx % 2 == 0).then_some(2048),
            state_rev: (idx as u64) + 1,
            active_operation: (idx == 1).then_some(ActiveOperation { id: 2, kind: OperationKind::Start }),
            effective_mounts: (idx % 2 == 0).then(|| base_config.mounts.clone()),
            effective_rosetta: (idx % 2 == 0).then_some(idx % 4 == 0),
        };
        replies.push(Reply::State(Box::new(state)));
    }
    replies.push(Reply::Accepted { operation_id: 7 });
    replies.push(Reply::Cloned { guest_path: "/home/yori/work/app".into(), method: "tar".into() });
    replies.push(Reply::Unwatched);
    replies.into_iter().map(|reply| ServerMsg::Sandbox { id: 9, reply }).collect()
}
