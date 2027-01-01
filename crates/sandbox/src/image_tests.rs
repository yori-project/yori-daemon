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
    assert!(matches!(validate_manifest_files(&dir, &manifest, true), ImageStatus::Ready(_)));
    fs::write(dir.join("vmlinux"), b"tampered").unwrap();
    assert!(matches!(validate_manifest_files(&dir, &manifest, true), ImageStatus::Corrupt(_)));

    let bad_path = ImageManifest { kernel: "../evil".into(), ..manifest };
    assert!(matches!(validate_manifest_files(&dir, &bad_path, false), ImageStatus::Corrupt(_)));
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
    assert!(matches!(pin_boot_image_files(&scratch_leg, &layout), Err(SandboxError::Config(_))));
    assert_eq!(fs::read(real_boot.join("vmlinux")).unwrap(), b"real-kernel");

    let file_link_inst = root.join("file-link-inst");
    fs::create_dir_all(file_link_inst.join("boot")).unwrap();
    std::os::unix::fs::symlink(real_boot.join("vmlinux"), file_link_inst.join("boot/vmlinux")).unwrap();
    assert!(matches!(pin_boot_image_files(&file_link_inst, &layout), Err(SandboxError::Config(_))));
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
