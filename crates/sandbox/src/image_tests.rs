use super::*;

#[test]
fn rejects_unsigned_manifest_and_accepts_verified_manifest_files() {
    let dir = std::env::temp_dir().join(format!("yori-sb-img-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("vmlinux"), b"kernel-bytes").unwrap();
    fs::write(dir.join("initrd.img"), b"initrd-bytes").unwrap();
    fs::write(dir.join("rootfs.img"), b"rootfs-bytes").unwrap();

    let manifest = ImageManifest {
        version: "0.1.0".into(),
        arch: "aarch64".into(),
        kernel: "vmlinux".into(),
        kernel_sha256: sha256_file(&dir.join("vmlinux")).unwrap(),
        initrd: "initrd.img".into(),
        initrd_sha256: sha256_file(&dir.join("initrd.img")).unwrap(),
        rootfs: "rootfs.img".into(),
        rootfs_sha256: sha256_file(&dir.join("rootfs.img")).unwrap(),
    };
    fs::write(dir.join(IMAGE_MANIFEST_FILE), serde_json::to_vec(&manifest).unwrap()).unwrap();

    // Without minisign signature and without dev opt-in, verification fails closed.
    assert!(matches!(inspect_base_image(&dir), ImageStatus::Corrupt(_)));
    // File validator itself catches tampering and traversal.
    assert!(validate_manifest_files_verified(&dir, &manifest).is_ok());
    fs::write(dir.join("vmlinux"), b"tampered").unwrap();
    assert!(matches!(validate_manifest_files_verified(&dir, &manifest), Err(VerifiedImageStatus::Corrupt(_))));

    let bad_path = ImageManifest { kernel: "../evil".into(), ..manifest.clone() };
    assert!(resolve_manifest_paths(&dir, &bad_path).is_err());
    let custom_name = ImageManifest { version: "0.3.0-debian12".into(), kernel: "vmlinux-custom".into(), ..manifest };
    assert!(resolve_manifest_paths(&dir, &custom_name).unwrap_err().contains("expected 'vmlinux'"));
    let raw = serde_json::to_vec(&custom_name).unwrap();
    assert!(
        crate::download::parse_and_validate_manifest(&raw, true)
            .unwrap_err()
            .to_string()
            .contains("expected 'vmlinux'")
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cow_clone_grows_sparse_disk() {
    let dir = std::env::temp_dir().join(format!("yori-sb-cow-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let base = dir.join("rootfs.img");
    let disk = dir.join("disk.img");
    fs::write(&base, vec![0xAB; 4096]).unwrap();

    ensure_instance_disk(&base, &disk, 1).unwrap();
    assert_eq!(fs::metadata(&disk).unwrap().len(), 1024 * 1024 * 1024);
    ensure_instance_disk(&base, &disk, 2).unwrap();
    assert_eq!(fs::metadata(&disk).unwrap().len(), 2 * 1024 * 1024 * 1024);
    assert!(matches!(ensure_instance_disk(&base, &disk, 1), Err(SandboxError::Config(_))));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn detects_outdated_base_image_versions() {
    assert!(!base_image_is_current("0.1.0-debian12"));
    assert!(!base_image_is_current("0.1.9"));
    assert!(base_image_is_current("0.2.0-debian12"));
    assert!(base_image_is_current("0.2.1-debian12"));
    assert!(base_image_is_current("1.0.0-debian13"));
    assert!(!base_image_is_current("invalid"));
}

#[cfg(unix)]
#[test]
fn rejects_redirected_legacy_boot_dir_and_symlinked_pin_targets() {
    let root = std::env::temp_dir().join(format!("yori-sb-boot-guard-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let user_home = root.join("home");
    let real_boot = user_home.join("Library/Application Support/Yori/sandbox/default/boot");
    let scratch_app = root.join("scratch-app");
    let scratch_leg = scratch_app.join("sandbox/default");
    fs::create_dir_all(&real_boot).unwrap();
    fs::write(real_boot.join("vmlinux"), b"real-kernel").unwrap();
    fs::create_dir_all(&scratch_leg).unwrap();
    fs::write(scratch_leg.join("disk.img"), b"scratch-disk").unwrap();
    std::os::unix::fs::symlink(&real_boot, scratch_leg.join("boot")).unwrap();

    let paths = crate::config::SandboxPaths::for_daemon(
        root.join("scratch-yori"),
        Some(scratch_app),
        None,
        Some(user_home),
        None,
    );
    assert!(matches!(crate::instance::inspect_active_state(&paths, |_| false), Err(SandboxError::Config(_))));
    assert!(matches!(crate::instance::ensure_migrated_state(&paths, |_| false), Err(SandboxError::Config(_))));

    let img_dir = root.join("img");
    fs::create_dir_all(&img_dir).unwrap();
    let layout = BaseImageLayout {
        version: "0.3.0".into(),
        kernel: img_dir.join("vmlinux"),
        initrd: img_dir.join("initrd.img"),
        rootfs: img_dir.join("rootfs.img"),
    };
    for p in [&layout.kernel, &layout.initrd, &layout.rootfs] {
        fs::write(p, b"new-image").unwrap();
    }
    assert!(matches!(pin_boot_image_files(&scratch_leg, &layout, None), Err(SandboxError::Config(_))));
    assert_eq!(fs::read(real_boot.join("vmlinux")).unwrap(), b"real-kernel");

    let file_link_inst = root.join("file-link-inst");
    fs::create_dir_all(file_link_inst.join("boot")).unwrap();
    std::os::unix::fs::symlink(real_boot.join("vmlinux"), file_link_inst.join("boot/vmlinux")).unwrap();
    assert!(matches!(pin_boot_image_files(&file_link_inst, &layout, None), Err(SandboxError::Config(_))));
    assert_eq!(fs::read(real_boot.join("vmlinux")).unwrap(), b"real-kernel");
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn try_find_existing_generations_rejects_noncanonical_and_symlinked_entries() {
    let root = std::env::temp_dir().join(format!("yori-sb-gen-canon-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for bad in ["gen-01", "gen-+1", "gen-0", "gen-abc"] {
        let dir = root.join(bad);
        fs::create_dir_all(&dir).unwrap();
        let err = crate::instance::try_find_existing_generations(&root)
            .expect_err("noncanonical generation entry must fail with RecoveryRequired");
        assert!(matches!(err, SandboxError::RecoveryRequired(_)), "unexpected for {bad}: {err}");
        fs::remove_dir(&dir).unwrap();
    }
    let outside = root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("gen-1")).unwrap();
    let err = crate::instance::try_find_existing_generations(&root)
        .expect_err("symlinked gen-1 must fail with RecoveryRequired");
    assert!(matches!(err, SandboxError::RecoveryRequired(_)), "unexpected error: {err}");
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn stage_seed_dir_rejects_symlinked_dir_and_unexpected_entries_preserving_retired_keys() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("yori-sb-seed-guard-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let outside = root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::set_permissions(&outside, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(outside.join("secret.txt"), b"host-secret").unwrap();
    let link_seed = root.join("seed-link");
    std::os::unix::fs::symlink(&outside, &link_seed).unwrap();

    let cfg = crate::config::SandboxConfig::default();
    let host = crate::provider::HostIdentity {
        public_key: yori_net::DeviceKey::generate().unwrap().public().to_string(),
        host_name: "mac".into(),
        linux_daemon_bin: None,
    };
    let err = stage_seed_dir_in(&link_seed, &cfg, &host).expect_err("symlinked seed dir must fail");
    assert!(matches!(err, SandboxError::Config(_)), "unexpected error: {err}");
    assert_eq!(fs::metadata(&outside).unwrap().permissions().mode() & 0o777, 0o755);

    let real_seed = root.join("seed-real");
    fs::create_dir_all(&real_seed).unwrap();
    let old_key = yori_net::DeviceKey::generate().unwrap().public().to_string();
    fs::write(real_seed.join("host.pub"), format!("{old_key}\n")).unwrap();
    fs::write(real_seed.join("unexpected.txt"), b"leak").unwrap();
    assert!(stage_seed_dir_in(&real_seed, &cfg, &host).is_err(), "unexpected file in seed/ must fail");
    fs::remove_file(real_seed.join("unexpected.txt")).unwrap();
    stage_seed_dir_in(&real_seed, &cfg, &host).unwrap();
    assert_eq!(fs::read_to_string(real_seed.join("retired-hosts.pub")).unwrap().trim(), old_key);
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn rejects_symlinked_disk_recovers_seed_temps_and_protects_legacy_seed_symlink_on_reset() {
    let root = std::env::temp_dir().join(format!("yori-sb-disk-seed-reset-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (inst, outside) = (root.join("inst"), root.join("outside"));
    fs::create_dir_all(&inst).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let victim = outside.join("victim.bin");
    fs::write(&victim, b"small").unwrap();
    let base = root.join("rootfs.img");
    fs::write(&base, b"base").unwrap();
    std::os::unix::fs::symlink(&victim, inst.join("disk.img")).unwrap();
    assert!(matches!(ensure_instance_disk(&base, &inst.join("disk.img"), 1), Err(SandboxError::Config(_))));
    assert!(matches!(validate_launch_paths_readonly(&inst, Some(1)), Err(SandboxError::Config(_))));
    assert_eq!(fs::metadata(&victim).unwrap().len(), 5, "symlinked disk target must not be resized");
    fs::remove_file(inst.join("disk.img")).unwrap();

    // Recognized interrupted seed temp files pass readonly preflight and are cleaned on stage.
    let seed = inst.join("seed");
    fs::create_dir_all(&seed).unwrap();
    fs::write(seed.join("host.tmp.99.1"), b"partial").unwrap();
    fs::write(seed.join("yori-linux-aarch64.tmp"), b"bin").unwrap();
    validate_launch_paths_readonly(&inst, Some(1)).unwrap();
    let host = crate::provider::HostIdentity {
        public_key: yori_net::DeviceKey::generate().unwrap().public().to_string(),
        host_name: "mac".into(),
        linux_daemon_bin: None,
    };
    stage_seed_dir_in(&seed, &crate::config::SandboxConfig::default(), &host).unwrap();
    assert!(!seed.join("host.tmp.99.1").exists() && !seed.join("yori-linux-aarch64.tmp").exists());

    // Legacy reset must unlink a redirected seed symlink without deleting files in its target.
    let leg = root.join("legacy");
    fs::create_dir_all(&leg).unwrap();
    fs::write(outside.join("yori-linux-aarch64"), b"keep-host-bin").unwrap();
    std::os::unix::fs::symlink(&outside, leg.join("seed")).unwrap();
    crate::reset::clear_generation_dir(&leg, true).unwrap();
    assert!(fs::symlink_metadata(leg.join("seed")).is_err());
    assert_eq!(fs::read(outside.join("yori-linux-aarch64")).unwrap(), b"keep-host-bin");
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn rejects_boot_dir_file_collision_symlinked_stop_sock_and_scoped_zero_missing_meta_wipe() {
    let root = std::env::temp_dir().join(format!("yori-sb-stop-boot-wipe-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let inst = root.join("inst");
    fs::create_dir_all(inst.join("boot/vmlinux")).unwrap();
    assert!(matches!(validate_launch_paths_readonly(&inst, Some(1)), Err(SandboxError::Config(_))));

    let other_sock = root.join("other.sock");
    fs::write(&other_sock, b"").unwrap();
    std::os::unix::fs::symlink(&other_sock, inst.join("vm.sock")).unwrap();
    let target = crate::macos_locks::StopTarget { generation: Some(1), allow_legacy_v1: false };
    assert!(matches!(
        crate::macos_locks::stop_supervisor_in(&inst, target, std::time::Duration::from_millis(50)),
        Err(SandboxError::Config(_))
    ));

    // Missing active.json with orphan gen-2 must fail scoped Some(0) wipe (preserving gen-2).
    let paths = crate::SandboxPaths::for_daemon(root.join("yori"), None, None, Some(root.clone()), None);
    let gen2 = paths.generation_dir(2);
    fs::create_dir_all(&gen2).unwrap();
    fs::write(gen2.join("disk.img"), b"keep").unwrap();
    let mgr = crate::SandboxManager::for_host(paths);
    assert!(mgr.wipe_stopped_generation(Some(0)).is_err());
    assert!(gen2.join("disk.img").is_file());
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn rejects_redirected_legacy_dir_on_normal_home() {
    let root = std::env::temp_dir().join(format!("yori-sb-leg-redir-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let outside = root.join("outside-data");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("disk.img"), b"unrelated-user-file").unwrap();
    let normal_home = root.join("user-home");
    let app_home = normal_home.join("Library/Application Support/Yori");
    fs::create_dir_all(app_home.join("sandbox")).unwrap();
    let legacy_dir = app_home.join("sandbox/default");
    std::os::unix::fs::symlink(&outside, &legacy_dir).unwrap();
    let paths =
        crate::SandboxPaths::for_daemon(normal_home.join(".yori"), Some(app_home), None, Some(normal_home), None);
    let adopted = crate::ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        legacy_dir: Some(legacy_dir.clone()),
        ..Default::default()
    };
    assert!(matches!(crate::instance::validate_persisted_legacy_dir(&adopted, &paths), Err(SandboxError::Config(_))));
    assert!(matches!(crate::migration::detect_legacy_instance(&paths, |_| false), Err(SandboxError::Config(_))));
    assert!(matches!(crate::reset::clear_generation_dir(&legacy_dir, true), Err(SandboxError::Config(_))));
    assert!(outside.join("disk.img").is_file(), "redirected legacy symlink target must never be wiped");
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn verifies_pinned_boot_and_rootfs_digests_against_tampering() {
    let root = std::env::temp_dir().join(format!("yori-sb-pin-digest-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let img_dir = root.join("img");
    fs::create_dir_all(&img_dir).unwrap();
    fs::write(img_dir.join("vmlinux"), b"good-kernel").unwrap();
    fs::write(img_dir.join("initrd.img"), b"good-initrd").unwrap();
    fs::write(img_dir.join("rootfs.img"), b"good-rootfs").unwrap();
    let manifest = ImageManifest {
        version: "0.3.0-debian12".into(),
        arch: "aarch64".into(),
        kernel: "vmlinux".into(),
        kernel_sha256: sha256_file(&img_dir.join("vmlinux")).unwrap(),
        initrd: "initrd.img".into(),
        initrd_sha256: sha256_file(&img_dir.join("initrd.img")).unwrap(),
        rootfs: "rootfs.img".into(),
        rootfs_sha256: sha256_file(&img_dir.join("rootfs.img")).unwrap(),
    };
    fs::write(img_dir.join(IMAGE_MANIFEST_FILE), serde_json::to_vec(&manifest).unwrap()).unwrap();
    let VerifiedImageStatus::Ready(snap) = inspect_base_image_verified(&img_dir, true) else {
        panic!("verified image should load");
    };
    assert!(snap.matches_disk(&snap.layout, true));
    fs::write(&snap.layout.kernel, b"evil-kernel").unwrap();
    assert!(!snap.matches_disk(&snap.layout, true));
    let inst = root.join("inst");
    fs::create_dir_all(&inst).unwrap();
    assert!(matches!(
        pin_boot_image_files(&inst, &snap.layout, Some(&snap.digests)),
        Err(SandboxError::ImageCorrupt(_))
    ));
    assert!(!inst.join("boot/vmlinux").exists());
    fs::write(&snap.layout.rootfs, b"evil-rootfs-longer").unwrap();
    assert!(matches!(
        crate::image_disk::ensure_instance_disk_verified(
            &snap.layout.rootfs,
            &inst.join("disk.img"),
            1,
            Some((snap.rootfs_stamp(), &snap.digests.rootfs_sha256)),
        ),
        Err(SandboxError::ImageCorrupt(_))
    ));
    assert!(!inst.join("disk.img").exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn ensure_instance_disk_verified_rejects_same_stamp_tampered_rootfs() {
    let root = std::env::temp_dir().join(format!("yori-sb-rootfs-tamper-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let base = root.join("base");
    let inst = root.join("gen-1");
    fs::create_dir_all(&base).unwrap();
    let rootfs = base.join("rootfs.img");
    fs::write(&rootfs, b"AAAA-original-rootfs-content-000").unwrap();
    let orig_sha = sha256_file(&rootfs).unwrap();
    let stamp = file_stamp(&rootfs).unwrap();
    // Simulate same-size, same-mtime in-place overwrite after verification.
    let meta_before = fs::metadata(&rootfs).unwrap();
    fs::write(&rootfs, b"BBBB-tampered-rootfs-content-000").unwrap();
    let _ = fs::File::options().write(true).open(&rootfs).unwrap().set_modified(meta_before.modified().unwrap());
    let disk = inst.join("disk.img");
    let err = crate::image_disk::ensure_instance_disk_verified(&rootfs, &disk, 1, Some((&stamp, &orig_sha)))
        .expect_err("in-place tampered rootfs must fail cloned-file digest verification");
    assert!(matches!(err, SandboxError::ImageCorrupt(_)), "unexpected error: {err}");
    assert!(!disk.exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn legacy_dual_keys_stop_older_orphans_and_pending_legacy_config_during_recovery() {
    let root = std::env::temp_dir().join(format!("yori-sb-leg-dual-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (yori_home, app_home) = (root.join("yori"), root.join("app"));
    let legacy = app_home.join("sandbox/default");
    fs::create_dir_all(&legacy).unwrap();
    fs::write(app_home.join("sandbox.toml"), "network = \"offline\"\n").unwrap();
    let (k1, k2) =
        (yori_net::DeviceKey::generate().unwrap().public(), yori_net::DeviceKey::generate().unwrap().public());
    crate::save_persisted_identity_at(
        &legacy.join("state.json"),
        &crate::PersistedSandboxIdentity {
            generation: 0,
            fingerprint: k1.fingerprint().hex(),
            public_key: k1.to_string(),
        },
    )
    .unwrap();
    // Corrupt identity.json alongside valid state.json must still discover & block k1 while refusing adoption.
    fs::write(legacy.join("identity.json"), b"{corrupt").unwrap();
    let paths =
        crate::SandboxPaths::for_daemon(yori_home, Some(app_home.clone()), Some(app_home), Some(root.clone()), None);
    assert_eq!(crate::instance::discover_legacy_identity_keys(&paths), vec![k1]);
    assert!(crate::instance::discover_legacy_identity_key(&paths).is_none());
    // Disagreement between identity.json (k2) and state.json (k1) blocks BOTH keys and fails load_identity.
    crate::save_persisted_identity_at(
        &legacy.join("identity.json"),
        &crate::PersistedSandboxIdentity {
            generation: 1,
            fingerprint: k2.fingerprint().hex(),
            public_key: k2.to_string(),
        },
    )
    .unwrap();
    let both = crate::instance::discover_legacy_identity_keys(&paths);
    assert!(both.contains(&k1) && both.contains(&k2));
    assert!(crate::instance::discover_legacy_identity_key(&paths).is_none());
    let active_leg = crate::ActiveState { active_generation: Some(1), legacy_dir: Some(legacy), ..Default::default() };
    assert!(matches!(active_leg.load_identity(&paths), crate::IdentityLoad::Corrupt(_)));

    // Missing active.json + orphan gen-1 + pending legacy sandbox.toml must refuse partial mutation.
    fs::create_dir_all(paths.generation_dir(1)).unwrap();
    let mgr = crate::SandboxManager::for_host(paths.clone());
    assert!(matches!(mgr.load_config_for_mutation(), Err(SandboxError::RecoveryRequired(_))));
    assert!(!paths.config_file().exists());

    // Explicit stop_extra_generations includes older orphan gen-1 when active_generation = 2, next_generation = 3.
    let active2 = crate::ActiveState { active_generation: Some(2), next_generation: 3, ..Default::default() };
    assert_eq!(crate::reset::stop_extra_generations(&active2, &paths).unwrap(), vec![1]);
    let _ = fs::remove_dir_all(&root);
}
