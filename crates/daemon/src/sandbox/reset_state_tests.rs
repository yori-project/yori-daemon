//! Unit tests for durable reset-scope reservation, missing-metadata orphan
//! sweeps, and preserving unpersisted operation failures across refreshes.

use crate::{Config, Daemon, Launch};
use std::sync::Arc;
use yori_net::DeviceKey;
use yori_net::trust::Gives;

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

#[tokio::test]
async fn fenced_reset_reservation_persists_narrow_scope_before_crash_recovery() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-res-narrow-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, Some(root.clone()), None);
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
    // Prior failed unconditional reset left broad sweep_generations=[2] & extra_public_keys=[key2].
    let active = yori_sandbox::ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        enrolled_public_key: Some(key1.to_string()),
        intent: Some(yori_sandbox::LifecycleIntent::Resetting {
            generation: 1,
            public_key: Some(key1.to_string()),
            extra_public_keys: vec![key2.to_string()],
            sweep_generations: vec![2],
            orphan_only: false,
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

    // Reserve a fenced retry for gen 1, then simulate crash BEFORE do_sandbox_reset runs!
    let _op_id =
        daemon.reserve_and_persist_operation(&mgr, yori_sandbox::OperationKind::ResetDisk, Some(1)).await.unwrap();
    daemon.recover_sandbox_intent(&mgr).await;

    assert!(!paths.generation_dir(1).exists(), "confirmed gen-1 must be wiped by crash recovery");
    assert!(paths.generation_dir(2).join("disk.img").is_file(), "unconfirmed gen-2 must survive crash recovery");
    assert!(daemon.store(|t| t.machine(&key1).is_none()).unwrap(), "gen-1 trust must be removed");
    assert!(daemon.store(|t| t.machine(&key2).is_some()).unwrap(), "unconfirmed gen-2 trust must survive");
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn missing_metadata_orphan_reset_clears_all_generations_from_reservation_to_wipe() {
    let root = std::env::temp_dir().join(format!("yori-daemon-sb-orphan-full-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let paths = yori_sandbox::SandboxPaths::for_daemon(root.clone(), None, None, Some(root.clone()), None);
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
        daemon.reserve_and_persist_operation(&mgr, yori_sandbox::OperationKind::ResetDisk, Some(0)).await.is_err(),
        "scoped Some(0) reset must refuse missing-metadata multi-generation sweep without --all-generations"
    );
    assert!(paths.generation_dir(1).exists() && paths.generation_dir(2).exists());
    let op_id = daemon.reserve_and_persist_operation(&mgr, yori_sandbox::OperationKind::ResetDisk, None).await.unwrap();
    daemon.do_sandbox_reset(op_id, None).await.unwrap();

    assert!(!paths.generation_dir(1).exists(), "orphan gen-1 must be removed");
    assert!(!paths.generation_dir(2).exists(), "orphan gen-2 must be removed");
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
            orphan_only: true,
        }),
        ..Default::default()
    };
    conflicting.save(&paths.active_state_file()).unwrap();
    let mgr = yori_sandbox::SandboxManager::with_provider(paths, Box::new(StubSupportedProvider));
    assert!(!super::reset_state::reset_generation_matches(&conflicting, Some(0)));
    assert!(super::reset_state::plan_reset_intent(&mgr, Some(0)).is_err());
    assert!(super::reset_state::plan_reset_intent(&mgr, Some(2)).is_err());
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
        s.host_grant_warning_key = Some(sb_key);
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
            restart_needed: false,
            spawned_new: false,
        },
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

    let mut plan = super::reset_state::plan_reset_intent(&mgr, None).unwrap();
    daemon.augment_reset_plan_with_sandbox_machines(&mut plan).await.unwrap();
    assert!(plan.preserved_keys.is_empty() && !plan.preserved_has_unidentified);
    let committed = plan.state_to_commit.unwrap();
    assert!(matches!(
        committed.intent,
        Some(yori_sandbox::LifecycleIntent::Resetting { ref sweep_generations, .. }) if sweep_generations.contains(&1)
    ));

    // Concurrent reset with mismatched scope (scoped Some(2) running, new request None) must return busy.
    {
        let mut s = daemon.sandbox.state.lock().unwrap();
        s.active = active;
        s.active.active_operation = Some((42, yori_sandbox::OperationKind::ResetDisk));
        s.active_reset_scope = Some(Some(2));
    }
    assert!(daemon.duplicate_or_busy_action(1, yori_sandbox::OperationKind::ResetDisk, Some(2)).is_ok());
    assert!(daemon.duplicate_or_busy_action(2, yori_sandbox::OperationKind::ResetDisk, None).is_err());
    {
        let mut s = daemon.sandbox.state.lock().unwrap();
        s.active.active_operation = Some((43, yori_sandbox::OperationKind::Stop));
        s.active_reset_scope = None;
    }
    assert!(daemon.duplicate_or_busy_action(3, yori_sandbox::OperationKind::Stop, Some(2)).is_ok());
    assert!(daemon.duplicate_or_busy_action(4, yori_sandbox::OperationKind::Stop, Some(1)).is_err());
    let _ = std::fs::remove_dir_all(&root);
}
