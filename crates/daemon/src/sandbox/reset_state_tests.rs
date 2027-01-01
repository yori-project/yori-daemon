//! Unit tests for durable reset-scope reservation, missing-metadata orphan
//! sweeps, and preserving unpersisted operation failures across refreshes.

use super::op_state::ActionScope as Scope;
use super::reset_state::plan_reset_intent;
use crate::{Config, Daemon, Launch};
use std::sync::Arc;
use yori_net::DeviceKey;
use yori_net::trust::Gives;
use yori_sandbox::OperationKind;

pub(super) struct StubSupportedProvider;
impl yori_sandbox::SandboxProvider for StubSupportedProvider {
    fn recipe(&self) -> yori_sandbox::RecipeKind {
        yori_sandbox::RecipeKind::MacOsVirtualization
    }
    fn is_supported(&self) -> bool {
        true
    }
    fn status(&self) -> yori_sandbox::SandboxStatus {
        yori_sandbox::SandboxStatus::off()
    }
    fn start(
        &self,
        _: &yori_sandbox::SandboxConfig,
        _: &yori_sandbox::HostIdentity,
    ) -> Result<yori_sandbox::SandboxStatus, yori_sandbox::SandboxError> {
        unreachable!()
    }
    fn stop(&self) -> Result<yori_sandbox::SandboxStatus, yori_sandbox::SandboxError> {
        Ok(yori_sandbox::SandboxStatus::off())
    }
    fn reset(&self) -> Result<yori_sandbox::SandboxStatus, yori_sandbox::SandboxError> {
        unreachable!()
    }
    fn repair_base_image(&self) -> Result<yori_sandbox::SandboxStatus, yori_sandbox::SandboxError> {
        unreachable!()
    }
    fn clone_project(
        &self,
        _: &std::path::Path,
        _: &str,
        _: &yori_sandbox::CloneTarget,
    ) -> Result<yori_sandbox::CloneOutcome, yori_sandbox::SandboxError> {
        unreachable!()
    }
}

fn seed_two_generations(paths: &yori_sandbox::SandboxPaths) -> (yori_net::PublicKey, yori_net::PublicKey) {
    let (key1, key2) = (DeviceKey::generate().unwrap().public(), DeviceKey::generate().unwrap().public());
    for (g, key) in [(1, key1), (2, key2)] {
        let dir = paths.generation_dir(g);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("disk.img"), format!("disk-{g}")).unwrap();
        yori_sandbox::save_persisted_identity_at(
            &dir.join("identity.json"),
            &yori_sandbox::PersistedSandboxIdentity {
                generation: g,
                public_key: key.to_string(),
                fingerprint: key.fingerprint().hex(),
            },
        )
        .unwrap();
    }
    (key1, key2)
}

#[tokio::test]
async fn fenced_reset_reservation_persists_narrow_scope_before_crash_recovery() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-res-narrow-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, Some(root.clone()), None);
    let (key1, key2) = seed_two_generations(&paths);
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
    std::fs::write(paths.config_file(), "enabled = true\nnetwork = \"offline\"\n").unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    daemon
        .write_trust(move |t| {
            t.add_machine(key1, "sb1", &["127.0.0.1:41001".into()], Gives::Owner, 1)?;
            t.set_machine_sandbox(&key1, true)?;
            t.add_machine(key2, "sb2", &["127.0.0.1:41002".into()], Gives::Owner, 1)?;
            t.set_machine_sandbox(&key2, true)?;
            Ok(())
        })
        .await
        .unwrap();
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(paths.clone(), Box::new(StubSupportedProvider)));
    daemon.sandbox.state.lock().unwrap().manager = Some(mgr.clone());

    let _op_id = daemon
        .reserve_and_persist_operation(&mgr, OperationKind::ResetDisk, Scope::for_generation(Some(1)))
        .await
        .unwrap();
    daemon.recover_sandbox_intent(&mgr).await;
    assert!(!paths.generation_dir(1).exists() && paths.generation_dir(2).join("disk.img").is_file());
    assert!(daemon.store(|t| t.machine(&key1).is_none() && t.machine(&key2).is_some()).unwrap());
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn missing_metadata_orphan_reset_clears_all_generations_from_reservation_to_wipe() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-orphan-full-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, Some(root.clone()), None);
    let (key1, key2) = seed_two_generations(&paths);
    std::fs::write(paths.config_file(), "enabled = true\nnetwork = \"offline\"\n").unwrap();
    assert!(!paths.active_state_file().exists());
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    daemon
        .write_trust(move |t| {
            t.add_machine(key1, "sb1", &["127.0.0.1:41001".into()], Gives::Owner, 1)?;
            t.set_machine_sandbox(&key1, true)?;
            t.add_machine(key2, "sb2", &["127.0.0.1:41002".into()], Gives::Owner, 1)?;
            t.set_machine_sandbox(&key2, true)?;
            Ok(())
        })
        .await
        .unwrap();
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(paths.clone(), Box::new(StubSupportedProvider)));
    daemon.sandbox.state.lock().unwrap().manager = Some(mgr.clone());

    assert!(
        daemon
            .reserve_and_persist_operation(&mgr, OperationKind::ResetDisk, Scope::for_generation(Some(0)))
            .await
            .is_err()
    );
    assert!(paths.generation_dir(1).exists() && paths.generation_dir(2).exists());
    let op_id =
        daemon.reserve_and_persist_operation(&mgr, OperationKind::ResetDisk, Scope::all_generations()).await.unwrap();
    daemon.do_sandbox_reset(op_id, Scope::all_generations()).await.unwrap();
    assert!(!paths.generation_dir(1).exists() && !paths.generation_dir(2).exists());
    assert!(daemon.store(|t| t.machine(&key1).is_none() && t.machine(&key2).is_none()).unwrap());
    let after = mgr.inspect_active_state().unwrap();
    assert!(after.active_generation.is_none() && after.intent.is_none() && after.next_generation >= 3);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn failed_outcome_persistence_is_preserved_across_stale_disk_refreshes() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-persist-fail-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, Some(root.clone()), None);
    std::fs::create_dir_all(paths.instance_root()).unwrap();
    let stale_disk = yori_sandbox::ActiveState {
        next_operation_id: 3,
        active_operation: Some((2, yori_sandbox::OperationKind::Stop)),
        last_operation: Some(yori_sandbox::OperationOutcome {
            id: 1,
            action: yori_sandbox::OperationKind::Start,
            ok: true,
            error: None,
        }),
        ..Default::default()
    };
    stale_disk.save(&paths.active_state_file()).unwrap();
    std::fs::write(paths.config_file(), "enabled = false\nnetwork = \"offline\"\n").unwrap();

    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(paths, Box::new(StubSupportedProvider)));
    {
        let mut s = daemon.sandbox.state.lock().unwrap();
        s.manager = Some(mgr.clone());
        s.busy = false;
        s.persist_failure = Some("could not persist sandbox operation outcome: disk full".into());
        s.active.active_operation = None;
        s.active.last_operation = Some(yori_sandbox::OperationOutcome {
            id: 2,
            action: yori_sandbox::OperationKind::Stop,
            ok: false,
            error: Some("could not persist sandbox operation outcome: disk full".into()),
        });
    }

    daemon.refresh_sandbox_from(&mgr).await;
    let snap = daemon.sandbox_snapshot();
    assert_eq!(snap.phase, yori_proto::sandbox::Phase::RecoveryRequired);
    assert!(snap.detail.contains("disk full"));
    assert!(snap.active_operation.is_none(), "stale unfinished reservation must not reappear while busy == false");
    let last = snap.last_operation.expect("newer failed outcome must remain visible");
    assert_eq!(last.id, 2);
    assert!(!last.ok);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn conflicting_orphan_intent_alongside_active_generation_is_rejected() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-conflict-orphan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, Some(root.clone()), None);
    for g in [1, 2] {
        let dir = paths.generation_dir(g);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("disk.img"), format!("disk-{g}")).unwrap();
    }
    let conflicting = yori_sandbox::ActiveState {
        active_generation: Some(2),
        next_generation: 3,
        intent: Some(yori_sandbox::LifecycleIntent::Resetting {
            generation: 1,
            public_key: None,
            extra_public_keys: Vec::new(),
            sweep_generations: vec![1],
            sweep_identities: Default::default(),
            orphan_only: true,
            sweep_legacy: None,
            active_disk_verified: false,
            active_target: None,
        }),
        ..Default::default()
    };
    conflicting.save(&paths.active_state_file()).unwrap();
    let mgr = yori_sandbox::SandboxManager::with_provider(paths, Box::new(StubSupportedProvider));
    assert!(!super::reset_state::reset_generation_matches(&conflicting, Some(0)));
    assert!(
        super::reset_state::plan_reset_intent(&mgr, super::op_state::ActionScope::for_generation(Some(0))).is_err()
    );
    assert!(
        super::reset_state::plan_reset_intent(&mgr, super::op_state::ActionScope::for_generation(Some(2))).is_err()
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn host_grant_conflict_keeps_background_observer_and_unreachable_hides_planned_resources() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-obs-res-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let sb_key = DeviceKey::generate().unwrap().public();
    {
        let mut s = daemon.sandbox.state.lock().unwrap();
        s.supported = true;
        s.busy = false;
        s.authenticated = None;
        s.auth_failed_endpoint = Some("1:127.0.0.1:41234:key".into());
        s.host_grant_warning_keys = vec![sb_key];
        s.live = yori_sandbox::SandboxStatus::with_phase(
            yori_sandbox::SandboxPhase::IdentityMismatch,
            "host grant conflict",
        );
        assert!(
            super::observer::needs_background_adoption_state(&s),
            "background observer must stay active for recoverable host-grant conflicts"
        );
        s.live = yori_sandbox::SandboxStatus::with_phase(
            yori_sandbox::SandboxPhase::SupervisorUnreachable,
            "control socket timed out",
        );
    }
    let snap = daemon.sandbox_snapshot();
    assert_eq!(snap.effective_cpus, 0);
    assert_eq!(snap.effective_memory_mib, 0);
    assert!(snap.target_memory_mib.is_none());

    // A blocked sandbox key without any machine entry in trust.json must still
    // be refused when attempting to add a host device or session-member grant.
    daemon.identity.block_sandbox_key(Some(sb_key));
    let err = daemon
        .write_trust(move |t| t.add_device(sb_key, "sneaky", yori_net::trust::Added::Ssh, 1).map(|_| ()))
        .await
        .expect_err("blocked sandbox key must not gain host device grant");
    assert!(err.to_string().contains("sandbox machine keys"));
    assert!(daemon.store(|t| t.device(&sb_key).is_none()).unwrap());
    let _ = std::fs::remove_dir_all(&root);
}

fn loaded_running_state(
    revs: (u64, u64),
    refresh_seq: u64,
    ep: yori_sandbox::SandboxEndpoint,
) -> super::observer::LoadedSandboxState {
    super::observer::LoadedSandboxState {
        config_rev: revs.0,
        lifecycle_rev: revs.1,
        refresh_seq,
        active: yori_sandbox::ActiveState::default(),
        config: yori_sandbox::SandboxConfig::default(),
        problems: Vec::new(),
        live: yori_sandbox::SandboxStatus {
            phase: yori_sandbox::SandboxPhase::Running,
            detail: None,
            endpoint: Some(ep),
            live_policy: None,
            restart_needed: false,
            spawned_new: false,
        },
        live_policy: None,
        identity: yori_sandbox::IdentityLoad::Missing,
    }
}

#[tokio::test]
async fn stale_refresh_seq_does_not_overwrite_newer_applied_state() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-refresh-seq-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let sb_key = DeviceKey::generate().unwrap().public();
    let revs = {
        let mut s = daemon.sandbox.state.lock().unwrap();
        s.applied_refresh_seq = 5;
        s.live = yori_sandbox::SandboxStatus::off();
        (s.config_rev, s.lifecycle_rev)
    };
    let ep = yori_sandbox::SandboxEndpoint {
        public_key: sb_key.to_string(),
        fingerprint: sb_key.fingerprint().hex(),
        udp_addr: "127.0.0.1:41234".into(),
        network: None,
        pid: 99,
        effective_cpus: None,
        effective_memory_mib: None,
        target_memory_mib: None,
        effective_mounts: None,
        effective_rosetta: None,
        rosetta_warning: None,
        network_warning: None,
    };
    assert!(daemon.apply_refreshed_state(loaded_running_state(revs, 3, ep.clone()), None, None).is_none());
    {
        let s = daemon.sandbox.state.lock().unwrap();
        assert_eq!(s.applied_refresh_seq, 5);
        assert_eq!(s.live.phase, yori_sandbox::SandboxPhase::Off, "stale refresh must not overwrite newer phase");
        assert!(s.live.endpoint.is_none(), "stale refresh must not overwrite newer endpoint");
    }
    let _ = daemon.apply_refreshed_state(loaded_running_state(revs, 6, ep), None, None);
    let s = daemon.sandbox.state.lock().unwrap();
    assert_eq!(s.applied_refresh_seq, 6);
    assert!(s.live.endpoint.as_ref().is_some_and(|e| e.network.is_none()));
    drop(s);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn all_generations_reset_sweeps_older_orphan_and_rejects_mismatched_scope_dedup() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-allgen-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, None, None);
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(paths.clone(), Box::new(StubSupportedProvider)));
    // gen-2 is active with next_generation=3, while an older orphaned gen-1 exists on disk.
    for g in [1u64, 2] {
        let dir = paths.generation_dir(g);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("disk.img"), format!("disk-{g}")).unwrap();
    }
    let active = yori_sandbox::ActiveState { active_generation: Some(2), next_generation: 3, ..Default::default() };
    active.save(&paths.active_state_file()).unwrap();

    let mut plan = plan_reset_intent(&mgr, Scope::all_generations()).unwrap();
    daemon.augment_reset_plan_with_sandbox_machines(&mut plan).await.unwrap();
    assert!(plan.preserved_keys.is_empty() && !plan.preserved_has_unidentified);
    let committed = plan.state_to_commit.unwrap();
    assert!(matches!(
        committed.intent,
        Some(yori_sandbox::LifecycleIntent::Resetting { ref sweep_generations, .. }) if sweep_generations.contains(&1)
    ));
    let s2 = Scope::for_generation(Some(2));
    {
        let mut s = daemon.sandbox.state.lock().unwrap();
        (s.active, s.active_reset_scope) = (active, Some(s2));
        s.active.active_operation = Some((42, OperationKind::ResetDisk));
    }
    assert!(daemon.duplicate_or_busy_action(1, OperationKind::ResetDisk, s2).is_ok());
    assert!(daemon.duplicate_or_busy_action(2, OperationKind::ResetDisk, Scope::all_generations()).is_err());
    {
        let mut s = daemon.sandbox.state.lock().unwrap();
        (s.active.active_operation, s.active_reset_scope) = (Some((43, OperationKind::Stop)), None);
    }
    assert!(daemon.duplicate_or_busy_action(3, OperationKind::Stop, s2).is_ok());
    assert!(daemon.duplicate_or_busy_action(4, OperationKind::Stop, Scope::for_generation(Some(1))).is_err());
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn refresh_sandbox_snapshot_retries_when_lifecycle_rev_advances_mid_refresh() {
    struct BumpOnceProvider {
        daemon: Arc<Daemon>,
        bumped: std::sync::atomic::AtomicBool,
        calls: Arc<std::sync::atomic::AtomicUsize>,
        ep: yori_sandbox::SandboxEndpoint,
    }
    impl yori_sandbox::SandboxProvider for BumpOnceProvider {
        fn recipe(&self) -> yori_sandbox::RecipeKind {
            yori_sandbox::RecipeKind::MacOsVirtualization
        }
        fn is_supported(&self) -> bool {
            true
        }
        fn status(&self) -> yori_sandbox::SandboxStatus {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if !self.bumped.swap(true, std::sync::atomic::Ordering::SeqCst) {
                self.daemon.sandbox.state.lock().unwrap().lifecycle_rev += 1;
            }
            yori_sandbox::SandboxStatus::running(self.ep.clone(), true)
        }
        fn start(
            &self,
            _: &yori_sandbox::SandboxConfig,
            _: &yori_sandbox::HostIdentity,
        ) -> Result<yori_sandbox::SandboxStatus, yori_sandbox::SandboxError> {
            unreachable!()
        }
        fn stop(&self) -> Result<yori_sandbox::SandboxStatus, yori_sandbox::SandboxError> {
            Ok(yori_sandbox::SandboxStatus::off())
        }
        fn reset(&self) -> Result<yori_sandbox::SandboxStatus, yori_sandbox::SandboxError> {
            unreachable!()
        }
        fn repair_base_image(&self) -> Result<yori_sandbox::SandboxStatus, yori_sandbox::SandboxError> {
            unreachable!()
        }
        fn clone_project(
            &self,
            _: &std::path::Path,
            _: &str,
            _: &yori_sandbox::CloneTarget,
        ) -> Result<yori_sandbox::CloneOutcome, yori_sandbox::SandboxError> {
            unreachable!()
        }
    }

    let root = std::env::temp_dir().join(format!("yori-daemon-sb-refresh-retry-{}", std::process::id()));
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
        network: Some(yori_sandbox::NetworkMode::Offline),
        pid: 42,
        effective_cpus: Some(4),
        effective_memory_mib: Some(4096),
        target_memory_mib: Some(4096),
        effective_mounts: Some(Vec::new()),
        effective_rosetta: Some(false),
        rosetta_warning: None,
        network_warning: None,
    };
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, None, None);
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths,
        Box::new(BumpOnceProvider {
            daemon: daemon.clone(),
            bumped: std::sync::atomic::AtomicBool::new(false),
            calls: calls.clone(),
            ep,
        }),
    ));
    let _ = daemon.refresh_sandbox_snapshot(&mgr).await;
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2, "invalidated refresh must retry");
    let s = daemon.sandbox.state.lock().unwrap();
    assert!(s.live.restart_needed, "retried refresh must apply authoritative restart_needed");
    assert!(s.live_policy.is_some(), "retried refresh must apply authoritative live_policy");
    drop(s);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn sandbox_snapshot_advances_state_rev_atomically_before_tell() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-atomic-rev-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let before = daemon.sandbox_snapshot();
    let revs = {
        let s = daemon.sandbox.state.lock().unwrap();
        (s.config_rev, s.lifecycle_rev)
    };
    let sb_key = DeviceKey::generate().unwrap().public();
    let ep = yori_sandbox::SandboxEndpoint {
        public_key: sb_key.to_string(),
        fingerprint: sb_key.fingerprint().hex(),
        udp_addr: "127.0.0.1:41234".into(),
        network: Some(yori_sandbox::NetworkMode::Offline),
        pid: 77,
        effective_cpus: Some(4),
        effective_memory_mib: Some(4096),
        target_memory_mib: Some(4096),
        effective_mounts: Some(Vec::new()),
        effective_rosetta: Some(false),
        rosetta_warning: None,
        network_warning: None,
    };
    // Apply new state WITHOUT calling tell(); a concurrent snapshot must already see a strictly newer state_rev.
    let _ = daemon.apply_refreshed_state(loaded_running_state(revs, 1, ep), None, None);
    let after = daemon.sandbox_snapshot();
    assert!(
        after.state_rev > before.state_rev,
        "snapshot after state mutation must advance state_rev atomically before tell(): {} -> {}",
        before.state_rev,
        after.state_rev
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn startup_detached_preflight_times_out_without_holding_commit_locks() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-startup-bound-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
    let res = daemon
        .run_detached_with_timeout("test-stalled-legacy-mount", std::time::Duration::from_millis(50), move || {
            let _ = gate_rx.recv();
            42u32
        })
        .await;
    assert!(res.is_none(), "stalled detached preflight must time out cleanly");
    assert!(daemon.check_sandbox_idle_for_handover().is_ok(), "timed-out preflight must not hold handover locks");
    let _ = gate_tx.send(());
    let _ = std::fs::remove_dir_all(&root);
}

struct HashCheckingProvider {
    paths: yori_sandbox::SandboxPaths,
    boot_hash: String,
    ep: yori_sandbox::SandboxEndpoint,
}
impl yori_sandbox::SandboxProvider for HashCheckingProvider {
    fn recipe(&self) -> yori_sandbox::RecipeKind {
        yori_sandbox::RecipeKind::MacOsVirtualization
    }
    fn is_supported(&self) -> bool {
        true
    }
    fn status(&self) -> yori_sandbox::SandboxStatus {
        let (cfg, _) = yori_sandbox::SandboxConfig::load(&self.paths.config_file());
        let restart_needed = yori_sandbox::image::boot_config_hash(&cfg) != self.boot_hash;
        yori_sandbox::SandboxStatus::running(self.ep.clone(), restart_needed)
    }
    fn start(
        &self,
        _: &yori_sandbox::SandboxConfig,
        _: &yori_sandbox::HostIdentity,
    ) -> Result<yori_sandbox::SandboxStatus, yori_sandbox::SandboxError> {
        unreachable!()
    }
    fn stop(&self) -> Result<yori_sandbox::SandboxStatus, yori_sandbox::SandboxError> {
        Ok(yori_sandbox::SandboxStatus::off())
    }
    fn reset(&self) -> Result<yori_sandbox::SandboxStatus, yori_sandbox::SandboxError> {
        unreachable!()
    }
    fn repair_base_image(&self) -> Result<yori_sandbox::SandboxStatus, yori_sandbox::SandboxError> {
        unreachable!()
    }
    fn clone_project(
        &self,
        _: &std::path::Path,
        _: &str,
        _: &yori_sandbox::CloneTarget,
    ) -> Result<yori_sandbox::CloneOutcome, yori_sandbox::SandboxError> {
        unreachable!()
    }
}

#[tokio::test]
async fn remove_mount_repairs_pending_legacy_mount_and_watchers_only_see_refreshed_restart_needed() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-watch-restart-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (yori_home, cfg_home, good) = (root.join("yori"), root.join("cfg"), root.join("good"));
    for d in [&yori_home, &cfg_home, &good] {
        std::fs::create_dir_all(d).unwrap();
    }
    let canon_good = std::fs::canonicalize(&good).unwrap();
    std::fs::write(
        cfg_home.join("sandbox.toml"),
        format!(
            "network = \"offline\"\ncpus = 6\n[[mounts]]\nhost_path = \"{}\"\nguest_name = \"good\"\n[[mounts]]\nhost_path = \"{}\"\nguest_name = \"gone\"\n",
            canon_good.display(),
            root.join("missing").display(),
        ),
    )
    .unwrap();
    let mut cfg =
        Config::new(Some(yori_home.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = yori_home.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let paths =
        yori_sandbox::SandboxPaths::for_daemon(yori_home.clone(), None, Some(cfg_home), Some(root.clone()), None);
    let sb_key = DeviceKey::generate().unwrap().public();
    let ep = yori_sandbox::SandboxEndpoint {
        public_key: sb_key.to_string(),
        fingerprint: sb_key.fingerprint().hex(),
        udp_addr: "127.0.0.1:41234".into(),
        network: Some(yori_sandbox::NetworkMode::Offline),
        pid: 77,
        effective_cpus: Some(6),
        effective_memory_mib: Some(4096),
        target_memory_mib: Some(4096),
        effective_mounts: Some(Vec::new()),
        effective_rosetta: Some(false),
        rosetta_warning: None,
        network_warning: None,
    };
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths.clone(),
        Box::new(HashCheckingProvider { paths, boot_hash: "initial-boot-hash".into(), ep }),
    ));
    daemon.sandbox.state.lock().unwrap().manager = Some(mgr);
    let mut rx = daemon.sandbox.changed.subscribe();
    let _ = rx.borrow_and_update();

    let reply = daemon.handle_remove_mount(1, "gone".into(), None).await.unwrap();
    let yori_proto::ServerMsg::Sandbox { reply: yori_proto::sandbox::Reply::State(state), .. } = reply else {
        panic!("expected State reply, got {reply:?}");
    };
    assert_eq!((state.config.mounts.len(), state.config.cpus, state.restart_needed), (1, 6, true));
    assert_eq!(state.config.mounts[0].guest_name, "good");
    assert!(rx.has_changed().unwrap(), "watcher must be notified once refreshed state commits");
    assert!(daemon.sandbox_snapshot().restart_needed);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn stalled_mount_probe_is_superseded_when_mounts_change_and_late_result_is_discarded() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-probe-supersede-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let mount_a = yori_sandbox::MountSpec::new(root.join("a"), "a".into());
    let mount_b = yori_sandbox::MountSpec::new(root.join("b"), "b".into());

    daemon.sandbox.state.lock().unwrap().config.mounts = vec![mount_a.clone()];
    let gen1 = daemon.begin_mount_probe_generation().expect("first probe generation starts");
    assert!(daemon.begin_mount_probe_generation().is_none(), "same mounts coalesce while in flight");

    // Owner removes mount_a and switches to mount_b while gen1 is still stalled: gen2 must supersede.
    daemon.sandbox.state.lock().unwrap().config.mounts = vec![mount_b.clone()];
    let gen2 = daemon.begin_mount_probe_generation().expect("changed mounts must supersede stalled probe");
    assert_ne!(gen1, gen2);
    let (changed_b, rerun_b) = daemon.apply_mount_probe_result(gen2, vec![mount_b.clone()], vec!["b ok".into()]);
    assert!((changed_b, rerun_b) == (true, false));

    // Late result from stalled gen1 must be discarded without overwriting mount_b diagnostics.
    let (changed_a, rerun_a) = daemon.apply_mount_probe_result(gen1, vec![mount_a], vec!["stale a".into()]);
    assert!((changed_a, rerun_a) == (false, false));
    assert_eq!(daemon.sandbox.state.lock().unwrap().mount_problems, vec!["b ok"]);

    // Bounded worker cap prevents unbounded thread spawning when MAX_CONCURRENT_MOUNT_PROBES are stalled.
    {
        let mut s = daemon.sandbox.state.lock().unwrap();
        s.mount_probe_in_flight = true;
        s.active_mount_probes = super::mount_probe::MAX_CONCURRENT_MOUNT_PROBES;
        s.config.mounts = vec![yori_sandbox::MountSpec::new(root.join("c"), "c".into())];
    }
    assert!(daemon.begin_mount_probe_generation().is_none(), "must respect MAX_CONCURRENT_MOUNT_PROBES cap");
    let _ = std::fs::remove_dir_all(&root);
}

struct StalledPreflightProvider(std::sync::Mutex<Option<std::sync::mpsc::Receiver<()>>>);
impl yori_sandbox::SandboxProvider for StalledPreflightProvider {
    fn recipe(&self) -> yori_sandbox::RecipeKind {
        yori_sandbox::RecipeKind::MacOsVirtualization
    }
    fn is_supported(&self) -> bool {
        true
    }
    fn status(&self) -> yori_sandbox::SandboxStatus {
        yori_sandbox::SandboxStatus::off()
    }
    fn preflight_start(&self, _: &yori_sandbox::SandboxConfig) -> Result<(), yori_sandbox::SandboxError> {
        if let Some(rx) = self.0.lock().unwrap().take() {
            let _ = rx.recv();
        }
        Ok(())
    }
    fn start(
        &self,
        _: &yori_sandbox::SandboxConfig,
        _: &yori_sandbox::HostIdentity,
    ) -> Result<yori_sandbox::SandboxStatus, yori_sandbox::SandboxError> {
        unreachable!()
    }
    fn stop(&self) -> Result<yori_sandbox::SandboxStatus, yori_sandbox::SandboxError> {
        Ok(yori_sandbox::SandboxStatus::off())
    }
    fn reset(&self) -> Result<yori_sandbox::SandboxStatus, yori_sandbox::SandboxError> {
        unreachable!()
    }
    fn repair_base_image(&self) -> Result<yori_sandbox::SandboxStatus, yori_sandbox::SandboxError> {
        unreachable!()
    }
    fn clone_project(
        &self,
        _: &std::path::Path,
        _: &str,
        _: &yori_sandbox::CloneTarget,
    ) -> Result<yori_sandbox::CloneOutcome, yori_sandbox::SandboxError> {
        unreachable!()
    }
}

#[tokio::test]
async fn preflight_start_within_times_out_on_stalled_provider_without_blocking_handover() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-preflight-bound-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let mut cfg = Config::new(Some(root.clone()), None, crate::version::info("test"), Launch::InProcess, Vec::new());
    cfg.places.home = root.clone();
    let daemon = Daemon::start(cfg).await.unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, None, None);
    let mgr = Arc::new(yori_sandbox::SandboxManager::with_provider(
        paths,
        Box::new(StalledPreflightProvider(std::sync::Mutex::new(Some(rx)))),
    ));
    let err = daemon
        .preflight_start_within(&mgr, &yori_sandbox::SandboxConfig::default(), std::time::Duration::from_millis(50))
        .await
        .expect_err("stalled preflight_start must time out cleanly");
    assert!(err.to_string().contains("timed out"), "unexpected error: {err}");
    assert!(daemon.check_sandbox_idle_for_handover().is_ok());
    let _ = tx.send(());
    let _ = std::fs::remove_dir_all(&root);
}
