use super::*;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

#[test]
fn bounded_stream_terminates_subprocesses_holding_stdout_and_stderr() {
    let dst = std::env::temp_dir().join(format!("yori-stream-test-{}.bin", std::process::id()));
    let mut cmd = Command::new("sh");
    cmd.args(["-c", "(sleep 30) & yes 0123456789abcdef"]);
    let start = std::time::Instant::now();
    let bounds =
        StreamBounds { limit: 1024, timeout: Duration::from_secs(5), cancelled: Arc::new(AtomicBool::new(false)) };
    let err = stream_command_bounded(&mut cmd, None, &dst, bounds).expect_err("must reject oversized stream");
    assert!(matches!(err, SandboxError::Config(_)), "unexpected error: {err}");
    assert!(start.elapsed() < Duration::from_secs(5), "hung waiting for child stderr");
    assert!(!dst.exists(), "partial output must be removed");
}

#[test]
fn bounded_stream_aborts_stalled_child_on_timeout_and_cancel() {
    let dst = std::env::temp_dir().join(format!("yori-stall-test-{}.bin", std::process::id()));
    let mut cmd = Command::new("sh");
    cmd.args(["-c", "sleep 30"]);
    let start = std::time::Instant::now();
    let bounds =
        StreamBounds { limit: 1024, timeout: Duration::from_millis(200), cancelled: Arc::new(AtomicBool::new(false)) };
    let err = stream_command_bounded(&mut cmd, None, &dst, bounds).expect_err("must time out stalled child");
    assert!(matches!(err, SandboxError::HelperFailed(_)), "unexpected error: {err}");
    assert!(start.elapsed() < Duration::from_secs(3), "hung waiting for stalled child");
    assert!(!dst.exists());

    let cancelled = Arc::new(AtomicBool::new(false));
    let c2 = cancelled.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(120));
        c2.store(true, Ordering::SeqCst);
    });
    let mut cmd2 = Command::new("sh");
    cmd2.args(["-c", "sleep 30"]);
    let start2 = std::time::Instant::now();
    let bounds2 = StreamBounds { limit: 1024, timeout: Duration::from_secs(30), cancelled };
    let err2 = stream_command_bounded(&mut cmd2, None, &dst, bounds2).expect_err("must abort on cancellation");
    assert!(err2.to_string().contains("cancelled"), "unexpected error: {err2}");
    assert!(start2.elapsed() < Duration::from_secs(3));
}

#[test]
fn git_bundle_clears_inherited_git_dir_pointing_at_another_repo() {
    let root = std::env::temp_dir().join(format!("yori-git-env-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let repo_a = root.join("repo-a");
    let repo_b = root.join("repo-b");
    let staging = root.join("staging");
    for d in [&repo_a, &repo_b, &staging] {
        fs::create_dir_all(d).unwrap();
    }
    for (dir, file, body) in [(&repo_a, "secret.txt", "secret-from-a"), (&repo_b, "target.txt", "hello-from-b")] {
        assert!(Command::new("git").args(["-C", &dir.to_string_lossy(), "init", "-q"]).status().unwrap().success());
        assert!(
            Command::new("git")
                .args(["-C", &dir.to_string_lossy(), "config", "user.email", "t@example.com"])
                .status()
                .unwrap()
                .success()
        );
        assert!(
            Command::new("git")
                .args(["-C", &dir.to_string_lossy(), "config", "user.name", "T"])
                .status()
                .unwrap()
                .success()
        );
        fs::write(dir.join(file), body).unwrap();
        assert!(Command::new("git").args(["-C", &dir.to_string_lossy(), "add", file]).status().unwrap().success());
        assert!(
            Command::new("git")
                .args(["-C", &dir.to_string_lossy(), "commit", "-q", "-m", "init"])
                .status()
                .unwrap()
                .success()
        );
    }
    let canon_b = fs::canonicalize(&repo_b).unwrap();
    let dir_fd = open_verified_source_dir(&canon_b).unwrap();
    let mut cmd = Command::new("git");
    cmd.env("GIT_DIR", repo_a.join(".git")).args([
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.hooksPath=/dev/null",
        "bundle",
        "create",
        "-",
        "--all",
    ]);
    for var in INHERITED_GIT_ENV {
        cmd.env_remove(var);
    }
    let bundle = staging.join("b.bundle");
    let bounds = StreamBounds {
        limit: MAX_CLONE_ARCHIVE_BYTES,
        timeout: Duration::from_secs(10),
        cancelled: Arc::new(AtomicBool::new(false)),
    };
    stream_command_bounded(&mut cmd, Some(&dir_fd), &bundle, bounds).unwrap();

    let verify_dir = root.join("unpacked");
    assert!(
        Command::new("git")
            .args(["clone", "-q", &bundle.to_string_lossy(), &verify_dir.to_string_lossy()])
            .status()
            .unwrap()
            .success()
    );
    assert!(verify_dir.join("target.txt").is_file(), "must export target repo-b");
    assert!(!verify_dir.join("secret.txt").exists(), "must never leak repo-a via inherited GIT_DIR");
    let _ = fs::remove_dir_all(&root);
}
