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

    // Reset must refuse to remove the sandbox entry while a conflicting host grant remains.
    assert!(daemon.forget_sandbox_machine(sb_key, true).await.is_err());
    assert!(daemon.store(|t| t.machine(&sb_key).is_some_and(|m| m.is_sandbox)).unwrap());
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
