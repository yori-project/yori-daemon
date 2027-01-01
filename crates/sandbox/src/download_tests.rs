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
    let abandoned = root.join(".staging-image-99999-12345-0");
    let custom = root.join(format!(".staging-image-{}", std::process::id()));
    let outside = root.join("outside");
    fs::create_dir_all(&abandoned).unwrap();
    fs::create_dir_all(&custom).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(abandoned.join("rootfs.img"), b"partial").unwrap();
    fs::write(custom.join("keep.txt"), b"user file").unwrap();
    fs::write(outside.join("rootfs.img"), b"keep outside").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, root.join(".staging-image-77777")).unwrap();

    let lock = acquire_image_cache_lock(&image_dir).unwrap();
    recover_interrupted_image_publish(&image_dir, &lock);
    assert!(!abandoned.exists(), "abandoned verified staging dir must be reclaimed");
    assert!(custom.join("keep.txt").is_file(), "staging dir with unrelated file must be preserved");
    assert!(outside.join("rootfs.img").is_file(), "symlink target must not be deleted");

    let unique = create_unique_staging_dir(&root, &lock).unwrap();
    assert_ne!(unique, custom, "unique staging dir must never collide with or delete pre-existing custom dir");
    assert!(custom.join("keep.txt").is_file());
    let _ = fs::remove_dir_all(&root);
}
