//! Serving the home's socket once the daemon has started: until it is
//! handed over, stopped by a SIGINT or stops, restarting in place onto the
//! next build whenever it asks.

use super::interrupt::Interrupts;
use super::taking_home::Held;
use crate::settings_for_tests::Holds;
use anyhow::Result;
use std::future::Future;
use std::os::fd::AsRawFd as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use yori_daemon::Daemon;
use yori_daemon::platform::reexec::{self, Carried};

/// The SIGINTs a daemon that holds its home acts on: each removes its
/// socket, the lock still held, before the daemon lets go of the rest.
pub(super) struct Stopping {
    interrupts: Interrupts,
    socket: PathBuf,
}

impl Stopping {
    pub(super) fn new(interrupts: Interrupts, socket: &Path) -> Stopping {
        Stopping { interrupts, socket: socket.to_path_buf() }
    }

    /// The next SIGINT, taken, and the socket removed. Cancel-safe
    /// ([`Interrupts::next`]).
    async fn stopped(&mut self) {
        self.interrupts.next().await;
        self.remove_socket();
    }

    /// What `work` comes to, unless a SIGINT comes first: then `None`, the
    /// socket removed.
    pub(super) async fn first<T>(&mut self, work: impl Future<Output = Result<T>>) -> Result<Option<T>> {
        let done = self.interrupts.first(work).await?;
        if done.is_none() {
            self.remove_socket();
        }
        Ok(done)
    }

    fn remove_socket(&self) {
        let _ = std::fs::remove_file(&self.socket);
    }
}

/// A daemon's checks for new releases: stopped while it restarts in
/// place, and started again if that fails.
pub(super) struct ReleaseChecking {
    /// Whether it checks at all.
    on: bool,
    checks: Option<yori_daemon::release_check::ReleaseChecks>,
}

impl ReleaseChecking {
    pub(super) fn new(on: bool) -> ReleaseChecking {
        ReleaseChecking { on, checks: None }
    }

    pub(super) fn start(&mut self, daemon: &Arc<Daemon>) {
        self.checks = self.on.then(|| daemon.check_for_releases()).flatten();
    }

    fn stop(&mut self) {
        drop(self.checks.take());
    }
}

/// What a restart in place carries and runs: the home held, the binary
/// the daemon was installed as, and where a test asked it to hold.
pub(super) struct InPlace<'a> {
    pub held: &'a Held,
    pub exe: &'a Path,
    pub holds: Holds,
}

/// Serve the socket until the daemon is handed over, stopped (`stopping`)
/// or stops, restarting in place onto the next build whenever it asks (and
/// carrying on as it is if that fails). How serving ended. A SIGINT that
/// comes once serving has stopped for a restart in place stays pending
/// across the exec, and stops the next image.
pub(super) async fn serve(
    daemon: &Arc<Daemon>,
    stopping: &mut Stopping,
    in_place: &InPlace<'_>,
    releases: &mut ReleaseChecking,
) -> Result<()> {
    loop {
        // The socket is served through a copy of its descriptor, so a
        // restart in place still has it once serving stops.
        let serving = tokio::net::UnixListener::from_std(in_place.held.listener.try_clone()?)?;
        let served = tokio::select! {
            r = daemon.clone().serve_unix(serving) => r,
            // The socket is the next daemon's now: leave it alone.
            _ = daemon.handed_over() => Ok(()),
            // Stopped, even if a restart in place was asked for meanwhile.
            () = stopping.stopped() => {
                let commits_drained = daemon.shutdown_sandbox().await;
                daemon.shutdown_mic().await;
                if !commits_drained {
                    eprintln!("yori: sandbox shutdown timed out with active worker or disk commit; exiting immediately to keep daemon lock fenced");
                    std::process::exit(1);
                }
                return Ok(());
            }
        };
        let Some((copy, successor)) = served.is_ok().then(|| daemon.in_place()).flatten() else {
            return served;
        };
        // The same process, the next build: its service manager keeps
        // tracking it. A check for a
        // release is stopped here; if its process hasn't been waited
        // for by the exec, the next image waits for it, as for every
        // child this image leaves.
        releases.stop();
        let failed = restart_in_place(in_place, stopping, &copy, &successor.build).await;
        eprintln!("yori: couldn't restart in place onto {successor} ({failed}); carrying on as {}", daemon.build());
        daemon.carry_on_after_failed_exec(&failed).await;
        releases.start(daemon);
    }
}

/// Exec the copy of the next build at `copy`, checked to be `build`, as
/// this process, carrying the home held across: only returns, saying why,
/// if that failed.
async fn restart_in_place(in_place: &InPlace<'_>, stopping: &Stopping, copy: &Path, build: &str) -> String {
    if let Err(e) = in_place.holds.at("before it restarts in place").await {
        return format!("{e:#}");
    }
    // The copy is hashed again now, and (on Linux) that open file is
    // what runs.
    let (checking, checked_build) = (copy.to_path_buf(), build.to_string());
    let checked = tokio::task::spawn_blocking(move || reexec::open_checked(&checking, &checked_build)).await;
    match checked.map_err(anyhow::Error::from).and_then(|r| r) {
        Ok(file) => {
            let exec = |sigint_taken| exec_onto(in_place, &file, copy, build, sigint_taken);
            stopping.interrupts.across_exec(exec).to_string()
        }
        Err(e) => format!("{e:#}"),
    }
}

/// Exec `file`, the copy at `copy` checked to be `build`, as this process,
/// carrying the home held across, and a SIGINT this image took if
/// `sigint_taken`: only returns, saying why, if that failed.
fn exec_onto(
    in_place: &InPlace<'_>,
    file: &std::fs::File,
    copy: &Path,
    build: &str,
    sigint_taken: bool,
) -> std::io::Error {
    let held = in_place.held;
    let carried = Carried {
        lock: held.lock.as_raw_fd(),
        socket: held.listener.as_raw_fd(),
        core: yori_daemon::platform::dumps::soft_before(),
        sigint_taken,
    };
    let mut args: Vec<std::ffi::OsString> =
        ["daemon", "--service", "--in-place", &carried.arg(), "--installed"].iter().map(Into::into).collect();
    args.push(in_place.exe.into());
    reexec::exec(file, copy, build, &args, &[carried.lock, carried.socket])
}
