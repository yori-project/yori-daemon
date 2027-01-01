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
            sweep_identities: Default::default(),
            orphan_only: false,
            sweep_legacy: None,
            active_disk_verified: false,
            active_target: None,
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
            sweep_identities: Default::default(),
            orphan_only: false,
            sweep_legacy: None,
            active_disk_verified: false,
            active_target: None,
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
            sweep_identities: Default::default(),
            orphan_only: true,
            sweep_legacy: None,
            active_disk_verified: false,
            active_target: None,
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
    let (yori_home, app_home) = (root.join("yori"), root.join("app"));
    std::fs::create_dir_all(&yori_home).unwrap();
    let legacy = app_home.join("sandbox/default");
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::write(legacy.join("disk.img"), b"legacy-disk").unwrap();
    let (legacy_key, native_key) = (DeviceKey::generate().unwrap().public(), DeviceKey::generate().unwrap().public());
    write_test_identity(&legacy.join("state.json"), 1, &legacy_key);

    let paths =
        yori_sandbox::SandboxPaths::for_daemon(yori_home.clone(), Some(app_home), None, Some(root.clone()), None);
    let gen2 = paths.generation_dir(2);
    std::fs::create_dir_all(&gen2).unwrap();
    std::fs::write(gen2.join("disk.img"), b"native-gen2").unwrap();
    write_test_identity(&gen2.join("identity.json"), 2, &native_key);

    let mut cfg =
        Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = yori_home;
    let daemon = Daemon::start(cfg).await.unwrap();
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths.clone(),
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    ));

    let err = mgr.inspect_active_state().expect_err("missing active.json with orphans must require recovery");
    assert!(err.to_string().contains("legacy"), "unexpected error: {err}");

    let _ = super::persist_operation_reservation(
        &mgr,
        daemon.me.clone(),
        1,
        yori_sandbox::OperationKind::Stop,
        super::ActionScope::for_generation(None),
    )
    .await
    .unwrap();
    assert!(!paths.active_state_file().exists(), "Stop under missing metadata must not hide legacy via active.json");
    assert!(super::super::reset_state::plan_reset_intent(&mgr, super::ActionScope::for_generation(None)).is_err());

    let plan = super::super::reset_state::plan_reset_intent(&mgr, super::ActionScope::all_generations()).unwrap();
    assert!(plan.legacy_key == Some(legacy_key) && plan.keys.contains(&legacy_key) && plan.keys.contains(&native_key));
    super::super::reset_state::commit_reset_intent(&mgr, &plan).unwrap();
    mgr.wipe_stopped_generation(plan.generation).unwrap();
    assert!(!legacy.join("disk.img").exists() && !gen2.exists());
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

#[test]
fn plan_reset_refuses_conflicting_disk_identity_and_preserves_pending_legacy_config() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-id-cfg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (yori_home, app_home) = (root.join("yori"), root.join("app"));
    let legacy = app_home.join("sandbox/default");
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::write(legacy.join("disk.img"), b"legacy-disk").unwrap();
    std::fs::write(app_home.join("sandbox.toml"), "network = \"offline\"\n").unwrap();
    let paths = yori_sandbox::SandboxPaths::for_daemon(
        yori_home,
        Some(app_home.clone()),
        Some(app_home),
        Some(root.clone()),
        None,
    );
    let gen2 = paths.generation_dir(2);
    std::fs::create_dir_all(&gen2).unwrap();
    std::fs::write(gen2.join("disk.img"), b"orphan-2").unwrap();
    let mgr = yori_sandbox::SandboxManager::with_provider(
        paths.clone(),
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    );
    // Missing active.json recovery must keep legacy_config_pending=true so offline legacy config imports.
    let plan = super::super::reset_state::plan_reset_intent(&mgr, super::ActionScope::all_generations()).unwrap();
    let committed = plan.state_to_commit.as_ref().unwrap();
    assert!(committed.legacy_config_pending, "synthetic recovery state must preserve pending legacy sandbox.toml");
    super::super::reset_state::commit_reset_intent(&mgr, &plan).unwrap();
    mgr.wipe_stopped_generation(plan.generation).unwrap();
    let migrated = mgr.active_state().unwrap();
    assert!(!migrated.legacy_config_pending);
    assert_eq!(mgr.load_config().0.network, yori_sandbox::NetworkMode::Offline);

    // Conflicting valid disk identity vs enrolled_public_key must fail BEFORE reserving a reset.
    let (key_a, key_b) = (DeviceKey::generate().unwrap().public(), DeviceKey::generate().unwrap().public());
    let gen3 = paths.generation_dir(3);
    std::fs::create_dir_all(&gen3).unwrap();
    write_test_identity(&gen3.join("identity.json"), 3, &key_b);
    let active = yori_sandbox::ActiveState {
        active_generation: Some(3),
        next_generation: 4,
        enrolled_public_key: Some(key_a.to_string()),
        ..Default::default()
    };
    active.save(&paths.active_state_file()).unwrap();
    let err = super::super::reset_state::plan_reset_intent(&mgr, super::ActionScope::for_generation(Some(3)))
        .err()
        .expect("conflicting disk identity vs enrolled key must block reset reservation");
    assert!(err.to_string().contains("disagrees"), "unexpected error: {err}");
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn removing_conflicting_machine_clears_cached_collision_and_retries_adoption() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-mach-rm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let sb_key = DeviceKey::generate().unwrap().public();
    let hex = sb_key.fingerprint().hex();
    {
        let mut s = daemon.sandbox.state.lock().unwrap();
        s.legacy_sandbox_key = Some(sb_key);
        s.auth_failed_endpoint = Some(format!("1:127.0.0.1:41234:{sb_key}"));
        s.auth_failure = Some((
            yori_sandbox::SandboxPhase::IdentityMismatch,
            "sandbox key collides with an existing dialed machine".into(),
        ));
        s.live.phase = yori_sandbox::SandboxPhase::IdentityMismatch;
        s.migration_problems.push(format!("legacy sandbox key {hex} has non-loopback addresses in trust.json; hiding"));
    }
    daemon.invalidate_sandbox_auth_for_key(&sb_key);
    let s = daemon.sandbox.state.lock().unwrap();
    assert!(s.auth_failure.is_none() && s.auth_failed_endpoint.is_none());
    assert_eq!(s.live.phase, yori_sandbox::SandboxPhase::Authenticating);
    assert!(s.migration_problems.is_empty());
    drop(s);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn orphan_generation_keys_are_blocked_from_host_admission_and_chat_roles() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-orphan-block-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let yori_home = root.join("yori");
    std::fs::create_dir_all(&yori_home).unwrap();
    let paths = yori_sandbox::SandboxPaths::for_daemon(
        yori_home.clone(),
        Some(root.join("app")),
        None,
        Some(root.clone()),
        None,
    );
    let orphan_key = DeviceKey::generate().unwrap().public();
    let mut cfg =
        Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = yori_home;
    let daemon = Daemon::start(cfg).await.unwrap();
    daemon
        .write_trust(move |t| {
            t.add_device(orphan_key, "orphan-dev", yori_net::trust::Added::Pair, 1)?;
            t.give(orphan_key, "orphan-mem", 9, yori_net::trust::TrustRole::Editor, None, 1)?;
            Ok(())
        })
        .await
        .unwrap();
    let gen1 = paths.generation_dir(1);
    std::fs::create_dir_all(&gen1).unwrap();
    std::fs::create_dir_all(paths.instance_root().join("gen-01")).unwrap(); // malformed sibling must not hide gen-1!
    write_test_identity(&gen1.join("identity.json"), 1, &orphan_key);
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths,
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    ));
    daemon
        .write_trust(move |t| {
            t.add_machine(
                orphan_key,
                "Sneaky",
                &["10.0.0.9:4710".into(), "127.0.0.1:41009".into()],
                yori_net::trust::Gives::Owner,
                1,
            )?;
            Ok(())
        })
        .await
        .unwrap();
    daemon.reconcile_legacy_sandbox_classification(&mgr).await;
    assert!(daemon.identity.is_blocked_sandbox_key(&orphan_key) && daemon.identity.trusted(&orphan_key).is_none());
    let roles = daemon.chat_roles(9).unwrap();
    assert!(!roles.owners.contains(orphan_key.as_bytes()) && !roles.with_a_role.contains_key(orphan_key.as_bytes()));
    assert!(daemon.sandbox.state.lock().unwrap().host_grant_warning_keys.contains(&orphan_key));
    assert!(
        daemon.sandbox.state.lock().unwrap().migration_problems.iter().any(|p| p.contains("scan incomplete")),
        "malformed gen-01 sibling must surface scan warning"
    );
    let info = daemon.store(|t| daemon.machine_info(t.machine(&orphan_key).unwrap(), None)).unwrap();
    assert!(info.is_sandbox, "blocked orphan key must be classified as sandbox in machine snapshots");
    assert_eq!(info.addresses, vec!["127.0.0.1:41009"], "non-loopback routes must be stripped");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn swapped_or_wrong_gen_sweep_identities_fail_reset_planning_and_recovery() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-sweep-swap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.join("yori"), None, None, Some(root.clone()), None);
    let (key1, key2) = (DeviceKey::generate().unwrap().public(), DeviceKey::generate().unwrap().public());
    let (gen1, gen2) = (paths.generation_dir(1), paths.generation_dir(2));
    std::fs::create_dir_all(&gen1).unwrap();
    std::fs::create_dir_all(&gen2).unwrap();
    write_test_identity(&gen1.join("identity.json"), 1, &key2);
    write_test_identity(&gen2.join("identity.json"), 2, &key1);
    let mgr = yori_sandbox::SandboxManager::with_provider(
        paths,
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    );
    let swapped = yori_sandbox::ActiveState {
        active_generation: None,
        next_generation: 3,
        intent: Some(yori_sandbox::LifecycleIntent::Resetting {
            generation: 2,
            public_key: Some(key2.to_string()),
            extra_public_keys: vec![key1.to_string()],
            sweep_generations: vec![1, 2],
            sweep_identities: vec![(1, key1.to_string()), (2, key2.to_string())],
            orphan_only: true,
            sweep_legacy: None,
            active_disk_verified: false,
            active_target: None,
        }),
        ..Default::default()
    };
    assert!(super::validate_reset_recovery_target(&mgr, &swapped).is_err());
    write_test_identity(&gen1.join("identity.json"), 1, &key1);
    write_test_identity(&gen2.join("identity.json"), 3, &key2);
    assert!(super::super::reset_state::plan_reset_intent(&mgr, super::ActionScope::all_generations()).is_err());
    assert!(super::validate_reset_recovery_target(&mgr, &swapped).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn all_gen_reset_restricts_legacy_loopback_cleanup_to_legacy_key() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-leg-loop-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (yori_home, app_home) = (root.join("yori"), root.join("app"));
    std::fs::create_dir_all(&yori_home).unwrap();
    let paths = yori_sandbox::SandboxPaths::for_daemon(
        yori_home.clone(),
        Some(app_home.clone()),
        None,
        Some(root.clone()),
        None,
    );
    let (key1, leg_key) = (DeviceKey::generate().unwrap().public(), DeviceKey::generate().unwrap().public());
    let mut cfg =
        Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = yori_home;
    let daemon = Daemon::start(cfg).await.unwrap();
    daemon
        .write_trust(move |t| {
            t.add_machine(leg_key, "Legacy", &["127.0.0.1:41001".into()], yori_net::trust::Gives::Owner, 1)?;
            t.add_machine(key1, "Other Local", &["127.0.0.1:41002".into()], yori_net::trust::Gives::Owner, 1)?;
            Ok(())
        })
        .await
        .unwrap();
    let (gen1, legacy) = (paths.generation_dir(1), app_home.join("sandbox/default"));
    std::fs::create_dir_all(&gen1).unwrap();
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::write(legacy.join("disk.img"), b"leg").unwrap();
    write_test_identity(&gen1.join("identity.json"), 1, &key1);
    write_test_identity(&legacy.join("state.json"), 1, &leg_key);
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths,
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    ));
    daemon.sandbox.state.lock().unwrap().manager = Some(mgr.clone());
    let op_id = daemon
        .reserve_and_persist_operation(
            &mgr,
            yori_sandbox::OperationKind::ResetDisk,
            super::ActionScope::all_generations(),
        )
        .await
        .unwrap();
    daemon.do_sandbox_reset(op_id, super::ActionScope::all_generations()).await.unwrap();
    assert!(daemon.store(|t| t.machine(&leg_key).is_none() && t.machine(&key1).is_some()).unwrap());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn reset_recovery_fails_closed_when_recorded_identity_disappears_while_disk_still_exists() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-corrupt-replay-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.join("yori"), None, None, Some(root.clone()), None);
    let (key1, key2) = (DeviceKey::generate().unwrap().public(), DeviceKey::generate().unwrap().public());
    let (gen1, gen2) = (paths.generation_dir(1), paths.generation_dir(2));
    std::fs::create_dir_all(&gen1).unwrap();
    std::fs::create_dir_all(&gen2).unwrap();
    std::fs::write(gen1.join("disk.img"), b"active-disk").unwrap();
    std::fs::write(gen1.join("identity.json"), b"{corrupt").unwrap();
    let mgr = yori_sandbox::SandboxManager::with_provider(
        paths,
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    );
    let active = yori_sandbox::ActiveState {
        active_generation: Some(1),
        next_generation: 3,
        enrolled_public_key: Some(key1.to_string()),
        intent: Some(yori_sandbox::LifecycleIntent::Resetting {
            generation: 1,
            public_key: Some(key1.to_string()),
            extra_public_keys: vec![key2.to_string()],
            sweep_generations: vec![2],
            sweep_identities: vec![(2, key2.to_string())],
            orphan_only: false,
            sweep_legacy: None,
            active_disk_verified: true,
            active_target: None,
        }),
        ..Default::default()
    };
    assert!(
        super::validate_reset_recovery_target(&mgr, &active).is_err(),
        "corrupt active identity with disk must fail"
    );
    write_test_identity(&gen1.join("identity.json"), 1, &key1);
    std::fs::write(gen2.join("disk.img"), b"sweep-disk").unwrap();
    assert!(
        super::validate_reset_recovery_target(&mgr, &active).is_err(),
        "missing sweep identity with disk must fail"
    );
    // Once gen-2's disk was already removed by a partial reset, replay may proceed.
    let _ = std::fs::remove_dir_all(&gen2);
    assert!(super::validate_reset_recovery_target(&mgr, &active).is_ok());
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn resolving_active_host_grant_retries_adoption_even_when_orphan_grant_remains() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-grant-active-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let (active_k, orphan_k) = (DeviceKey::generate().unwrap().public(), DeviceKey::generate().unwrap().public());
    daemon
        .write_trust(move |t| {
            t.add_device(orphan_k, "orphan-grant", yori_net::trust::Added::Pair, 1)?;
            Ok(())
        })
        .await
        .unwrap();
    {
        let mut s = daemon.sandbox.state.lock().unwrap();
        s.host_grant_warning_keys = vec![active_k, orphan_k];
        s.auth_failed_endpoint = Some(format!("1:127.0.0.1:41234:{active_k}"));
        s.auth_failure = Some((
            yori_sandbox::SandboxPhase::IdentityMismatch,
            "sandbox key collides with an existing trusted device or member".into(),
        ));
        s.live.phase = yori_sandbox::SandboxPhase::IdentityMismatch;
    }
    daemon.clear_resolved_host_grant_conflict();
    let s = daemon.sandbox.state.lock().unwrap();
    assert_eq!(s.host_grant_warning_keys, vec![orphan_k], "orphan grant warning must remain");
    assert!(s.auth_failure.is_none() && s.auth_failed_endpoint.is_none());
    assert_eq!(s.live.phase, yori_sandbox::SandboxPhase::Authenticating);
    drop(s);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn conflicting_legacy_identity_files_block_reset_reservation_and_recovery_replay() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-leg-conflict-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (yori_home, app_home) = (root.join("yori"), root.join("app"));
    let legacy = app_home.join("sandbox/default");
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::write(legacy.join("disk.img"), b"legacy-disk").unwrap();
    let (key_a, key_b) = (DeviceKey::generate().unwrap().public(), DeviceKey::generate().unwrap().public());
    write_test_identity(&legacy.join("identity.json"), 1, &key_a);
    write_test_identity(&legacy.join("state.json"), 1, &key_b);
    let paths = yori_sandbox::SandboxPaths::for_daemon(yori_home, Some(app_home), None, Some(root.clone()), None);
    let mgr = yori_sandbox::SandboxManager::with_provider(
        paths.clone(),
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    );
    // Active adopted legacy instance without enrolled_public_key must reject both planning and recovery.
    let active = yori_sandbox::ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        legacy_dir: Some(legacy.clone()),
        enrolled_public_key: None,
        intent: Some(yori_sandbox::LifecycleIntent::Resetting {
            generation: 1,
            public_key: None,
            extra_public_keys: Vec::new(),
            sweep_generations: Vec::new(),
            sweep_identities: Vec::new(),
            orphan_only: false,
            sweep_legacy: None,
            active_disk_verified: false,
            active_target: None,
        }),
        ..Default::default()
    };
    active.save(&paths.active_state_file()).unwrap();
    let plan_err = super::super::reset_state::plan_reset_intent(&mgr, super::ActionScope::for_generation(Some(1)))
        .err()
        .expect("conflicting legacy identity files must block reset preflight");
    assert!(plan_err.to_string().contains("disagrees"), "unexpected error: {plan_err}");
    let rec_err = super::validate_reset_recovery_target(&mgr, &active)
        .expect_err("conflicting legacy identity files must block reset recovery replay");
    assert!(rec_err.to_string().contains("disagrees"), "unexpected error: {rec_err}");

    // Missing active.json synthetic recovery must also reject conflicting legacy identity files.
    std::fs::remove_file(paths.active_state_file()).unwrap();
    let gen2 = paths.generation_dir(2);
    std::fs::create_dir_all(&gen2).unwrap();
    let syn_err = super::super::reset_state::plan_reset_intent(&mgr, super::ActionScope::all_generations())
        .err()
        .expect("missing-metadata reset must reject conflicting legacy identity files");
    assert!(syn_err.to_string().contains("disagrees"), "unexpected error: {syn_err}");
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn stop_is_allowed_nonpersisting_when_existing_active_json_requires_recovery() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-rec-stop-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, Some(root.clone()), None);
    let damaged = yori_sandbox::ActiveState { active_generation: Some(0), next_generation: 2, ..Default::default() };
    std::fs::create_dir_all(paths.instance_root()).unwrap();
    std::fs::write(paths.active_state_file(), serde_json::to_vec_pretty(&damaged).unwrap()).unwrap();
    let raw_before = std::fs::read(paths.active_state_file()).unwrap();
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths.clone(),
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    ));

    for (id, raw) in [(1, raw_before.as_slice()), (2, b"{truncated".as_slice())] {
        std::fs::write(paths.active_state_file(), raw).unwrap();
        let scope = super::ActionScope::for_generation(None);
        super::persist_operation_reservation(&mgr, daemon.me.clone(), id, yori_sandbox::OperationKind::Stop, scope)
            .await
            .expect("Stop must succeed during RecoveryRequired or malformed active.json");
        let done =
            yori_sandbox::OperationOutcome { id, action: yori_sandbox::OperationKind::Stop, ok: true, error: None };
        super::persist_operation_outcome(&mgr, daemon.me.clone(), done).await.unwrap();
        assert_eq!(std::fs::read(paths.active_state_file()).unwrap(), raw);
        assert!(super::super::reset_state::plan_reset_intent(&mgr, super::ActionScope::all_generations()).is_err());
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn blocked_sandbox_grant_excluded_from_listener_and_rejects_role_upgrade() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-grant-upgrade-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let sb_key = DeviceKey::generate().unwrap().public();
    daemon
        .write_trust(move |t| {
            t.give(sb_key, "Legacy Sandbox", 7, yori_net::trust::TrustRole::Viewer, None, 1)?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(daemon.identity.has_someone_to_let_in());

    daemon.identity.block_sandbox_key(Some(sb_key));
    assert!(!daemon.identity.has_someone_to_let_in(), "blocked sandbox key must not open network listener");
    assert!(!daemon.identity.has_shared_editors());

    // Upgrading an existing Viewer grant to Editor must be refused for a blocked sandbox key.
    let upgrade = daemon
        .write_trust(move |t| {
            t.set_role(&sb_key, 7, yori_net::trust::TrustRole::Editor)?;
            Ok(())
        })
        .await;
    assert!(upgrade.is_err(), "role upgrade on blocked sandbox key must be rejected");

    // Revoking the conflicting grant must still succeed.
    daemon
        .write_trust(move |t| {
            t.untrust(&sb_key, None)?;
            Ok(())
        })
        .await
        .expect("revoking blocked sandbox key grant must still be allowed");
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn all_gen_reset_includes_legacy_scoped_preserves_legacy_and_save_config_guards_migration() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-legacy-sweep-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = yori_sandbox::SandboxPaths::for_daemon(
        root.join("yori"),
        Some(root.join("app")),
        Some(root.join("cfg")),
        Some(root.clone()),
        None,
    );
    let (native_key, legacy_key) = (DeviceKey::generate().unwrap().public(), DeviceKey::generate().unwrap().public());
    let gen1 = paths.generation_dir(1);
    let legacy_dir = paths.legacy_instance_dir().unwrap();
    std::fs::create_dir_all(&gen1).unwrap();
    std::fs::create_dir_all(&legacy_dir).unwrap();
    write_test_identity(&gen1.join("identity.json"), 1, &native_key);
    write_test_identity(&legacy_dir.join("state.json"), 1, &legacy_key);
    std::fs::write(legacy_dir.join("disk.img"), b"legacy-disk").unwrap();
    let active = yori_sandbox::ActiveState { active_generation: Some(1), next_generation: 2, ..Default::default() };
    active.save(&paths.active_state_file()).unwrap();
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths.clone(),
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    ));

    // 1. Scoped reset of native gen-1 preserves legacy key and sets sweep_legacy=false.
    let scoped =
        super::super::reset_state::plan_reset_intent(&mgr, super::ActionScope::for_generation(Some(1))).unwrap();
    assert!(scoped.preserved_keys.contains(&legacy_key));
    assert!(matches!(
        scoped.state_to_commit.as_ref().and_then(|s| s.intent.as_ref()),
        Some(yori_sandbox::LifecycleIntent::Resetting { sweep_legacy: None, .. })
    ));

    // 2. --all-generations reset pins legacy dir + key, wiping legacy disk on wipe.
    let all = super::super::reset_state::plan_reset_intent(&mgr, super::ActionScope::all_generations()).unwrap();
    assert!(all.keys.contains(&legacy_key) && all.legacy_key == Some(legacy_key));
    let committed = all.state_to_commit.unwrap();
    assert!(matches!(
        &committed.intent,
        Some(yori_sandbox::LifecycleIntent::Resetting { sweep_legacy: Some(t), .. })
            if t.dir == legacy_dir && t.public_key.as_deref() == Some(legacy_key.to_string().as_str())
    ));
    committed.save(&paths.active_state_file()).unwrap();
    mgr.wipe_stopped_generation(Some(1)).unwrap();
    assert!(!legacy_dir.join("disk.img").exists(), "all-generations wipe must remove legacy disk");

    // 3. Full handle_save_config refuses while legacy sandbox.toml migration is pending and malformed.
    std::fs::create_dir_all(root.join("cfg")).unwrap();
    std::fs::write(root.join("cfg/sandbox.toml"), "network = [invalid\n").unwrap();
    let mut cfg =
        Config::new(Some(root.join("yori")), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    daemon.sandbox.state.lock().unwrap().manager = Some(mgr);
    let pending = yori_sandbox::ActiveState { legacy_config_pending: true, ..Default::default() };
    pending.save(&paths.active_state_file()).unwrap();
    let incoming = yori_proto::sandbox::Config { enabled: false, ..Default::default() };
    assert!(daemon.handle_save_config(1, incoming).await.is_err());
    assert!(!paths.config_file().exists(), "refused save_config must not create native config.toml");
    let _ = std::fs::remove_dir_all(&root);
}

fn setup_native_and_legacy_all_gen_reset(
    root: &std::path::Path,
) -> (
    yori_sandbox::SandboxPaths,
    Arc<yori_sandbox::SandboxManager>,
    yori_sandbox::ActiveState,
    yori_net::PublicKey,
    yori_net::PublicKey,
) {
    let paths = yori_sandbox::SandboxPaths::for_daemon(
        root.join("yori"),
        Some(root.join("app1")),
        Some(root.join("cfg")),
        Some(root.to_path_buf()),
        None,
    );
    let (native_key, legacy_key) = (DeviceKey::generate().unwrap().public(), DeviceKey::generate().unwrap().public());
    let (gen1, legacy_dir) = (paths.generation_dir(1), paths.legacy_instance_dir().unwrap());
    std::fs::create_dir_all(&gen1).unwrap();
    std::fs::create_dir_all(&legacy_dir).unwrap();
    write_test_identity(&gen1.join("identity.json"), 1, &native_key);
    write_test_identity(&legacy_dir.join("state.json"), 1, &legacy_key);
    std::fs::write(gen1.join("disk.img"), b"native-disk").unwrap();
    std::fs::write(legacy_dir.join("disk.img"), b"legacy-disk").unwrap();
    let initial = yori_sandbox::ActiveState { active_generation: Some(1), next_generation: 2, ..Default::default() };
    initial.save(&paths.active_state_file()).unwrap();
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths.clone(),
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    ));
    let mut committed = super::super::reset_state::plan_reset_intent(&mgr, super::ActionScope::all_generations())
        .unwrap()
        .state_to_commit
        .unwrap();
    committed.active_operation = Some((1, yori_sandbox::OperationKind::ResetDisk));
    committed.save(&paths.active_state_file()).unwrap();
    (paths, mgr, committed, native_key, legacy_key)
}

#[tokio::test]
async fn reset_recovery_pins_legacy_identity_and_dir_across_app_home_changes() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-legacy-pin-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (paths, mgr, committed, _, _) = setup_native_and_legacy_all_gen_reset(&root);
    let legacy_dir = paths.legacy_instance_dir().unwrap();

    let saved_state = std::fs::read(legacy_dir.join("state.json")).unwrap();
    std::fs::remove_file(legacy_dir.join("state.json")).unwrap();
    assert!(super::validate_reset_recovery_target(&mgr, &committed).is_err());
    std::fs::write(legacy_dir.join("state.json"), &saved_state).unwrap();

    let other_paths = yori_sandbox::SandboxPaths::for_daemon(
        root.join("yori"),
        Some(root.join("app2")),
        Some(root.join("cfg")),
        Some(root.clone()),
        None,
    );
    let other_legacy = other_paths.legacy_instance_dir().unwrap();
    std::fs::create_dir_all(&other_legacy).unwrap();
    std::fs::write(other_legacy.join("disk.img"), b"other-unidentified-disk").unwrap();
    let other_mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(
        other_paths,
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    ));
    assert!(super::validate_reset_recovery_target(&other_mgr, &committed).is_err());
    assert!(other_mgr.wipe_stopped_generation(Some(1)).is_err());
    assert!(other_legacy.join("disk.img").exists(), "relocated YORI_APP_HOME legacy disk must never be deleted");
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn reset_recovery_forgets_unclassified_swept_legacy_machine_alongside_native_gen() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-legacy-forget-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("yori")).unwrap();
    let mut cfg =
        Config::new(Some(root.join("yori")), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let (paths, mgr, _, native_key, legacy_key) = setup_native_and_legacy_all_gen_reset(&root);
    let legacy_dir = paths.legacy_instance_dir().unwrap();
    daemon
        .write_trust(move |t| {
            t.add_machine(legacy_key, "Mac Sandbox", &["127.0.0.1:41234".into()], yori_net::trust::Gives::Owner, 1)?;
            t.add_machine(native_key, "Mac Sandbox", &["127.0.0.1:41235".into()], yori_net::trust::Gives::Owner, 1)?;
            t.set_machine_sandbox(&native_key, true)?;
            Ok(())
        })
        .await
        .unwrap();
    daemon.recover_sandbox_intent(&mgr).await;
    assert!(daemon.store(|t| t.machine(&legacy_key).is_none()).unwrap(), "swept legacy machine must be removed");
    assert!(daemon.store(|t| t.machine(&native_key).is_none()).unwrap(), "active native machine must be removed");
    assert!(!legacy_dir.join("disk.img").exists(), "pinned legacy disk must be wiped");
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn reserved_reset_executes_pinned_targets_and_refuses_post_acceptance_identity_changes() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-reserved-reset-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let yori_home = root.join("yori");
    std::fs::create_dir_all(&yori_home).unwrap();
    let mut cfg =
        Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = yori_home.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let paths = yori_sandbox::SandboxPaths::for_daemon(yori_home, None, None, Some(root.clone()), None);
    let (key1, key2, key3) = (
        DeviceKey::generate().unwrap().public(),
        DeviceKey::generate().unwrap().public(),
        DeviceKey::generate().unwrap().public(),
    );
    let (gen1, gen2) = (paths.generation_dir(1), paths.generation_dir(2));
    std::fs::create_dir_all(&gen1).unwrap();
    std::fs::create_dir_all(&gen2).unwrap();
    std::fs::write(gen1.join("disk.img"), b"active-gen1").unwrap();
    std::fs::write(gen2.join("disk.img"), b"orphan-gen2").unwrap();
    write_test_identity(&gen1.join("identity.json"), 1, &key1);
    write_test_identity(&gen2.join("identity.json"), 2, &key2);
    yori_sandbox::ActiveState {
        active_generation: Some(1),
        next_generation: 3,
        enrolled_public_key: Some(key1.to_string()),
        ..Default::default()
    }
    .save(&paths.active_state_file())
    .unwrap();
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths.clone(),
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    ));
    let (_, committed) = super::persist_operation_reservation(
        &mgr,
        daemon.me.clone(),
        1,
        yori_sandbox::OperationKind::ResetDisk,
        super::ActionScope::all_generations(),
    )
    .await
    .unwrap();
    let expected = yori_sandbox::ExpectedResetWipe {
        active_generation: Some(committed.active_generation.unwrap_or(0)),
        active_target: Some(yori_sandbox::ResetActiveTarget::from_state(&committed)),
        operation_id: Some(1),
        expected_intent: Some(committed.intent.clone()),
    };

    // Mutate orphan gen-2 identity after acceptance: execution must reuse reservation and refuse.
    write_test_identity(&gen2.join("identity.json"), 2, &key3);
    assert!(super::super::reset_legacy::execution_from_reserved_reset(&mgr, 1, &expected).is_err());

    // Restore gen-2, then remove active gen-1 identity while disk remains: active_disk_verified must refuse.
    write_test_identity(&gen2.join("identity.json"), 2, &key2);
    std::fs::remove_file(gen1.join("identity.json")).unwrap();
    assert!(super::super::reset_legacy::execution_from_reserved_reset(&mgr, 1, &expected).is_err());
    assert!(gen1.join("disk.img").is_file() && gen2.join("disk.img").is_file());
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn adopt_reports_error_when_host_device_key_unavailable_and_clears_when_restored() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-adopt-nokey-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let yori_home = root.join("yori");
    std::fs::create_dir_all(&yori_home).unwrap();
    std::fs::write(yori_home.join("device.key"), b"corrupt-key-bytes").unwrap();
    let mut cfg =
        Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = yori_home.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    assert!(daemon.identity.device_key().is_err());
    let paths = yori_sandbox::SandboxPaths::for_daemon(yori_home, None, None, Some(root.clone()), None);
    let sb_key = DeviceKey::generate().unwrap().public();
    std::fs::create_dir_all(paths.generation_dir(1)).unwrap();
    std::fs::write(paths.generation_dir(1).join("disk.img"), b"active-disk").unwrap();
    write_test_identity(&paths.generation_dir(1).join("identity.json"), 1, &sb_key);
    yori_sandbox::ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        enrolled_public_key: Some(sb_key.to_string()),
        ..Default::default()
    }
    .save(&paths.active_state_file())
    .unwrap();
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths,
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    ));
    let ep = yori_sandbox::SandboxEndpoint {
        public_key: sb_key.to_string(),
        fingerprint: sb_key.fingerprint().hex(),
        udp_addr: "127.0.0.1:41234".into(),
        network: Some(yori_sandbox::NetworkMode::Internet),
        pid: 42,
        effective_cpus: None,
        effective_memory_mib: None,
        target_memory_mib: None,
        effective_mounts: None,
        effective_rosetta: None,
        rosetta_warning: None,
        network_warning: None,
    };
    let ep_key = super::super::observer::endpoint_auth_key(1, &ep);
    {
        let mut s = daemon.sandbox.state.lock().unwrap();
        (s.manager, s.supported, s.live.phase, s.live.endpoint) =
            (Some(mgr), true, yori_sandbox::SandboxPhase::Authenticating, Some(ep.clone()));
    }
    daemon.clone().authenticate_adopted_running(1, ep, ep_key.clone()).await;
    {
        let s = daemon.sandbox.state.lock().unwrap();
        assert_eq!(s.live.phase, yori_sandbox::SandboxPhase::Error);
        assert_eq!(s.auth_failed_endpoint.as_deref(), Some(ep_key.as_str()));
        assert!(s.live.detail.as_deref().is_some_and(|d| d.contains("host device key unavailable")));
        assert!(!super::super::observer::needs_background_adoption_state(&s));
    }
    daemon.identity.new_key().unwrap();
    daemon.clear_resolved_host_key_error();
    let s = daemon.sandbox.state.lock().unwrap();
    assert!(s.auth_failure.is_none() && s.auth_failed_endpoint.is_none());
    assert_eq!(s.live.phase, yori_sandbox::SandboxPhase::Authenticating);
    drop(s);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn reset_execution_and_wipe_refuse_missing_or_mutated_reservation() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-reset-pin-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let yori_home = root.join("yori");
    std::fs::create_dir_all(&yori_home).unwrap();
    let mut cfg = Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, vec![]);
    cfg.places.home = yori_home.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let paths = yori_sandbox::SandboxPaths::for_daemon(yori_home, None, None, Some(root.clone()), None);
    let (key1, key2) = (DeviceKey::generate().unwrap().public(), DeviceKey::generate().unwrap().public());
    for (g, k) in [(1, &key1), (2, &key2)] {
        let dir = paths.generation_dir(g);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("disk.img"), format!("gen{g}")).unwrap();
        write_test_identity(&dir.join("identity.json"), g, k);
    }
    yori_sandbox::ActiveState {
        active_generation: Some(1),
        next_generation: 3,
        enrolled_public_key: Some(key1.to_string()),
        ..Default::default()
    }
    .save(&paths.active_state_file())
    .unwrap();
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths.clone(),
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    ));
    let (_, committed) = super::persist_operation_reservation(
        &mgr,
        daemon.me.clone(),
        7,
        yori_sandbox::OperationKind::ResetDisk,
        super::ActionScope::for_generation(Some(1)),
    )
    .await
    .unwrap();
    let expected = yori_sandbox::ExpectedResetWipe {
        active_generation: Some(committed.active_generation.unwrap_or(0)),
        active_target: Some(yori_sandbox::ResetActiveTarget::from_state(&committed)),
        operation_id: Some(7),
        expected_intent: Some(committed.intent.clone()),
    };
    let exec = super::super::reset_legacy::execution_from_reserved_reset(&mgr, 7, &expected).unwrap();
    let mut tampered = mgr.inspect_active_state().unwrap();
    if let Some(yori_sandbox::LifecycleIntent::Resetting { sweep_generations, sweep_identities, .. }) =
        &mut tampered.intent
    {
        sweep_generations.push(2);
        sweep_identities.push((2, key2.to_string()));
    }
    tampered.save(&paths.active_state_file()).unwrap();
    assert!(super::super::reset_legacy::execution_from_reserved_reset(&mgr, 7, &expected).is_err());
    assert!(mgr.stop_for_verified_reset(&expected).is_err());
    let lock = mgr.acquire_instance_lock().unwrap();
    assert!(mgr.wipe_stopped_generation_verified_locked(&lock, &exec.expected_wipe, None).is_err());
    drop(lock);
    assert!(paths.generation_dir(1).join("disk.img").is_file() && paths.generation_dir(2).join("disk.img").is_file());
    std::fs::remove_file(paths.active_state_file()).unwrap();
    assert!(super::super::reset_legacy::execution_from_reserved_reset(&mgr, 7, &expected).is_err());
    assert!(mgr.stop_for_verified_reset(&expected).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn reset_pins_active_target_against_legacy_native_swap_and_preserves_newer_ops() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-target-pin-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (yori_home, app_home) = (root.join("yori"), root.join("app"));
    std::fs::create_dir_all(&yori_home).unwrap();
    let mut cfg = Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, vec![]);
    cfg.places.home = yori_home.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let paths =
        yori_sandbox::SandboxPaths::for_daemon(yori_home, Some(app_home.clone()), None, Some(root.clone()), None);
    let (gen1, legacy) = (paths.generation_dir(1), app_home.join("sandbox/default"));
    std::fs::create_dir_all(&gen1).unwrap();
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::write(gen1.join("disk.img"), b"native-gen1").unwrap();
    std::fs::write(legacy.join("disk.img"), b"legacy-gen1").unwrap();
    yori_sandbox::ActiveState { active_generation: Some(1), next_generation: 2, ..Default::default() }
        .save(&paths.active_state_file())
        .unwrap();
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths.clone(),
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    ));
    let (_, committed) = super::persist_operation_reservation(
        &mgr,
        daemon.me.clone(),
        7,
        yori_sandbox::OperationKind::ResetDisk,
        super::ActionScope::for_generation(Some(1)),
    )
    .await
    .unwrap();
    let expected = yori_sandbox::ExpectedResetWipe {
        active_generation: Some(1),
        active_target: Some(yori_sandbox::ResetActiveTarget::from_state(&committed)),
        operation_id: Some(7),
        expected_intent: Some(committed.intent.clone()),
    };
    let mut swapped = committed.clone();
    swapped.legacy_dir = Some(legacy.clone());
    swapped.save(&paths.active_state_file()).unwrap();
    assert!(super::super::reset_legacy::execution_from_reserved_reset(&mgr, 7, &expected).is_err());
    assert!(super::validate_reset_recovery_target(&mgr, &swapped).is_err());
    assert!(mgr.stop_for_verified_reset(&expected).is_err());
    let lock = mgr.acquire_instance_lock().unwrap();
    assert!(mgr.wipe_stopped_generation_verified_locked(&lock, &expected, None).is_err());
    drop(lock);
    assert!(gen1.join("disk.img").is_file() && legacy.join("disk.img").is_file());
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn stale_operation_outcome_preserves_newer_reservation_on_disk() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-preserve-op-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let yori_home = root.join("yori");
    std::fs::create_dir_all(&yori_home).unwrap();
    let mut cfg = Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, vec![]);
    cfg.places.home = yori_home.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let paths = yori_sandbox::SandboxPaths::for_daemon(yori_home, None, None, Some(root.clone()), None);
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths.clone(),
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    ));
    yori_sandbox::ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        next_operation_id: 9,
        active_operation: Some((8, yori_sandbox::OperationKind::Start)),
        ..Default::default()
    }
    .save(&paths.active_state_file())
    .unwrap();
    let stale_fail = yori_sandbox::OperationOutcome {
        id: 7,
        action: yori_sandbox::OperationKind::ResetDisk,
        ok: false,
        error: Some("stale reset rejected".into()),
    };
    assert_eq!(
        super::persist_operation_outcome(&mgr, daemon.me.clone(), stale_fail).await.unwrap(),
        super::super::op_state::OutcomePersist::Superseded
    );
    let reloaded = mgr.inspect_active_state().unwrap();
    assert_eq!(reloaded.active_operation, Some((8, yori_sandbox::OperationKind::Start)));
    assert_eq!(reloaded.last_operation, None);

    // Allocating a reservation with stale cached min_op_id=1 must jump past durable active_operation (8) -> 9.
    let (allocated_id, reserved) = super::persist_operation_reservation(
        &mgr,
        daemon.me.clone(),
        1,
        yori_sandbox::OperationKind::Stop,
        super::ActionScope::default(),
    )
    .await
    .unwrap();
    assert_eq!(allocated_id, 9);
    assert_eq!(reserved.active_operation, Some((9, yori_sandbox::OperationKind::Stop)));
    assert!(super::super::conflict::is_permanent_identity_conflict("guest refused this host key; restart sandbox"));
    assert!(super::super::conflict::is_permanent_identity_conflict("guest granted Editor instead of Owner"));
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn refresh_snapshot_reports_mount_problems_inline_and_inactive_watch_polls() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-mount-status-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (yori_home, proj) = (root.join("yori"), root.join("proj"));
    std::fs::create_dir_all(&yori_home).unwrap();
    std::fs::create_dir_all(&proj).unwrap();
    let mut cfg =
        Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = yori_home.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let paths = yori_sandbox::SandboxPaths::for_daemon(yori_home, None, None, Some(root.clone()), None);
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths,
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    ));
    let mut sb_cfg = yori_sandbox::SandboxConfig::default();
    sb_cfg.add_mount(proj.clone(), mgr.paths()).unwrap();
    mgr.save_config(&sb_cfg).unwrap();
    daemon.sandbox.state.lock().unwrap().supported = true;

    // Removing the mounted folder must surface immediately on the very first snapshot refresh.
    std::fs::remove_dir(&proj).unwrap();
    daemon.refresh_sandbox_snapshot(&mgr).await;
    assert!(!daemon.sandbox_snapshot().problems.is_empty(), "one-shot status must include missing-mount diagnostic");

    // Scalar config patches (e.g. tightening network to offline) must still succeed with a missing mount.
    daemon.sandbox.state.lock().unwrap().manager = Some(mgr.clone());
    daemon
        .handle_patch_config(
            1,
            yori_proto::sandbox::ConfigPatch {
                network: Some(yori_proto::sandbox::NetworkMode::Offline),
                ..Default::default()
            },
        )
        .await
        .expect("scalar config patch must succeed even when a mount folder is unavailable");
    assert_eq!(daemon.sandbox_snapshot().config.network, yori_proto::sandbox::NetworkMode::Offline);

    // Inactive watched phases (Off/Error) must still poll periodically when a watcher is attached.
    daemon.sandbox.watchers.lock().unwrap().insert(1, crate::task_guard::TaskGuard::spawn(async {}));
    assert!(daemon.should_poll_supervisor(3));
    assert!(!daemon.should_poll_supervisor(1));
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn legacy_mounts_reapprove_independently_and_full_config_save_keeps_pinned_mounts_during_reset() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-mnt-reapprove-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (yori_home, dir_a, dir_b) = (root.join("yori"), root.join("proj-a"), root.join("proj-b"));
    for d in [&yori_home, &dir_a, &dir_b] {
        std::fs::create_dir_all(d).unwrap();
    }
    let mut cfg = Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, vec![]);
    cfg.places.home = yori_home.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let paths = yori_sandbox::SandboxPaths::for_daemon(yori_home, None, None, Some(root.clone()), None);
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths.clone(),
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    ));
    let legacy = yori_sandbox::SandboxConfig {
        mounts: vec![
            yori_sandbox::MountSpec::new(std::fs::canonicalize(&dir_a).unwrap(), "proj-a".into()),
            yori_sandbox::MountSpec::new(std::fs::canonicalize(&dir_b).unwrap(), "proj-b".into()),
        ],
        ..Default::default()
    };
    mgr.save_config_scalars_only(&legacy).unwrap();
    daemon.sandbox.state.lock().unwrap().supported = true;
    daemon.sandbox.state.lock().unwrap().manager = Some(mgr.clone());

    // Reapproving proj-a (remove + add) must succeed while legacy unpinned proj-b still exists.
    daemon.handle_remove_mount(1, "proj-a".into(), None).await.unwrap();
    daemon.handle_add_mount(2, dir_a.to_string_lossy().into_owned(), None).await.unwrap();
    daemon.handle_remove_mount(3, "proj-b".into(), None).await.unwrap();
    daemon.handle_add_mount(4, dir_b.to_string_lossy().into_owned(), None).await.unwrap();
    assert!(mgr.load_config().0.mounts.iter().all(|m| m.host_dev.is_some() && m.host_ino.is_some()));

    // During an interrupted reset, SetConfig changing scalars while keeping existing mounts (without daemon-only pins) must succeed.
    yori_sandbox::ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        intent: Some(yori_sandbox::LifecycleIntent::Resetting {
            generation: 1,
            public_key: None,
            extra_public_keys: vec![],
            sweep_generations: vec![1],
            sweep_identities: vec![],
            orphan_only: false,
            sweep_legacy: None,
            active_disk_verified: false,
            active_target: Some(yori_sandbox::ResetActiveTarget::Native),
        }),
        ..Default::default()
    }
    .save(&paths.active_state_file())
    .unwrap();
    let mut proto_cfg = daemon.sandbox_snapshot().config;
    proto_cfg.network = yori_proto::sandbox::NetworkMode::Offline;
    daemon
        .handle_save_config(5, proto_cfg)
        .await
        .expect("scalar SaveConfig with unchanged mounts must pass during reset");
    assert_eq!(daemon.sandbox_snapshot().config.network, yori_proto::sandbox::NetworkMode::Offline);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn observer_refresh_while_busy_keeps_inflight_operation_until_finish() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-busy-obs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let prev =
        yori_sandbox::OperationOutcome { id: 1, action: yori_sandbox::OperationKind::Start, ok: true, error: None };
    let finished =
        yori_sandbox::OperationOutcome { id: 2, action: yori_sandbox::OperationKind::Stop, ok: true, error: None };
    let (cfg_rev, life_rev) = {
        let mut s = daemon.sandbox.state.lock().unwrap();
        s.busy = true;
        s.active.active_operation = Some((2, yori_sandbox::OperationKind::Stop));
        s.active.last_operation = Some(prev);
        (s.config_rev, s.lifecycle_rev)
    };
    let disk_active = yori_sandbox::ActiveState {
        active_operation: None,
        last_operation: Some(finished),
        next_operation_id: 3,
        ..Default::default()
    };
    let loaded = super::super::observer::LoadedSandboxState {
        config_rev: cfg_rev,
        lifecycle_rev: life_rev,
        refresh_seq: 1,
        active: disk_active,
        config: yori_sandbox::SandboxConfig::default(),
        problems: Vec::new(),
        live: yori_sandbox::SandboxStatus::off(),
        live_policy: None,
        identity: yori_sandbox::IdentityLoad::Missing,
    };
    daemon.apply_refreshed_state(loaded, None, None);
    let s = daemon.sandbox.state.lock().unwrap();
    assert_eq!(s.active.active_operation, Some((2, yori_sandbox::OperationKind::Stop)));
    assert_eq!(s.active.last_operation.as_ref().map(|o| o.id), Some(1));
    assert!(s.next_op_id >= 3);
    drop(s);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn unwatch_sandbox_releases_watcher_and_stops_observer() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-unwatch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    daemon.sandbox.state.lock().unwrap().supported = true;
    daemon.sandbox.watchers.lock().unwrap().insert(77, crate::task_guard::TaskGuard::spawn(std::future::pending()));
    daemon.ensure_supervisor_observer();
    assert_eq!(daemon.sandbox.watchers.lock().unwrap().len(), 1);
    assert!(daemon.sandbox.observer.lock().unwrap().1.is_some());

    let reply = daemon.unwatch_sandbox(77, 9);
    assert!(matches!(reply, yori_proto::ServerMsg::Sandbox { id: 9, reply: yori_proto::sandbox::Reply::Unwatched }));
    assert!(daemon.sandbox.watchers.lock().unwrap().is_empty());
    assert!(daemon.sandbox.observer.lock().unwrap().1.is_none());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn scoped_reset_rejects_key_shared_with_preserved_generation() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-shared-key-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.join("yori"), None, None, Some(root.clone()), None);
    let shared_key = DeviceKey::generate().unwrap().public();
    for g in [1u64, 2] {
        let dir = paths.generation_dir(g);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("disk.img"), b"disk").unwrap();
        write_test_identity(&dir.join("identity.json"), g, &shared_key);
    }
    yori_sandbox::ActiveState { active_generation: Some(2), next_generation: 3, ..Default::default() }
        .save(&paths.active_state_file())
        .unwrap();
    let mgr = yori_sandbox::SandboxManager::with_provider(
        paths,
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    );
    let err = super::super::reset_state::plan_reset_intent(&mgr, super::ActionScope::for_generation(Some(2)))
        .err()
        .expect("scoped reset sharing a key with preserved gen-1 must fail");
    assert!(err.to_string().contains("shared with a preserved generation"), "unexpected error: {err}");
    assert!(super::super::reset_state::plan_reset_intent(&mgr, super::ActionScope::all_generations()).is_ok());
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn failed_auth_preserves_live_policy_while_hiding_unverified_identity() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-authfail-policy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let sb_key = DeviceKey::generate().unwrap().public();
    let live_mount = yori_sandbox::MountSpec::new(root.join("host-proj"), "host-proj".into());
    let ep = yori_sandbox::SandboxEndpoint {
        public_key: sb_key.to_string(),
        fingerprint: sb_key.fingerprint().hex(),
        udp_addr: "127.0.0.1:41234".into(),
        network: Some(yori_sandbox::NetworkMode::Full),
        pid: 4242,
        effective_cpus: Some(6),
        effective_memory_mib: Some(8192),
        target_memory_mib: Some(4096),
        effective_mounts: Some(vec![live_mount]),
        effective_rosetta: None,
        rosetta_warning: None,
        network_warning: None,
    };
    let ep_key = super::super::observer::endpoint_auth_key(1, &ep);
    let (cfg_rev, life_rev) = {
        let mut s = daemon.sandbox.state.lock().unwrap();
        (s.supported, s.auth_failed_endpoint) = (true, Some(ep_key));
        s.auth_failure = Some((yori_sandbox::SandboxPhase::IdentityMismatch, "host key refused".into()));
        (s.config_rev, s.lifecycle_rev)
    };
    let loaded = super::super::observer::LoadedSandboxState {
        config_rev: cfg_rev,
        lifecycle_rev: life_rev,
        refresh_seq: 1,
        active: yori_sandbox::ActiveState { active_generation: Some(1), ..Default::default() },
        config: yori_sandbox::SandboxConfig::default(),
        problems: Vec::new(),
        live: yori_sandbox::SandboxStatus::running(ep.clone(), false),
        live_policy: Some(yori_sandbox::SandboxLivePolicy::from_endpoint(&ep)),
        identity: yori_sandbox::IdentityLoad::Missing,
    };
    assert!(daemon.apply_refreshed_state(loaded, None, None).is_none());
    let snap = daemon.sandbox_snapshot();
    assert_eq!(snap.phase, yori_proto::sandbox::Phase::IdentityMismatch);
    assert!(snap.udp_addr.is_empty() && snap.verified_public_key.is_empty() && snap.verified_fingerprint.is_empty());
    assert_eq!(
        (snap.effective_network, snap.effective_cpus, snap.effective_memory_mib, snap.target_memory_mib),
        (Some(yori_proto::sandbox::NetworkMode::Full), 6, 8192, Some(4096))
    );
    let mounts = snap.effective_mounts.expect("live RW mounts must remain visible on auth failure");
    assert_eq!(mounts.len(), 1);
    assert_eq!(mounts[0].guest_name, "host-proj");
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn authenticating_hides_udp_record_auth_failure_clears_verified_and_stop_clears_live_policy() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-auth-udp-policy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let sb_key = DeviceKey::generate().unwrap().public();
    let ep = yori_sandbox::SandboxEndpoint {
        public_key: sb_key.to_string(),
        fingerprint: sb_key.fingerprint().hex(),
        udp_addr: "127.0.0.1:41234".into(),
        network: Some(yori_sandbox::NetworkMode::Full),
        pid: 4242,
        effective_cpus: Some(4),
        effective_memory_mib: Some(4096),
        target_memory_mib: Some(2048),
        effective_mounts: Some(vec![yori_sandbox::MountSpec::new(root.join("m"), "m".into())]),
        effective_rosetta: None,
        rosetta_warning: None,
        network_warning: None,
    };
    {
        let mut s = daemon.sandbox.state.lock().unwrap();
        (s.supported, s.verified) = (true, Some((sb_key.to_string(), sb_key.fingerprint().hex())));
        s.live = yori_sandbox::SandboxStatus {
            phase: yori_sandbox::SandboxPhase::Authenticating,
            ..yori_sandbox::SandboxStatus::running(ep.clone(), false)
        };
        s.live_policy = Some(yori_sandbox::SandboxLivePolicy::from_endpoint(&ep));
    }
    let authing = daemon.sandbox_snapshot();
    assert!(authing.udp_addr.is_empty() && authing.effective_network == Some(yori_proto::sandbox::NetworkMode::Full));
    daemon.record_auth_failure(yori_sandbox::SandboxPhase::IdentityMismatch, "wrong guest key".into());
    let failed = daemon.sandbox_snapshot();
    assert_eq!(failed.phase, yori_proto::sandbox::Phase::IdentityMismatch);
    assert!(
        failed.verified_public_key.is_empty() && failed.verified_fingerprint.is_empty() && failed.udp_addr.is_empty()
    );
    assert_eq!(failed.effective_network, Some(yori_proto::sandbox::NetworkMode::Full));
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.join("yori"), None, None, Some(root.clone()), None);
    let mgr = std::sync::Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths,
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    ));
    daemon.stop_sandbox_vm(&mgr).await.unwrap();
    daemon.set_sandbox_progress(yori_sandbox::SandboxProgress::with_stage(
        yori_sandbox::ProgressStage::Booting,
        "Booting…",
    ));
    let restarting = daemon.sandbox_snapshot();
    assert_eq!(
        (restarting.phase, restarting.effective_network, restarting.effective_mounts, restarting.target_memory_mib),
        (yori_proto::sandbox::Phase::Starting, None, None, None)
    );
    assert!(super::super::conflict::is_permanent_identity_conflict("guest reported an invalid Ed25519 key: bad"));
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn start_verification_failure_invalidates_prior_cached_authentication() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-start-inval-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let sb_key = DeviceKey::generate().unwrap().public();
    let host_key = daemon.identity.device_key().unwrap().public();
    let ep = yori_sandbox::SandboxEndpoint {
        public_key: sb_key.to_string(),
        fingerprint: sb_key.fingerprint().hex(),
        udp_addr: "127.0.0.1:41234".into(),
        network: Some(yori_sandbox::NetworkMode::Internet),
        pid: 4242,
        effective_cpus: Some(4),
        effective_memory_mib: Some(4096),
        target_memory_mib: Some(4096),
        effective_mounts: Some(Vec::new()),
        effective_rosetta: None,
        rosetta_warning: None,
        network_warning: None,
    };
    {
        let mut s = daemon.sandbox.state.lock().unwrap();
        s.supported = true;
        s.authenticated = Some(super::super::AuthenticatedEndpoint {
            generation: 1,
            host_key,
            public_key: sb_key,
            udp_addr: ep.udp_addr.clone(),
        });
        s.live = yori_sandbox::SandboxStatus::running(ep.clone(), false);
    }
    daemon.invalidate_sandbox_auth();
    let (cfg_rev, life_rev) = {
        let s = daemon.sandbox.state.lock().unwrap();
        assert!(s.authenticated.is_none());
        (s.config_rev, s.lifecycle_rev)
    };
    let loaded = super::super::observer::LoadedSandboxState {
        config_rev: cfg_rev,
        lifecycle_rev: life_rev,
        refresh_seq: 1,
        active: yori_sandbox::ActiveState { active_generation: Some(1), ..Default::default() },
        config: yori_sandbox::SandboxConfig::default(),
        problems: Vec::new(),
        live: yori_sandbox::SandboxStatus::running(ep.clone(), false),
        live_policy: Some(yori_sandbox::SandboxLivePolicy::from_endpoint(&ep)),
        identity: yori_sandbox::IdentityLoad::Missing,
    };
    assert!(daemon.apply_refreshed_state(loaded, Some(host_key), Some(sb_key)).is_some());
    assert_eq!(daemon.sandbox_snapshot().phase, yori_proto::sandbox::Phase::Authenticating);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn record_enrolled_sandbox_fences_active_state_and_publication_after_seal() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-enroll-seal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let yori_home = root.join("yori");
    std::fs::create_dir_all(&yori_home).unwrap();
    let paths = yori_sandbox::SandboxPaths::for_daemon(yori_home.clone(), None, None, Some(root.clone()), None);
    let mut cfg =
        Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = yori_home;
    let daemon = Daemon::start(cfg).await.unwrap();
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths.clone(),
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    ));
    let (host_key, sb_key) = (DeviceKey::generate().unwrap().public(), DeviceKey::generate().unwrap().public());
    let active = yori_sandbox::ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        intent: Some(yori_sandbox::LifecycleIntent::Starting { generation: 1, fresh_generation: true }),
        ..Default::default()
    };
    let auth = super::super::AuthenticatedEndpoint {
        generation: 1,
        host_key,
        public_key: sb_key,
        udp_addr: "127.0.0.1:41234".into(),
    };
    daemon.sandbox.seal();
    assert!(daemon.record_enrolled_sandbox(&mgr, active, auth).is_err(), "sealed sandbox must fence enrollment commit");
    assert!(!paths.active_state_file().exists(), "sealed enrollment must not write active.json");
    assert!(daemon.sandbox.state.lock().unwrap().authenticated.is_none(), "sealed enrollment must not publish auth");
    let _ = std::fs::remove_dir_all(&root);
}

struct StubRunningProvider(yori_sandbox::SandboxEndpoint);

impl yori_sandbox::SandboxProvider for StubRunningProvider {
    fn recipe(&self) -> yori_sandbox::RecipeKind {
        yori_sandbox::RecipeKind::MacOsVirtualization
    }
    fn is_supported(&self) -> bool {
        true
    }
    fn status(&self) -> yori_sandbox::SandboxStatus {
        yori_sandbox::SandboxStatus::running(self.0.clone(), false)
    }
    fn start(
        &self,
        _: &yori_sandbox::SandboxConfig,
        _: &yori_sandbox::HostIdentity,
    ) -> std::result::Result<yori_sandbox::SandboxStatus, yori_sandbox::SandboxError> {
        Ok(self.status())
    }
    fn stop(&self) -> std::result::Result<yori_sandbox::SandboxStatus, yori_sandbox::SandboxError> {
        Ok(yori_sandbox::SandboxStatus::off())
    }
    fn reset(&self) -> std::result::Result<yori_sandbox::SandboxStatus, yori_sandbox::SandboxError> {
        Ok(yori_sandbox::SandboxStatus::off())
    }
    fn repair_base_image(&self) -> std::result::Result<yori_sandbox::SandboxStatus, yori_sandbox::SandboxError> {
        Ok(self.status())
    }
    fn clone_project(
        &self,
        _: &std::path::Path,
        _: &str,
        _: &yori_sandbox::CloneTarget,
    ) -> std::result::Result<yori_sandbox::CloneOutcome, yori_sandbox::SandboxError> {
        Err(yori_sandbox::SandboxError::NotRunning("stub".into()))
    }
}

fn sample_running_endpoint(sb_key: yori_net::PublicKey) -> yori_sandbox::SandboxEndpoint {
    yori_sandbox::SandboxEndpoint {
        public_key: sb_key.to_string(),
        fingerprint: sb_key.fingerprint().hex(),
        udp_addr: "127.0.0.1:41234".into(),
        network: Some(yori_sandbox::NetworkMode::Internet),
        pid: 4242,
        effective_cpus: Some(4),
        effective_memory_mib: Some(4096),
        target_memory_mib: Some(4096),
        effective_mounts: Some(Vec::new()),
        effective_rosetta: None,
        rosetta_warning: None,
        network_warning: None,
    }
}

#[tokio::test]
async fn committed_operation_clears_prior_persist_failure_before_refresh() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-c83-persist-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let yori_home = root.join("yori");
    std::fs::create_dir_all(&yori_home).unwrap();
    let paths = yori_sandbox::SandboxPaths::for_daemon(yori_home.clone(), None, None, Some(root.clone()), None);
    let mut cfg =
        Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = yori_home;
    let daemon = Daemon::start(cfg).await.unwrap();
    let (host_key, sb_key) = (daemon.identity.device_key().unwrap().public(), DeviceKey::generate().unwrap().public());
    daemon
        .write_trust(move |t| t.set_sandbox_machine(sb_key, "Sandbox", "127.0.0.1:41234", 1).map(|_| ()))
        .await
        .unwrap();
    let gen1 = paths.generation_dir(1);
    std::fs::create_dir_all(&gen1).unwrap();
    std::fs::write(gen1.join("disk.img"), b"disk").unwrap();
    write_test_identity(&gen1.join("identity.json"), 1, &sb_key);
    let active = yori_sandbox::ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        enrolled_public_key: Some(sb_key.to_string()),
        active_operation: Some((4, yori_sandbox::OperationKind::Start)),
        next_operation_id: 5,
        ..Default::default()
    };
    active.save(&paths.active_state_file()).unwrap();
    let ep = sample_running_endpoint(sb_key);
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(paths, Box::new(StubRunningProvider(ep.clone()))));
    {
        let mut s = daemon.sandbox.state.lock().unwrap();
        (s.manager, s.supported, s.last_live_verified) = (Some(mgr), true, Some(std::time::Instant::now()));
        let err = "could not persist sandbox operation outcome: disk full".to_string();
        (s.persist_failure, s.auth_failure) =
            (Some(err.clone()), Some((yori_sandbox::SandboxPhase::RecoveryRequired, err)));
        s.authenticated = Some(super::super::AuthenticatedEndpoint {
            generation: 1,
            host_key,
            public_key: sb_key,
            udp_addr: ep.udp_addr.clone(),
        });
    }
    let ok =
        yori_sandbox::OperationOutcome { id: 4, action: yori_sandbox::OperationKind::Start, ok: true, error: None };
    daemon.finish_sandbox_operation(ok).await;
    assert_eq!(daemon.sandbox_snapshot().phase, yori_proto::sandbox::Phase::Running);
    assert!(daemon.sandbox.state.lock().unwrap().authenticated.is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn shutdown_sandbox_bounds_wait_when_disk_commit_lock_stalls() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-c83-seal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let yori_home = root.join("yori");
    std::fs::create_dir_all(&yori_home).unwrap();
    let mut cfg =
        Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = yori_home;
    let daemon = Daemon::start(cfg).await.unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let d_bg = daemon.clone();
    let bg = std::thread::spawn(move || {
        let _guard = d_bg.sandbox.disk_commit_lock.lock().unwrap();
        let _ = tx.send(());
        std::thread::sleep(std::time::Duration::from_millis(300));
    });
    rx.recv().unwrap();
    let t0 = std::time::Instant::now();
    let drained = daemon.shutdown_sandbox_with_timeout(std::time::Duration::from_millis(60)).await;
    assert!(!drained, "stalled disk commit must report undrained so caller keeps daemon lock fenced");
    assert!(daemon.sandbox.is_sealed(), "begin_seal must fence new commits immediately");
    assert!(t0.elapsed() < std::time::Duration::from_millis(250), "shutdown must respect bounded timeout");
    bg.join().unwrap();
    assert!(
        daemon.shutdown_sandbox_with_timeout(std::time::Duration::from_millis(200)).await,
        "once commit lock releases, shutdown must report commits drained"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn stalled_mount_probe_does_not_block_runtime_shutdown() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-c88-probe-exit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let yori_home = root.join("yori");
    std::fs::create_dir_all(&yori_home).unwrap();
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (unblock_tx, unblock_rx) = std::sync::mpsc::channel::<()>();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(async move {
        let mut cfg =
            Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
        cfg.places.home = yori_home;
        let daemon = Daemon::start(cfg).await.unwrap();
        let d_probe = daemon.clone();
        let task = tokio::spawn(async move {
            d_probe
                .run_mount_probe_detached(move || {
                    let _ = started_tx.send(());
                    let _ = unblock_rx.recv();
                    vec![]
                })
                .await
        });
        started_rx.recv().unwrap();
        assert!(daemon.shutdown_sandbox_with_timeout(std::time::Duration::from_millis(200)).await);
        assert_eq!(task.await.unwrap(), None, "sealing sandbox must immediately cancel waiting on detached probe");
    });
    // Dropping the Tokio runtime must return immediately even though `unblock_tx` is still held!
    let drop_start = std::time::Instant::now();
    drop(rt);
    assert!(
        drop_start.elapsed() < std::time::Duration::from_millis(500),
        "stalled mount probe must not block Tokio runtime shutdown: {:?}",
        drop_start.elapsed()
    );
    drop(unblock_tx);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn live_reverify_serializes_probes_and_fences_stale_results() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-c84-reverify-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let yori_home = root.join("yori");
    std::fs::create_dir_all(&yori_home).unwrap();
    let mut cfg =
        Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = yori_home;
    let daemon = Daemon::start(cfg).await.unwrap();
    let (host_key, sb_key) = (daemon.identity.device_key().unwrap().public(), DeviceKey::generate().unwrap().public());
    let ep = sample_running_endpoint(sb_key);
    let auth = super::super::AuthenticatedEndpoint {
        generation: 1,
        host_key,
        public_key: sb_key,
        udp_addr: ep.udp_addr.clone(),
    };
    {
        let mut s = daemon.sandbox.state.lock().unwrap();
        s.authenticated = Some(auth.clone());
        s.live = yori_sandbox::SandboxStatus::running(ep, false);
        s.last_live_verified = None;
    }
    let (claimed, rev, prev) = daemon.claim_live_reverify().expect("first probe must claim slot");
    assert!(claimed == auth);
    assert!(daemon.claim_live_reverify().is_none(), "concurrent probe must be serialized while in flight");

    // Simulate a newer verification advancing last_live_verified before the older probe fails.
    let newer = std::time::Instant::now();
    daemon.sandbox.state.lock().unwrap().last_live_verified = Some(newer);
    daemon.finish_live_reverify(&auth, rev, prev, Some(Err(anyhow::anyhow!("slow timeout"))));
    {
        let s = daemon.sandbox.state.lock().unwrap();
        assert!(!s.reverify_in_flight);
        assert!(s.authenticated.as_ref() == Some(&auth), "stale probe failure must not invalidate newer verification");
        assert_eq!(s.last_live_verified, Some(newer));
    }
    // Stale Ok after lifecycle_rev advances must not overwrite last_live_verified.
    daemon.sandbox.state.lock().unwrap().lifecycle_rev = rev + 1;
    daemon.finish_live_reverify(&auth, rev, Some(newer), Some(Ok(())));
    assert_eq!(daemon.sandbox.state.lock().unwrap().last_live_verified, Some(newer));
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn rosetta_unavailable_surfaces_problem_while_running_and_enabled() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-rosetta-warn-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let yori_home = root.join("yori");
    std::fs::create_dir_all(&yori_home).unwrap();
    let mut cfg =
        Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = yori_home;
    let daemon = Daemon::start(cfg).await.unwrap();
    let sb_key = DeviceKey::generate().unwrap().public();
    let mut ep = sample_running_endpoint(sb_key);
    ep.effective_rosetta = Some(false);
    ep.rosetta_warning = Some("Rosetta is not installed on this Mac".into());
    {
        let mut s = daemon.sandbox.state.lock().unwrap();
        s.supported = true;
        s.config.rosetta = true;
        s.live = yori_sandbox::SandboxStatus::running(ep.clone(), false);
    }
    let snap = daemon.sandbox_snapshot();
    assert!(
        snap.problems.iter().any(|p| p.contains("Rosetta is not installed")),
        "missing Rosetta warning in problems: {:?}",
        snap.problems
    );
    // Turning Rosetta off in config hides the discrepancy warning, while guest network warnings still surface.
    {
        let mut s = daemon.sandbox.state.lock().unwrap();
        s.config.rosetta = false;
        ep.network_warning = Some("guest DHCP failed in full network mode: dhclient timed out after 15s".into());
        s.live = yori_sandbox::SandboxStatus::running(ep.clone(), false);
    }
    let net_snap = daemon.sandbox_snapshot();
    assert_eq!(net_snap.problems.len(), 1);
    assert!(net_snap.problems[0].contains("guest DHCP failed"));
    // Fallback warning when supervisor only sets effective_rosetta = false without a custom message.
    {
        let mut s = daemon.sandbox.state.lock().unwrap();
        s.config.rosetta = true;
        ep.rosetta_warning = None;
        ep.network_warning = None;
        s.live = yori_sandbox::SandboxStatus::running(ep, false);
    }
    assert!(daemon.sandbox_snapshot().problems.iter().any(|p| p.contains("unavailable in the running VM")));
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn worker_drain_timeout_repair_phase_and_mixed_legacy_route_guard() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-c89-guards-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let yori_home = root.join("yori");
    std::fs::create_dir_all(&yori_home).unwrap();
    let mut cfg =
        Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = yori_home;
    let daemon = Daemon::start(cfg).await.unwrap();

    // 1. RepairImage progress while stopped must keep phase Off (not Starting).
    {
        let mut s = daemon.sandbox.state.lock().unwrap();
        s.supported = true;
        s.live = yori_sandbox::SandboxStatus::off();
        s.active.active_operation = Some((7, yori_sandbox::OperationKind::RepairImage));
    }
    daemon.set_sandbox_progress(yori_sandbox::SandboxProgress::with_stage(
        yori_sandbox::ProgressStage::DownloadingImage,
        "Downloading base image…",
    ));
    assert_eq!(daemon.sandbox_snapshot().phase, yori_proto::sandbox::Phase::Off);

    // 2. Mixed legacy sandbox entry must reject adding a second non-loopback address while allowing removal.
    let sb_key = DeviceKey::generate().unwrap().public();
    daemon
        .write_trust(move |t| {
            t.add_machine(
                sb_key,
                "Legacy",
                &["127.0.0.1:41000".into(), "10.0.0.5:4710".into()],
                yori_net::trust::Gives::Owner,
                1,
            )
            .map(|_| ())
        })
        .await
        .unwrap();
    daemon.identity.block_sandbox_key(Some(sb_key));
    let add_err = daemon
        .write_trust(move |t| {
            t.add_machine(sb_key, "Legacy", &["10.0.0.9:4710".into()], yori_net::trust::Gives::Owner, 2).map(|_| ())
        })
        .await
        .expect_err("adding a new non-loopback address to a mixed legacy sandbox entry must be refused");
    assert!(add_err.to_string().contains("non-loopback"));
    daemon
        .write_trust(move |t| {
            t.remove_machine(&sb_key)?;
            Ok(())
        })
        .await
        .expect("removing a mixed legacy sandbox entry must still be allowed");

    // 3. Holding worker_lock past shutdown timeout must report undrained (`false`).
    let _held_worker = daemon.sandbox.worker_lock.lock().await;
    assert!(!daemon.shutdown_sandbox_with_timeout(std::time::Duration::from_millis(50)).await);
    drop(_held_worker);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn startup_recovery_refuses_superseded_reset_operation_without_wiping_disk() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-c91-superseded-reset-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let yori_home = root.join("yori");
    std::fs::create_dir_all(&yori_home).unwrap();
    let paths = yori_sandbox::SandboxPaths::for_daemon(yori_home.clone(), None, None, Some(root.clone()), None);
    let gen1 = paths.generation_dir(1);
    std::fs::create_dir_all(&gen1).unwrap();
    let sb_key = DeviceKey::generate().unwrap().public();
    std::fs::write(gen1.join("disk.img"), b"precious-disk").unwrap();
    write_test_identity(&gen1.join("identity.json"), 1, &sb_key);
    let mut active = yori_sandbox::ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        enrolled_public_key: Some(sb_key.to_string()),
        active_operation: Some((5, yori_sandbox::OperationKind::ResetDisk)),
        last_operation: Some(yori_sandbox::OperationOutcome {
            id: 6,
            action: yori_sandbox::OperationKind::Start,
            ok: true,
            error: None,
        }),
        next_operation_id: 7,
        ..Default::default()
    };
    active.intent = Some(yori_sandbox::LifecycleIntent::Resetting {
        generation: 1,
        active_disk_verified: true,
        public_key: Some(sb_key.to_string()),
        extra_public_keys: Vec::new(),
        sweep_generations: Vec::new(),
        sweep_identities: Default::default(),
        orphan_only: false,
        sweep_legacy: None,
        active_target: Some(yori_sandbox::ResetActiveTarget::from_state(&active)),
    });
    active.save(&paths.active_state_file()).unwrap();
    let mut cfg =
        Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = yori_home;
    let daemon = Daemon::start(cfg).await.unwrap();
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths.clone(),
        Box::new(super::super::reset_state_tests::StubSupportedProvider),
    ));
    daemon.recover_sandbox_intent(&mgr).await;
    assert!(gen1.join("disk.img").is_file(), "superseded reset op must NOT automatically wipe disk.img");
    let after = mgr.inspect_active_state().unwrap();
    assert!(after.intent.is_some(), "incomplete reset intent must remain pending explicit confirmation");
    assert_eq!(after.last_operation.as_ref().map(|o| o.id), Some(6), "newer last_operation must not be clobbered");
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[tokio::test]
async fn restart_rejects_unwritable_symlink_config_omitting_network_before_stopping_vm() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use yori_sandbox::{
        BaseImageLayout, CloneOutcome, CloneTarget, HostIdentity, RecipeKind, SandboxConfig, SandboxError,
        SandboxProvider, SandboxStatus,
    };
    struct FailIfStoppedProvider(Arc<AtomicBool>);
    impl SandboxProvider for FailIfStoppedProvider {
        fn recipe(&self) -> RecipeKind {
            RecipeKind::MacOsVirtualization
        }
        fn is_supported(&self) -> bool {
            true
        }
        fn status(&self) -> SandboxStatus {
            SandboxStatus::off()
        }
        fn preflight_start(&self, _c: &SandboxConfig) -> Result<(), SandboxError> {
            Ok(())
        }
        fn ensure_base_image_with_progress(
            &self,
            _: &mut dyn FnMut(yori_sandbox::SandboxProgress),
        ) -> Result<Option<BaseImageLayout>, SandboxError> {
            Ok(None)
        }
        fn start(&self, _: &SandboxConfig, _: &HostIdentity) -> Result<SandboxStatus, SandboxError> {
            unreachable!()
        }
        fn stop(&self) -> Result<SandboxStatus, SandboxError> {
            self.0.store(true, Ordering::SeqCst);
            Ok(SandboxStatus::off())
        }
        fn reset(&self) -> Result<SandboxStatus, SandboxError> {
            unreachable!()
        }
        fn repair_base_image(&self) -> Result<SandboxStatus, SandboxError> {
            unreachable!()
        }
        fn clone_project(&self, _: &std::path::Path, _: &str, _: &CloneTarget) -> Result<CloneOutcome, SandboxError> {
            unreachable!()
        }
    }
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-restart-symcfg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, Some(root.clone()), None);
    std::fs::create_dir_all(paths.sandbox_root()).unwrap();
    let external = root.join("external.toml");
    std::fs::write(&external, "enabled = true\n").unwrap();
    std::os::unix::fs::symlink(&external, paths.config_file()).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let stopped = Arc::new(AtomicBool::new(false));
    daemon.sandbox.state.lock().unwrap().manager = Some(Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths,
        Box::new(FailIfStoppedProvider(stopped.clone())),
    )));
    let err = daemon.do_sandbox_restart().await.expect_err("symlinked config requiring persist must fail");
    assert!(err.to_string().contains("symlink"), "unexpected error: {err:#}");
    assert!(!stopped.load(Ordering::SeqCst), "restart must fail before stopping the running VM");

    // Also reject a symlinked config with an explicit network when enabled = false (patch_sandbox_enabled would fail after restart).
    std::fs::write(&external, "enabled = false\nnetwork = \"offline\"\n").unwrap();
    let err2 = daemon
        .do_sandbox_restart()
        .await
        .expect_err("symlinked config with enabled = false must fail before stopping VM");
    assert!(err2.to_string().contains("symlink"), "unexpected error: {err2:#}");
    assert!(!stopped.load(Ordering::SeqCst), "restart must fail before stopping the running VM when enabled=false");
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn blocked_sandbox_members_are_excluded_from_session_sharing_at_startup() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-reshare-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, Some(root.clone()), None);
    let gen1 = paths.generation_dir(1);
    std::fs::create_dir_all(&gen1).unwrap();

    let sb_orphan = yori_net::DeviceKey::generate().unwrap().public();
    let sb_persisted = yori_net::DeviceKey::generate().unwrap().public();
    let real_peer = yori_net::DeviceKey::generate().unwrap().public();

    // Persist an orphaned/legacy sandbox key on disk (not marked is_sandbox in trust.json).
    let id = yori_sandbox::identity::PersistedSandboxIdentity {
        generation: 1,
        fingerprint: sb_orphan.fingerprint().hex(),
        public_key: sb_orphan.to_string(),
    };
    yori_sandbox::identity::save_persisted_identity_at(&gen1.join("identity.json"), &id).unwrap();

    // Seed trust.json:
    // - session 10: only member is the in-memory-blocked orphaned sandbox key
    // - session 20: only member is a persisted is_sandbox key
    // - session 30: orphaned sandbox key + a real non-owner peer
    let mut trust = yori_net::Trust::default();
    trust.give(sb_orphan, "orphan-sb", 10, yori_net::trust::TrustRole::Editor, None, 1).unwrap();
    trust.give(sb_orphan, "orphan-sb", 30, yori_net::trust::TrustRole::Editor, None, 1).unwrap();
    trust
        .add_machine(sb_persisted, "persisted-sb", &["127.0.0.1:4710".into()], yori_net::trust::Gives::Owner, 1)
        .unwrap();
    trust.give(sb_persisted, "persisted-sb-mem", 20, yori_net::trust::TrustRole::Viewer, None, 1).unwrap();
    trust.set_machine_sandbox(&sb_persisted, true).unwrap();
    trust.give(real_peer, "real-peer", 30, yori_net::trust::TrustRole::Editor, None, 1).unwrap();
    yori_net::trust::save(&root, &trust).unwrap();

    // Seed state/structure.state with tabs for all three sessions so `load_structure`
    // records how many sessions were treated as solo vs shared during startup.
    let one_tab = |tid: u64| crate::structure::body::SessionTabs {
        shown: vec![yori_proto::Tab {
            id: tid,
            parts: vec![yori_proto::Part::Pane { id: tid + 100, terminal: tid + 200 }],
        }],
        kept: Default::default(),
    };
    let structure = crate::structure::body::StructureFile {
        sessions: vec![(10, one_tab(1)), (20, one_tab(2)), (30, one_tab(3))],
        pins: Default::default(),
        dropped: Default::default(),
    };
    std::fs::create_dir_all(root.join("state")).unwrap();
    crate::structure::save(&root, &structure, None).unwrap();

    let logs = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let logs_sink = logs.clone();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    cfg.log = crate::Log::to(move |line| logs_sink.lock().unwrap().push(line.to_string()));
    let daemon = Daemon::start(cfg).await.unwrap();

    let logged = logs.lock().unwrap().join("\n");
    assert!(
        logged.contains("dropped the tabs of 2 solo sessions"),
        "expected exactly sessions 10 and 20 (blocked sandbox-only members) to be dropped as solo before load_structure, logs:\n{logged}"
    );
    assert!(daemon.identity.is_blocked_sandbox_key(&sb_orphan));
    assert!(daemon.identity.is_blocked_sandbox_key(&sb_persisted));
    assert_eq!(daemon.identity.effective_sessions_with_members(), Some(std::collections::BTreeSet::new()));
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn cancelled_config_mutation_keeps_config_lock_until_blocking_work_finishes() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-cancel-cfg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let mgr = daemon.sandbox_manager().unwrap();
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(std::sync::Barrier::new(2));
    let (e2, r2) = (entered.clone(), release.clone());
    let d_bg = daemon.clone();
    let m_bg = mgr.clone();
    let task = tokio::spawn(async move {
        let _ = d_bg
            .run_config_tx(&m_bg, move |d, m, mut existing| {
                e2.notify_one();
                r2.wait();
                existing.network = yori_sandbox::NetworkMode::Full;
                d.sandbox
                    .commit_disk_if_unsealed(|| m.save_config_scalars_only(&existing).map_err(anyhow::Error::from))?;
                Ok(Some((existing, ())))
            })
            .await;
    });
    entered.notified().await;
    task.abort();
    let _ = task.await;
    // Even after the async RPC future is aborted, config_lock MUST stay held until the blocking write finishes.
    assert!(
        daemon.sandbox.config_lock.try_lock().is_err(),
        "config_lock must remain held by the in-flight blocking closure after request cancellation"
    );
    let d_patch = daemon.clone();
    let patch_task = tokio::spawn(async move {
        d_patch
            .handle_patch_config(
                1,
                yori_proto::sandbox::ConfigPatch {
                    network: Some(yori_proto::sandbox::NetworkMode::Offline),
                    ..Default::default()
                },
            )
            .await
            .unwrap()
    });
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    assert!(!patch_task.is_finished(), "concurrent patch must wait for cancelled blocking tx to finish");
    release.wait();
    patch_task.await.unwrap();
    let (loaded, _) = mgr.load_config();
    assert_eq!(
        loaded.network,
        yori_sandbox::NetworkMode::Offline,
        "newer Offline patch must run strictly after cancelled Full mutation and never be reverted"
    );
    let _ = std::fs::remove_dir_all(&root);
}
