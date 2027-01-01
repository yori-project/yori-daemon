//! Unit tests for daemon sandbox reset fencing, legacy migration isolation,
//! and startup crash/failure recovery.

use crate::{Config, Daemon, Launch};
use std::sync::Arc;
use yori_net::DeviceKey;
use yori_net::trust::Gives;

#[test]
fn wipe_stopped_generation_records_completed_outcome_atomically() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-wipe-atom-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, Some(root.clone()), None);
    let gen1 = paths.generation_dir(1);
    std::fs::create_dir_all(&gen1).unwrap();
    std::fs::write(gen1.join("disk.img"), b"disk").unwrap();
    let active = yori_sandbox::ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        active_operation: Some((7, yori_sandbox::OperationKind::ResetDisk)),
        ..yori_sandbox::ActiveState::default()
    };
    active.save(&paths.active_state_file()).unwrap();

    let mgr = yori_sandbox::SandboxManager::for_host(paths);
    let outcome =
        yori_sandbox::OperationOutcome { id: 7, action: yori_sandbox::OperationKind::ResetDisk, ok: true, error: None };
    mgr.wipe_stopped_generation_with_outcome(Some(1), Some(outcome.clone())).unwrap();
    let after = mgr.active_state().unwrap();
    assert!(after.active_generation.is_none() && after.intent.is_none() && after.active_operation.is_none());
    assert_eq!(after.last_operation, Some(outcome));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn fenced_reset_for_gen1_never_sweeps_unconfirmed_gen2_orphan() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-fence-gen2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, Some(root.clone()), None);
    for g in [1, 2] {
        let dir = paths.generation_dir(g);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("disk.img"), format!("disk-{g}")).unwrap();
    }
    let active = yori_sandbox::ActiveState { active_generation: Some(1), next_generation: 2, ..Default::default() };
    active.save(&paths.active_state_file()).unwrap();

    let mgr = yori_sandbox::SandboxManager::with_provider(
        paths.clone(),
        Box::new(super::reset_state_tests::StubSupportedProvider),
    );
    let plan =
        super::reset_state::plan_reset_intent(&mgr, super::op_state::ActionScope::for_generation(Some(1))).unwrap();
    super::reset_state::commit_reset_intent(&mgr, &plan).unwrap();
    let committed = mgr.active_state().unwrap();
    assert!(
        yori_sandbox::stop_extra_generations(&committed, &paths).unwrap().is_empty(),
        "fenced Resetting intent must not stop unconfirmed gen-2"
    );
    mgr.wipe_stopped_generation(Some(1)).unwrap();
    assert!(!paths.generation_dir(1).exists(), "confirmed gen-1 must be wiped");
    assert!(paths.generation_dir(2).join("disk.img").is_file(), "unconfirmed gen-2 must survive");
    let after = mgr.active_state().unwrap();
    assert_eq!(yori_sandbox::stop_extra_generations(&after, &paths).unwrap(), vec![2]);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn legacy_sandbox_key_is_blocked_even_when_legacy_config_is_malformed() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-badcfg-block-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (yori_home, app_home, cfg_home) = (root.join("yori"), root.join("app"), root.join("cfg"));
    let legacy_inst = app_home.join("sandbox/default");
    std::fs::create_dir_all(&yori_home).unwrap();
    std::fs::create_dir_all(&legacy_inst).unwrap();
    std::fs::create_dir_all(&cfg_home).unwrap();
    std::fs::write(cfg_home.join("sandbox.toml"), "cpus = [broken\n").unwrap();
    let sb_key = DeviceKey::generate().unwrap().public();
    let id = yori_sandbox::PersistedSandboxIdentity {
        generation: 1,
        public_key: sb_key.to_string(),
        fingerprint: sb_key.fingerprint().hex(),
    };
    yori_sandbox::save_persisted_identity_at(&legacy_inst.join("state.json"), &id).unwrap();

    let mut cfg =
        Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    daemon
        .write_trust(move |t| {
            t.add_device(sb_key, "legacy-grant", yori_net::trust::Added::Pair, 1)?;
            Ok(())
        })
        .await
        .unwrap();
    let paths =
        yori_sandbox::SandboxPaths::for_daemon(yori_home, Some(app_home), Some(cfg_home), Some(root.clone()), None);
    let mgr = Arc::new(yori_sandbox::SandboxManager::for_host(paths));
    assert!(mgr.active_state().is_err(), "malformed legacy config fails active_state");
    daemon.reconcile_legacy_sandbox_classification(&mgr).await;
    assert!(daemon.identity.trusted(&sb_key).is_none(), "legacy key must still be blocked despite malformed config");
    assert!(
        daemon.sandbox_tracks_legacy_key(&sb_key),
        "persisted legacy sandbox key must stay classified in memory even without an outbound machine entry"
    );
    let err = daemon
        .write_trust(move |t| t.add_machine(sb_key, "sneaky", &["10.0.0.5:4710".into()], Gives::Owner, 1).map(|_| ()))
        .await
        .expect_err("persisted sandbox key must not be added as an ordinary non-loopback machine");
    assert!(err.to_string().contains("ordinary machines"));
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn in_memory_legacy_sandbox_filters_non_loopback_addresses_and_relay() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-inmem-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let yori_home = root.join("yori");
    let app_home = root.join("app-data");
    let legacy_dir = app_home.join("sandbox/default");
    std::fs::create_dir_all(&yori_home).unwrap();
    std::fs::create_dir_all(&legacy_dir).unwrap();
    let mut cfg =
        Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = yori_home.clone();
    let daemon = Daemon::start(cfg).await.unwrap();

    let legacy_key = DeviceKey::generate().unwrap().public();
    yori_sandbox::save_persisted_identity_at(
        &legacy_dir.join("identity.json"),
        &yori_sandbox::PersistedSandboxIdentity {
            generation: 1,
            public_key: legacy_key.to_string(),
            fingerprint: legacy_key.fingerprint().hex(),
        },
    )
    .unwrap();
    std::fs::write(legacy_dir.join("disk.img"), b"legacy-disk").unwrap();
    daemon
        .write_trust(move |t| {
            t.add_machine(
                legacy_key,
                "Legacy Sandbox",
                &["127.0.0.1:41234".into(), "10.0.0.5:4710".into()],
                Gives::Owner,
                1,
            )?;
            let relay = yori_net::relay::RelayAddress::parse("relay.example.org:8443").unwrap();
            let _ = t.machine_relay_is(&legacy_key, Ok(relay));
            Ok(())
        })
        .await
        .unwrap();
    let paths = yori_sandbox::SandboxPaths::for_daemon(yori_home, Some(app_home), None, Some(root.clone()), None);
    let mgr = Arc::new(yori_sandbox::SandboxManager::for_host(paths));
    daemon.reconcile_legacy_sandbox_classification(&mgr).await;
    let raw = daemon.store(|t| t.machine(&legacy_key).cloned()).unwrap().unwrap();
    assert!(!raw.is_sandbox, "mixed-route entry must NOT auto-take ownership in trust.json");
    let info = daemon.machine_info(&raw, None);
    assert!(info.is_sandbox, "startup reconciliation must apply restrictive in-memory sandbox classification");
    assert_eq!(info.addresses, vec!["127.0.0.1:41234".to_string()]);
    assert!(info.relay.is_none());
    assert!(daemon.identity.trusted(&legacy_key).is_none());

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn conflicting_orphan_only_reset_intent_with_matching_active_generation_is_rejected_on_startup() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-orphan-conflict-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let gen1 = root.join("sandbox/instances/default/gen-1");
    std::fs::create_dir_all(&gen1).unwrap();
    std::fs::write(gen1.join("disk.img"), b"must-not-wipe").unwrap();
    let active = yori_sandbox::ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        intent: Some(yori_sandbox::LifecycleIntent::Resetting {
            generation: 1,
            public_key: None,
            extra_public_keys: Vec::new(),
            sweep_generations: Vec::new(),
            sweep_identities: Default::default(),
            orphan_only: true,
            sweep_legacy: None,
            active_disk_verified: false,
            active_target: None,
        }),
        ..Default::default()
    };
    active.save(&root.join("sandbox/instances/default/active.json")).unwrap();

    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let mgr = daemon.sandbox_manager().unwrap();
    daemon.recover_sandbox_intent(&mgr).await;
    assert!(gen1.join("disk.img").is_file(), "conflicting orphan_only intent must NOT wipe active disk");
    assert_eq!(daemon.sandbox.state.lock().unwrap().live.phase, yori_sandbox::SandboxPhase::RecoveryRequired);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn failed_reset_is_not_silently_completed_on_daemon_restart() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-fail-reset-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let gen1 = root.join("sandbox/instances/default/gen-1");
    std::fs::create_dir_all(&gen1).unwrap();
    std::fs::write(gen1.join("disk.img"), b"user-work-after-failed-reset").unwrap();
    let active = yori_sandbox::ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        active_operation: None,
        intent: Some(yori_sandbox::LifecycleIntent::Resetting {
            generation: 1,
            public_key: None,
            extra_public_keys: Vec::new(),
            sweep_generations: Vec::new(),
            sweep_identities: Default::default(),
            orphan_only: false,
            sweep_legacy: None,
            active_disk_verified: false,
            active_target: None,
        }),
        last_operation: Some(yori_sandbox::OperationOutcome {
            id: 3,
            action: yori_sandbox::OperationKind::ResetDisk,
            ok: false,
            error: Some("stop failed".into()),
        }),
        ..Default::default()
    };
    active.save(&root.join("sandbox/instances/default/active.json")).unwrap();

    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let mgr = daemon.sandbox_manager().unwrap();
    daemon.recover_sandbox_intent(&mgr).await;
    assert!(gen1.join("disk.img").is_file(), "failed reset must NOT auto-wipe disk on restart");
    assert!(matches!(
        mgr.inspect_active_state().unwrap().intent,
        Some(yori_sandbox::LifecycleIntent::Resetting { generation: 1, .. })
    ));
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn resolved_host_grant_collision_clears_latched_failure_while_key_mismatch_stays() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-grant-retry-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let sb_key = DeviceKey::generate().unwrap().public();
    daemon
        .write_trust(move |t| {
            t.add_device(sb_key, "conflicting-grant", yori_net::trust::Added::Pair, 1)?;
            Ok(())
        })
        .await
        .unwrap();
    {
        let mut s = daemon.sandbox.state.lock().unwrap();
        s.host_grant_warning_keys = vec![sb_key];
        s.migration_problems.push("sandbox key also has a host device or session-member grant".into());
        s.auth_failed_endpoint = Some("1:127.0.0.1:41234:key".into());
        s.auth_failure = Some((
            yori_sandbox::SandboxPhase::IdentityMismatch,
            "sandbox key collides with an existing trusted device or member".into(),
        ));
        s.live.phase = yori_sandbox::SandboxPhase::IdentityMismatch;
    }
    // Removing the grant must clear both the warning AND the latched collision endpoint so re-auth runs.
    daemon
        .write_trust(move |t| {
            t.devices.retain(|d| d.key != sb_key);
            Ok(())
        })
        .await
        .unwrap();
    daemon.clear_resolved_host_grant_conflict();
    {
        let s = daemon.sandbox.state.lock().unwrap();
        assert!(s.host_grant_warning_keys.is_empty());
        assert!(s.auth_failed_endpoint.is_none() && s.auth_failure.is_none());
        assert_eq!(s.live.phase, yori_sandbox::SandboxPhase::Authenticating);
    }
    // A genuine guest key mismatch must remain permanently latched even when a host grant clears.
    {
        let mut s = daemon.sandbox.state.lock().unwrap();
        s.host_grant_warning_keys = vec![sb_key];
        s.auth_failed_endpoint = Some("1:127.0.0.1:41234:key".into());
        s.auth_failure = Some((
            yori_sandbox::SandboxPhase::IdentityMismatch,
            "sandbox guest key changed from persisted identity; use Reset disk".into(),
        ));
        s.live.phase = yori_sandbox::SandboxPhase::IdentityMismatch;
    }
    daemon.clear_resolved_host_grant_conflict();
    {
        let s = daemon.sandbox.state.lock().unwrap();
        assert!(s.auth_failed_endpoint.is_some());
        assert_eq!(s.live.phase, yori_sandbox::SandboxPhase::IdentityMismatch);
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn fenced_reset_retry_does_not_inherit_prior_unconditional_orphan_sweep() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-fenced-retry-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, Some(root.clone()), None);
    for g in [1, 2] {
        let dir = paths.generation_dir(g);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("disk.img"), format!("disk-{g}")).unwrap();
    }
    let key1 = DeviceKey::generate().unwrap().public();
    let key2 = DeviceKey::generate().unwrap().public();
    let active = yori_sandbox::ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        enrolled_public_key: Some(key1.to_string()),
        intent: Some(yori_sandbox::LifecycleIntent::Resetting {
            generation: 1,
            public_key: Some(key1.to_string()),
            extra_public_keys: vec![key2.to_string()],
            sweep_generations: vec![2],
            sweep_identities: Default::default(),
            orphan_only: false,
            sweep_legacy: None,
            active_disk_verified: false,
            active_target: None,
        }),
        ..Default::default()
    };
    active.save(&paths.active_state_file()).unwrap();

    let mgr = yori_sandbox::SandboxManager::with_provider(
        paths.clone(),
        Box::new(super::reset_state_tests::StubSupportedProvider),
    );
    let plan =
        super::reset_state::plan_reset_intent(&mgr, super::op_state::ActionScope::for_generation(Some(1))).unwrap();
    assert_eq!(plan.keys, vec![key1], "fenced retry for gen 1 must not inherit gen 2's key");
    super::reset_state::commit_reset_intent(&mgr, &plan).unwrap();
    mgr.wipe_stopped_generation(Some(1)).unwrap();
    assert!(!paths.generation_dir(1).exists());
    assert!(paths.generation_dir(2).join("disk.img").is_file(), "gen 2 must survive fenced gen-1 retry");
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn reset_refuses_mixed_route_legacy_sandbox_entry_until_explicitly_resolved() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-mixed-reset-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let yori_home = root.join("yori-home");
    std::fs::create_dir_all(&yori_home).unwrap();
    let mut cfg =
        Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = yori_home;
    let daemon = Daemon::start(cfg).await.unwrap();

    let key = DeviceKey::generate().unwrap().public();
    daemon
        .write_trust(move |t| {
            t.add_machine(
                key,
                "Mac Sandbox",
                &["127.0.0.1:41234".into(), "10.0.0.9:4710".into()],
                yori_net::trust::Gives::Owner,
                1,
            )?;
            Ok(())
        })
        .await
        .unwrap();
    daemon.sandbox.state.lock().unwrap().legacy_sandbox_key = Some(key);
    let err = daemon
        .ensure_no_host_grants_for_reset(&[key])
        .await
        .expect_err("mixed-route legacy sandbox entry must block reset until resolved");
    assert!(err.to_string().contains("non-loopback routes"), "unexpected error: {err}");
    assert!(daemon.forget_sandbox_machine(key, true).await.is_err());
    assert!(daemon.store(|t| t.machine(&key).is_some()).unwrap(), "mixed-route entry must NOT be auto-deleted");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn legacy_all_generations_reset_includes_same_numbered_native_gen_1() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-leg-gen1-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let legacy = root.join("app/sandbox/default");
    std::fs::create_dir_all(&legacy).unwrap();
    let paths = yori_sandbox::SandboxPaths::for_daemon(
        root.join("yori"),
        Some(root.join("app")),
        None,
        Some(root.clone()),
        None,
    );
    let native_gen1 = paths.generation_dir(1);
    std::fs::create_dir_all(&native_gen1).unwrap();
    std::fs::write(native_gen1.join("disk.img"), b"native-1").unwrap();
    let native_key = DeviceKey::generate().unwrap().public();
    yori_sandbox::save_persisted_identity_at(
        &native_gen1.join("identity.json"),
        &yori_sandbox::PersistedSandboxIdentity {
            generation: 1,
            public_key: native_key.to_string(),
            fingerprint: native_key.fingerprint().hex(),
        },
    )
    .unwrap();
    let active = yori_sandbox::ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        legacy_dir: Some(legacy),
        ..Default::default()
    };
    active.save(&paths.active_state_file()).unwrap();
    let mgr =
        yori_sandbox::SandboxManager::with_provider(paths, Box::new(super::reset_state_tests::StubSupportedProvider));

    let scoped =
        super::reset_state::plan_reset_intent(&mgr, super::op_state::ActionScope::for_generation(Some(1))).unwrap();
    assert_eq!(scoped.preserved_keys, vec![native_key], "scoped legacy reset preserves native gen-1 key");
    let unscoped =
        super::reset_state::plan_reset_intent(&mgr, super::op_state::ActionScope::all_generations()).unwrap();
    assert!(unscoped.preserved_keys.is_empty());
    assert!(matches!(
        unscoped.state_to_commit.unwrap().intent,
        Some(yori_sandbox::LifecycleIntent::Resetting { ref sweep_generations, .. }) if sweep_generations == &[1]
    ));
    let _ = std::fs::remove_dir_all(&root);
}
