use super::*;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread;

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

#[test]
fn empty_dot_git_inside_parent_repo_never_bundles_parent_history() {
    let root = std::env::temp_dir().join(format!("yori-parent-git-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let parent = root.join("parent");
    let child = parent.join("subproject");
    let staging = root.join("staging");
    fs::create_dir_all(child.join(".git")).unwrap();
    fs::create_dir_all(&staging).unwrap();
    assert!(Command::new("git").args(["-C", &parent.to_string_lossy(), "init", "-q"]).status().unwrap().success());
    assert!(
        Command::new("git")
            .args(["-C", &parent.to_string_lossy(), "config", "user.email", "t@example.com"])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["-C", &parent.to_string_lossy(), "config", "user.name", "T"])
            .status()
            .unwrap()
            .success()
    );
    fs::write(parent.join("parent-secret.txt"), "top-secret").unwrap();
    assert!(
        Command::new("git")
            .args(["-C", &parent.to_string_lossy(), "add", "parent-secret.txt"])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["-C", &parent.to_string_lossy(), "commit", "-q", "-m", "parent"])
            .status()
            .unwrap()
            .success()
    );

    let canon_child = fs::canonicalize(&child).unwrap();
    let dir_fd = open_verified_source_dir(&canon_child).unwrap();
    let res = package_host_project(
        &dir_fd,
        &canon_child,
        &staging,
        "subproject",
        Duration::from_secs(10),
        &Arc::new(AtomicBool::new(false)),
    );
    assert!(res.is_err(), "empty .git directory must fail instead of exporting parent repository");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn linked_git_worktree_file_is_rejected_instead_of_tarring_untracked_files() {
    let root = std::env::temp_dir().join(format!("yori-wt-git-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let wt = root.join("worktree");
    let staging = root.join("staging");
    fs::create_dir_all(&wt).unwrap();
    fs::create_dir_all(&staging).unwrap();
    fs::write(wt.join(".git"), "gitdir: /tmp/some-main/.git/worktrees/wt\n").unwrap();
    fs::write(wt.join(".env"), "SECRET=123").unwrap();

    let canon_wt = fs::canonicalize(&wt).unwrap();
    let dir_fd = open_verified_source_dir(&canon_wt).unwrap();
    let err = package_host_project(
        &dir_fd,
        &canon_wt,
        &staging,
        "wt",
        Duration::from_secs(10),
        &Arc::new(AtomicBool::new(false)),
    )
    .expect_err("linked worktree .git file must not fall back to tar");
    assert!(matches!(err, SandboxError::Config(_)), "unexpected error: {err}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn remove_generation_files_holds_vm_lock_and_cleans_legacy_staging() {
    let root = std::env::temp_dir().join(format!("yori-vm-lock-wipe-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let staging = root.join("staging");
    fs::create_dir_all(&staging).unwrap();
    fs::write(root.join("disk.img"), b"disk").unwrap();
    fs::write(staging.join("abandoned.tar.gz"), b"archive").unwrap();

    let guard = crate::macos_locks::acquire_vm_lock_nonblocking_in(&root).unwrap().expect("lock acquired");
    let err = crate::macos_runtime::remove_generation_files(&root, true).expect_err("must reject while locked");
    assert!(err.to_string().contains("still running"), "unexpected error: {err}");
    assert!(root.join("disk.img").exists());
    assert!(staging.exists());

    drop(guard);
    crate::macos_runtime::remove_generation_files(&root, true).expect("wipe after unlock");
    assert!(!root.join("disk.img").exists());
    assert!(!staging.exists(), "legacy staging archives must be removed on reset");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn fresh_launch_rejects_outdated_generationless_helper_while_legacy_adoption_allows_it() {
    let root = std::env::temp_dir().join(format!("yori-vm-gen-check-{}", std::process::id()));
    let paths = crate::SandboxPaths::for_daemon(root.join("yori-home"), None, None, Some(root.clone()), None);
    let v1_reply = crate::protocol::ControlResponse {
        ok: true,
        protocol_version: None,
        guest_protocol: None,
        generation: None,
        phase: "running".into(),
        error: None,
        pubkey: Some("ed25519:test".into()),
        fingerprint: Some("1122334455667788".into()),
        udp_port: Some(41234),
        network: Some(crate::NetworkMode::Internet),
        pid: Some(4242),
        config_hash: None,
        guest_path: None,
        method: None,
        effective_cpus: Some(4),
        effective_memory_mib: Some(4096),
        target_memory_mib: Some(4096),
        effective_mounts: Some(Vec::new()),
        effective_rosetta: None,
        rosetta_warning: None,
        network_warning: None,
    };
    let fresh = crate::ActiveState { active_generation: Some(2), ..crate::ActiveState::default() };
    assert!(!crate::macos_runtime::supervisor_matches_state(&v1_reply, &fresh));
    let err = crate::macos_helper::evaluate_ready_reply(&paths, &fresh, &v1_reply, (Some(4242), false))
        .expect("must fail fast for outdated fresh helper")
        .expect_err("must reject generation-less fresh helper");
    assert!(err.to_string().contains("outdated"), "unexpected error: {err}");

    let adopted = crate::ActiveState {
        active_generation: Some(1),
        legacy_dir: Some(root.join("legacy")),
        ..crate::ActiveState::default()
    };
    assert!(crate::macos_runtime::supervisor_matches_state(&v1_reply, &adopted));
    let err = crate::macos_helper::evaluate_ready_reply(&paths, &adopted, &v1_reply, (Some(4242), false))
        .expect("must reject newly spawned outdated helper even for legacy_dir")
        .expect_err("must reject generation-less newly spawned helper");
    assert!(err.to_string().contains("outdated"), "unexpected error: {err}");
    assert!(crate::macos_helper::evaluate_ready_reply(&paths, &adopted, &v1_reply, (None, false)).is_some());
}

#[test]
fn clone_requires_guest_protocol_v2_even_on_v2_supervisor() {
    let key = yori_net::DeviceKey::generate().unwrap().public();
    let fp = key.fingerprint().hex();
    let state = crate::ActiveState { active_generation: Some(1), ..crate::ActiveState::default() };
    let persisted =
        crate::PersistedSandboxIdentity { generation: 1, public_key: key.to_string(), fingerprint: fp.clone() };
    let target = crate::CloneTarget { generation: 1, public_key: key.to_string(), udp_addr: "127.0.0.1:41234".into() };
    let mut reply = crate::protocol::ControlResponse {
        ok: true,
        protocol_version: Some(2),
        guest_protocol: None,
        generation: Some(1),
        phase: "running".into(),
        error: None,
        pubkey: Some(key.to_string()),
        fingerprint: Some(fp),
        udp_port: Some(41234),
        network: Some(crate::NetworkMode::Internet),
        pid: Some(4242),
        config_hash: None,
        guest_path: None,
        method: None,
        effective_cpus: Some(4),
        effective_memory_mib: Some(4096),
        target_memory_mib: Some(4096),
        effective_mounts: Some(Vec::new()),
        effective_rosetta: None,
        rosetta_warning: None,
        network_warning: None,
    };
    let err = crate::macos_runtime::verify_live_clone_reply(&reply, &state, &target, &persisted)
        .expect_err("old guest image without guest_protocol >= 2 must be rejected");
    assert!(err.to_string().contains("bounded project cloning"), "unexpected error: {err}");

    reply.guest_protocol = Some(2);
    reply.pubkey = Some(key.to_string().to_ascii_uppercase());
    assert_eq!(reply.endpoint().unwrap().public_key, key.to_string(), "endpoint must canonicalize valid keys");
    crate::macos_runtime::verify_live_clone_reply(&reply, &state, &target, &persisted)
        .expect("guest_protocol 2 with uppercase key must normalize and pass");

    let mut stopping = reply.clone();
    stopping.phase = "stopping".into();
    let err = crate::macos_runtime::verify_live_clone_reply(&stopping, &state, &target, &persisted)
        .expect_err("stopping supervisor must be rejected before clone transfer");
    assert!(err.to_string().contains("no longer running"), "unexpected error: {err}");

    let mut failed = reply.clone();
    failed.ok = false;
    failed.phase = "error".into();
    let err = crate::macos_runtime::verify_live_clone_reply(&failed, &state, &target, &persisted)
        .expect_err("errored supervisor must be rejected before clone transfer");
    assert!(err.to_string().contains("no longer running"), "unexpected error: {err}");
}

#[cfg(unix)]
#[test]
fn verify_helper_protocol_does_not_block_when_grandchild_inherits_stdout() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("yori-helper-probe-nonblock-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let helper = root.join("yori-vm");
    // Wrapper prints "2" and spawns a sleeping grandchild that inherits stdout.
    fs::write(&helper, "#!/bin/sh\n(sleep 30) &\nprintf '2\\n'\nexit 0\n").unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();
    let start = std::time::Instant::now();
    crate::macos_helper::verify_helper_protocol(&helper)
        .expect("probe must succeed without blocking on grandchild stdout");
    assert!(start.elapsed() < Duration::from_secs(3), "probe blocked on inherited stdout: {:?}", start.elapsed());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn status_from_reply_preserves_live_policy_and_restart_needed_when_starting() {
    let root = std::env::temp_dir().join(format!("yori-sb-starting-policy-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = crate::SandboxPaths::for_daemon(root.join("yori"), None, None, Some(root.clone()), None);
    fs::create_dir_all(&root).unwrap();
    let mount = crate::MountSpec::new(root.join("proj"), "proj".into());
    let reply = crate::protocol::ControlResponse {
        ok: true,
        protocol_version: Some(2),
        guest_protocol: Some(2),
        generation: Some(1),
        phase: "starting".into(),
        error: None,
        pubkey: None,
        fingerprint: None,
        udp_port: None,
        network: Some(crate::NetworkMode::Full),
        pid: Some(4242),
        config_hash: Some("stale-boot-hash".into()),
        guest_path: None,
        method: None,
        effective_cpus: Some(6),
        effective_memory_mib: Some(8192),
        target_memory_mib: Some(3072),
        effective_mounts: Some(vec![mount.clone()]),
        effective_rosetta: Some(false),
        rosetta_warning: Some("Rosetta not installed".into()),
        network_warning: Some("DHCP timed out".into()),
    };
    let st = crate::macos_runtime::status_from_reply(&paths, &crate::ActiveState::default(), &reply);
    assert_eq!(st.phase, crate::SandboxPhase::Starting);
    assert!(st.endpoint.is_none());
    assert!(st.restart_needed, "restart_needed must be preserved when guest channel drops to starting");
    let lp = st.live_policy.expect("live_policy must be preserved when guest channel drops to starting");
    assert_eq!(lp.network, Some(crate::NetworkMode::Full));
    assert_eq!(lp.effective_cpus, Some(6));
    assert_eq!(lp.effective_memory_mib, Some(8192));
    assert_eq!(lp.target_memory_mib, Some(3072));
    assert_eq!(lp.effective_mounts, Some(vec![mount]));
    assert_eq!(lp.effective_rosetta, Some(false));
    assert_eq!(lp.rosetta_warning.as_deref(), Some("Rosetta not installed"));
    assert_eq!(lp.network_warning.as_deref(), Some("DHCP timed out"));
    let mut mismatch = crate::SandboxStatus::with_phase(crate::SandboxPhase::IdentityMismatch, "corrupt identity");
    crate::macos_runtime::apply_live_policy_from_reply(&paths, &crate::ActiveState::default(), &reply, &mut mismatch);
    assert_eq!(mismatch.phase, crate::SandboxPhase::IdentityMismatch);
    assert!(mismatch.endpoint.is_none());
    assert!(mismatch.restart_needed);
    assert_eq!(mismatch.live_policy.as_ref().and_then(|p| p.network), Some(crate::NetworkMode::Full));
    let expired =
        std::time::Instant::now().checked_sub(Duration::from_millis(1)).unwrap_or_else(std::time::Instant::now);
    assert!(
        crate::clone_stream::StreamBounds::for_deadline(1024, expired, Arc::new(AtomicBool::new(false))).is_err(),
        "expired shared packaging deadline must reject subsequent git subprocesses"
    );
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn spawn_detached_helper_hands_off_vm_lock_without_unlocked_gap() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("yori-vm-lock-handoff-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let helper = root.join("fake-helper.sh");
    fs::write(&helper, "#!/bin/sh\nexec sleep 2\n").unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();
    let launch = root.join("launch.json");
    fs::write(&launch, "{}").unwrap();

    let guard = crate::macos_locks::acquire_vm_lock_nonblocking_in(&root).unwrap().expect("lock acquired");
    let spawned =
        crate::macos_helper::spawn_detached_helper(&helper, &launch, &root.join("startup.err"), Some(guard)).unwrap();
    assert_eq!(
        crate::macos_locks::vm_lock_state_in(&root),
        crate::macos_locks::VmLockState::Held,
        "child must keep vm.lock continuously held after parent handoff"
    );
    spawned.terminate_if_running();
    assert_eq!(
        crate::macos_locks::vm_lock_state_in(&root),
        crate::macos_locks::VmLockState::Unlocked,
        "vm.lock must release once child terminates"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn package_host_project_exports_colliding_branch_and_tag_names_without_stash() {
    let root = std::env::temp_dir().join(format!("yori-sb-git-ambiguous-ref-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (repo, staging) = (root.join("repo"), root.join("staging"));
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&staging).unwrap();
    for args in [&["init", "-q", "-b", "feature"][..], &["config", "user.email", "t@e"], &["config", "user.name", "T"]]
    {
        assert!(Command::new("git").args(args).current_dir(&repo).status().unwrap().success());
    }
    fs::write(repo.join("a.txt"), "orig-a\n").unwrap();
    assert!(Command::new("git").args(["add", "."]).current_dir(&repo).status().unwrap().success());
    assert!(Command::new("git").args(["commit", "-q", "-m", "init"]).current_dir(&repo).status().unwrap().success());
    assert!(
        Command::new("git")
            .args(["tag", "-a", "feature", "-m", "colliding tag", "HEAD"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    fs::write(repo.join("a.txt"), "stashed\n").unwrap();
    assert!(
        Command::new("git")
            .args(["stash", "push", "-q", "-m", "secret"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );

    let canonical = fs::canonicalize(&repo).unwrap();
    let dir_fd = open_verified_source_dir(&canonical).unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let packaged = package_host_project(&dir_fd, &canonical, &staging, "repo", Duration::from_secs(30), &cancel)
        .expect("repo with colliding branch/tag names must bundle cleanly");
    let out = Command::new("git").args(["bundle", "list-heads"]).arg(&packaged.path).output().unwrap();
    assert!(out.status.success());
    let heads = String::from_utf8_lossy(&out.stdout);
    assert!(heads.contains(" HEAD\n") || heads.ends_with(" HEAD"), "missing HEAD in:\n{heads}");
    assert!(heads.contains(" refs/heads/feature"), "missing colliding branch in:\n{heads}");
    assert!(heads.contains(" refs/tags/feature"), "missing colliding tag in:\n{heads}");
    assert!(!heads.contains("refs/stash"), "stash must never be exported:\n{heads}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn package_host_project_rejects_git_replace_refs() {
    let root = std::env::temp_dir().join(format!("yori-sb-git-replace-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (repo, staging) = (root.join("repo"), root.join("staging"));
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&staging).unwrap();
    for args in [&["init", "-q", "-b", "main"][..], &["config", "user.email", "t@e"], &["config", "user.name", "T"]] {
        assert!(Command::new("git").args(args).current_dir(&repo).status().unwrap().success());
    }
    fs::write(repo.join("f.txt"), "first\n").unwrap();
    assert!(Command::new("git").args(["add", "."]).current_dir(&repo).status().unwrap().success());
    assert!(Command::new("git").args(["commit", "-q", "-m", "c1"]).current_dir(&repo).status().unwrap().success());
    let c1 =
        String::from_utf8(Command::new("git").args(["rev-parse", "HEAD"]).current_dir(&repo).output().unwrap().stdout)
            .unwrap()
            .trim()
            .to_string();
    fs::write(repo.join("f.txt"), "second\n").unwrap();
    assert!(Command::new("git").args(["commit", "-aq", "-m", "c2"]).current_dir(&repo).status().unwrap().success());
    assert!(Command::new("git").args(["replace", "HEAD", &c1]).current_dir(&repo).status().unwrap().success());
    let canonical = fs::canonicalize(&repo).unwrap();
    let dir_fd = open_verified_source_dir(&canonical).unwrap();
    let err = package_host_project(
        &dir_fd,
        &canonical,
        &staging,
        "repo",
        Duration::from_secs(30),
        &Arc::new(AtomicBool::new(false)),
    )
    .expect_err("refs/replace must be refused");
    assert!(err.to_string().contains("refs/replace"), "unexpected error: {err}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn redirected_native_dir_and_live_socket_without_vm_lock_fail_closed() {
    let root = std::env::temp_dir().join(format!("yori-sb-nat-sock-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (real_home, scratch_home) = (root.join("real"), root.join("scratch"));
    let real_default = real_home.join("sandbox/instances/default");
    let real_gen1 = real_default.join("gen-1");
    fs::create_dir_all(&real_gen1).unwrap();
    fs::write(real_gen1.join("disk.img"), b"precious").unwrap();
    fs::create_dir_all(scratch_home.join("sandbox/instances")).unwrap();
    std::os::unix::fs::symlink(&real_default, scratch_home.join("sandbox/instances/default")).unwrap();
    let scratch_paths = crate::SandboxPaths::for_daemon(scratch_home.clone(), None, None, Some(root.clone()), None);
    assert!(crate::inspect_active_state(&scratch_paths, |_| false).is_err());
    assert!(crate::reset_fs::remove_generation_files(&scratch_paths.generation_dir(1), false).is_err());
    assert!(real_gen1.join("disk.img").is_file(), "symlinked native parent must never delete real disk");

    // Live control.sock with no vm.lock must block remove_generation_files and never be unlinked as dead.
    let live_gen = root.join("live-gen");
    fs::create_dir_all(&live_gen).unwrap();
    let sock = crate::SandboxPaths::control_socket_in(&live_gen);
    let _listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    assert!(crate::reset_fs::remove_generation_files(&live_gen, false).is_err());
    assert!(sock.exists(), "live control.sock must not be removed");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn redirected_sandbox_root_active_gen_lock_and_non_ascii_mount_names_are_safe() {
    let root = std::env::temp_dir().join(format!("yori-sb-iso-mount-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (other_home, scratch_home) = (root.join("other"), root.join("scratch"));
    let other_sb = other_home.join("sandbox");
    fs::create_dir_all(&other_sb).unwrap();
    fs::write(other_sb.join("config.toml"), "network = \"offline\"\n").unwrap();
    fs::create_dir_all(&scratch_home).unwrap();
    std::os::unix::fs::symlink(&other_sb, scratch_home.join("sandbox")).unwrap();
    let scratch_paths = crate::SandboxPaths::for_daemon(scratch_home.clone(), None, None, Some(root.clone()), None);
    let mgr = crate::SandboxManager::for_host(scratch_paths.clone());
    assert!(mgr.load_config_for_mutation().is_err(), "must reject redirected sandbox root before config mutation");
    assert!(mgr.save_config_scalars_only(&crate::SandboxConfig::default()).is_err());
    assert!(mgr.acquire_instance_lock().is_err(), "must reject symlinked root before creating sandbox.lock");
    assert!(!other_sb.join("instances/default/sandbox.lock").exists());

    // Symlinked active gen-1 with existing active.json must fail with RecoveryRequired.
    let sym_home = root.join("sym-gen");
    let sym_paths = crate::SandboxPaths::for_daemon(sym_home.clone(), None, None, Some(root.clone()), None);
    let external_gen = root.join("external-gen");
    fs::create_dir_all(&external_gen).unwrap();
    fs::create_dir_all(sym_paths.instance_root()).unwrap();
    std::os::unix::fs::symlink(&external_gen, sym_paths.generation_dir(1)).unwrap();
    crate::ActiveState { active_generation: Some(1), next_generation: 2, ..Default::default() }
        .save(&sym_paths.active_state_file())
        .unwrap();
    assert!(matches!(crate::inspect_active_state(&sym_paths, |_| false), Err(SandboxError::RecoveryRequired(_))));

    // Non-ASCII folder name must never derive a leading-hyphen mount name.
    let jp = root.join("日本");
    fs::create_dir_all(&jp).unwrap();
    let mut cfg = crate::SandboxConfig::default();
    let spec = cfg.add_mount(jp, &sym_paths).unwrap();
    assert!(!spec.guest_name.starts_with('-'), "derived mount name must not start with '-': {}", spec.guest_name);

    // Dangling config.toml symlink must fail closed rather than looking absent.
    let dang_home = root.join("dangling-cfg");
    fs::create_dir_all(dang_home.join("sandbox")).unwrap();
    std::os::unix::fs::symlink(root.join("missing-target.toml"), dang_home.join("sandbox/config.toml")).unwrap();
    let dang_paths = crate::SandboxPaths::for_daemon(dang_home, None, None, Some(root.clone()), None);
    assert!(crate::SandboxConfig::load_strict_detailed(&dang_paths.config_file()).is_err());

    // Scratch home with sandbox/images symlinked into real ~/.yori/sandbox must be refused.
    let real_images = root.join(".yori/sandbox/images");
    fs::create_dir_all(&real_images).unwrap();
    let img_scratch = root.join("img-scratch");
    fs::create_dir_all(img_scratch.join("sandbox")).unwrap();
    std::os::unix::fs::symlink(&real_images, img_scratch.join("sandbox/images")).unwrap();
    let img_paths = crate::SandboxPaths::for_daemon(img_scratch, None, None, Some(root.clone()), None);
    assert!(img_paths.ensure_unredirected_image_dir().is_err());
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn status_for_lock_state_detects_live_socket_without_vm_lock() {
    let root = std::env::temp_dir().join(format!("yori-sb-sock-status-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let sock = root.join("vm.sock");
    let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    let status = crate::macos_runtime::status_for_lock_state(&root, crate::macos_locks::VmLockState::Unlocked)
        .expect("live vm.sock without vm.lock must report SupervisorUnreachable");
    assert_eq!(status.phase, crate::SandboxPhase::SupervisorUnreachable);
    drop(listener);
    assert!(
        crate::macos_runtime::status_for_lock_state(&root, crate::macos_locks::VmLockState::Unlocked).is_none(),
        "stale vm.sock without a listener should not block Off status"
    );
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn rollback_legacy_cache_isolation_and_launch_output_preflight_enforce_safety() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("yori-sb-c72-guards-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let active = root.join("inst/active.json");
    fs::create_dir_all(active.parent().unwrap()).unwrap();
    fs::write(&active, b"{\"new\":true}").unwrap();
    crate::paths::rollback_active_state_file(&active, Some(b"{\"old\":true}")).unwrap();
    assert_eq!(fs::read(&active).unwrap(), b"{\"old\":true}");
    assert_eq!(fs::metadata(&active).unwrap().permissions().mode() & 0o777, 0o600);
    crate::paths::rollback_active_state_file(&active, None).unwrap();
    assert!(!active.exists());

    // Scratch YORI_HOME with legacy_app_home pointing at real ~/.yori must not touch real image cache.
    let real_yori = root.join(".yori");
    fs::create_dir_all(real_yori.join("sandbox/images/debian-arm64")).unwrap();
    let scratch = crate::SandboxPaths::for_daemon(
        root.join("scratch-home"),
        Some(real_yori.clone()),
        None,
        Some(root.clone()),
        None,
    );
    assert!(scratch.legacy_image_dir().is_none(), "scratch home must not use ~/.yori as legacy image cache");
    assert!(scratch.ensure_not_real_user_image_cache(&real_yori.join("sandbox/images/debian-arm64")).is_err());

    // Read-only launch preflight must reject symlinked startup.err and directory launch.json before stopping VM.
    let inst = root.join("gen-1");
    fs::create_dir_all(&inst).unwrap();
    std::os::unix::fs::symlink(root.join("outside.log"), inst.join("startup.err")).unwrap();
    assert!(crate::image::validate_launch_paths_readonly(&inst, None).is_err());
    fs::remove_file(inst.join("startup.err")).unwrap();
    fs::create_dir_all(inst.join("launch.json")).unwrap();
    assert!(crate::image::validate_launch_paths_readonly(&inst, None).is_err());

    // Helper protocol probe must accept v2 helper and reject legacy helper before restart stops VM.
    let v2_helper = root.join("yori-vm-v2.sh");
    fs::write(&v2_helper, "#!/bin/sh\n[ \"$1\" = protocol-version ] && echo 2 && exit 0\nexit 2\n").unwrap();
    fs::set_permissions(&v2_helper, fs::Permissions::from_mode(0o755)).unwrap();
    crate::macos_helper::verify_helper_protocol(&v2_helper).expect("v2 helper must pass protocol probe");
    let old_helper = root.join("yori-vm-old.sh");
    fs::write(&old_helper, "#!/bin/sh\nexit 2\n").unwrap();
    fs::set_permissions(&old_helper, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(crate::macos_helper::verify_helper_protocol(&old_helper).is_err());

    // Redirected vm.lock and vm.sock symlinks must never be followed during adoption or launch.
    let (foreign, local) = (root.join("foreign"), root.join("local"));
    fs::create_dir_all(&foreign).unwrap();
    fs::create_dir_all(&local).unwrap();
    let _foreign_lock = crate::macos_locks::acquire_vm_lock_nonblocking_in(&foreign).unwrap().unwrap();
    let _foreign_sock = std::os::unix::net::UnixListener::bind(foreign.join("vm.sock")).unwrap();
    std::os::unix::fs::symlink(foreign.join("vm.lock"), local.join("vm.lock")).unwrap();
    std::os::unix::fs::symlink(foreign.join("vm.sock"), local.join("vm.sock")).unwrap();
    assert!(matches!(crate::macos_locks::vm_lock_state_in(&local), crate::macos_locks::VmLockState::Unknown(_)));
    assert!(crate::macos_locks::acquire_vm_lock_nonblocking_in(&local).is_err());
    assert!(!crate::macos_runtime::is_non_symlink_socket(&local.join("vm.sock")));
    let _ = fs::remove_dir_all(&root);
}

fn sample_running_reply(key: String) -> crate::protocol::ControlResponse {
    crate::protocol::ControlResponse {
        ok: true,
        phase: "running".into(),
        error: None,
        udp_port: Some(41000),
        pubkey: Some(key),
        fingerprint: None,
        config_hash: Some("stale-hash".into()),
        protocol_version: Some(2),
        guest_protocol: Some(2),
        generation: Some(1),
        pid: Some(4242),
        guest_path: None,
        method: None,
        effective_mounts: Some(vec![]),
        network: Some(crate::NetworkMode::Offline),
        effective_cpus: Some(4),
        effective_memory_mib: Some(4096),
        target_memory_mib: Some(2048),
        effective_rosetta: None,
        rosetta_warning: None,
        network_warning: None,
    }
}

#[cfg(unix)]
#[test]
fn missing_enrolled_disk_surfaces_recovery_with_live_policy_and_blocks_clones() {
    let root = std::env::temp_dir().join(format!("yori-sb-missing-disk-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = crate::SandboxPaths::for_daemon(root.join("home"), None, None, Some(root.clone()), None);
    let gen_dir = paths.generation_dir(1);
    fs::create_dir_all(&gen_dir).unwrap();
    let key = yori_net::DeviceKey::generate().unwrap().public().to_string();
    let fp = crate::derive_key_fingerprint(&key).unwrap();
    let id = crate::PersistedSandboxIdentity { generation: 1, fingerprint: fp, public_key: key.clone() };
    crate::save_persisted_identity_at(&gen_dir.join("identity.json"), &id).unwrap();
    let state = crate::ActiveState {
        active_generation: Some(1),
        next_generation: 2,
        enrolled_public_key: Some(key.clone()),
        ..Default::default()
    };
    state.save(&paths.active_state_file()).unwrap();

    // Enrolled generation without disk.img must require recovery before accepting a live supervisor.
    let mut st =
        crate::identity::check_disk_identity_status(&state, &paths, crate::identity::is_regular_disk_file(&gen_dir))
            .expect("missing enrolled disk must trigger RecoveryRequired");
    assert_eq!(st.phase, crate::SandboxPhase::RecoveryRequired);
    assert!(st.endpoint.is_none());
    crate::macos_runtime::apply_live_policy_from_reply(&paths, &state, &sample_running_reply(key.clone()), &mut st);
    assert_eq!(st.phase, crate::SandboxPhase::RecoveryRequired);
    assert_eq!(st.live_policy.as_ref().and_then(|p| p.effective_cpus), Some(4));
    assert!(st.restart_needed);
    assert!(matches!(
        crate::instance::validate_startable_state(&state, &paths),
        Err(crate::SandboxError::RecoveryRequired(_))
    ));
    let target = crate::CloneTarget { generation: 1, public_key: key, udp_addr: "127.0.0.1:41000".into() };
    let clone_err = crate::macos_runtime::verify_running_identity(
        &paths,
        &state,
        &gen_dir,
        &target,
        std::time::Duration::from_millis(200),
    );
    assert!(matches!(clone_err, Err(crate::SandboxError::RecoveryRequired(_))));
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn scan_persisted_generation_keys_rejects_redirected_native_root() {
    let root = std::env::temp_dir().join(format!("yori-sb-scan-redir-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let real_yori = root.join(".yori");
    let real_gen1 = real_yori.join("sandbox/instances/default/gen-1");
    fs::create_dir_all(&real_gen1).unwrap();
    let real_key = yori_net::DeviceKey::generate().unwrap().public().to_string();
    let fp = crate::derive_key_fingerprint(&real_key).unwrap();
    crate::save_persisted_identity_at(
        &real_gen1.join("identity.json"),
        &crate::PersistedSandboxIdentity { generation: 1, fingerprint: fp, public_key: real_key },
    )
    .unwrap();

    let scratch_home = root.join("scratch-home");
    fs::create_dir_all(&scratch_home).unwrap();
    std::os::unix::fs::symlink(real_yori.join("sandbox"), scratch_home.join("sandbox")).unwrap();
    let paths = crate::SandboxPaths::for_daemon(scratch_home, None, None, Some(root.clone()), None);
    let mgr = crate::SandboxManager::for_host(paths);
    let (keys, err) = mgr.scan_persisted_generation_keys();
    assert!(keys.is_empty(), "redirected scratch sandbox must never read real home's keys");
    assert!(err.is_some(), "redirected scratch sandbox must surface a scan diagnostic");
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn remove_disk_files_durably_deletes_disks_before_identity_allowing_crash_recovery() {
    let root = std::env::temp_dir().join(format!("yori-sb-disk-first-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = crate::SandboxPaths::for_daemon(root.join("home"), None, None, Some(root.clone()), None);
    let gen_dir = paths.generation_dir(1);
    fs::create_dir_all(&gen_dir).unwrap();
    let key = yori_net::DeviceKey::generate().unwrap().public().to_string();
    let fp = crate::derive_key_fingerprint(&key).unwrap();
    crate::save_persisted_identity_at(
        &gen_dir.join("identity.json"),
        &crate::PersistedSandboxIdentity { generation: 1, fingerprint: fp, public_key: key.clone() },
    )
    .unwrap();
    fs::write(gen_dir.join("disk.img"), b"disk-bytes").unwrap();
    crate::reset_fs::remove_disk_files_durably(&gen_dir).unwrap();
    assert!(!gen_dir.join("disk.img").exists(), "disk.img must be removed first");
    assert!(gen_dir.join("identity.json").is_file(), "identity.json must remain intact until disk is removed");
    // Even if identity.json were removed next before crash, recovery must still allow completing wipe.
    fs::remove_file(gen_dir.join("identity.json")).unwrap();
    let policy = crate::reset_fs::WipeIdentityPolicy::ConfirmedOnDisk {
        expected_gen: Some(1),
        expected_key: Some(key.as_str()),
    };
    crate::reset_fs::remove_verified_generation_files(&gen_dir, false, policy)
        .expect("partial wipe after disk removal must complete automatically");
    assert!(!gen_dir.exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn validate_startable_state_rejects_unsupported_uefi_cloud_format() {
    let root = std::env::temp_dir().join(format!("yori-sb-uefi-reject-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = crate::SandboxPaths::for_daemon(root.join("home"), None, None, Some(root.clone()), None);
    let mut state = crate::ActiveState { format: crate::InstanceFormat::UefiCloud, ..Default::default() };
    let err = crate::instance::validate_startable_state(&state, &paths).unwrap_err();
    assert!(matches!(err, crate::SandboxError::RecoveryRequired(ref m) if m.contains("uefi-cloud")));
    crate::macos_runtime::clear_reset_state(&mut state);
    assert_eq!(state.format, crate::InstanceFormat::LegacyDirectBoot);
    crate::instance::validate_startable_state(&state, &paths)
        .expect("resetting a uefi-cloud state must restore the startable format");
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn bounded_stream_aborts_when_descendant_keeps_only_stderr_open() {
    let mut cmd = std::process::Command::new("sh");
    // Direct child closes stdout and exits 0 immediately, while a grandchild keeps only stderr open.
    cmd.args(["-c", "(sleep 30 >/dev/null) & exit 0"]);
    let bounds = crate::clone_stream::StreamBounds {
        limit: 4096,
        timeout: Duration::from_millis(200),
        cancelled: Arc::new(AtomicBool::new(false)),
    };
    let t0 = std::time::Instant::now();
    let err = crate::clone_stream::scan_command_stdout_bounded(&mut cmd, None, bounds, |_out, _lim| Ok(()))
        .expect_err("descendant holding stderr past deadline must abort");
    assert!(err.to_string().contains("timed out"), "unexpected error: {err}");
    assert!(t0.elapsed() < Duration::from_secs(3), "stderr join hung waiting on descendant: {:?}", t0.elapsed());
}

#[cfg(unix)]
#[test]
fn status_for_state_reports_recovery_required_with_live_policy_when_stale_newer_gen_exists() {
    use std::io::Write;
    use std::os::unix::net::UnixListener;
    let root = std::env::temp_dir().join(format!("yori-sb-live-rec-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let paths = crate::SandboxPaths::for_daemon(root.join("home"), None, None, Some(root.clone()), None);
    let gen1 = paths.generation_dir(1);
    let gen2 = paths.generation_dir(2);
    fs::create_dir_all(&gen1).unwrap();
    fs::create_dir_all(&gen2).unwrap();
    fs::write(crate::SandboxPaths::disk_image_in(&gen1), b"disk1").unwrap();
    fs::write(crate::SandboxPaths::disk_image_in(&gen2), b"disk2").unwrap();
    let _vm_lock = crate::reset_fs::acquire_idle_vm_lock(&gen1).unwrap();
    let sock = crate::SandboxPaths::control_socket_in(&gen1);
    let listener = UnixListener::bind(&sock).unwrap();
    let srv = std::thread::spawn(move || {
        use std::io::BufRead;
        if let Ok((mut s, _)) = listener.accept() {
            let mut req = String::new();
            let _ = std::io::BufReader::new(&s).read_line(&mut req);
            let reply = r#"{"ok":true,"phase":"running","generation":1,"network":"offline","effective_cpus":4,"effective_memory_mib":4096}"#;
            let _ = writeln!(s, "{reply}");
        }
    });
    let state = crate::ActiveState { active_generation: Some(1), next_generation: 2, ..Default::default() };
    let provider = crate::macos::MacOsVirtualizationProvider::new(paths);
    let status = provider.status_for_state(&state);
    let _ = srv.join();
    assert_eq!(status.phase, crate::SandboxPhase::RecoveryRequired, "stale newer gen must block live adoption");
    assert_eq!(
        status.live_policy.as_ref().and_then(|p| p.network),
        Some(crate::NetworkMode::Offline),
        "live policy must remain attached for recovery visibility"
    );
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn startup_diag_read_is_bounded_and_rejects_fifo_and_symlink() {
    let root = std::env::temp_dir().join(format!("yori-sb-stderr-diag-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let big = root.join("startup.err");
    fs::write(&big, vec![b'E'; 100 * 1024]).unwrap();
    assert_eq!(crate::macos_helper::read_bounded_startup_diag(&big, 1024).len(), 1024);

    let link = root.join("link.err");
    std::os::unix::fs::symlink(&big, &link).unwrap();
    assert!(crate::macos_helper::read_bounded_startup_diag(&link, 1024).is_empty(), "must refuse symlink");

    let fifo = root.join("fifo.err");
    let c_fifo = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
    assert!(
        crate::macos_helper::read_bounded_startup_diag(&fifo, 1024).is_empty(),
        "must refuse FIFO without blocking"
    );
    let _ = fs::remove_dir_all(&root);
}
