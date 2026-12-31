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

    // Add a conflicting host device grant WITHOUT any outbound machine entry.
    daemon
        .write_trust(move |t| {
            t.add_device(sb_key, "stale-host-grant", yori_net::trust::Added::Pair, 1)?;
            Ok(())
        })
        .await
        .unwrap();
    let mgr = daemon.sandbox_manager().unwrap();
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
        .reserve_and_persist_operation(&mgr, yori_sandbox::OperationKind::ResetDisk, Some(1))
        .await
        .expect_err("reset must be refused while host grant exists");
    assert!(err.to_string().contains(&hex), "unexpected error: {err:#}");
    let reloaded = mgr.active_state().unwrap();
    assert!(reloaded.intent.is_none(), "refused reset must never leave a Resetting intent on disk");
    assert!(gen1.join("disk.img").is_file());

    let _ = std::fs::remove_dir_all(&root);
}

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

    let mgr = yori_sandbox::SandboxManager::for_host(paths.clone());
    let plan = super::reset_state::plan_reset_intent(&mgr, Some(1)).unwrap();
    super::reset_state::commit_reset_intent(&mgr, &plan).unwrap();
    let committed = mgr.active_state().unwrap();
    assert!(
        yori_sandbox::stop_extra_generations(&committed, &paths).is_empty(),
        "fenced Resetting intent must not stop unconfirmed gen-2"
    );
    mgr.wipe_stopped_generation(Some(1)).unwrap();
    assert!(!paths.generation_dir(1).exists(), "confirmed gen-1 must be wiped");
    assert!(paths.generation_dir(2).join("disk.img").is_file(), "unconfirmed gen-2 must survive");
    let after = mgr.active_state().unwrap();
    assert_eq!(yori_sandbox::stop_extra_generations(&after, &paths), vec![2]);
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
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn in_memory_legacy_sandbox_filters_non_loopback_addresses_and_relay() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-inmem-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();

    let legacy_key = DeviceKey::generate().unwrap().public();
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
    daemon.sandbox.state.lock().unwrap().legacy_sandbox_key = Some(legacy_key);
    let raw = daemon.store(|t| t.machine(&legacy_key).cloned()).unwrap().unwrap();
    assert!(!raw.is_sandbox, "persisted flag remains false in trust.json");
    let info = daemon.machine_info(&raw, None);
    assert!(info.is_sandbox);
    assert_eq!(info.addresses, vec!["127.0.0.1:41234".to_string()]);
    assert!(info.relay.is_none());

    let _ = std::fs::remove_dir_all(&root);
}
