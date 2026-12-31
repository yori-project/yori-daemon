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
