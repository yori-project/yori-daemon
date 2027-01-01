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
    use crate::image_publish::{
        ImageResolveCtx, acquire_image_cache_lock_with_timeout, resolve_base_image_cached_with_policy,
    };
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
    let paths = crate::SandboxPaths::for_daemon(root.join("yori"), Some(legacy_app), None, Some(root.clone()), None);
    let cache = std::sync::Mutex::new(None);
    let ctx = ImageResolveCtx { paths: &paths, cache: &cache, cancelled: &never, prefer_telemetry: false };
    let locked = resolve_base_image_cached_with_policy(ctx, None, &mut |_| {}, &held, true).unwrap();
    assert!(
        acquire_image_cache_lock_with_timeout(&legacy_img, &never, Duration::from_millis(80)).is_err(),
        "legacy image cache must remain locked while LockedBaseImage is held"
    );
    drop(locked);
    assert!(
        acquire_image_cache_lock_with_timeout(&legacy_img, &never, Duration::from_millis(200)).is_ok(),
        "legacy image cache lock must release once LockedBaseImage is dropped"
    );
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn image_publish_protects_unowned_backup_and_skips_absent_readonly_legacy() {
    use crate::image_publish::{ImageResolveCtx, resolve_base_image_cached_with_policy};
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("yori-sb-dl-backup-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let never = AtomicBool::new(false);

    // An unowned pre-existing `<target>.yori-prev` containing only `rootfs.img` must NEVER be deleted.
    let custom_target = root.join("custom-img");
    let foreign_prev = root.join("custom-img.yori-prev");
    let staging = root.join(".staging-image-999-1");
    fs::create_dir_all(&foreign_prev).unwrap();
    fs::write(foreign_prev.join("rootfs.img"), b"user-data").unwrap();
    fs::create_dir_all(&staging).unwrap();
    let custom_lock = acquire_image_cache_lock(&custom_target, &never).unwrap();
    let err = publish_staging_dir(&staging, &custom_target, &custom_lock)
        .expect_err("unowned .yori-prev directory must not be deleted");
    assert!(err.to_string().contains("unowned"), "unexpected error: {err}");
    assert_eq!(fs::read(foreign_prev.join("rootfs.img")).unwrap(), b"user-data");

    // A symlinked image target directory must be rejected without writing markers or renaming the symlink.
    let real_other = root.join("real-other");
    let link_target = root.join("link-img");
    fs::create_dir_all(&real_other).unwrap();
    std::os::unix::fs::symlink(&real_other, &link_target).unwrap();
    let sym_err = publish_staging_dir(&staging, &link_target, &custom_lock)
        .expect_err("symlinked image target must be rejected before modification");
    assert!(sym_err.to_string().contains("symlink"), "unexpected error: {sym_err}");
    assert!(fs::symlink_metadata(&link_target).unwrap().file_type().is_symlink());
    assert!(!real_other.join(".yori-image-backup").exists());
    drop(custom_lock);

    // A missing legacy cache under a read-only parent must be skipped without creating a lock file.
    let ro_app = root.join("ro-legacy-app");
    fs::create_dir_all(&ro_app).unwrap();
    fs::set_permissions(&ro_app, fs::Permissions::from_mode(0o555)).unwrap();
    let ro_paths =
        crate::SandboxPaths::for_daemon(root.join("yori-ro"), Some(ro_app.clone()), None, Some(root.clone()), None);
    let ro_lock = acquire_image_cache_lock(&ro_paths.image_dir(), &never).unwrap();
    let ro_cache = std::sync::Mutex::new(None);
    let cancelled = AtomicBool::new(true);
    let ro_ctx = ImageResolveCtx { paths: &ro_paths, cache: &ro_cache, cancelled: &cancelled, prefer_telemetry: false };
    let msg = resolve_base_image_cached_with_policy(ro_ctx, None, &mut |_| {}, &ro_lock, true)
        .err()
        .expect("cancelled download should error")
        .to_string();
    assert!(msg.contains("cancelled"), "absent read-only legacy cache must be skipped, got: {msg}");
    fs::set_permissions(&ro_app, fs::Permissions::from_mode(0o755)).unwrap();
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn verified_live_image_reclaims_leftover_owned_backup_but_preserves_unowned() {
    use crate::image_publish::{ImageResolveCtx, resolve_base_image_cached_with_policy};
    let root = std::env::temp_dir().join(format!("yori-sb-reclaim-prev-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = crate::SandboxPaths::for_daemon(root.join("yori"), None, None, Some(root.clone()), None);
    let img_dir = paths.image_dir();
    fs::create_dir_all(&img_dir).unwrap();
    for (name, bytes) in [("vmlinux", b"k".as_slice()), ("initrd.img", b"i"), ("rootfs.img", b"r")] {
        fs::write(img_dir.join(name), bytes).unwrap();
    }
    let manifest = crate::image::ImageManifest {
        version: "0.3.0-debian12".into(),
        arch: "aarch64".into(),
        kernel: "vmlinux".into(),
        kernel_sha256: crate::image::sha256_file(&img_dir.join("vmlinux")).unwrap(),
        initrd: "initrd.img".into(),
        initrd_sha256: crate::image::sha256_file(&img_dir.join("initrd.img")).unwrap(),
        rootfs: "rootfs.img".into(),
        rootfs_sha256: crate::image::sha256_file(&img_dir.join("rootfs.img")).unwrap(),
    };
    fs::write(img_dir.join(IMAGE_MANIFEST_FILE), serde_json::to_vec(&manifest).unwrap()).unwrap();
    let backup = img_dir.with_file_name("debian-arm64.yori-prev");
    fs::create_dir_all(&backup).unwrap();
    fs::write(backup.join("rootfs.img"), b"old").unwrap();
    fs::write(backup.join(".yori-image-backup"), b"yori-image-target:debian-arm64\n").unwrap();

    let never = AtomicBool::new(false);
    let lock = acquire_image_cache_lock(&img_dir, &never).unwrap();
    let cache = std::sync::Mutex::new(None);
    let ctx = ImageResolveCtx { paths: &paths, cache: &cache, cancelled: &never, prefer_telemetry: true };
    resolve_base_image_cached_with_policy(ctx, None, &mut |_| {}, &lock, true).unwrap();
    assert!(!backup.exists(), "verified live image must reclaim owned leftover .yori-prev backup");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn auto_mode_prefers_telemetry_image_and_disables_dynamic_memory_for_v02_images() {
    let root = std::env::temp_dir().join(format!("yori-sb-v02-telemetry-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = crate::SandboxPaths::for_daemon(root.join("yori"), None, None, Some(root.clone()), None);
    let img_dir = paths.image_dir();
    let v02 = crate::image::BaseImageLayout {
        version: "0.2.0-debian12".into(),
        kernel: img_dir.join("vmlinux"),
        initrd: img_dir.join("initrd.img"),
        rootfs: img_dir.join("rootfs.img"),
    };
    let v03 = crate::image::BaseImageLayout { version: "0.3.0-debian12".into(), ..v02.clone() };
    assert!(!crate::image_publish::image_layout_usable(&v02, false, true));
    assert!(crate::image_publish::image_layout_usable(&v02, false, false));
    assert!(crate::image_publish::image_layout_usable(&v03, false, true));
    let auto_cfg = crate::SandboxConfig::default();
    let launch_dir = root.join("gen-1");
    fs::create_dir_all(&launch_dir).unwrap();
    let spec_v02_path = crate::macos_runtime::write_launch_spec(
        crate::macos_runtime::LaunchSpecInput {
            paths: &paths,
            dir: &launch_dir,
            generation: 1,
            config: &auto_cfg,
            image: &crate::image::VerifiedImageSnapshot::unverified_for_test(v02),
            control_socket: launch_dir.join("vm.sock"),
        },
        img_dir.join("vmlinux"),
        img_dir.join("initrd.img"),
    )
    .unwrap();
    let spec_v02: crate::macos_runtime::LaunchSpec = serde_json::from_slice(&fs::read(spec_v02_path).unwrap()).unwrap();
    assert!(!spec_v02.dynamic_memory, "0.2.x base image lacks balloon telemetry and must not enable dynamic_memory");

    // Download manifest validation must enforce telemetry 0.3.0+ BEFORE fetching payloads in Auto mode.
    let v02_json = serde_json::json!({
        "version": "0.2.0-debian12", "arch": "aarch64",
        "kernel": "vmlinux", "kernel_sha256": "0",
        "initrd": "initrd.img", "initrd_sha256": "0",
        "rootfs": "rootfs.img", "rootfs_sha256": "0"
    })
    .to_string();
    assert!(crate::download::parse_and_validate_manifest(v02_json.as_bytes(), false).is_ok());
    let err = crate::download::parse_and_validate_manifest(v02_json.as_bytes(), true)
        .expect_err("Auto download must reject 0.2.x manifest before fetching payloads");
    assert!(err.to_string().contains("0.3.0+"), "unexpected error: {err}");
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn cached_manifest_and_sig_reject_fifo_and_undeletable_staged_daemon_fails_seed() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = std::env::temp_dir().join(format!("yori-sb-manifest-fifo-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let img_dir = root.join("img");
    fs::create_dir_all(&img_dir).unwrap();
    let fifo = img_dir.join(IMAGE_MANIFEST_FILE);
    let c_fifo = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
    assert!(matches!(
        crate::image::inspect_base_image_quick(&img_dir),
        crate::image::ImageStatus::Corrupt(m) if m.contains("regular file")
    ));

    fs::remove_file(&fifo).unwrap();
    fs::write(&fifo, b"{}").unwrap();
    let sig_fifo = img_dir.join(IMAGE_MANIFEST_SIG_FILE);
    let c_sig = std::ffi::CString::new(sig_fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_sig.as_ptr(), 0o600) }, 0);
    assert!(matches!(
        crate::image::inspect_base_image_with_policy(&img_dir, false),
        crate::image::ImageStatus::Corrupt(m) if m.contains("regular file")
    ));

    if unsafe { libc::geteuid() } != 0 {
        let seed_dir = root.join("seed");
        fs::create_dir_all(&seed_dir).unwrap();
        fs::write(seed_dir.join("yori-linux-aarch64"), b"old-binary").unwrap();
        fs::set_permissions(&seed_dir, fs::Permissions::from_mode(0o500)).unwrap();
        let err = crate::seed::sync_staged_daemon(&seed_dir, None)
            .expect_err("undeletable stale staged guest daemon must fail launch");
        fs::set_permissions(&seed_dir, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(err.to_string().contains("stale staged guest daemon"), "unexpected error: {err}");
    }
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn fifo_payload_symlinked_stop_dir_and_malformed_legacy_config_fail_closed() {
    let root = std::env::temp_dir().join(format!("yori-sb-codex55-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    // 1. FIFO at cached kernel payload rejects non-blockingly in both quick and full verification.
    let img_dir = root.join("img");
    fs::create_dir_all(&img_dir).unwrap();
    let manifest = crate::image::ImageManifest {
        version: "0.3.0-debian12".into(),
        arch: "aarch64".into(),
        kernel: "vmlinux".into(),
        kernel_sha256: "0".into(),
        initrd: "initrd.img".into(),
        initrd_sha256: "0".into(),
        rootfs: "rootfs.img".into(),
        rootfs_sha256: "0".into(),
    };
    fs::write(img_dir.join(IMAGE_MANIFEST_FILE), serde_json::to_vec(&manifest).unwrap()).unwrap();
    fs::write(img_dir.join("initrd.img"), b"i").unwrap();
    fs::write(img_dir.join("rootfs.img"), b"r").unwrap();
    let k_fifo = img_dir.join("vmlinux");
    let c_k = std::ffi::CString::new(k_fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_k.as_ptr(), 0o600) }, 0);
    assert!(matches!(
        crate::image::inspect_base_image_with_policy(&img_dir, true),
        crate::image::ImageStatus::Corrupt(m) if m.contains("regular file")
    ));

    // 2. Symlinked gen-1 directory is rejected before touching vm.lock or vm.sock on Stop.
    let foreign = root.join("other-install/gen-1");
    fs::create_dir_all(&foreign).unwrap();
    let link_gen1 = root.join("yori/sandbox/instances/default/gen-1");
    fs::create_dir_all(link_gen1.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&foreign, &link_gen1).unwrap();
    let stop_target = crate::macos_locks::StopTarget { generation: Some(1), allow_legacy_v1: false };
    let stop_err = crate::macos_locks::stop_supervisor_in(&link_gen1, stop_target, Duration::from_secs(1))
        .expect_err("symlinked generation dir must be rejected before Stop");
    assert!(stop_err.to_string().contains("symlinked"), "unexpected error: {stop_err}");

    // 3. Directory or dangling symlink at legacy sandbox.toml fails migration instead of skipping as absent.
    let cfg_home = root.join("cfg");
    fs::create_dir_all(&cfg_home).unwrap();
    std::os::unix::fs::symlink(root.join("missing-target.toml"), cfg_home.join("sandbox.toml")).unwrap();
    let paths = crate::SandboxPaths::for_daemon(root.join("yori2"), None, Some(cfg_home), Some(root.clone()), None);
    assert!(crate::instance::pending_legacy_config_problem(&paths).is_some());
    assert!(crate::instance::ensure_migrated_state(&paths, |_| false).is_err());
    assert!(!paths.config_file().exists());
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn instance_lock_acquisition_is_cancellable_when_held_by_another_process() {
    let root = std::env::temp_dir().join(format!("yori-sb-inst-lock-cancel-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = crate::SandboxPaths::for_daemon(root.join("yori"), None, None, Some(root.clone()), None);
    let holder = crate::macos_locks::acquire_instance_lock_cancellable(
        &paths.instance_root(),
        &AtomicBool::new(false),
        Duration::from_secs(5),
    )
    .unwrap();
    let mgr = std::sync::Arc::new(crate::SandboxManager::for_host(paths));
    let cancel_mgr = mgr.clone();
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(80));
        cancel_mgr.cancel_in_flight();
    });
    let err = mgr.acquire_instance_lock().err().expect("held sandbox.lock must cancel promptly");
    t.join().unwrap();
    assert!(err.to_string().contains("cancelled"), "unexpected error: {err}");
    drop(holder);
    let _ = fs::remove_dir_all(&root);
}
