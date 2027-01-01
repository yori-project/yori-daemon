//! Regression tests for reset-recovery identity validation, coexisting legacy
//! and native orphan recovery, and blocked sandbox key chat-role exclusion.

use crate::Daemon;
use crate::config::{Config, Launch};
use std::sync::Arc;
use yori_net::DeviceKey;

fn write_test_identity(path: &std::path::Path, generation: u64, key: &yori_net::PublicKey) {
    yori_sandbox::save_persisted_identity_at(
        path,
        &yori_sandbox::PersistedSandboxIdentity {
            generation,
            public_key: key.to_string(),
            fingerprint: key.fingerprint().hex(),
        },
    )
    .unwrap();
}

#[tokio::test]
async fn startup_recovery_refuses_reset_replay_when_identity_disagrees_with_intent() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-reset-id-conflict-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let (key_a, key_b) = (DeviceKey::generate().unwrap().public(), DeviceKey::generate().unwrap().public());
    daemon
        .write_trust(move |t| {
            t.set_sandbox_machine(key_a, "Sandbox A", "127.0.0.1:41234", 1)?;
            t.set_sandbox_machine(key_b, "Sandbox B", "127.0.0.1:41235", 1)?;
            Ok(())
        })
        .await
        .unwrap();
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, Some(root.clone()), None);
    let gen1 = paths.generation_dir(1);
    std::fs::create_dir_all(&gen1).unwrap();
    std::fs::write(gen1.join("disk.img"), b"restored-key-b-disk").unwrap();
    write_test_identity(&gen1.join("identity.json"), 1, &key_b);
    let active = yori_sandbox::ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        enrolled_public_key: Some(key_a.to_string()),
        active_operation: Some((9, yori_sandbox::OperationKind::ResetDisk)),
        intent: Some(yori_sandbox::LifecycleIntent::Resetting {
            generation: 1,
            public_key: Some(key_a.to_string()),
            extra_public_keys: Vec::new(),
            sweep_generations: Vec::new(),
            orphan_only: false,
        }),
        ..Default::default()
    };
    active.save(&paths.active_state_file()).unwrap();
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths.clone(),
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    ));
    daemon.recover_sandbox_intent(&mgr).await;
    assert!(gen1.join("disk.img").is_file(), "disk belonging to key B must NOT be wiped by key A reset intent");
    assert!(daemon.store(|t| t.machine(&key_a).is_some() && t.machine(&key_b).is_some()).unwrap());
    let reloaded = mgr.inspect_active_state().unwrap();
    assert!(matches!(reloaded.last_operation, Some(ref op) if op.id == 9 && !op.ok) && reloaded.intent.is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn reset_recovery_validator_rejects_enrolled_and_sweep_identity_mismatches() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-reset-val-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, Some(root.clone()), None);
    let mgr = yori_sandbox::SandboxManager::with_provider(
        paths.clone(),
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    );
    let (key_a, key_b) = (DeviceKey::generate().unwrap().public(), DeviceKey::generate().unwrap().public());
    let enrolled_conflict = yori_sandbox::ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        enrolled_public_key: Some(key_b.to_string()),
        intent: Some(yori_sandbox::LifecycleIntent::Resetting {
            generation: 1,
            public_key: Some(key_a.to_string()),
            extra_public_keys: Vec::new(),
            sweep_generations: Vec::new(),
            orphan_only: false,
        }),
        ..Default::default()
    };
    assert!(super::validate_reset_recovery_target(&mgr, &enrolled_conflict).is_err());

    let gen2 = paths.generation_dir(2);
    std::fs::create_dir_all(&gen2).unwrap();
    write_test_identity(&gen2.join("identity.json"), 2, &key_b);
    let orphan_conflict = yori_sandbox::ActiveState {
        active_generation: None,
        next_generation: 3,
        intent: Some(yori_sandbox::LifecycleIntent::Resetting {
            generation: 2,
            public_key: Some(key_a.to_string()),
            extra_public_keys: Vec::new(),
            sweep_generations: vec![2],
            orphan_only: true,
        }),
        ..Default::default()
    };
    assert!(super::validate_reset_recovery_target(&mgr, &orphan_conflict).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn missing_active_json_with_both_native_and_legacy_preserves_legacy_on_stop_and_wipes_both_on_all_gen_reset() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-leg-native-orphan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let yori_home = root.join("yori");
    let app_home = root.join("app");
    std::fs::create_dir_all(&yori_home).unwrap();
    let legacy = app_home.join("sandbox/default");
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::write(legacy.join("disk.img"), b"legacy-disk").unwrap();
    let legacy_key = DeviceKey::generate().unwrap().public();
    yori_sandbox::save_persisted_identity_at(
        &legacy.join("state.json"),
        &yori_sandbox::PersistedSandboxIdentity {
            generation: 1,
            public_key: legacy_key.to_string(),
            fingerprint: legacy_key.fingerprint().hex(),
        },
    )
    .unwrap();

    let paths =
        yori_sandbox::SandboxPaths::for_daemon(yori_home.clone(), Some(app_home), None, Some(root.clone()), None);
    let gen2 = paths.generation_dir(2);
    std::fs::create_dir_all(&gen2).unwrap();
    std::fs::write(gen2.join("disk.img"), b"native-gen2").unwrap();
    let native_key = DeviceKey::generate().unwrap().public();
    yori_sandbox::save_persisted_identity_at(
        &gen2.join("identity.json"),
        &yori_sandbox::PersistedSandboxIdentity {
            generation: 2,
            public_key: native_key.to_string(),
            fingerprint: native_key.fingerprint().hex(),
        },
    )
    .unwrap();

    let mut cfg =
        Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = yori_home;
    let daemon = Daemon::start(cfg).await.unwrap();
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths.clone(),
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    ));

    // Passive inspect surfaces RecoveryRequired mentioning both gen-2 and legacy.
    let err = mgr.inspect_active_state().expect_err("missing active.json with orphans must require recovery");
    assert!(err.to_string().contains("legacy"), "unexpected error: {err}");

    // Stop reservation must NOT write active.json and hide legacy discovery.
    let _ = super::persist_operation_reservation(&mgr, daemon.me.clone(), 1, yori_sandbox::OperationKind::Stop, None)
        .await
        .unwrap();
    assert!(!paths.active_state_file().exists(), "Stop under missing metadata must not hide legacy via active.json");

    // All-generations reset plans and wipes BOTH legacy and native gen-2, including both keys.
    let plan = super::super::reset_state::plan_reset_intent(&mgr, None).unwrap();
    assert!(plan.is_legacy);
    assert!(plan.keys.contains(&legacy_key) && plan.keys.contains(&native_key));
    super::super::reset_state::commit_reset_intent(&mgr, &plan).unwrap();
    mgr.wipe_stopped_generation(plan.generation).unwrap();
    assert!(!legacy.join("disk.img").exists(), "legacy disk must be wiped by all-generations recovery");
    assert!(!gen2.exists(), "native orphan gen-2 must be wiped by all-generations recovery");
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn blocked_sandbox_keys_are_excluded_from_chat_roles_for_device_and_member_grants() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-chat-roles-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();

    let persisted_sb = DeviceKey::generate().unwrap().public();
    let mem_blocked_sb = DeviceKey::generate().unwrap().public();
    let normal_device = DeviceKey::generate().unwrap().public();
    daemon
        .write_trust(move |t| {
            t.add_device(normal_device, "laptop", yori_net::trust::Added::Pair, 1)?;
            t.add_device(persisted_sb, "stale-sb-dev", yori_net::trust::Added::Pair, 1)?;
            t.set_sandbox_machine(persisted_sb, "Mac Sandbox", "127.0.0.1:41234", 1)?;
            t.give(mem_blocked_sb, "stale-sb-mem", 7, yori_net::trust::TrustRole::Editor, None, 1)?;
            Ok(())
        })
        .await
        .unwrap();
    daemon.identity.block_sandbox_key(Some(mem_blocked_sb));

    let roles = daemon.chat_roles(7).expect("chat_roles should resolve");
    assert!(roles.owners.contains(normal_device.as_bytes()));
    assert!(!roles.owners.contains(persisted_sb.as_bytes()), "persisted sandbox key must be excluded from chat owners");
    assert!(
        !roles.with_a_role.contains_key(persisted_sb.as_bytes()),
        "persisted sandbox key must be excluded from chat roles"
    );
    assert!(
        !roles.with_a_role.contains_key(mem_blocked_sb.as_bytes()),
        "in-memory blocked sandbox key must be excluded from chat roles"
    );
    let _ = std::fs::remove_dir_all(&root);
}
