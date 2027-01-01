use super::*;
use crate::config::SandboxConfig;

#[test]
fn generation_counter_stays_monotonic_across_reset() {
    let mut s = ActiveState::default();
    assert_eq!(s.allocate_generation(), 1);
    assert_eq!(s.next_generation, 2);
    s.active_generation = None;
    assert_eq!(s.allocate_generation(), 2);
    assert_eq!(s.next_generation, 3);
}

#[test]
fn missing_active_json_with_orphaned_generation_requires_recovery() {
    let root = std::env::temp_dir().join(format!("yori-sb-orphan-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = SandboxPaths::for_daemon(root.join("yori-home"), None, None, Some(root.clone()), None);
    let gen1 = paths.generation_dir(1);
    fs::create_dir_all(&gen1).unwrap();
    fs::write(gen1.join("disk.img"), b"populated-disk").unwrap();

    let err = ensure_migrated_state(&paths, |_| false).expect_err("must not silently reuse gen-1");
    assert!(matches!(err, SandboxError::RecoveryRequired(_)), "unexpected error: {err}");
    assert_eq!(find_existing_generations(&paths.instance_root()), vec![1]);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn load_identity_rejects_mismatched_generation_and_enrolled_key() {
    let root = std::env::temp_dir().join(format!("yori-sb-gen-id-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = SandboxPaths::for_daemon(root.join("yori-home"), None, None, Some(root.clone()), None);
    let key = yori_net::DeviceKey::generate().unwrap().public();
    let other = yori_net::DeviceKey::generate().unwrap().public();
    let mut state = ActiveState::default();
    let g = state.allocate_generation();
    assert_eq!(g, 1);
    let id =
        PersistedSandboxIdentity { generation: 2, public_key: key.to_string(), fingerprint: key.fingerprint().hex() };
    state.save_identity(&paths, &id).unwrap();
    assert!(matches!(state.load_identity(&paths), IdentityLoad::Corrupt(_)));

    let matching = PersistedSandboxIdentity { generation: 1, ..id };
    state.save_identity(&paths, &matching).unwrap();
    state.enrolled_public_key = Some(other.to_string());
    assert!(matches!(state.load_identity(&paths), IdentityLoad::Corrupt(_)));

    state.enrolled_public_key = Some(key.to_string());
    assert!(matches!(state.load_identity(&paths), IdentityLoad::Valid(_)));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn load_config_for_mutation_fails_closed_to_offline_when_active_state_is_corrupt() {
    let root = std::env::temp_dir().join(format!("yori-sb-corrupt-meta-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = SandboxPaths::for_daemon(root.join("yori-home"), None, None, Some(root.clone()), None);
    fs::create_dir_all(paths.active_state_file().parent().unwrap()).unwrap();
    fs::write(paths.active_state_file(), b"{not valid json").unwrap();
    fs::write(paths.config_file(), "enabled = true\n").unwrap();

    let mgr = crate::SandboxManager::for_host(paths);
    let cfg = mgr.load_config_for_mutation().expect("valid config with corrupt metadata");
    assert_eq!(cfg.network, crate::NetworkMode::Offline);
    let (fast_cfg, problems) = mgr.load_config_fast();
    assert_eq!(fast_cfg.network, crate::NetworkMode::Offline);
    assert!(!problems.is_empty());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn wipe_stopped_generation_refuses_missing_metadata_when_specific_generation_expected() {
    let root = std::env::temp_dir().join(format!("yori-sb-wipe-fence-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = SandboxPaths::for_daemon(root.join("yori-home"), None, None, Some(root.clone()), None);
    let gen2 = paths.generation_dir(2);
    fs::create_dir_all(&gen2).unwrap();
    fs::write(gen2.join("disk.img"), b"keep-me").unwrap();

    let mgr = crate::SandboxManager::for_host(paths);
    let err = mgr.wipe_stopped_generation(Some(1)).expect_err("must not sweep gen-2 when gen-1 was confirmed");
    assert!(err.to_string().contains("disappeared"), "unexpected error: {err}");
    assert!(gen2.join("disk.img").exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn adopted_legacy_generation_with_missing_disk_requires_recovery() {
    let root = std::env::temp_dir().join(format!("yori-sb-legacy-missing-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let legacy = root.join("legacy/sandbox/default");
    fs::create_dir_all(&legacy).unwrap();
    let paths =
        SandboxPaths::for_daemon(root.join("yori-home"), Some(root.join("legacy")), None, Some(root.clone()), None);
    let mut state = ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        legacy_dir: Some(legacy),
        enrolled_public_key: None,
        ..ActiveState::default()
    };
    let err = state.prepare_starting_generation(&paths).expect_err("missing legacy disk must require recovery");
    assert!(matches!(err, SandboxError::RecoveryRequired(_)), "unexpected error: {err}");
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn unreadable_legacy_dir_fails_migration_before_writing_internet_config() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let root = std::env::temp_dir().join(format!("yori-sb-unreadable-leg-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let yori_home = root.join("yori-home");
    let app_home = root.join("app-home");
    let cfg_home = root.join("cfg-home");
    let legacy_inst = app_home.join("sandbox").join("default");
    fs::create_dir_all(&legacy_inst).unwrap();
    fs::create_dir_all(&cfg_home).unwrap();
    fs::write(legacy_inst.join("disk.img"), b"legacy-ext4").unwrap();
    fs::write(cfg_home.join("sandbox.toml"), "cpus = 2\n").unwrap();

    fs::set_permissions(&legacy_inst, fs::Permissions::from_mode(0o000)).unwrap();
    let paths = SandboxPaths {
        yori_home,
        legacy_app_home: Some(app_home),
        legacy_config_home: Some(cfg_home),
        user_home: Some(root.clone()),
        updater_dir: None,
    };
    let err = ensure_migrated_state(&paths, |_| false).expect_err("unreadable legacy dir must fail closed");
    assert!(matches!(err, SandboxError::Io(_)), "unexpected error: {err}");
    assert!(!paths.config_file().exists(), "must not persist internet config before inspecting legacy disk");

    fs::set_permissions(&legacy_inst, fs::Permissions::from_mode(0o700)).unwrap();
    let state = ensure_migrated_state(&paths, |_| false).expect("migration succeeds once readable");
    assert_eq!(state.active_generation, Some(1));
    let (cfg, _) = SandboxConfig::load(&paths.config_file());
    assert_eq!(cfg.network, crate::config::NetworkMode::Offline);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn legacy_identity_without_disk_still_migrates_and_requires_recovery() {
    let root = std::env::temp_dir().join(format!("yori-sb-leg-id-only-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let app_home = root.join("app-home");
    let legacy_inst = app_home.join("sandbox").join("default");
    fs::create_dir_all(&legacy_inst).unwrap();
    let key = yori_net::DeviceKey::generate().unwrap().public();
    let id =
        PersistedSandboxIdentity { generation: 1, public_key: key.to_string(), fingerprint: key.fingerprint().hex() };
    save_persisted_identity_at(&legacy_inst.join("state.json"), &id).unwrap();

    let paths = SandboxPaths::for_daemon(root.join("yori-home"), Some(app_home), None, Some(root.clone()), None);
    let mut state = ensure_migrated_state(&paths, |_| false).expect("legacy identity must trigger adoption");
    assert_eq!(state.legacy_dir, Some(legacy_inst));
    assert!(matches!(state.load_identity(&paths), IdentityLoad::Valid(v) if v.public_key == key.to_string()));
    let (cfg, _) = SandboxConfig::load(&paths.config_file());
    assert_eq!(cfg.network, crate::config::NetworkMode::Offline);
    assert!(matches!(state.prepare_starting_generation(&paths), Err(SandboxError::RecoveryRequired(_))));
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn scratch_home_rejects_symlinked_legacy_sandbox_pointing_into_real_user_app_home() {
    let root = std::env::temp_dir().join(format!("yori-sb-sym-scratch-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let user_home = root.join("home");
    let real_default = user_home.join("Library/Application Support/Yori/sandbox/default");
    let fake_app = root.join("fake-app");
    fs::create_dir_all(&real_default).unwrap();
    fs::write(real_default.join("disk.img"), b"real-disk").unwrap();
    fs::create_dir_all(fake_app.join("sandbox")).unwrap();
    std::os::unix::fs::symlink(&real_default, fake_app.join("sandbox/default")).unwrap();

    let paths =
        SandboxPaths::for_daemon(root.join("scratch-yori"), Some(fake_app), None, Some(user_home.clone()), None);
    let err = ensure_migrated_state(&paths, |_| false).expect_err("must reject symlink into real Yori app folder");
    assert!(matches!(err, SandboxError::Config(_)), "unexpected error: {err}");

    let fake_app2 = root.join("fake-app-seed");
    let leg2 = fake_app2.join("sandbox/default");
    fs::create_dir_all(&leg2).unwrap();
    fs::write(leg2.join("disk.img"), b"scratch-disk").unwrap();
    let real_seed = real_default.join("seed");
    fs::create_dir_all(&real_seed).unwrap();
    std::os::unix::fs::symlink(&real_seed, leg2.join("seed")).unwrap();
    let paths2 = SandboxPaths::for_daemon(root.join("scratch-yori-2"), Some(fake_app2), None, Some(user_home), None);
    let err2 = ensure_migrated_state(&paths2, |_| false).expect_err("must reject symlinked legacy seed dir");
    assert!(matches!(err2, SandboxError::Config(_)), "unexpected error: {err2}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn malformed_legacy_config_fails_retryably_without_overwriting_destination() {
    let root = std::env::temp_dir().join(format!("yori-sb-bad-leg-cfg-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let cfg_home = root.join("cfg-home");
    fs::create_dir_all(&cfg_home).unwrap();
    fs::write(cfg_home.join("sandbox.toml"), "cpus = [bad toml\n").unwrap();
    let paths =
        SandboxPaths::for_daemon(root.join("yori-home"), None, Some(cfg_home.clone()), Some(root.clone()), None);

    let err = ensure_migrated_state(&paths, |_| false).expect_err("malformed legacy config must fail migration");
    assert!(matches!(err, SandboxError::Config(_)), "unexpected error: {err}");
    assert!(!paths.config_file().exists(), "must not save fallback defaults over destination");
    let mgr = crate::SandboxManager::for_host(paths.clone());
    assert!(mgr.load_config_for_mutation().is_err(), "partial mutation must not bypass failed legacy import");

    fs::write(cfg_home.join("sandbox.toml"), "cpus = 6\nnetwork = \"offline\"\n").unwrap();
    let cfg = mgr.load_config_for_mutation().expect("partial mutation imports repaired legacy config first");
    assert_eq!(cfg.cpus, 6);
    assert_eq!(cfg.network, crate::config::NetworkMode::Offline);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn inspect_active_state_is_readonly_and_discovers_live_legacy_despite_malformed_config() {
    let root = std::env::temp_dir().join(format!("yori-sb-ro-leg-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (app_home, cfg_home) = (root.join("app-home"), root.join("cfg-home"));
    let legacy_inst = app_home.join("sandbox/default");
    fs::create_dir_all(&legacy_inst).unwrap();
    fs::create_dir_all(&cfg_home).unwrap();
    fs::write(legacy_inst.join("disk.img"), b"legacy-disk").unwrap();
    fs::write(cfg_home.join("sandbox.toml"), "visibility = \"bad\"\n").unwrap();
    let paths = SandboxPaths::for_daemon(
        root.join("yori-home"),
        Some(app_home),
        Some(cfg_home.clone()),
        Some(root.clone()),
        None,
    );

    // Read-only inspection discovers the live legacy instance without writing files.
    let inspected = inspect_active_state(&paths, |_| true).expect("must discover live legacy VM despite bad config");
    assert_eq!(inspected.legacy_dir, Some(legacy_inst.clone()));
    assert!(!paths.active_state_file().exists() && !paths.config_file().exists());

    // Even if Stop persists active.json, ensure_migrated_state still blocks until legacy config is repaired.
    inspected.save(&paths.active_state_file()).unwrap();
    assert!(ensure_migrated_state(&paths, |_| false).is_err());
    assert!(!paths.config_file().exists());

    fs::write(cfg_home.join("sandbox.toml"), "network = \"offline\"\ncpus = 3\n").unwrap();
    let migrated = ensure_migrated_state(&paths, |_| false).expect("retry imports repaired config");
    assert_eq!(migrated.legacy_dir, Some(legacy_inst));
    let (cfg, _) = SandboxConfig::load(&paths.config_file());
    assert_eq!((cfg.network, cfg.cpus), (crate::config::NetworkMode::Offline, 3));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn check_existing_disk_size_rejects_shrink_without_mutating_disk() {
    let root = std::env::temp_dir().join(format!("yori-sb-shrink-pre-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let disk = root.join("disk.img");
    let f = fs::File::create(&disk).unwrap();
    f.set_len(16 * 1024 * 1024 * 1024).unwrap();
    let err = crate::image::check_existing_disk_size(&disk, 8).expect_err("shrinking 16 GiB to 8 GiB must fail");
    assert!(err.to_string().contains("cannot shrink"), "unexpected error: {err}");
    assert!(crate::image::check_existing_disk_size(&disk, 16).is_ok());
    assert!(crate::image::check_existing_disk_size(&disk, 32).is_ok());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn stale_wipe_mismatch_preserves_newer_generation_state_and_intent() {
    let root = std::env::temp_dir().join(format!("yori-sb-stale-wipe-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = SandboxPaths::for_daemon(root.join("yori-home"), None, None, Some(root.clone()), None);
    let gen2 = paths.generation_dir(2);
    fs::create_dir_all(&gen2).unwrap();
    fs::write(gen2.join("disk.img"), b"gen2-disk").unwrap();
    let expected_state = ActiveState {
        active_generation: Some(2),
        next_generation: 3,
        intent: Some(LifecycleIntent::Starting { generation: 2, fresh_generation: true }),
        ..Default::default()
    };
    expected_state.save(&paths.active_state_file()).unwrap();

    let mgr = crate::SandboxManager::for_host(paths.clone());
    let err = mgr.wipe_stopped_generation(Some(1)).expect_err("stale gen-1 wipe must fail");
    assert!(err.to_string().contains("generation changed"), "unexpected error: {err}");
    assert_eq!(ActiveState::load(&paths.active_state_file()).unwrap(), Some(expected_state));
    assert!(gen2.join("disk.img").is_file());
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn unreadable_instance_root_propagates_error_instead_of_assuming_no_disks() {
    use std::os::unix::fs::PermissionsExt;
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let root = std::env::temp_dir().join(format!("yori-sb-unreadable-inst-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = SandboxPaths::for_daemon(root.join("yori-home"), None, None, Some(root.clone()), None);
    let gen4 = paths.generation_dir(4);
    fs::create_dir_all(&gen4).unwrap();
    fs::write(gen4.join("disk.img"), b"disk-4").unwrap();
    fs::set_permissions(paths.instance_root(), fs::Permissions::from_mode(0o111)).unwrap();

    let mgr = crate::SandboxManager::for_host(paths.clone());
    assert!(matches!(mgr.inspect_active_state(), Err(SandboxError::Io(_))));
    assert!(matches!(mgr.active_state(), Err(SandboxError::Io(_))));
    assert!(matches!(mgr.load_config_for_mutation(), Err(SandboxError::Io(_))));
    assert_eq!(mgr.load_config_fast().0.network, crate::config::NetworkMode::Offline);

    fs::set_permissions(paths.instance_root(), fs::Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(mgr.inspect_active_state(), Err(SandboxError::RecoveryRequired(_))));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn legacy_dir_without_active_generation_is_rejected_on_load_and_hides_active_dir() {
    let root = std::env::temp_dir().join(format!("yori-sb-legacy-nogen-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let legacy_dir = root.join("app/sandbox/default");
    fs::create_dir_all(&legacy_dir).unwrap();
    let paths = SandboxPaths::for_daemon(root.join("yori"), Some(root.join("app")), None, Some(root.clone()), None);
    let bad = ActiveState { active_generation: None, legacy_dir: Some(legacy_dir), ..Default::default() };
    assert!(bad.active_dir(&paths).is_none(), "active_dir must not resolve legacy_dir without active_generation");
    let active_path = paths.active_state_file();
    assert!(bad.save(&active_path).is_err(), "save must reject legacy_dir without active_generation");
    fs::create_dir_all(active_path.parent().unwrap()).unwrap();
    fs::write(&active_path, serde_json::to_vec_pretty(&bad).unwrap()).unwrap();
    assert!(
        matches!(ActiveState::load(&active_path), Err(SandboxError::RecoveryRequired(_))),
        "active.json with legacy_dir and active_generation=None must require recovery"
    );

    // Wiping when active_generation == next_generation and gen-4 is missing must still advance next_generation >= 5.
    let stale_counter = ActiveState { active_generation: Some(4), next_generation: 4, ..Default::default() };
    stale_counter.save(&active_path).unwrap();
    let mgr = crate::SandboxManager::for_host(paths);
    mgr.wipe_stopped_generation(Some(4)).unwrap();
    let after = ActiveState::load(&active_path).unwrap().unwrap();
    assert_eq!(after.active_generation, None);
    assert!(after.next_generation >= 5, "reset floor must advance past recorded active_generation");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn overlong_control_socket_path_is_rejected_before_launch() {
    let long_home = PathBuf::from(format!("/tmp/{}", "a".repeat(80)));
    let paths = SandboxPaths::for_daemon(long_home, None, None, None, None);
    let state = ActiveState::default();
    let err = crate::macos_runtime::validate_prospective_control_socket(&paths, &state)
        .expect_err("control socket path over 103 bytes must fail preflight");
    assert!(err.to_string().contains("103 bytes"), "unexpected error: {err}");

    let short_paths = SandboxPaths::for_daemon(PathBuf::from("/tmp/yori-s"), None, None, None, None);
    assert!(crate::macos_runtime::validate_prospective_control_socket(&short_paths, &state).is_ok());
}

#[test]
fn load_rejects_exhausted_u64_max_counters() {
    let root = std::env::temp_dir().join(format!("yori-sb-u64max-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let path = root.join("active.json");
    let cases = [
        ActiveState { active_generation: Some(0), ..Default::default() },
        ActiveState { next_generation: u64::MAX, ..Default::default() },
        ActiveState { next_operation_id: u64::MAX, ..Default::default() },
        ActiveState {
            last_operation: Some(OperationOutcome {
                id: u64::MAX,
                action: OperationKind::Start,
                ok: true,
                error: None,
            }),
            ..Default::default()
        },
    ];
    let valid = ActiveState { active_generation: Some(1), next_generation: 2, ..Default::default() };
    valid.save(&path).unwrap();
    for state in cases {
        assert!(state.save(&path).is_err(), "save must reject invalid/exhausted counters");
        assert_eq!(ActiveState::load(&path).unwrap().unwrap().next_generation, 2, "must not overwrite valid state");
        fs::write(&path, serde_json::to_vec_pretty(&state).unwrap()).unwrap();
        let err = ActiveState::load(&path).expect_err("u64::MAX counter must fail with RecoveryRequired");
        assert!(matches!(err, SandboxError::RecoveryRequired(_)), "unexpected error: {err:?}");
        valid.save(&path).unwrap();
    }
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn active_state_load_rejects_fifo_and_oversized_and_atomic_write_is_exclusive() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = std::env::temp_dir().join(format!("yori-sb-active-bound-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let fifo = root.join("active.json");
    let c_fifo = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
    assert!(matches!(ActiveState::load(&fifo), Err(SandboxError::Config(m)) if m.contains("regular file")));

    let big = root.join("big-active.json");
    fs::write(&big, vec![b' '; 70 * 1024]).unwrap();
    assert!(matches!(ActiveState::load(&big), Err(SandboxError::Config(m)) if m.contains("exceeds")));

    // Pre-existing sibling symlink at colliding temp paths must never be followed or truncated.
    let victim = root.join("victim.txt");
    fs::write(&victim, b"untouched").unwrap();
    let target = root.join("state.json");
    let pid = std::process::id();
    for seq in 0..8 {
        let _ = std::os::unix::fs::symlink(&victim, target.with_extension(format!("tmp.{pid}.{seq}")));
    }
    atomic_write_private(&target, b"{\"ok\":true}").unwrap();
    assert_eq!(fs::read(&victim).unwrap(), b"untouched");
    assert_eq!(fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o600);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn preserved_older_generation_below_floor_allows_fresh_start_after_scoped_reset() {
    let root = std::env::temp_dir().join(format!("yori-sb-preserved-start-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = SandboxPaths::for_daemon(root.join("yori"), Some(root.join("app")), None, Some(root.clone()), None);
    let gen1 = paths.generation_dir(1);
    fs::create_dir_all(&gen1).unwrap();
    fs::write(gen1.join("disk.img"), b"preserved-gen1").unwrap();
    // After a scoped reset of gen-2, active_generation is None and next_generation is 3.
    let mut state = ActiveState { active_generation: None, next_generation: 3, ..Default::default() };
    state.save(&paths.active_state_file()).unwrap();

    assert!(try_stale_orphan_generations(&state, &paths).unwrap().is_empty());
    validate_startable_state(&state, &paths).expect("preserved gen-1 below next_generation=3 must not block Start");

    // A preserved generation below next_generation that STILL holds vm.lock MUST block Start!
    let gen2 = paths.generation_dir(2);
    fs::create_dir_all(&gen2).unwrap();
    let held_lock = crate::macos_locks::acquire_vm_lock_nonblocking_in(&gen2).unwrap();
    assert!(matches!(validate_startable_state(&state, &paths), Err(SandboxError::RecoveryRequired(_))));
    drop(held_lock);
    validate_startable_state(&state, &paths).expect("stopped preserved gen-2 below next_generation=3 allows Start");

    // A live legacy instance holding vm.lock also blocks starting a native generation.
    let legacy_dir = paths.legacy_instance_dir().unwrap();
    fs::create_dir_all(&legacy_dir).unwrap();
    let legacy_lock = crate::macos_locks::acquire_vm_lock_nonblocking_in(&legacy_dir).unwrap();
    assert!(matches!(validate_startable_state(&state, &paths), Err(SandboxError::RecoveryRequired(_))));
    drop(legacy_lock);
    validate_startable_state(&state, &paths).expect("stopped legacy dir allows native Start");

    let (new_gen, new_dir) = state.prepare_starting_generation(&paths).unwrap();
    assert_eq!(new_gen, 3);
    assert_eq!(new_dir, paths.generation_dir(3));
    assert!(gen1.join("disk.img").is_file(), "fresh start must preserve gen-1");

    // A generation at or above next_generation is still flagged as stale metadata.
    fs::create_dir_all(paths.generation_dir(4)).unwrap();
    let stale = ActiveState { active_generation: None, next_generation: 4, ..Default::default() };
    assert_eq!(try_stale_orphan_generations(&stale, &paths).unwrap(), vec![4]);
    assert!(matches!(validate_startable_state(&stale, &paths), Err(SandboxError::RecoveryRequired(_))));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn save_bounds_huge_operation_errors_and_refuses_oversized_active_json() {
    let root = std::env::temp_dir().join(format!("yori-sb-save-bound-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let path = root.join("active.json");
    let huge_err = "x".repeat(70 * 1024);
    let state = ActiveState {
        active_generation: Some(2),
        next_generation: 3,
        last_operation: Some(OperationOutcome {
            id: 7,
            action: OperationKind::Start,
            ok: false,
            error: Some(huge_err),
        }),
        ..Default::default()
    };
    state.save(&path).expect("huge operation error must truncate cleanly on save");
    let reloaded = ActiveState::load(&path).expect("saved active.json must remain readable").unwrap();
    let saved_err = reloaded.last_operation.unwrap().error.unwrap();
    assert!(saved_err.len() <= MAX_OPERATION_ERROR_BYTES && saved_err.ends_with('…'));

    // Non-truncatable oversized payload must fail BEFORE overwriting previous valid active.json.
    let bloated = ActiveState {
        active_generation: Some(2),
        next_generation: 3,
        intent: Some(LifecycleIntent::Resetting {
            generation: 2,
            public_key: None,
            extra_public_keys: vec!["k".repeat(1024); 80],
            sweep_generations: Vec::new(),
            sweep_identities: Vec::new(),
            orphan_only: false,
            sweep_legacy: None,
            active_disk_verified: false,
            active_target: None,
        }),
        ..Default::default()
    };
    assert!(bloated.save(&path).is_err(), "oversized active.json must fail before replacing previous state");
    assert_eq!(ActiveState::load(&path).unwrap().unwrap().last_operation.unwrap().id, 7);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn wipe_rejects_exhausted_generation_floor_before_persisting_or_deleting() {
    let root = std::env::temp_dir().join(format!("yori-sb-exhausted-floor-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = SandboxPaths::for_daemon(root.join("yori"), None, None, Some(root.clone()), None);
    let extreme_gen = u64::MAX - 1;
    let gen1 = paths.generation_dir(1);
    let extreme = paths.generation_dir(extreme_gen);
    fs::create_dir_all(&gen1).unwrap();
    fs::create_dir_all(&extreme).unwrap();
    fs::write(gen1.join("disk.img"), b"disk-1").unwrap();
    fs::write(extreme.join("disk.img"), b"disk-extreme").unwrap();
    let active = ActiveState { active_generation: Some(1), next_generation: 2, ..Default::default() };
    active.save(&paths.active_state_file()).unwrap();
    let mgr = crate::SandboxManager::for_host(paths.clone());

    let err = mgr.wipe_stopped_generation(Some(1)).expect_err("u64::MAX floor must fail before wiping");
    assert!(matches!(err, SandboxError::RecoveryRequired(_)), "unexpected error: {err:?}");
    let reloaded = ActiveState::load(&paths.active_state_file()).unwrap().unwrap();
    assert_eq!(reloaded.next_generation, 2, "must not persist unreadable u64::MAX next_generation");
    assert!(gen1.join("disk.img").exists(), "must not delete gen-1 disk on exhausted floor");
    assert!(extreme.join("disk.img").exists(), "must not delete extreme generation disk");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn wipe_revalidates_pinned_legacy_identity_under_lock_before_deleting() {
    let root = std::env::temp_dir().join(format!("yori-sb-wipe-reval-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = SandboxPaths::for_daemon(root.join("yori"), Some(root.join("app")), None, Some(root.clone()), None);
    let (gen1, legacy_dir) = (paths.generation_dir(1), paths.legacy_instance_dir().unwrap());
    fs::create_dir_all(&gen1).unwrap();
    fs::create_dir_all(&legacy_dir).unwrap();
    let orig_key = yori_net::DeviceKey::generate().unwrap().public();
    let repl_key = yori_net::DeviceKey::generate().unwrap().public();
    let native_key = yori_net::DeviceKey::generate().unwrap().public();
    save_persisted_identity_at(
        &gen1.join("identity.json"),
        &PersistedSandboxIdentity {
            generation: 1,
            public_key: native_key.to_string(),
            fingerprint: native_key.fingerprint().hex(),
        },
    )
    .unwrap();
    fs::write(gen1.join("disk.img"), b"native").unwrap();
    // Simulate legacy disk replaced with a different identity AFTER Resetting intent was persisted.
    save_persisted_identity_at(
        &legacy_dir.join("state.json"),
        &PersistedSandboxIdentity {
            generation: 1,
            public_key: repl_key.to_string(),
            fingerprint: repl_key.fingerprint().hex(),
        },
    )
    .unwrap();
    fs::write(legacy_dir.join("disk.img"), b"replacement-legacy").unwrap();
    let active = ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        intent: Some(LifecycleIntent::Resetting {
            generation: 1,
            public_key: Some(native_key.to_string()),
            extra_public_keys: vec![orig_key.to_string()],
            sweep_generations: Vec::new(),
            sweep_identities: Vec::new(),
            orphan_only: false,
            sweep_legacy: Some(crate::SweptLegacyTarget {
                dir: legacy_dir.clone(),
                public_key: Some(orig_key.to_string()),
            }),
            active_disk_verified: true,
            active_target: None,
        }),
        ..Default::default()
    };
    active.save(&paths.active_state_file()).unwrap();
    let mgr = crate::SandboxManager::for_host(paths);

    let err = mgr.wipe_stopped_generation(Some(1)).expect_err("changed legacy identity must abort wipe");
    assert!(matches!(err, SandboxError::RecoveryRequired(_)), "unexpected error: {err:?}");
    assert!(legacy_dir.join("disk.img").exists(), "replacement legacy disk must NOT be deleted");
    let _ = fs::remove_dir_all(&root);
}
