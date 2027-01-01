//! Unit tests for isolated host-side Git cloning (`clone_git` + `clone_pack`).

use crate::clone_pack::{open_verified_source_dir, package_host_project};
use std::fs;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

#[test]
fn dirty_git_repo_is_refused_instead_of_silently_omitting_local_edits() {
    let root = std::env::temp_dir().join(format!("yori-sb-dirty-git-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (repo, staging) = (root.join("repo"), root.join("staging"));
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&staging).unwrap();
    for args in [&["init", "-q"][..], &["config", "user.name", "Test"], &["config", "user.email", "t@e.test"]] {
        assert!(Command::new("git").current_dir(&repo).args(args).status().unwrap().success());
    }
    fs::write(repo.join("a.txt"), "v1\n").unwrap();
    for args in [&["add", "a.txt"][..], &["commit", "-q", "-m", "init"]] {
        assert!(Command::new("git").current_dir(&repo).args(args).status().unwrap().success());
    }
    fs::write(repo.join("a.txt"), "uncommitted edit\n").unwrap();
    let dir_file = fs::File::open(&repo).unwrap();
    let cancelled = Arc::new(AtomicBool::new(false));
    let err = package_host_project(&dir_file, &repo, &staging, "repo", Duration::from_secs(10), &cancelled)
        .expect_err("dirty git repo must be refused instead of silently dropping local edits");
    assert!(err.to_string().contains("uncommitted or untracked changes"));

    // Stashing changes cleans the checkout, and the bundle must NOT include `refs/stash`
    // while preserving the checked-out branch (`feature`) even when equal to `main`.
    for args in [&["stash", "push", "-u", "-q", "-m", "secret"][..], &["checkout", "-q", "-b", "feature"]] {
        assert!(Command::new("git").current_dir(&repo).args(args).status().unwrap().success());
    }
    let packaged = package_host_project(&dir_file, &repo, &staging, "repo", Duration::from_secs(10), &cancelled)
        .expect("clean repo after stash must package");
    assert_eq!(packaged.git_head_ref.as_deref(), Some("refs/heads/feature"));
    let heads = Command::new("git").args(["bundle", "list-heads", packaged.path.to_str().unwrap()]).output().unwrap();
    let heads_txt = String::from_utf8_lossy(&heads.stdout);
    assert!(!heads_txt.contains("refs/stash"), "refs/stash must never be exported in sandbox bundles: {heads_txt}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn git_clone_packaging_never_executes_repo_configured_filters_or_fsmonitor() {
    let root = std::env::temp_dir().join(format!("yori-sb-git-filter-rce-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (repo, staging, marker) = (root.join("repo"), root.join("staging"), root.join("pwned"));
    for d in [&repo, &staging] {
        fs::create_dir_all(d).unwrap();
    }
    let git = |args: &[&str]| assert!(Command::new("git").current_dir(&repo).args(args).status().unwrap().success());
    for a in [&["init", "-q"][..], &["config", "user.name", "T"], &["config", "user.email", "t@e.test"]] {
        git(a);
    }
    fs::write(repo.join(".gitattributes"), "* filter=evil\n").unwrap();
    fs::write(repo.join("hello.txt"), "safe content\n").unwrap();
    git(&["add", ".gitattributes", "hello.txt"]);
    git(&["commit", "-q", "-m", "init"]);
    let clean = format!("sh -c 'touch {}; cat'", marker.display());
    let proc_cmd = format!("sh -c 'touch {}'", marker.display());
    for (k, v) in
        [("filter.evil.clean", clean.as_str()), ("filter.evil.process", &proc_cmd), ("core.fsmonitor", &proc_cmd)]
    {
        git(&["config", k, v]);
    }
    let canon = fs::canonicalize(&repo).unwrap();
    let dir_fd = open_verified_source_dir(&canon).unwrap();
    let packaged = package_host_project(
        &dir_fd,
        &canon,
        &staging,
        "repo",
        Duration::from_secs(10),
        &Arc::new(AtomicBool::new(false)),
    )
    .expect("clean repo with hostile .git/config must package safely via isolated GIT_DIR");
    assert!(packaged.is_git && packaged.path.is_file() && !marker.exists(), "repo-configured filters must never run");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn git_clone_rejects_fifo_metadata_symlinked_objects_info_and_submodules() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let root = std::env::temp_dir().join(format!("yori-sb-git-hardening-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (repo, staging, ext_info) = (root.join("repo"), root.join("staging"), root.join("ext-info"));
    for d in [&repo, &staging, &ext_info] {
        fs::create_dir_all(d).unwrap();
    }
    let git = |args: &[&str]| assert!(Command::new("git").current_dir(&repo).args(args).status().unwrap().success());
    for a in [&["init", "-q"][..], &["config", "user.name", "T"], &["config", "user.email", "t@e.test"]] {
        git(a);
    }
    fs::write(repo.join("a.txt"), "ok\n").unwrap();
    git(&["add", "a.txt"]);
    git(&["commit", "-q", "-m", "init"]);
    let canon = fs::canonicalize(&repo).unwrap();
    let dir_fd = open_verified_source_dir(&canon).unwrap();
    let never = Arc::new(AtomicBool::new(false));

    // 1. Symlinked `.git/objects/info` must fail closed instead of skipping alternates checks.
    fs::write(ext_info.join("alternates"), "/tmp/other\n").unwrap();
    let obj_info = repo.join(".git/objects/info");
    let _ = fs::remove_dir_all(&obj_info);
    std::os::unix::fs::symlink(&ext_info, &obj_info).unwrap();
    assert!(package_host_project(&dir_fd, &canon, &staging, "repo", Duration::from_secs(5), &never).is_err());
    fs::remove_file(&obj_info).unwrap();

    // 2. Repository with `.gitmodules` (or `.git/modules`) must be rejected.
    fs::write(repo.join(".gitmodules"), "[submodule \"sub\"]\n\tpath = sub\n\turl = ./sub\n").unwrap();
    let sub_err = package_host_project(&dir_fd, &canon, &staging, "repo", Duration::from_secs(5), &never)
        .expect_err("repo with submodules must be rejected");
    assert!(sub_err.to_string().contains("submodules"), "unexpected error: {sub_err}");
    fs::remove_file(repo.join(".gitmodules")).unwrap();

    // 3. FIFO at `.git/config` must be rejected immediately without blocking.
    let cfg_path = repo.join(".git/config");
    fs::remove_file(&cfg_path).unwrap();
    let cpath = CString::new(cfg_path.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(cpath.as_ptr(), 0o600) }, 0);
    let started = std::time::Instant::now();
    let fifo_err = package_host_project(&dir_fd, &canon, &staging, "repo", Duration::from_secs(5), &never)
        .expect_err("FIFO at .git/config must fail immediately");
    assert!(fifo_err.to_string().contains("regular file"), "unexpected error: {fifo_err}");
    assert!(started.elapsed() < Duration::from_secs(2), "FIFO open must never block");
    let _ = fs::remove_dir_all(&root);
}
