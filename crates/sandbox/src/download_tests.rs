use super::*;

#[test]
fn refuses_to_overwrite_non_empty_custom_image_dir_with_unrelated_files() {
    let dir = std::env::temp_dir().join(format!("yori-sb-dl-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    assert!(ensure_safe_image_target(&dir).is_ok());

    fs::write(dir.join("manifest.json"), b"{}").unwrap();
    assert!(ensure_safe_image_target(&dir).is_ok());

    fs::write(dir.join("my-notes.txt"), b"keep me").unwrap();
    assert!(matches!(ensure_safe_image_target(&dir), Err(SandboxError::Config(_))));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cancelled_read_chunk_aborts_after_timeout_error() {
    struct TimedOutReader;
    impl Read for TimedOutReader {
        fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "slice timeout"))
        }
    }
    let cancelled = AtomicBool::new(true);
    let mut reader = TimedOutReader;
    let mut buf = [0u8; 16];
    let err = read_chunk_cancellable(&mut reader, &mut buf, &cancelled, "https://example.test/img")
        .expect_err("cancelled download must fail immediately");
    assert!(err.to_string().contains("cancelled"));
}

#[test]
fn recover_interrupted_image_publish_reclaims_verified_abandoned_staging_dirs_only() {
    let root = std::env::temp_dir().join(format!("yori-sb-dl-reclaim-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let image_dir = root.join("image");
    let foreign_staging = root.join(".staging-image-99999-12345-0");
    let other_target = root.join(".staging-image-88888-12345-0");
    let custom = root.join(format!(".staging-image-{}", std::process::id()));
    let outside = root.join("outside");
    for d in [&foreign_staging, &other_target, &custom, &outside] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(foreign_staging.join("rootfs.img"), b"unrelated-build").unwrap();
    fs::write(other_target.join("rootfs.img"), b"other-cache").unwrap();
    fs::write(other_target.join(".yori-image-staging"), b"yori-image-target:other\n").unwrap();
    fs::write(custom.join("keep.txt"), b"user file").unwrap();
    fs::write(outside.join("rootfs.img"), b"keep outside").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, root.join(".staging-image-77777")).unwrap();

    let never = AtomicBool::new(false);
    let lock = acquire_image_cache_lock(&image_dir, &never).unwrap();
    let owned_abandoned = create_unique_staging_dir(&image_dir, &lock).unwrap();
    fs::write(owned_abandoned.join("rootfs.img"), b"partial").unwrap();

    recover_interrupted_image_publish(&image_dir, &lock);
    assert!(!owned_abandoned.exists(), "daemon-owned abandoned staging dir must be reclaimed");
    assert!(foreign_staging.join("rootfs.img").is_file(), "unmarked sibling staging dir must be preserved");
    assert!(other_target.join("rootfs.img").is_file(), "staging dir owned by another target must be preserved");
    assert!(custom.join("keep.txt").is_file(), "staging dir with unrelated file must be preserved");
    assert!(outside.join("rootfs.img").is_file(), "symlink target must not be deleted");

    // Even if `image_dir` itself matches the staging naming pattern, recovery must never delete it,
    // and a leftover owner marker from a crash right after rename is cleaned up cleanly.
    let named_like_staging = root.join(".staging-image-42");
    fs::create_dir_all(&named_like_staging).unwrap();
    fs::write(named_like_staging.join(".yori-image-staging"), b"yori-image-target:.staging-image-42\n").unwrap();
    fs::write(named_like_staging.join("rootfs.img"), b"live").unwrap();
    recover_interrupted_image_publish(&named_like_staging, &lock);
    assert!(named_like_staging.join("rootfs.img").is_file(), "configured target itself must never be deleted");
    assert!(!named_like_staging.join(".yori-image-staging").exists(), "post-rename marker must be cleaned up");

    let unique = create_unique_staging_dir(&image_dir, &lock).unwrap();
    assert_ne!(unique, custom, "unique staging dir must never collide with or delete pre-existing custom dir");
    assert!(custom.join("keep.txt").is_file());
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn image_cache_lock_observes_cancellation_and_timeout_and_locks_legacy_cache() {
    use crate::image_publish::{ImageResolveCtx, acquire_image_cache_lock_with_timeout, resolve_base_image_cached};
    let root = std::env::temp_dir().join(format!("yori-sb-dl-lock-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let primary_img = root.join("yori/sandbox/images/debian-arm64");
    let legacy_app = root.join("app");
    let legacy_img = legacy_app.join("sandbox/images/debian-arm64");
    fs::create_dir_all(&legacy_img).unwrap();

    let never = AtomicBool::new(false);
    let held = acquire_image_cache_lock(&primary_img, &never).unwrap();

    // Contended lock must abort promptly on timeout and on cancellation.
    let err_to = acquire_image_cache_lock_with_timeout(&primary_img, &never, Duration::from_millis(80))
        .expect_err("contended image lock must time out");
    assert!(err_to.to_string().contains("timed out"), "unexpected error: {err_to}");

    let cancel = std::sync::Arc::new(AtomicBool::new(false));
    let c2 = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(60));
        c2.store(true, Ordering::SeqCst);
    });
    let started = Instant::now();
    let err_cancel = acquire_image_cache_lock_with_timeout(&primary_img, &cancel, Duration::from_secs(10))
        .expect_err("contended image lock must abort on cancellation");
    assert!(err_cancel.to_string().contains("cancelled"), "unexpected error: {err_cancel}");
    assert!(started.elapsed() < Duration::from_secs(2));

    // When resolving an unsigned dev image from legacy_image_dir, the legacy cache lock must stay held.
    for (name, bytes) in [("vmlinux", b"k".as_slice()), ("initrd.img", b"i"), ("rootfs.img", b"r")] {
        fs::write(legacy_img.join(name), bytes).unwrap();
    }
    let manifest = crate::image::ImageManifest {
        version: "0.3.0-debian12".into(),
        arch: "aarch64".into(),
        kernel: "vmlinux".into(),
        kernel_sha256: crate::image::sha256_file(&legacy_img.join("vmlinux")).unwrap(),
        initrd: "initrd.img".into(),
        initrd_sha256: crate::image::sha256_file(&legacy_img.join("initrd.img")).unwrap(),
        rootfs: "rootfs.img".into(),
        rootfs_sha256: crate::image::sha256_file(&legacy_img.join("rootfs.img")).unwrap(),
    };
    fs::write(legacy_img.join(IMAGE_MANIFEST_FILE), serde_json::to_vec(&manifest).unwrap()).unwrap();
    // SAFETY: unit test sets dev-unsigned opt-in strictly for local fixture resolution.
    unsafe { std::env::set_var(crate::image::ALLOW_UNSIGNED_ENV, "1") };
    let paths = crate::SandboxPaths::for_daemon(root.join("yori"), Some(legacy_app), None, Some(root.clone()), None);
    let cache = std::sync::Mutex::new(None);
    let ctx = ImageResolveCtx { paths: &paths, cache: &cache, cancelled: &never };
    let locked = resolve_base_image_cached(ctx, None, &mut |_| {}, &held).unwrap();
    assert!(
        acquire_image_cache_lock_with_timeout(&legacy_img, &never, Duration::from_millis(80)).is_err(),
        "legacy image cache must remain locked while LockedBaseImage is held"
    );
    drop(locked);
    assert!(
        acquire_image_cache_lock_with_timeout(&legacy_img, &never, Duration::from_millis(200)).is_ok(),
        "legacy image cache lock must release once LockedBaseImage is dropped"
    );
    // SAFETY: restore environment.
    unsafe { std::env::remove_var(crate::image::ALLOW_UNSIGNED_ENV) };
    let _ = fs::remove_dir_all(&root);
}
