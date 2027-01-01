//! Unit tests for daemon sandbox QUIC proof-of-possession, key collision
//! rejection, safe reset trust cleanup, and handover fencing.

use super::trust::verify_guest_quic_possession;
use crate::{Config, Daemon, Launch};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use yori_net::DeviceKey;
use yori_net::quic::{Listener, Timers};
use yori_net::trust::Gives;

#[tokio::test]
async fn quic_proof_of_possession_accepts_owner_welcome_and_rejects_refusal_or_wrong_key() {
    use bytes::Bytes;
    use yori_proto::{self as proto, Role, m1};

    let host_key = DeviceKey::generate().unwrap();
    let guest_key = DeviceKey::generate().unwrap();
    let decoy_key = DeviceKey::generate().unwrap();
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    let mut listener = Listener::bind(addr, &guest_key, Timers::default(), Arc::new(|_| {}), None).unwrap();
    let listen_addr = listener.local_addr().to_string();

    let server = tokio::spawn(async move {
        // 1st connection: admit as Owner.
        if let Some(conn) = listener.accept().await
            && let Ok((send, recv)) = conn.accept_stream(std::time::Duration::from_secs(2)).await
        {
            let (mut wr, mut rd) = (proto::writer(send), proto::reader(recv));
            let _ = proto::recv_frame(&mut rd).await;
            let welcome = m1::Greeting::Welcome(m1::Welcome {
                client_id: 1,
                role: Role::Owner,
                capabilities: Vec::new(),
                build: proto::Build { release: "0.3.0".into(), build: "test".into(), made: proto::Made::Unsaid },
            });
            let _ = proto::send_frame(&mut wr, Bytes::from(m1::encode_greeting(&welcome))).await;
            let _ = conn.closed().await;
        }
        // 2nd connection: refuse host key after QUIC handshake.
        if let Some(conn) = listener.accept().await {
            conn.refuse("host key not trusted");
        }
        // 3rd connection: wrong expected key (aborted during TLS handshake).
        let _ = listener.accept().await;
    });

    verify_guest_quic_possession(host_key.clone(), &listen_addr, guest_key.public())
        .await
        .expect("matching guest key admitting Owner should pass verification");

    let refused = verify_guest_quic_possession(host_key.clone(), &listen_addr, guest_key.public())
        .await
        .expect_err("guest refusal after QUIC handshake must fail enrollment");
    assert!(refused.to_string().contains("refused"), "unexpected error: {refused:#}");

    let err = verify_guest_quic_possession(host_key, &listen_addr, decoy_key.public())
        .await
        .expect_err("wrong guest key must be rejected");
    assert!(err.to_string().contains("proof-of-possession"), "unexpected error: {err:#}");

    server.abort();
}

#[tokio::test]
async fn handover_seal_blocks_sandbox_mutations_until_unsealed() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-seal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    daemon.sandbox.seal();
    assert!(daemon.ensure_sandbox_unsealed().is_err());
    daemon.sandbox.unseal();
    assert!(daemon.ensure_sandbox_unsealed().is_ok());
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn collision_check_and_reset_never_touch_ordinary_remote_machines() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-coll-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();

    let remote_key = DeviceKey::generate().unwrap().public();
    daemon
        .write_trust(move |t| {
            t.add_machine(remote_key, "prod-server", &["10.0.0.9:4710".into()], Gives::Owner, 1)?;
            Ok(())
        })
        .await
        .unwrap();

    // Even with a matching persisted identity or legacy adoption flag, an
    // ordinary remote machine must NEVER be reclassified or forgotten by reset.
    assert!(daemon.check_key_collision(&remote_key, Some(remote_key), true).is_err());
    daemon.forget_sandbox_machine(remote_key, true).await.unwrap();
    assert!(daemon.store(|t| t.machine(&remote_key).is_some()).unwrap(), "ordinary machine must remain intact");

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn host_key_rotation_invalidates_cached_sandbox_auth() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-rot-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();

    let host_key = daemon.identity.device_key().unwrap().public();
    let guest_key = DeviceKey::generate().unwrap().public();
    {
        let mut s = daemon.sandbox.state.lock().unwrap();
        s.authenticated = Some(super::AuthenticatedEndpoint {
            generation: 1,
            host_key,
            public_key: guest_key,
            udp_addr: "127.0.0.1:41234".into(),
        });
        s.live.phase = yori_sandbox::SandboxPhase::Running;
    }
    daemon.invalidate_all_sandbox_auth();
    {
        let s = daemon.sandbox.state.lock().unwrap();
        assert!(s.authenticated.is_none(), "cached auth must clear immediately on host key rotation");
        assert_eq!(s.live.phase, yori_sandbox::SandboxPhase::Authenticating);
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn migrated_sandbox_key_is_never_admitted_even_with_existing_host_grant() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-admit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();

    let sb_key = DeviceKey::generate().unwrap().public();
    daemon
        .write_trust(move |t| {
            t.add_machine(sb_key, "Mac Sandbox", &["127.0.0.1:41234".into()], Gives::Owner, 1)?;
            t.add_device(sb_key, "legacy-sb-device", yori_net::trust::Added::Pair, 1)?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(daemon.identity.trusted(&sb_key).is_some(), "unclassified legacy grant starts admitted");

    daemon.identity.block_sandbox_key(Some(sb_key));
    assert!(daemon.identity.trusted(&sb_key).is_none());
    assert!(daemon.identity.admit(&sb_key).is_err());

    daemon.identity.block_sandbox_key(None);
    daemon.write_trust(move |t| t.set_machine_sandbox(&sb_key, true)).await.unwrap();
    assert!(daemon.identity.trusted(&sb_key).is_none());
    assert!(daemon.identity.admit(&sb_key).is_err());

    // Reset must refuse to remove the sandbox entry while a conflicting host grant remains,
    // and the printed fingerprint must resolve directly via `Trust::find`.
    let err = daemon.forget_sandbox_machine(sb_key, true).await.unwrap_err().to_string();
    let hex = sb_key.fingerprint().hex();
    assert!(err.contains(&format!("yori trust rm {hex}")), "expected usable hex fingerprint in error: {err}");
    assert!(daemon.store(|t| t.find(&hex).is_ok()).unwrap(), "printed hex must match Trust::find");
    assert!(daemon.store(|t| t.machine(&sb_key).is_some_and(|m| m.is_sandbox)).unwrap());

    // Even if the outbound machine entry was already removed, forget_sandbox_machine must still refuse.
    daemon
        .write_trust(move |t| {
            let _ = t.remove_machine(&sb_key);
            Ok(())
        })
        .await
        .unwrap();
    assert!(daemon.forget_sandbox_machine(sb_key, true).await.is_err());

    daemon
        .write_trust(move |t| {
            t.devices.retain(|d| d.key != sb_key);
            Ok(())
        })
        .await
        .unwrap();
    daemon.forget_sandbox_machine(sb_key, true).await.unwrap();
    assert!(daemon.store(|t| t.machine(&sb_key).is_none()).unwrap());

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn legacy_sandbox_key_is_blocked_without_machine_entry_and_refused_reset_leaves_no_intent() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-nomach-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let sb_key = DeviceKey::generate().unwrap().public();
    let gen1 = root.join("sandbox/instances/default/gen-1");
    std::fs::create_dir_all(&gen1).unwrap();
    std::fs::write(gen1.join("disk.img"), b"keep-me").unwrap();
    let active = yori_sandbox::ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        enrolled_public_key: Some(sb_key.to_string()),
        ..yori_sandbox::ActiveState::default()
    };
    active.save(&root.join("sandbox/instances/default/active.json")).unwrap();
    let id = yori_sandbox::PersistedSandboxIdentity {
        generation: 1,
        public_key: sb_key.to_string(),
        fingerprint: sb_key.fingerprint().hex(),
    };
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, Some(root.clone()), None);
    active.save_identity(&paths, &id).unwrap();

    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();

    // Seed a pre-existing conflicting host device grant WITHOUT any outbound machine entry
    // (as if present in trust.json before startup), then run startup reconciliation.
    daemon.identity.block_sandbox_key(None);
    daemon
        .write_trust(move |t| {
            t.add_device(sb_key, "stale-host-grant", yori_net::trust::Added::Pair, 1)?;
            Ok(())
        })
        .await
        .unwrap();
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths,
        Box::new(super::reset_state_tests::StubSupportedProvider),
    ));
    daemon.sandbox.state.lock().unwrap().manager = Some(mgr.clone());
    daemon.reconcile_legacy_sandbox_classification(&mgr).await;
    assert!(daemon.identity.trusted(&sb_key).is_none(), "persisted sandbox key must be blocked even without machine");
    let hex = sb_key.fingerprint().hex();
    assert!(
        daemon
            .sandbox
            .state
            .lock()
            .unwrap()
            .migration_problems
            .iter()
            .any(|p| p.contains(&format!("yori trust rm {hex}"))),
        "warning must include usable hex fingerprint"
    );

    // Reserving ResetDisk must fail BEFORE writing LifecycleIntent::Resetting to active.json.
    let err = daemon
        .reserve_and_persist_operation(
            &mgr,
            yori_sandbox::OperationKind::ResetDisk,
            super::op_state::ActionScope::for_generation(Some(1)),
        )
        .await
        .expect_err("reset must be refused while host grant exists");
    assert!(err.to_string().contains(&hex), "unexpected error: {err:#}");
    let reloaded = mgr.active_state().unwrap();
    assert!(reloaded.intent.is_none(), "refused reset must never leave a Resetting intent on disk");
    assert!(gen1.join("disk.img").is_file());

    // Removing the conflicting host grant must clear the diagnostic on refresh
    // even when no outbound machine entry exists.
    daemon
        .write_trust(move |t| {
            t.devices.retain(|d| d.key != sb_key);
            Ok(())
        })
        .await
        .unwrap();
    let _ = daemon.refresh_sandbox_snapshot(&mgr).await;
    assert!(
        !daemon.sandbox_snapshot().problems.iter().any(|p| p.contains("host device or session-member")),
        "resolved host-grant warning must clear without a machine entry"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn missing_active_and_corrupt_orphan_identity_still_cleans_sandbox_trust() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-orphan-trust-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let (sb_key, normal_key) = (DeviceKey::generate().unwrap().public(), DeviceKey::generate().unwrap().public());
    daemon
        .write_trust(move |t| {
            t.set_sandbox_machine(sb_key, "Mac Sandbox", "127.0.0.1:41234", 1)?;
            t.add_machine(normal_key, "build", &["10.0.0.2:4710".into()], yori_net::trust::Gives::Owner, 1)?;
            Ok(())
        })
        .await
        .unwrap();
    let mgr = daemon.sandbox_manager().unwrap();
    let gen_dir = mgr.paths().generation_dir(1);
    std::fs::create_dir_all(&gen_dir).unwrap();
    std::fs::write(gen_dir.join("rootfs.img"), b"disk").unwrap();
    std::fs::write(gen_dir.join("identity.json"), b"{corrupt").unwrap();

    let mut plan = super::reset_state::PlannedReset {
        generation: None,
        is_legacy: false,
        keys: Vec::new(),
        state_to_commit: Some(super::reset_state::synthetic_recovery_reset_state(&mgr).unwrap()),
        sweep_unidentified_sandbox_machines: true,
        preserved_keys: Vec::new(),
        preserved_has_unidentified: false,
    };
    daemon.augment_reset_plan_with_sandbox_machines(&mut plan).await.unwrap();
    assert_eq!(plan.keys, vec![sb_key]);
    assert!(!plan.keys.contains(&normal_key));
    assert!(matches!(
        plan.state_to_commit.unwrap().intent,
        Some(yori_sandbox::LifecycleIntent::Resetting { ref extra_public_keys, .. })
            if extra_public_keys.contains(&sb_key.to_string())
    ));
    let mk_scoped = |preserved_keys, preserved_has_unidentified| super::reset_state::PlannedReset {
        generation: Some(1),
        is_legacy: false,
        keys: Vec::new(),
        state_to_commit: None,
        sweep_unidentified_sandbox_machines: true,
        preserved_keys,
        preserved_has_unidentified,
    };
    let mut scoped = mk_scoped(vec![sb_key], false);
    daemon.augment_reset_plan_with_sandbox_machines(&mut scoped).await.unwrap();
    assert!(scoped.keys.is_empty(), "preserved generation key must not be retired");
    assert!(daemon.augment_reset_plan_with_sandbox_machines(&mut mk_scoped(Vec::new(), true)).await.is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn patch_sandbox_enabled_after_start_skips_unrelated_mount_revalidation() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-enable-mount-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let yori_home = root.join("home");
    std::fs::create_dir_all(&yori_home).unwrap();
    let mut cfg =
        Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = yori_home;
    let daemon = Daemon::start(cfg).await.unwrap();
    let mgr = daemon.sandbox_manager().unwrap();
    let missing_dir = root.join("missing-mount-dir");
    std::fs::create_dir_all(&missing_dir).unwrap();
    let mut bad_mount_cfg = yori_sandbox::SandboxConfig { enabled: false, ..Default::default() };
    bad_mount_cfg.mounts.push(yori_sandbox::MountSpec { host_path: missing_dir.clone(), guest_name: "missing".into() });
    mgr.save_config(&bad_mount_cfg).unwrap();
    std::fs::remove_dir(&missing_dir).unwrap();
    daemon.patch_sandbox_enabled(&mgr, true).await.unwrap();
    assert!(mgr.load_config().0.enabled);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn scoped_zero_reset_refuses_preserved_orphan_generation_without_all_generations() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-scoped-zero-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, Some(root.clone()), None);
    let gen2 = paths.generation_dir(2);
    std::fs::create_dir_all(&gen2).unwrap();
    std::fs::write(gen2.join("disk.img"), b"preserved-gen-2").unwrap();
    let active = yori_sandbox::ActiveState { active_generation: None, next_generation: 3, ..Default::default() };
    active.save(&paths.active_state_file()).unwrap();
    let mgr = yori_sandbox::SandboxManager::with_provider(
        paths.clone(),
        Box::new(super::reset_state_tests::StubSupportedProvider),
    );

    use super::op_state::ActionScope as Scope;
    let err = super::reset_state::plan_reset_intent(&mgr, Scope::for_generation(Some(0)))
        .err()
        .expect("scoped Some(0) reset must not silently sweep preserved gen-2");
    assert!(err.to_string().contains("--all-generations"), "unexpected error: {err}");
    assert!(gen2.join("disk.img").is_file());

    let unscoped = super::reset_state::plan_reset_intent(&mgr, Scope::all_generations()).unwrap();
    let orphan_intent_state = unscoped.state_to_commit.unwrap();
    assert!(matches!(
        orphan_intent_state.intent,
        Some(yori_sandbox::LifecycleIntent::Resetting { ref sweep_generations, orphan_only: true, .. })
            if sweep_generations == &[2]
    ));
    orphan_intent_state.save(&paths.active_state_file()).unwrap();
    assert!(super::reset_state::plan_reset_intent(&mgr, Scope::for_generation(Some(0))).is_err());
    assert!(super::reset_state::plan_reset_intent(&mgr, Scope::for_generation(None)).is_err());
    assert!(super::reset_state::plan_reset_intent(&mgr, Scope::all_generations()).is_ok());
    let _ = std::fs::remove_dir_all(&root);
}
