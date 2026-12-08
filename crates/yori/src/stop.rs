//! `yori stop`: stopping this machine's daemon, whatever its version,
//! found by what its home holds and never by a message, every terminal left
//! running in its holder (architecture.md, Stopping).
//!
//! It finds the daemon (the process holding `daemon.lock` that the kernel
//! says listens on `daemon.sock` and that took a connection there, which
//! only a daemon serving does), reads how it was started for an advisory
//! line, holds on to that process so a pid reused meanwhile is never hit,
//! checks once more that it is the daemon serving, sends it one SIGINT,
//! which every release since v0.2.0 handles as a clean stop once it serves,
//! and waits for the process to exit and the lock to be free. It writes
//! nothing anywhere and never starts a daemon; each wait is bounded by
//! `stop_wait` (`yori_proto::timers`).

mod decision;
mod lock;
mod looking;
mod outcome;
mod process;
mod service_line;
mod waiting;

use anyhow::{Context as _, Result, bail};
use looking::Finding;
use outcome::{Outcome, Refusal};
use process::{Handle, Signalled};
use service_line::ServiceLine;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::time::Instant;
use waiting::Ended;

/// A home's paths, as `yori stop` names them: absolute, whatever
/// `YORI_HOME` gives.
struct Home {
    dir: PathBuf,
    lock: PathBuf,
    socket: PathBuf,
}

impl Home {
    fn at(given: &Path) -> Result<Home> {
        let dir = std::path::absolute(given).with_context(|| format!("reading {}", given.display()))?;
        Ok(Home { lock: yori_daemon::lock::path(&dir), socket: dir.join(crate::home::SOCKET), dir })
    }
}

/// `yori stop`: stop the daemon of this machine's home and say how it went.
pub async fn run() -> Result<()> {
    let home = Home::at(&crate::home::path()?)?;
    let wait = yori_proto::timers::get().stop_wait;
    let outcome = stop(&home, wait).await?;
    let said = outcome.said(&home, wait);
    if !outcome.is_success() {
        bail!("{said}");
    }
    println!("{said}");
    Ok(())
}

/// Stop the daemon of `home`, each wait at most `wait`.
async fn stop(home: &Home, wait: Duration) -> Result<Outcome> {
    let Held { pid, handle, service } = match held(home, wait).await? {
        Holding::Held(held) => held,
        Holding::Done(done) => return Ok(done),
    };
    let signalling = || format!("signalling the daemon (pid {pid})");
    match handle.signal() {
        Signalled::Sent | Signalled::Gone => {}
        Signalled::Refused => return another_users(pid).with_context(signalling),
        Signalled::Failed(e) => return Err(e).with_context(signalling),
    }
    Ok(match waiting::wait(&home.lock, &handle, pid, Instant::now() + wait).await? {
        Ended::Stopped => Outcome::Stopped { pid, service },
        Ended::NotStopped(not) => Outcome::NotStopped(not),
    })
}

/// The daemon, held on to and checked, ready for the signal.
struct Held {
    pid: u32,
    handle: Handle,
    /// How to start it again under its service manager, if that started it.
    service: Option<ServiceLine>,
}

/// What getting hold of the daemon came to.
enum Holding {
    Held(Held),
    /// Nothing to signal: not running, or refused.
    Done(Outcome),
}

/// Find the daemon, read how it was started, hold on to it, and check once
/// more that it is the daemon serving, looking again while it changes under
/// us: everything slow comes before that last check, so nothing but the
/// signal follows it. Finding has `wait`, and the last check a `wait` of its
/// own.
async fn held(home: &Home, wait: Duration) -> Result<Holding> {
    let deadline = Instant::now() + wait;
    loop {
        let found = match looking::find(home, deadline).await? {
            Finding::Found(found) => found,
            Finding::Done(done) => return Ok(Holding::Done(done)),
        };
        let service = service_line::of(&home.dir, found.pid);
        let Some(handle) = process::hold(&found)? else { continue };
        if looking::still_serving(home, found.pid, Instant::now() + wait).await? {
            return Ok(Holding::Held(Held { pid: found.pid, handle, service }));
        }
    }
}

/// The kernel refused the signal: the daemon `pid` runs as another user,
/// named by its real uid.
fn another_users(pid: u32) -> Result<Outcome> {
    match yori_daemon::holder::sweep::real_uid(pid) {
        Some(uid) => Ok(Outcome::Refused(Refusal::AnotherUsers { pid, uid })),
        None => Err(std::io::Error::from_raw_os_error(libc::EPERM).into()),
    }
}
