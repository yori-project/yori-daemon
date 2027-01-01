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

    let paths = SandboxPaths::for_daemon(yori_home, Some(app_home), Some(cfg_home.clone()), Some(root.clone()), None);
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

    let paths = SandboxPaths::for_daemon(yori_home, Some(app_home), None, Some(root.clone()), None);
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

    let paths = SandboxPaths::for_daemon(yori_home, Some(app_home), Some(cfg_home), Some(root.clone()), None);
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
    let canon_proj = fs::canonicalize(&proj).unwrap();
    fs::write(
        cfg_home.join("sandbox.toml"),
        format!("network = \"full\"\n[[mounts]]\nhost_path = \"{}\"\nguest_name = \"proj\"\n", canon_proj.display()),
    )
    .unwrap();

    let paths = SandboxPaths::for_daemon(yori_home, Some(app_home), Some(cfg_home), Some(root.clone()), None);
    let mgr = crate::SandboxManager::for_host(paths.clone());
    let state = mgr.active_state().unwrap();
    assert!(!state.legacy_config_pending);
    let imported = mgr.load_config_fast().0;
    assert_eq!(imported.network, crate::config::NetworkMode::Full);
    assert!(imported.validate_pinned_mounts(&paths).is_ok(), "migrated legacy mount must be pinned");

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

    // Helper bundled beside the running executable must take precedence over updater_dir.
    let exe_dir = root.join("exe");
    fs::create_dir_all(&exe_dir).unwrap();
    let exe_helper = exe_dir.join("yori-vm");
    fs::write(&exe_helper, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&exe_helper, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(&non_exec, fs::Permissions::from_mode(0o755)).unwrap();
    let preferred = crate::macos_helper::locate_helper_in_order(Some(&exe_dir), Some(&updater), &yori_home).unwrap();
    assert_eq!(preferred, exe_helper, "running executable's sibling helper must win over updater_dir");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn prepare_launch_files_checks_host_key_compat_before_growing_disk() {
    let root = std::env::temp_dir().join(format!("yori-sb-compat-before-grow-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = SandboxPaths::for_daemon(root.join("yori"), None, None, Some(root.clone()), None);
    let gen1 = paths.generation_dir(1);
    let seed_dir = SandboxPaths::seed_dir_in(&gen1);
    fs::create_dir_all(&seed_dir).unwrap();
    let disk = SandboxPaths::disk_image_in(&gen1);
    let f = fs::File::create(&disk).unwrap();
    f.set_len(2 * 1024 * 1024 * 1024).unwrap();
    drop(f);
    let old_host = yori_net::DeviceKey::generate().unwrap().public().to_string();
    let new_host = yori_net::DeviceKey::generate().unwrap().public().to_string();
    fs::write(seed_dir.join("host.pub"), format!("{old_host}\n")).unwrap();

    let cfg = crate::SandboxConfig { disk_gib: 16, ..crate::SandboxConfig::default() };
    let image = crate::image::VerifiedImageSnapshot::unverified_for_test(crate::image::BaseImageLayout {
        version: "0.2.0-debian12".into(),
        kernel: root.join("vmlinux"),
        initrd: root.join("initrd"),
        rootfs: root.join("rootfs"),
    });
    let host = crate::provider::HostIdentity { public_key: new_host, host_name: "mac".into(), linux_daemon_bin: None };
    let err = crate::macos_runtime::prepare_launch_files(
        crate::macos_runtime::LaunchSpecInput {
            paths: &paths,
            dir: &gen1,
            generation: 1,
            config: &cfg,
            image: &image,
            control_socket: SandboxPaths::control_socket_in(&gen1),
        },
        &host,
    )
    .expect_err("v0.2.0 image with rotated host key must fail before growing disk");
    assert!(err.to_string().contains("0.3.0+"), "unexpected error: {err}");
    assert_eq!(fs::metadata(&disk).unwrap().len(), 2 * 1024 * 1024 * 1024);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn prepare_launch_files_checks_pinned_mounts_before_growing_disk() {
    let root = std::env::temp_dir().join(format!("yori-sb-mount-before-grow-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = SandboxPaths::for_daemon(root.join("yori"), None, None, Some(root.clone()), None);
    let gen1 = paths.generation_dir(1);
    fs::create_dir_all(SandboxPaths::seed_dir_in(&gen1)).unwrap();
    let disk = SandboxPaths::disk_image_in(&gen1);
    fs::File::create(&disk).unwrap().set_len(2 * 1024 * 1024 * 1024).unwrap();
    let proj = root.join("proj");
    fs::create_dir_all(&proj).unwrap();
    let mut pinned_cfg = crate::SandboxConfig { disk_gib: 16, ..crate::SandboxConfig::default() };
    pinned_cfg.add_mount(proj.clone(), &paths).unwrap();
    fs::rename(&proj, root.join("proj-old")).unwrap();
    fs::create_dir_all(&proj).unwrap();
    let image_v3 = crate::image::VerifiedImageSnapshot::unverified_for_test(crate::image::BaseImageLayout {
        version: "0.3.0-debian12".into(),
        kernel: root.join("vmlinux"),
        initrd: root.join("initrd"),
        rootfs: root.join("rootfs"),
    });
    let host = crate::provider::HostIdentity {
        public_key: yori_net::DeviceKey::generate().unwrap().public().to_string(),
        host_name: "mac".into(),
        linux_daemon_bin: None,
    };
    let swap_err = crate::macos_runtime::prepare_launch_files(
        crate::macos_runtime::LaunchSpecInput {
            paths: &paths,
            dir: &gen1,
            generation: 1,
            config: &pinned_cfg,
            image: &image_v3,
            control_socket: SandboxPaths::control_socket_in(&gen1),
        },
        &host,
    )
    .expect_err("swapped pinned mount must fail before growing disk.img");
    assert!(swap_err.to_string().contains("different directory"), "unexpected error: {swap_err}");
    assert_eq!(fs::metadata(&disk).unwrap().len(), 2 * 1024 * 1024 * 1024);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn corrupt_legacy_image_falls_back_to_missing_while_corrupt_native_image_stays_corrupt() {
    let root = std::env::temp_dir().join(format!("yori-sb-legacy-corrupt-img-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths =
        SandboxPaths::for_daemon(root.join("yori"), Some(root.join("legacy-app")), None, Some(root.clone()), None);
    let legacy_img = paths.legacy_image_dir().unwrap();
    fs::create_dir_all(&legacy_img).unwrap();
    fs::write(legacy_img.join("manifest.json"), b"{not valid json").unwrap();
    assert!(
        matches!(
            crate::macos_runtime::inspect_effective_base_image_quick(&paths),
            crate::image::ImageStatus::Missing(_)
        ),
        "corrupt optional legacy cache must fall back to Missing so signed download can proceed"
    );
    fs::create_dir_all(paths.image_dir()).unwrap();
    fs::write(paths.image_dir().join("manifest.json"), b"{not valid json").unwrap();
    assert!(
        matches!(
            crate::macos_runtime::inspect_effective_base_image_quick(&paths),
            crate::image::ImageStatus::Corrupt(_)
        ),
        "corrupt native image cache must remain fatal until Repair image"
    );
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn validate_mounts_problems_reports_redirected_symlink_mount() {
    let root = std::env::temp_dir().join(format!("yori-sb-diag-redir-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (a, b) = (root.join("proj-a"), root.join("proj-b"));
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    let canon_a = fs::canonicalize(&a).unwrap();
    let paths = SandboxPaths::for_daemon(root.join("yori"), None, None, Some(root.clone()), None);
    let mgr = crate::SandboxManager::for_host(paths);
    let mut cfg = crate::SandboxConfig::default();
    cfg.add_mount(canon_a.clone(), mgr.paths()).unwrap();
    assert!(mgr.validate_mounts_problems(&cfg).is_empty());

    fs::remove_dir(&canon_a).unwrap();
    std::os::unix::fs::symlink(&b, &canon_a).unwrap();
    let problems = mgr.validate_mounts_problems(&cfg);
    assert_eq!(problems.len(), 1, "redirected symlink mount must surface in status problems: {problems:?}");
    assert!(problems[0].contains("now resolves to"));
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn spawn_detached_helper_rejects_symlinked_startup_err_without_truncating_target() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("yori-sb-err-nofollow-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let real_target = root.join("real-target.txt");
    fs::write(&real_target, b"keep-real-content").unwrap();
    let err_link = root.join("startup.err");
    std::os::unix::fs::symlink(&real_target, &err_link).unwrap();
    let helper = root.join("fake-helper.sh");
    fs::write(&helper, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();
    let launch = root.join("launch.json");
    fs::write(&launch, "{}").unwrap();

    assert!(
        crate::macos_helper::spawn_detached_helper(&helper, &launch, &err_link, None).is_err(),
        "symlinked startup.err must be rejected"
    );
    assert_eq!(fs::read(&real_target).unwrap(), b"keep-real-content", "symlink target must NOT be truncated");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn control_response_omitting_network_preserves_unknown_network() {
    let key = yori_net::DeviceKey::generate().unwrap().public();
    let reply = crate::protocol::ControlResponse {
        ok: true,
        phase: "running".into(),
        udp_port: Some(41234),
        pubkey: Some(key.to_string()),
        fingerprint: Some(key.fingerprint().hex()),
        network: None,
        config_hash: None,
        pid: Some(1234),
        guest_path: None,
        method: None,
        error: None,
        protocol_version: Some(1),
        guest_protocol: None,
        generation: None,
        effective_cpus: None,
        effective_memory_mib: None,
        target_memory_mib: None,
        effective_mounts: None,
        effective_rosetta: None,
        rosetta_warning: None,
        network_warning: None,
    };
    let ep = reply.endpoint().expect("running reply with port/key produces endpoint");
    assert!(ep.network.is_none(), "missing supervisor network field must remain None, not invent Internet");
    let paths = SandboxPaths::for_daemon(std::env::temp_dir().join("yori-sb-nostate"), None, None, None, None);
    let status = crate::macos_runtime::status_from_reply(&paths, &ActiveState::default(), &reply);
    assert!(status.restart_needed, "legacy supervisor omitting config_hash must report restart_needed");
}

#[cfg(unix)]
#[test]
fn unreadable_legacy_config_dir_still_allows_readonly_inspect_and_surfaces_problem() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("yori-sb-unreadable-cfg-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (yori_home, app_home, cfg_home) = (root.join("yori"), root.join("app"), root.join("cfg"));
    let legacy_inst = app_home.join("sandbox/default");
    for d in [&yori_home, &legacy_inst, &cfg_home] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(legacy_inst.join("disk.img"), b"legacy").unwrap();
    fs::write(cfg_home.join("sandbox.toml"), "network = \"full\"\n").unwrap();
    fs::set_permissions(&cfg_home, fs::Permissions::from_mode(0o000)).unwrap();

    let paths = SandboxPaths::for_daemon(yori_home, Some(app_home), Some(cfg_home.clone()), Some(root.clone()), None);
    let state = crate::instance::inspect_active_state(&paths, |_| true).unwrap();
    assert!(state.legacy_dir.is_some(), "live legacy instance must still be inspectable for Stop");
    assert!(state.legacy_config_pending);
    let problem = crate::instance::pending_legacy_config_problem(&paths);
    // Restore perms before assertions so cleanup always succeeds (note: root bypasses 0o000).
    let _ = fs::set_permissions(&cfg_home, fs::Permissions::from_mode(0o755));
    if unsafe { libc::geteuid() } != 0 {
        assert!(problem.is_some_and(|p| p.contains("could not be inspected")));
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn paired_legacy_disk_without_seed_host_pub_requires_recovery() {
    let root = std::env::temp_dir().join(format!("yori-sb-missing-host-pub-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let inst = root.join("gen-1");
    fs::create_dir_all(&inst).unwrap();
    fs::write(inst.join("disk.img"), b"paired").unwrap();
    fs::write(inst.join("state.json"), b"{\"public_key\":\"k\",\"fingerprint\":\"f\"}").unwrap();
    let err = crate::image::check_image_supports_host_key(&inst, "new-host-key", "0.2.6")
        .expect_err("paired disk without seed/host.pub must require recovery");
    assert!(matches!(err, SandboxError::RecoveryRequired(_)));

    let seed = SandboxPaths::seed_dir_in(&inst);
    fs::create_dir_all(&seed).unwrap();
    fs::write(seed.join("host.pub"), "truncated-invalid-key\n").unwrap();
    let bad_err = crate::image::check_image_supports_host_key(&inst, "new-host-key", "0.3.0")
        .expect_err("truncated nonempty seed/host.pub must require recovery even on 0.3.0");
    assert!(matches!(bad_err, SandboxError::RecoveryRequired(_)));

    let img_dir = root.join("img");
    fs::create_dir_all(&img_dir).unwrap();
    let (k, i, r) = (img_dir.join("vmlinux"), img_dir.join("initrd.img"), img_dir.join("rootfs.img"));
    fs::write(&k, b"kernel-v1").unwrap();
    fs::write(&i, b"initrd-v1").unwrap();
    fs::write(&r, b"rootfs-v1").unwrap();
    let layout = crate::BaseImageLayout { version: "0.3.0".into(), kernel: k.clone(), initrd: i.clone(), rootfs: r };
    let (pk, pi) = crate::image::pin_boot_image_files(&inst, &layout, None).unwrap();
    fs::write(&k, b"kernel-v2").unwrap();
    assert_eq!(fs::read(&pk).unwrap(), b"kernel-v1", "pinned kernel must be immune to later image dir swaps");
    assert_eq!(fs::read(&pi).unwrap(), b"initrd-v1", "pinned initrd must be immune to later image dir swaps");
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn unreadable_generation_dir_fails_closed_as_existing_disk() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("yori-sb-unreadable-disk-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let yori_home = root.join("yori");
    let gen1 = yori_home.join("sandbox/instances/default/gen-1");
    fs::create_dir_all(&gen1).unwrap();
    fs::write(gen1.join("disk.img"), b"existing").unwrap();
    fs::set_permissions(&gen1, fs::Permissions::from_mode(0o000)).unwrap();
    let paths = SandboxPaths::for_daemon(yori_home, None, None, Some(root.clone()), None);
    let has_disk = crate::instance::has_existing_disk(&paths, None);
    let _ = fs::set_permissions(&gen1, fs::Permissions::from_mode(0o755));
    assert!(has_disk, "unreadable generation dir must fail closed as existing disk");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn rotating_uppercase_seeded_host_key_writes_canonical_lowercase_retired_key() {
    let root = std::env::temp_dir().join(format!("yori-sb-canon-retire-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let seed = root.join("seed");
    fs::create_dir_all(&seed).unwrap();
    let old_key = yori_net::DeviceKey::generate().unwrap().public().to_string();
    let new_key = yori_net::DeviceKey::generate().unwrap().public().to_string();
    fs::write(seed.join("host.pub"), format!("{}\n", old_key.to_ascii_uppercase())).unwrap();

    let cfg = SandboxConfig::default();
    let host = crate::provider::HostIdentity {
        public_key: new_key.to_ascii_uppercase(),
        host_name: "mac".into(),
        linux_daemon_bin: None,
    };
    crate::image::stage_seed_dir_in(&seed, &cfg, &host).unwrap();
    assert_eq!(fs::read_to_string(seed.join("host.pub")).unwrap().trim(), new_key);
    assert_eq!(
        fs::read_to_string(seed.join("retired-hosts.pub")).unwrap().trim(),
        old_key,
        "retired-hosts.pub must store canonical lowercase public key for guest trust reconciliation"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn repaired_pending_legacy_config_is_shown_by_load_config_fast_before_start() {
    let root = std::env::temp_dir().join(format!("yori-sb-pending-show-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (yori_home, app_home, cfg_home, proj) =
        (root.join("yori-home"), root.join("app-home"), root.join("cfg-home"), root.join("proj"));
    let legacy_inst = app_home.join("sandbox/default");
    for d in [&legacy_inst, &cfg_home, &proj] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(legacy_inst.join("disk.img"), b"legacy-disk").unwrap();
    fs::write(cfg_home.join("sandbox.toml"), "cpus = [broken\n").unwrap();

    let paths = SandboxPaths::for_daemon(yori_home, Some(app_home), Some(cfg_home.clone()), Some(root.clone()), None);
    let mgr = crate::SandboxManager::for_host(paths.clone());
    let (bad_cfg, bad_problems) = mgr.load_config_fast();
    assert_eq!(bad_cfg.network, crate::config::NetworkMode::Offline);
    assert!(bad_problems.iter().any(|p| p.contains("could not be imported")));
    assert!(!paths.config_file().exists());

    // Repair legacy sandbox.toml while daemon is running; read-only status must show
    // the exact policy Start will import, without mutating disk yet.
    fs::write(
        cfg_home.join("sandbox.toml"),
        format!(
            "network = \"full\"\ncpus = 6\n[[mounts]]\nhost_path = \"{}\"\nguest_name = \"proj\"\n",
            proj.display()
        ),
    )
    .unwrap();
    let (repaired_cfg, repaired_problems) = mgr.load_config_fast();
    assert!(repaired_problems.is_empty(), "unexpected problems: {repaired_problems:?}");
    assert_eq!(repaired_cfg.network, crate::config::NetworkMode::Full);
    assert_eq!(repaired_cfg.cpus, 6);
    assert_eq!(repaired_cfg.resource_mode, crate::resources::ResourceMode::Manual);
    assert_eq!(repaired_cfg.mounts.len(), 1);
    assert!(!paths.config_file().exists(), "load_config_fast must remain read-only");
    assert!(!paths.active_state_file().exists(), "load_config_fast must not write active.json");

    // Legacy config omitting network with existing legacy disk must preview Offline just like migration.
    fs::write(cfg_home.join("sandbox.toml"), "cpus = 6\n").unwrap();
    let (omit_net_cfg, omit_net_problems) = mgr.load_config_fast();
    assert!(omit_net_problems.is_empty(), "unexpected problems: {omit_net_problems:?}");
    assert_eq!(omit_net_cfg.network, crate::config::NetworkMode::Offline);
    assert_eq!(omit_net_cfg.cpus, 6);
    assert_eq!(omit_net_cfg.resource_mode, crate::resources::ResourceMode::Manual);
    let mutated = mgr.load_config_for_mutation().unwrap();
    assert_eq!(mutated, omit_net_cfg);

    // Malformed legacy sandbox.toml with NO existing disk must still fail closed to Offline
    // without emitting the disk-specific missing-config diagnostic.
    let no_disk_root = root.join("no-disk");
    let no_disk_cfg_home = no_disk_root.join("cfg");
    fs::create_dir_all(&no_disk_cfg_home).unwrap();
    fs::write(no_disk_cfg_home.join("sandbox.toml"), "cpus = [broken\n").unwrap();
    let no_disk_paths = SandboxPaths::for_daemon(
        no_disk_root.join("yori"),
        None,
        Some(no_disk_cfg_home),
        Some(no_disk_root.clone()),
        None,
    );
    let (no_disk_cfg, no_disk_problems) = crate::SandboxManager::for_host(no_disk_paths).load_config_fast();
    assert_eq!(no_disk_cfg.network, crate::config::NetworkMode::Offline);
    assert_eq!(no_disk_problems.len(), 1, "unexpected problems: {no_disk_problems:?}");
    assert!(no_disk_problems[0].contains("could not be imported"));
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn legacy_migration_rejects_symlink_and_redirected_ancestor_mounts() {
    let root = std::env::temp_dir().join(format!("yori-sb-leg-mount-redir-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (yori_home, cfg_home, repos, evil_repos, sym_proj) = (
        root.join("yori-home"),
        root.join("cfg-home"),
        root.join("repos"),
        root.join("evil-repos"),
        root.join("sym-proj"),
    );
    let (proj, evil_proj) = (repos.join("proj"), evil_repos.join("proj"));
    for d in [&cfg_home, &proj, &evil_proj] {
        fs::create_dir_all(d).unwrap();
    }
    let (canon_proj, canon_repos) = (fs::canonicalize(&proj).unwrap(), fs::canonicalize(&repos).unwrap());
    std::os::unix::fs::symlink(&canon_proj, &sym_proj).unwrap();
    let paths = SandboxPaths::for_daemon(yori_home, None, Some(cfg_home.clone()), Some(root.clone()), None);
    let mgr = crate::SandboxManager::for_host(paths.clone());

    for (host, name) in [(&sym_proj, "sym"), (&root.join("missing"), "gone")] {
        fs::write(
            cfg_home.join("sandbox.toml"),
            format!("[[mounts]]\nhost_path = \"{}\"\nguest_name = \"{name}\"\n", host.display()),
        )
        .unwrap();
        assert!(mgr.active_state().is_err());
        assert!(!paths.config_file().exists());
    }

    // Redirected ancestor directory (repos -> evil-repos containing proj) must be rejected.
    let backup_repos = root.join("repos-orig");
    fs::rename(&canon_repos, &backup_repos).unwrap();
    std::os::unix::fs::symlink(&evil_repos, &canon_repos).unwrap();
    fs::write(
        cfg_home.join("sandbox.toml"),
        format!("[[mounts]]\nhost_path = \"{}\"\nguest_name = \"proj\"\n", canon_proj.display()),
    )
    .unwrap();
    assert!(mgr.active_state().is_err(), "redirected ancestor symlink must be rejected");
    assert!(!paths.config_file().exists());
    assert!(mgr.validate_mounts_problems(&mgr.load_config_fast().0).iter().any(|p| p.contains("now resolves to")));
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn legacy_migration_pins_valid_mounts_for_start_and_resave() {
    let root = std::env::temp_dir().join(format!("yori-sb-leg-mount-pin-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (yori_home, cfg_home, proj) = (root.join("yori-home"), root.join("cfg-home"), root.join("proj"));
    for d in [&cfg_home, &proj] {
        fs::create_dir_all(d).unwrap();
    }
    let canon_proj = fs::canonicalize(&proj).unwrap();
    let paths = SandboxPaths::for_daemon(yori_home, None, Some(cfg_home.clone()), Some(root.clone()), None);
    let mgr = crate::SandboxManager::for_host(paths.clone());

    fs::write(
        cfg_home.join("sandbox.toml"),
        format!("[[mounts]]\nhost_path = \"{}\"\nguest_name = \"proj\"\n", canon_proj.display()),
    )
    .unwrap();
    assert!(mgr.validate_mounts_problems(&mgr.load_config_fast().0).is_empty());
    let pinned = mgr.prepare_pending_legacy_mounts(crate::LegacyMountPreflightMode::Strict).unwrap();
    let _ = mgr.active_state_with_prepared_legacy_mounts(&pinned).unwrap();
    let migrated = mgr.load_config_for_mutation().unwrap();
    assert_eq!(migrated.mounts.len(), 1);
    assert!(migrated.mounts[0].host_dev.is_some() && migrated.mounts[0].host_ino.is_some());
    assert!(migrated.validate_pinned_mounts(&paths).is_ok());
    let mut resaved = migrated.clone();
    (resaved.mounts[0].host_dev, resaved.mounts[0].host_ino) = (None, None);
    assert!(resaved.pin_mounts_against(&migrated.mounts, &paths).is_ok());
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn best_effort_preflight_allows_removing_inaccessible_legacy_mount_while_pinning_valid_siblings() {
    let root = std::env::temp_dir().join(format!("yori-sb-leg-best-effort-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (yori_home, cfg_home, good) = (root.join("yori-home"), root.join("cfg-home"), root.join("good"));
    for d in [&cfg_home, &good] {
        fs::create_dir_all(d).unwrap();
    }
    let canon_good = fs::canonicalize(&good).unwrap();
    let paths = SandboxPaths::for_daemon(yori_home, None, Some(cfg_home.clone()), Some(root.clone()), None);
    let mgr = crate::SandboxManager::for_host(paths.clone());

    fs::write(
        cfg_home.join("sandbox.toml"),
        format!(
            "network = \"offline\"\ncpus = 6\n[[mounts]]\nhost_path = \"{}\"\nguest_name = \"good\"\n[[mounts]]\nhost_path = \"{}\"\nguest_name = \"gone\"\n",
            canon_good.display(),
            root.join("missing").display(),
        ),
    )
    .unwrap();
    assert!(mgr.prepare_pending_legacy_mounts(crate::LegacyMountPreflightMode::Strict).is_err());
    let prep = mgr.prepare_pending_legacy_mounts(crate::LegacyMountPreflightMode::BestEffort).unwrap();
    let mut cfg = mgr.load_config_for_mutation_prepared(&prep).unwrap();
    assert_eq!(
        (cfg.network, cfg.cpus, cfg.resource_mode),
        (crate::config::NetworkMode::Offline, 6, crate::resources::ResourceMode::Manual)
    );
    assert!(cfg.mounts[0].host_dev.is_some() && cfg.mounts[0].host_ino.is_some());
    assert!(cfg.mounts[1].host_dev.is_none() && cfg.mounts[1].host_ino.is_none());
    assert!(cfg.validate_pinned_mounts(&paths).is_err(), "unpinned broken mount still cannot start");
    assert!(cfg.remove_mount_matching("gone", None));
    mgr.save_config_scalars_only(&cfg).unwrap();
    assert!(mgr.load_config_fast().0.validate_pinned_mounts(&paths).is_ok());
    let _ = fs::remove_dir_all(&root);
}
