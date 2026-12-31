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
async fn quic_proof_of_possession_accepts_matching_key_and_rejects_wrong_key() {
    let host_key = DeviceKey::generate().unwrap();
    let guest_key = DeviceKey::generate().unwrap();
    let decoy_key = DeviceKey::generate().unwrap();
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    let mut listener = Listener::bind(addr, &guest_key, Timers::default(), Arc::new(|_| {}), None).unwrap();
    let listen_addr = listener.local_addr().to_string();

    let server = tokio::spawn(async move {
        let _ = listener.accept().await;
        let _ = listener.accept().await;
    });

    verify_guest_quic_possession(host_key.clone(), &listen_addr, guest_key.public())
        .await
        .expect("matching guest key should pass QUIC proof of possession");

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
