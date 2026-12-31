use super::*;
use crate::config::SandboxConfig;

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
fn completed_migration_never_reimports_obsolete_legacy_config_when_config_deleted() {
    let root = std::env::temp_dir().join(format!("yori-sb-no-reimport-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (yori_home, app_home, cfg_home, proj) =
        (root.join("yori-home"), root.join("app-home"), root.join("cfg-home"), root.join("proj"));
    let legacy_inst = app_home.join("sandbox/default");
    for d in [&legacy_inst, &cfg_home, &proj] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(legacy_inst.join("disk.img"), b"legacy-disk").unwrap();
    fs::write(
        cfg_home.join("sandbox.toml"),
        format!("network = \"full\"\n[[mounts]]\nhost_path = \"{}\"\nguest_name = \"proj\"\n", proj.display()),
    )
    .unwrap();

    let paths = SandboxPaths::for_daemon(yori_home, Some(app_home), Some(cfg_home), Some(root.clone()), None);
    let mgr = crate::SandboxManager::for_host(paths.clone());
    let state = mgr.active_state().unwrap();
    assert!(!state.legacy_config_pending);
    assert_eq!(mgr.load_config_fast().0.network, crate::config::NetworkMode::Full);

    // Owner later hardens to offline, removes mounts, and config.toml is deleted.
    fs::remove_file(paths.config_file()).unwrap();
    let after = mgr.active_state().unwrap();
    assert!(!after.legacy_config_pending);
    assert!(!paths.config_file().exists(), "obsolete legacy sandbox.toml must NOT be re-imported");
    let cfg = mgr.load_config_for_mutation().unwrap();
    assert_eq!(cfg.network, crate::config::NetworkMode::Offline);
    assert!(cfg.mounts.is_empty());
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn locate_helper_skips_non_executable_files_and_rejects_non_executable_only_candidate() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("yori-sb-helper-exec-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let updater = root.join("updater");
    let yori_home = root.join("yori");
    let home_bin = yori_home.join("bin");
    fs::create_dir_all(&updater).unwrap();
    fs::create_dir_all(&home_bin).unwrap();

    let non_exec = updater.join("yori-vm");
    fs::write(&non_exec, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&non_exec, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(
        crate::macos_helper::locate_helper_for(Some(&updater), &yori_home).is_err(),
        "non-executable helper must be rejected"
    );

    let exec = home_bin.join("yori-vm");
    fs::write(&exec, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&exec, fs::Permissions::from_mode(0o755)).unwrap();
    let found = crate::macos_helper::locate_helper_for(Some(&updater), &yori_home).unwrap();
    assert_eq!(found, exec, "must skip non-executable candidate and pick executable helper");
    let _ = fs::remove_dir_all(&root);
}
