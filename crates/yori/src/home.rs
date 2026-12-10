//! Where yori keeps its files (`~/.yori`, or `YORI_HOME`), which build
//! this binary is, and how the command line finds or starts the daemon.

mod daemon_process;
mod interrupt;
mod serving;
mod taking_home;

pub use daemon_process::{Crossed, Start, crossed, run_daemon};
pub use interrupt::block_sigint;

use anyhow::{Context as _, Result, bail};
use std::path::PathBuf;
use std::time::Duration;
use tokio::net::UnixStream;
use yori_proto::BuildInfo;

/// The daemon's socket in the home.
pub const SOCKET: &str = "daemon.sock";

/// The daemon's log in the home, when a command started it.
pub const LOG: &str = "daemon.log";

/// Where the home is, made or not.
pub fn path() -> Result<PathBuf> {
    match std::env::var_os("YORI_HOME") {
        Some(d) => Ok(PathBuf::from(d)),
        None => Ok(PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?)
            .join(yori_install_folders::YORI_HOME_DEFAULT)),
    }
}

pub fn dir() -> Result<PathBuf> {
    let dir = path()?;
    if !dir.exists() {
        use std::os::unix::fs::DirBuilderExt as _;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    }
    Ok(dir)
}

pub fn socket() -> Result<PathBuf> {
    Ok(dir()?.join(SOCKET))
}

/// Bytes nothing reads. The scenario harness changes them in a copy of
/// this binary to make "a new build" that behaves the same (S-023); being
/// part of the binary, they change its build id.
#[used]
static BUILD_SALT: [u8; 32] = *b"yori-build-salt:0000000000000000";

/// This binary's path: what a daemon makes its build's copy again from
/// if the copy goes missing, and names when it can't (its binary there is
/// another build now, after `just install`).
fn exe() -> Result<PathBuf> {
    std::env::current_exe().context("finding the yori binary")
}

/// The binary this process is running, to hash. On Linux that is
/// `/proc/self/exe`, which opens the file this process runs even after
/// `just install` has renamed a new binary over its path, so the build
/// worked out (and the copy a daemon makes of it in `YORI_HOME/builds/`
/// when it starts, which its holders start from) is always this one
/// (yori_daemon::holder::builds). Elsewhere, its path.
fn running() -> Result<PathBuf> {
    if cfg!(target_os = "linux") {
        return Ok(PathBuf::from("/proc/self/exe"));
    }
    exe()
}

/// Which build this binary is: its version and a hash of its bytes.
pub fn build() -> Result<BuildInfo> {
    std::hint::black_box(&BUILD_SALT);
    yori_daemon::version::build_of(&running()?)
}

/// This binary's build, worked out off the async threads (it hashes the
/// whole binary).
pub async fn build_async() -> Result<BuildInfo> {
    tokio::task::spawn_blocking(build).await.context("working out which build this is")?
}

/// The running daemon, if there is one; never starts one.
pub async fn existing_daemon() -> Option<UnixStream> {
    UnixStream::connect(socket().ok()?).await.ok()
}

pub async fn daemon_stream() -> Result<UnixStream> {
    if let Some(s) = existing_daemon().await {
        return Ok(s);
    }
    let started = start_daemon(false)?;
    wait_for_started(started, Duration::from_secs(10)).await
}

/// Wait for a daemon this started to listen, as [`wait_for_daemon`]; if it
/// was started through `systemd-run` and that failed, start it again
/// directly, outside the slice.
pub async fn wait_for_started(mut started: Started, within: Duration) -> Result<UnixStream> {
    let deadline = tokio::time::Instant::now() + within;
    let mut pause = Duration::from_millis(10);
    loop {
        if let Some(s) = existing_daemon().await {
            return Ok(s);
        }
        let failed =
            started.scoped.as_mut().is_some_and(|c| c.try_wait().is_ok_and(|s| s.is_some_and(|s| !s.success())));
        if failed {
            started.scoped = None;
            spawn_daemon(started.after_handover, Err("systemd-run couldn't start it in a scope"))?;
        }
        if tokio::time::Instant::now() + pause > deadline {
            bail!("no daemon is listening; see {}", dir()?.join(LOG).display());
        }
        tokio::time::sleep(pause).await;
        pause = (pause * 2).min(Duration::from_millis(200));
    }
}

/// Connect once a daemon is listening, trying again with a short backoff:
/// a socket gives no notice when someone starts listening on it.
pub async fn wait_for_daemon(within: Duration) -> Result<UnixStream> {
    let deadline = tokio::time::Instant::now() + within;
    let mut pause = Duration::from_millis(10);
    loop {
        if let Some(s) = existing_daemon().await {
            return Ok(s);
        }
        if tokio::time::Instant::now() + pause > deadline {
            bail!("no daemon is listening; see {}", dir()?.join(LOG).display());
        }
        tokio::time::sleep(pause).await;
        pause = (pause * 2).min(Duration::from_millis(200));
    }
}

/// A daemon being started.
pub struct Started {
    /// Through `systemd-run` (which execs the daemon in place).
    scoped: Option<std::process::Child>,
    after_handover: bool,
}

/// Start `yori daemon` in the background, in its own session so closing
/// this terminal doesn't end it (and the sessions it keeps), and, with a
/// systemd user manager, in a scope of its own in Yori's slice
/// (`yori-daemon-….scope`), so the memory guard covers it and it is never
/// in the cgroup of the terminal it was started from.
/// `after_handover`: it waits for the daemon handing over to exit.
pub fn start_daemon(after_handover: bool) -> Result<Started> {
    let systemd = yori_daemon::platform::limits::Systemd::from_env();
    let scoped = spawn_daemon(after_handover, systemd.as_ref().map_err(|_| ""))?;
    Ok(Started { scoped, after_handover })
}

/// Start the daemon in a scope of `systemd`'s, or directly. Returns the
/// child when it went through `systemd-run`, to see whether that failed.
fn spawn_daemon(
    after_handover: bool,
    systemd: std::result::Result<&yori_daemon::platform::limits::Systemd, &str>,
) -> Result<Option<std::process::Child>> {
    use std::os::unix::process::CommandExt as _;
    let log = std::fs::OpenOptions::new().create(true).append(true).open(dir()?.join(LOG))?;
    let exe = std::env::current_exe()?;
    let mut cmd = match systemd {
        Ok(systemd) => systemd.scoped("yori-daemon", false, &exe),
        Err(_) => yori_daemon::platform::command::new(&exe),
    };
    cmd.arg("daemon").stdin(std::process::Stdio::null()).stdout(log.try_clone()?).stderr(log);
    // Started from inside a terminal (`just install`), it mustn't carry
    // that terminal's token, or it would end with that terminal.
    cmd.env_remove(yori_daemon::holder::sweep::TOKEN_VAR);
    // A test's `yori` runs its daemon on the same timers.
    if let Some((k, v)) = yori_proto::timers::pass_on() {
        cmd.env(k, v);
    }
    if after_handover {
        cmd.arg("--after-handover");
    }
    // SAFETY: setsid is async-signal-safe and touches no memory of ours.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let child = cmd.spawn().context("starting the daemon")?;
    Ok(systemd.is_ok().then_some(child))
}
