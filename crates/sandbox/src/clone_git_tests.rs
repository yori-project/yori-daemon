//! Unit tests for isolated host-side Git cloning (`clone_git` + `clone_pack`).

use crate::clone_pack::{open_verified_source_dir, package_host_project};
use std::fs;
use std::path::Path;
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

#[test]
fn shallow_git_repo_and_renamed_source_checkout_are_rejected() {
    let root = std::env::temp_dir().join(format!("yori-sb-git-shallow-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (upstream, shallow, moved, staging) =
        (root.join("upstream"), root.join("shallow"), root.join("moved"), root.join("staging"));
    for d in [&upstream, &staging] {
        fs::create_dir_all(d).unwrap();
    }
    let git = |dir: &Path, args: &[&str]| {
        assert!(Command::new("git").current_dir(dir).args(args).status().unwrap().success());
    };
    for a in [&["init", "-q"][..], &["config", "user.name", "T"], &["config", "user.email", "t@e.test"]] {
        git(&upstream, a);
    }
    for (f, body, msg) in [("a.txt", "1\n", "c1"), ("b.txt", "2\n", "c2")] {
        fs::write(upstream.join(f), body).unwrap();
        git(&upstream, &["add", f]);
        git(&upstream, &["commit", "-q", "-m", msg]);
    }
    let file_url = format!("file://{}", fs::canonicalize(&upstream).unwrap().display());
    git(&root, &["clone", "-q", "--depth", "1", &file_url, shallow.to_str().unwrap()]);
    let canon_sh = fs::canonicalize(&shallow).unwrap();
    let sh_fd = open_verified_source_dir(&canon_sh).unwrap();
    let err = package_host_project(
        &sh_fd,
        &canon_sh,
        &staging,
        "sh",
        Duration::from_secs(5),
        &Arc::new(AtomicBool::new(false)),
    )
    .expect_err("shallow checkout must be refused before creating an unclonable bundle");
    assert!(err.to_string().contains("shallow"), "unexpected error: {err}");

    // Renaming the source checkout after `IsolatedGitDir::prepare` must fail `verify_unchanged`.
    let canon_up = fs::canonicalize(&upstream).unwrap();
    let up_fd = open_verified_source_dir(&canon_up).unwrap();
    let isolated = super::IsolatedGitDir::prepare(&up_fd, &staging, "pin-test").unwrap();
    assert!(isolated.verify_unchanged(&up_fd).is_ok());
    fs::rename(&canon_up, &moved).unwrap();
    assert!(isolated.verify_unchanged(&up_fd).is_err(), "renamed source checkout must fail verification");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn parse_head_branch_ref_preserves_trailing_unicode_whitespace_and_rejects_non_utf8() {
    let nbsp_branch = "ref: refs/heads/main\u{00a0}\n";
    assert_eq!(
        super::parse_head_branch_ref(nbsp_branch.as_bytes()).unwrap(),
        "refs/heads/main\u{00a0}",
        "trailing NBSP in a valid Git branch name must be preserved verbatim"
    );
    assert_eq!(super::parse_head_branch_ref(b"0123456789abcdef0123456789abcdef01234567\n").unwrap(), "");
    assert!(super::parse_head_branch_ref(b"ref: refs/heads/bad-\xff\n").is_err());
}

#[test]
fn git_clone_rejects_embedded_gitlink_without_gitmodules() {
    let root = std::env::temp_dir().join(format!("yori-sb-gitlink-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let repo = root.join("repo");
    let nested = repo.join("nested");
    let staging = root.join("staging");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir_all(&staging).unwrap();
    for dir in [&repo, &nested] {
        assert!(Command::new("git").args(["init", "-q"]).current_dir(dir).status().unwrap().success());
        assert!(Command::new("git").args(["config", "user.email", "t@e"]).current_dir(dir).status().unwrap().success());
        assert!(Command::new("git").args(["config", "user.name", "T"]).current_dir(dir).status().unwrap().success());
    }
    fs::write(nested.join("inner.txt"), "inner\n").unwrap();
    assert!(Command::new("git").args(["add", "inner.txt"]).current_dir(&nested).status().unwrap().success());
    assert!(Command::new("git").args(["commit", "-q", "-m", "inner"]).current_dir(&nested).status().unwrap().success());
    // Commit `nested` directly as a mode-160000 gitlink without creating `.gitmodules` or `.git/modules`.
    assert!(Command::new("git").args(["add", "nested"]).current_dir(&repo).status().unwrap().success());
    assert!(
        Command::new("git").args(["commit", "-q", "-m", "add gitlink"]).current_dir(&repo).status().unwrap().success()
    );
    assert!(!repo.join(".gitmodules").exists());

    let canonical = fs::canonicalize(&repo).unwrap();
    let dir_fd = open_verified_source_dir(&canonical).unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let err = package_host_project(&dir_fd, &canonical, &staging, "repo", Duration::from_secs(30), &cancel)
        .expect_err("committed mode-160000 gitlink must be rejected even without .gitmodules");
    assert!(err.to_string().contains("gitlink"), "unexpected error: {err}");

    // Also verify a newly STAGED (uncommitted) embedded gitlink is rejected even though
    // `git status --ignore-submodules=all` would otherwise hide it.
    let staged_repo = root.join("staged-repo");
    let staged_nested = staged_repo.join("nested");
    fs::create_dir_all(&staged_nested).unwrap();
    for dir in [&staged_repo, &staged_nested] {
        assert!(Command::new("git").args(["init", "-q"]).current_dir(dir).status().unwrap().success());
        assert!(Command::new("git").args(["config", "user.email", "t@e"]).current_dir(dir).status().unwrap().success());
        assert!(Command::new("git").args(["config", "user.name", "T"]).current_dir(dir).status().unwrap().success());
    }
    fs::write(staged_repo.join("a.txt"), "a\n").unwrap();
    assert!(Command::new("git").args(["add", "a.txt"]).current_dir(&staged_repo).status().unwrap().success());
    assert!(
        Command::new("git").args(["commit", "-q", "-m", "base"]).current_dir(&staged_repo).status().unwrap().success()
    );
    fs::write(staged_nested.join("inner.txt"), "in\n").unwrap();
    assert!(Command::new("git").args(["add", "inner.txt"]).current_dir(&staged_nested).status().unwrap().success());
    assert!(
        Command::new("git").args(["commit", "-q", "-m", "in"]).current_dir(&staged_nested).status().unwrap().success()
    );
    assert!(Command::new("git").args(["add", "nested"]).current_dir(&staged_repo).status().unwrap().success());
    let staged_canon = fs::canonicalize(&staged_repo).unwrap();
    let staged_fd = open_verified_source_dir(&staged_canon).unwrap();
    let staged_err =
        package_host_project(&staged_fd, &staged_canon, &staging, "srepo", Duration::from_secs(30), &cancel)
            .expect_err("staged mode-160000 gitlink must be rejected");
    assert!(staged_err.to_string().contains("gitlink"), "unexpected error: {staged_err}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn git_clone_packages_clean_split_index_repository() {
    let root = std::env::temp_dir().join(format!("yori-sb-split-index-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let repo = root.join("repo");
    let staging = root.join("staging");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&staging).unwrap();
    for args in [
        &["init", "-q"][..],
        &["config", "user.email", "t@e"],
        &["config", "user.name", "T"],
        &["update-index", "--split-index"],
    ] {
        assert!(Command::new("git").args(args).current_dir(&repo).status().unwrap().success());
    }
    fs::write(repo.join("hello.txt"), "split\n").unwrap();
    assert!(Command::new("git").args(["add", "hello.txt"]).current_dir(&repo).status().unwrap().success());
    assert!(Command::new("git").args(["commit", "-q", "-m", "init"]).current_dir(&repo).status().unwrap().success());
    assert!(Command::new("git").args(["update-index", "--split-index"]).current_dir(&repo).status().unwrap().success());

    let canonical = fs::canonicalize(&repo).unwrap();
    let dir_fd = open_verified_source_dir(&canonical).unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let packed = package_host_project(&dir_fd, &canonical, &staging, "repo", Duration::from_secs(30), &cancel)
        .expect("clean split-index repository must package cleanly");
    assert!(packed.is_git && packed.path.is_file());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn lock_and_sweep_clone_staging_reclaims_abandoned_archives_without_touching_active_lock() {
    let root = std::env::temp_dir().join(format!("yori-sb-clone-sweep-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let staging = root.join("staging");
    fs::create_dir_all(staging.join(".git-safe-999-1")).unwrap();
    fs::write(staging.join("abandoned-999-1.bundle"), b"stale").unwrap();
    let never = AtomicBool::new(false);

    let active_lock = crate::clone_pack::lock_and_sweep_clone_staging(&staging, &never).unwrap();
    assert!(!staging.join("abandoned-999-1.bundle").exists());
    assert!(!staging.join(".git-safe-999-1").exists());
    // While active_lock is held, a non-blocking startup sweep must NOT delete an in-flight archive.
    fs::write(staging.join("inflight.bundle"), b"active").unwrap();
    crate::clone_pack::try_sweep_abandoned_clone_staging(&staging);
    assert!(staging.join("inflight.bundle").is_file());
    drop(active_lock);
    // Once released, startup sweep reclaims the abandoned archive.
    crate::clone_pack::try_sweep_abandoned_clone_staging(&staging);
    assert!(!staging.join("inflight.bundle").exists());
    let _ = fs::remove_dir_all(&root);
}
