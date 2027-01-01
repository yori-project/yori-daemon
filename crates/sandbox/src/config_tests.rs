use super::*;

fn scratch_paths(root: &Path) -> SandboxPaths {
    let yori_home = root.join("yori-home");
    let app_home = root.join("app-home");
    let config_home = root.join("config-home");
    let user_home = root.join("user-home");
    for d in [&yori_home, &app_home, &config_home, &user_home] {
        fs::create_dir_all(d).unwrap();
    }
    SandboxPaths {
        yori_home,
        legacy_app_home: Some(app_home),
        legacy_config_home: Some(config_home),
        user_home: Some(user_home),
        updater_dir: None,
    }
}

#[test]
fn parse_defaults_and_fails_closed_on_unknown_or_wrong_type_network() {
    let (cfg, problems) = SandboxConfig::parse("enabled = true\nnetwork = \"wildcard\"\n");
    assert!(cfg.enabled);
    assert_eq!(cfg.network, NetworkMode::Offline);
    assert_eq!(problems.len(), 1);

    let (wrong_type, problems2) = SandboxConfig::parse("enabled = true\nnetwork = false\n");
    assert_eq!(wrong_type.network, NetworkMode::Offline);
    assert_eq!(problems2.len(), 1);

    let (broken, problems3) = SandboxConfig::parse("not = [valid toml");
    assert_eq!(broken.network, NetworkMode::Offline);
    assert_eq!(problems3.len(), 1);
}

#[test]
fn round_trip_save_and_load() {
    let root = std::env::temp_dir().join(format!("yori-sb-cfg-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = scratch_paths(&root);
    let proj = root.join("user-home/projects/alpha");
    fs::create_dir_all(&proj).unwrap();

    let mut cfg = SandboxConfig {
        enabled: true,
        visibility: HostVisibility::SandboxOnly,
        network: NetworkMode::Internet,
        cpus: 6,
        memory_mib: 6144,
        ..SandboxConfig::default()
    };
    let added = cfg.add_mount(proj.clone(), &paths).unwrap();
    assert_eq!(added.guest_name, "alpha");
    cfg.save(&paths.config_file()).unwrap();

    let (loaded, problems) = SandboxConfig::load(&paths.config_file());
    assert!(problems.is_empty());
    assert_eq!(loaded, cfg);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn rejects_sensitive_mounts_and_clone_sources() {
    let root = std::env::temp_dir().join(format!("yori-sb-sens-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = scratch_paths(&root);
    let mut cfg = SandboxConfig::default();

    for bad in [
        PathBuf::from("/"),
        paths.user_home.clone().unwrap(),
        paths.yori_home.clone(),
        paths.legacy_app_home.clone().unwrap(),
        paths.legacy_config_home.clone().unwrap(),
    ] {
        assert!(cfg.add_mount(bad.clone(), &paths).is_err());
        assert!(validate_clone_source(&bad, &paths, None).is_err());
    }
    let ok_proj = root.join("user-home/projects/safe-repo");
    fs::create_dir_all(&ok_proj).unwrap();
    assert_eq!(validate_clone_source(&ok_proj, &paths, None).unwrap().1, "safe-repo");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn unreadable_or_non_utf8_config_fails_closed_to_offline() {
    let root = std::env::temp_dir().join(format!("yori-sb-badutf8-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let cfg_path = root.join(SANDBOX_CONFIG_FILE);
    fs::write(&cfg_path, [0xFF, 0xFE, 0x00, 0x80]).unwrap();
    let (loaded, problems) = SandboxConfig::load(&cfg_path);
    assert_eq!(loaded.network, NetworkMode::Offline);
    assert!(!problems.is_empty());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn validate_rejects_out_of_range_resources() {
    let root = std::env::temp_dir().join(format!("yori-sb-res-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = scratch_paths(&root);
    assert!(SandboxConfig { cpus: 0, ..SandboxConfig::default() }.validate(&paths).is_err());
    assert!(SandboxConfig { memory_mib: 128, ..SandboxConfig::default() }.validate(&paths).is_err());
    assert!(SandboxConfig { disk_gib: 1, ..SandboxConfig::default() }.validate(&paths).is_err());
    assert!(SandboxConfig::default().validate(&paths).is_ok());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn load_strict_rejects_wrong_scalar_types_and_invalid_mounts() {
    let root = std::env::temp_dir().join(format!("yori-sb-strict-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let cfg_path = root.join(SANDBOX_CONFIG_FILE);

    for bad in [
        "cpus = \"8\"\n",
        "rosetta = \"false\"\n",
        "enabled = \"true\"\n",
        "name = 123\n",
        "mounts = \"not-an-array\"\n",
    ] {
        fs::write(&cfg_path, bad).unwrap();
        let (_, problems) = SandboxConfig::parse(bad);
        assert!(!problems.is_empty(), "expected diagnostic for {bad:?}");
        assert!(SandboxConfig::load_strict(&cfg_path).is_err(), "load_strict must reject {bad:?}");
    }
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn save_rejects_symlinked_config_without_clobbering_symlink_or_target() {
    let root = std::env::temp_dir().join(format!("yori-sb-sym-cfg-save-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let target = root.join("external.toml");
    let link = root.join("config.toml");
    fs::write(&target, "network = \"offline\"\n").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let cfg = SandboxConfig { name: "Changed".into(), ..Default::default() };
    let err = cfg.save(&link).expect_err("saving over a symlinked config must be refused");
    assert!(err.to_string().contains("symlink"), "unexpected error: {err}");
    assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "symlink must remain intact");
    assert_eq!(fs::read_to_string(&target).unwrap(), "network = \"offline\"\n");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn omitted_network_on_existing_disk_fails_closed_to_offline() {
    let root = std::env::temp_dir().join(format!("yori-sb-omit-net-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = scratch_paths(&root);
    let gen1 = paths.generation_dir(1);
    fs::create_dir_all(&gen1).unwrap();
    fs::write(gen1.join("disk.img"), b"existing-disk").unwrap();
    let mut active = crate::ActiveState::default();
    let _ = active.allocate_generation();
    active.save(&paths.active_state_file()).unwrap();
    fs::write(paths.config_file(), "enabled = true\n").unwrap();

    let mgr = crate::SandboxManager::for_host(paths);
    let (loaded, problems) = mgr.load_config();
    assert_eq!(loaded.network, NetworkMode::Offline);
    assert!(problems.iter().any(|p| p.contains("omits network")));
    let for_mut = mgr.load_config_for_mutation().unwrap();
    assert_eq!(for_mut.network, NetworkMode::Offline);
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn symlink_mounts_pin_canonical_target_and_reject_later_redirection() {
    let root = std::env::temp_dir().join(format!("yori-sb-sym-pin-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = scratch_paths(&root);
    let (dir_a, dir_b, link) = (root.join("dir-a"), root.join("dir-b"), root.join("link"));
    fs::create_dir_all(&dir_a).unwrap();
    fs::create_dir_all(&dir_b).unwrap();
    std::os::unix::fs::symlink(&dir_a, &link).unwrap();
    let canon_a = fs::canonicalize(&dir_a).unwrap();

    // `add_mount` pins the approved canonical directory, not the symlink path.
    let mut cfg = SandboxConfig::default();
    let added = cfg.add_mount(link.clone(), &paths).unwrap();
    assert_eq!(added.host_path, canon_a);
    assert_eq!(cfg.mounts[0].host_path, canon_a);

    // `pin_mounts_against` pins newly added symlinks, while rejecting redirection of persisted mounts.
    let mut cfg_save =
        SandboxConfig { mounts: vec![MountSpec::new(link.clone(), "link".into())], ..Default::default() };
    cfg_save.pin_mounts_against(&[], &paths).unwrap();
    assert_eq!(cfg_save.mounts[0].host_path, canon_a);

    // If a persisted mount path later resolves to a different directory (symlink swap),
    // BOTH unrelated config edits (`validate_pinned_mounts`) and full saves (`pin_mounts_against`)
    // and launch checks MUST reject it instead of silently rewriting to `dir_b`.
    let _ = fs::remove_file(&link);
    std::os::unix::fs::symlink(&dir_b, &link).unwrap();
    let swapped = SandboxConfig { mounts: vec![MountSpec::new(link.clone(), "link".into())], ..Default::default() };
    assert!(
        swapped.validate_pinned_mounts(&paths).unwrap_err().to_string().contains("now resolves to"),
        "unrelated config edit must never rewrite redirected mount"
    );
    let mut swapped_save = swapped.clone();
    assert!(
        swapped_save.pin_mounts_against(&swapped.mounts, &paths).unwrap_err().to_string().contains("now resolves to"),
        "SaveConfig must reject redirection of an already-persisted mount"
    );
    let err = crate::macos_runtime::canonicalize_and_validate_mounts(&swapped.mounts, &paths)
        .expect_err("redirected mount target must be rejected at launch");
    assert!(err.to_string().contains("now resolves to"), "unexpected error: {err}");
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn config_loaders_reject_fifo_nonblockingly_and_oversized_files() {
    let root = std::env::temp_dir().join(format!("yori-sb-cfg-fifo-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let fifo = root.join("config.toml");
    let c_fifo = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);

    let (cfg, problems) = SandboxConfig::load(&fifo);
    assert_eq!(cfg.network, NetworkMode::Offline);
    assert!(problems.iter().any(|p| p.contains("regular file")), "unexpected problems: {problems:?}");
    let strict_err = SandboxConfig::load_strict_detailed(&fifo).expect_err("strict load must reject FIFO");
    assert!(strict_err.to_string().contains("regular file"), "unexpected error: {strict_err}");

    let big = root.join("big.toml");
    fs::write(&big, vec![b'#'; 70 * 1024]).unwrap();
    let (big_cfg, big_probs) = SandboxConfig::load(&big);
    assert_eq!(big_cfg.network, NetworkMode::Offline);
    assert!(big_probs.iter().any(|p| p.contains("exceeds")));
    assert!(SandboxConfig::load_strict_detailed(&big).is_err());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn multibyte_display_names_count_unicode_characters_not_bytes() {
    let name_33: String = "é".repeat(33); // 66 UTF-8 bytes, 33 Unicode chars
    let parsed = SandboxConfig::parse(&format!("name = \"{name_33}\"\n"));
    assert!(parsed.1.is_empty(), "33-char accented name must parse cleanly: {:?}", parsed.1);
    assert_eq!(parsed.0.name, name_33);
    parsed.0.validate_scalars().expect("33-char accented name must pass validate_scalars");

    let name_65: String = "é".repeat(65);
    let parsed_too_long = SandboxConfig::parse(&format!("name = \"{name_65}\"\n"));
    assert!(!parsed_too_long.1.is_empty(), "65-char accented name must fail parse");
    let too_long = SandboxConfig { name: name_65, ..Default::default() };
    assert!(too_long.validate_scalars().is_err(), "65-char accented name must fail validate_scalars");

    for bad in ["deadbeef", "bad/name", "bad:name", ""] {
        let (_, probs) = SandboxConfig::parse(&format!("name = \"{bad}\"\n"));
        assert!(!probs.is_empty(), "parse must reject unusable machine name {bad:?}");
        let cfg = SandboxConfig { name: bad.into(), ..Default::default() };
        assert!(cfg.validate_scalars().is_err(), "validate_scalars must reject unusable machine name {bad:?}");
    }
}

#[cfg(unix)]
#[test]
fn other_gen_live_socket_without_lock_blocks_start_and_staging_create_rejects_symlinks() {
    let root = std::env::temp_dir().join(format!("yori-sb-sock-other-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = SandboxPaths::for_daemon(root.join("yori"), None, None, Some(root.clone()), None);
    let gen1 = paths.generation_dir(1);
    fs::create_dir_all(&gen1).unwrap();
    let _listener = std::os::unix::net::UnixListener::bind(SandboxPaths::control_socket_in(&gen1)).unwrap();
    let state = crate::instance::ActiveState { active_generation: Some(2), next_generation: 3, ..Default::default() };
    let err = crate::macos_locks::check_no_other_live_generations(&state, &paths)
        .expect_err("live control socket on non-active generation without vm.lock must block launch");
    assert!(err.to_string().contains("control socket"), "unexpected error: {err}");

    let victim = root.join("victim.txt");
    fs::write(&victim, b"untouched").unwrap();
    let link = root.join("staged.tar.gz");
    std::os::unix::fs::symlink(&victim, &link).unwrap();
    let mut cmd = std::process::Command::new("sh");
    cmd.args(["-c", "printf payload"]);
    let bounds = crate::clone_stream::StreamBounds {
        limit: 1024,
        timeout: std::time::Duration::from_secs(5),
        cancelled: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
    };
    assert!(crate::clone_stream::stream_command_bounded(&mut cmd, None, &link, bounds).is_err());
    assert_eq!(fs::read(&victim).unwrap(), b"untouched", "exclusive staging open must never clobber symlink target");
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn add_mount_duplicate_check_uses_pinned_identity_without_probing_existing_mounts() {
    let root = std::env::temp_dir().join(format!("yori-sb-dup-id-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = scratch_paths(&root);
    let dir_a = root.join("proj-a");
    let dir_b = root.join("proj-b");
    fs::create_dir_all(&dir_a).unwrap();
    fs::create_dir_all(&dir_b).unwrap();
    let canon_a = fs::canonicalize(&dir_a).unwrap();
    let (dev_a, ino_a) = crate::mounts::dir_identity(&canon_a).unwrap();
    // Simulate an existing mount whose path is stale/unresolvable but carries pinned (dev, ino).
    let mut cfg = SandboxConfig {
        mounts: vec![MountSpec {
            host_path: root.join("renamed-or-unreachable-alias"),
            guest_name: "proj-a".into(),
            host_dev: Some(dev_a),
            host_ino: Some(ino_a),
        }],
        ..Default::default()
    };
    let dup_err = cfg.add_mount(dir_a, &paths).expect_err("same (host_dev, host_ino) must be detected as duplicate");
    assert!(dup_err.to_string().contains("already mounted"), "unexpected error: {dup_err}");
    let added = cfg.add_mount(dir_b, &paths).expect("unrelated folder must add without probing existing mounts");
    assert_eq!(added.guest_name, "proj-b");
    let _ = fs::remove_dir_all(&root);
}
