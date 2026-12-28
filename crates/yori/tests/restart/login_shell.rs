//! A login shell asked what it has while the daemon restarts in place: an
//! exec ends every thread and no process, so one left running would have
//! nobody to end it.

use super::build_told::{connected, restarted_by};
use super::{Machine, WAIT, eventually};
use std::os::unix::fs::PermissionsExt as _;

#[tokio::test(flavor = "multi_thread")]
async fn a_login_shell_that_never_answers_ends_before_its_daemon_restarts_in_place() {
    let m = Machine::new();
    let asked = m.home.join("asked");
    // Stands in for a login shell whose startup files hang.
    let shell = m.home.join("zsh");
    let hangs = format!("#!/bin/sh\necho $$ > {0}.new; mv {0}.new {0}; exec sleep 60\n", asked.display());
    std::fs::write(&shell, hangs).unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
    let first = m.build_at(&m.installed(), 1);
    m.start_daemon_with(&first, &["--service"], &[("SHELL", shell.to_str().unwrap())]);
    let client = connected(&m, &m.installed()).await;
    let watching = tokio::spawn(async move { client.watch_setup().await.map(drop) });
    let pid = eventually(WAIT, async || std::fs::read_to_string(&asked)).await.expect("the shell is asked");
    let shell: libc::pid_t = pid.trim().parse().unwrap();

    let installed = m.install(2, true);
    restarted_by(&m, &installed);
    // SAFETY: kill with signal 0 only asks whether the process exists.
    let is_there = unsafe { libc::kill(shell, 0) } == 0;
    if is_there {
        // SAFETY: kill has no memory effects; the pid is this test's shell.
        unsafe { libc::kill(shell, libc::SIGKILL) };
    }
    assert!(!is_there, "the shell {shell} outlived the daemon that asked it");
    watching.abort();
}
