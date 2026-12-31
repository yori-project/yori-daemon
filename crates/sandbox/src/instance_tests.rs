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
fn adopts_legacy_v02_instance_and_imports_config_without_deleting_legacy_toml() {
    let root = std::env::temp_dir().join(format!("yori-sb-mig-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let yori_home = root.join("yori-home");
    let app_home = root.join("app-home");
    let cfg_home = root.join("cfg-home");
    let legacy_inst = app_home.join("sandbox").join("default");
    fs::create_dir_all(&legacy_inst).unwrap();
    fs::create_dir_all(&cfg_home).unwrap();
    fs::write(legacy_inst.join("disk.img"), b"legacy-ext4").unwrap();
    fs::write(cfg_home.join("sandbox.toml"), "enabled = true\nnetwork = \"offline\"\ncpus = 6\n").unwrap();

    let paths = SandboxPaths {
        yori_home,
        legacy_app_home: Some(app_home),
        legacy_config_home: Some(cfg_home.clone()),
        user_home: Some(root.clone()),
        updater_dir: None,
    };
    let state = ensure_migrated_state(&paths, |_| false).unwrap();
    assert_eq!(state.active_generation, Some(1));
    assert_eq!(state.next_generation, 2);
    assert_eq!(state.legacy_dir, Some(legacy_inst));
    assert!(cfg_home.join("sandbox.toml").is_file(), "legacy sandbox.toml preserved for app visibility");
    let (imported, problems) = SandboxConfig::load(&paths.config_file());
    assert!(problems.is_empty());
    assert_eq!(imported.cpus, 6);
    assert_eq!(imported.resource_mode, crate::resources::ResourceMode::Manual);
    assert_eq!(imported.network, crate::config::NetworkMode::Offline);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn legacy_disk_without_config_fails_closed_to_offline() {
    let root = std::env::temp_dir().join(format!("yori-sb-mig-off-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let yori_home = root.join("yori-home");
    let app_home = root.join("app-home");
    let legacy_inst = app_home.join("sandbox").join("default");
    fs::create_dir_all(&legacy_inst).unwrap();
    fs::write(legacy_inst.join("disk.img"), b"legacy-ext4").unwrap();

    let paths = SandboxPaths {
        yori_home,
        legacy_app_home: Some(app_home),
        legacy_config_home: None,
        user_home: Some(root.clone()),
        updater_dir: None,
    };
    let state = ensure_migrated_state(&paths, |_| false).unwrap();
    assert_eq!(state.active_generation, Some(1));
    let (cfg, _) = SandboxConfig::load(&paths.config_file());
    assert_eq!(cfg.network, crate::config::NetworkMode::Offline);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn legacy_disk_with_config_omitting_network_migrates_fail_closed_to_offline() {
    let root = std::env::temp_dir().join(format!("yori-sb-mig-omit-net-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let yori_home = root.join("yori-home");
    let app_home = root.join("app-home");
    let cfg_home = root.join("cfg-home");
    let legacy_inst = app_home.join("sandbox").join("default");
    fs::create_dir_all(&legacy_inst).unwrap();
    fs::create_dir_all(&cfg_home).unwrap();
    fs::write(legacy_inst.join("disk.img"), b"legacy-ext4").unwrap();
    fs::write(cfg_home.join("sandbox.toml"), "cpus = 2\n").unwrap();

    let paths = SandboxPaths {
        yori_home,
        legacy_app_home: Some(app_home),
        legacy_config_home: Some(cfg_home),
        user_home: Some(root.clone()),
        updater_dir: None,
    };
    let _ = ensure_migrated_state(&paths, |_| false).unwrap();
    let (cfg, _) = SandboxConfig::load(&paths.config_file());
    assert_eq!(cfg.network, crate::config::NetworkMode::Offline);
    assert_eq!(cfg.cpus, 2);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn rejects_copied_active_json_pointing_at_foreign_legacy_dir() {
    let root = std::env::temp_dir().join(format!("yori-sb-foreign-leg-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let foreign = root.join("real-app/sandbox/default");
    fs::create_dir_all(&foreign).unwrap();
    fs::write(foreign.join("disk.img"), b"real-disk").unwrap();

    let scratch_paths = SandboxPaths::for_daemon(root.join("scratch-home"), None, None, Some(root.clone()), None);
    let state = ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        legacy_dir: Some(foreign),
        ..ActiveState::default()
    };
    state.save(&scratch_paths.active_state_file()).unwrap();

    let err = ensure_migrated_state(&scratch_paths, |_| false).expect_err("foreign legacy_dir must be rejected");
    assert!(matches!(err, SandboxError::Config(_)), "unexpected error: {err}");
    let _ = fs::remove_dir_all(&root);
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
