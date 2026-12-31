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
