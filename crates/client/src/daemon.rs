//! Reaching this machine's daemon, and starting it when none runs, the
//! same way whatever protocol it speaks.
//!
//! The client never stops, signals or restarts a daemon or a holder. It
//! starts one only when none is running, and only the way the command line
//! does: until the command line's start logic moves into this crate (once
//! M3 has merged), by running `yori ls`, which starts the daemon if
//! it isn't running (in its own session, in a scope of Yori's slice when
//! there is a user manager, logging to `daemon.log`) and waits for it to
//! listen.
//!
//! While a daemon holds the home's lock (`daemon.lock`) but its socket
//! doesn't answer, it is starting or handing over to the next build: the
//! client waits for it and never starts another. Between a daemon handing
//! over and the next one taking the lock, nobody holds it for a moment, so
//! after a connection ends the client starts a daemon only once the lock
//! has been free for [`Patience::RECONNECT`]'s `free_for` (a daemon that was
//! stopped for good).

#[cfg(unix)]
use crate::Error;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Stdio;
use std::sync::Arc;
#[cfg(unix)]
use std::time::Duration;
#[cfg(unix)]
use tokio::net::UnixStream;
#[cfg(unix)]
use tokio::time::Instant;

/// The first wait between tries to reach a daemon that isn't answering;
/// it doubles up to [`MAX_WAIT`] (as `yori attach`).
#[cfg(unix)]
pub(crate) const FIRST_WAIT: Duration = Duration::from_millis(100);

/// The longest wait between tries.
#[cfg(unix)]
pub(crate) const MAX_WAIT: Duration = Duration::from_secs(2);

/// How long `yori ls` may take to start the daemon and list: it waits up
/// to 10 s for a daemon it started to listen.
#[cfg(unix)]
const START_WAIT: Duration = Duration::from_secs(30);

/// The wait after `wait`.
#[cfg(unix)]
pub(crate) fn next_wait(wait: Duration) -> Duration {
    (wait * 2).min(MAX_WAIT)
}

/// How to treat a daemon that isn't answering.
#[cfg(unix)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct Patience {
    /// Start a daemon once the home's lock has been free this long.
    pub free_for: Duration,
    /// Give up once a daemon has held the lock without answering this
    /// long (`None`: keep waiting).
    pub held_for: Option<Duration>,
}

#[cfg(unix)]
impl Patience {
    /// Connecting at launch: start a daemon at once if none holds the
    /// lock, as the command line does.
    pub const LAUNCH: Patience = Patience { free_for: Duration::ZERO, held_for: Some(Duration::from_secs(30)) };

    /// After a connection ended: it is restarting (wait however long the
    /// handover takes) or was stopped for good (then start it again).
    pub const RECONNECT: Patience = Patience { free_for: Duration::from_secs(2), held_for: None };

    /// After a connection ended, for a client that never starts one then
    /// (`yori attach`, [`crate::Options::start_again`]): wait for the next.
    pub const WAIT: Patience = Patience { free_for: Duration::MAX, held_for: None };
}

/// Where the daemon of one home is, and how to start it.
pub(crate) struct Daemon {
    home: PathBuf,
    starter: Arc<Starter>,
    /// The starts under way, each in a task of its own (so a caller that
    /// stops waiting never stops a start half way): aborted on drop.
    starts: std::sync::Mutex<Vec<tokio::task::AbortHandle>>,
}

/// How to start a daemon: what [`Daemon::start`]'s task needs.
struct Starter {
    #[cfg_attr(not(unix), allow(dead_code))]
    home: PathBuf,
    /// The `yori` to start it with, when the app was told (tests).
    yori: Option<PathBuf>,
    /// The whole environment `yori` is started with, when the app was told
    /// (tests give a clean one); otherwise this process's.
    #[cfg_attr(not(unix), allow(dead_code))]
    env: Option<Vec<(OsString, OsString)>>,
    /// One start at a time.
    #[cfg_attr(not(unix), allow(dead_code))]
    one: tokio::sync::Mutex<()>,
}

impl Daemon {
    /// The home it is the daemon of.
    pub fn home(&self) -> &std::path::Path {
        &self.home
    }

    pub fn new(home: PathBuf, yori: Option<PathBuf>, env: Option<Vec<(OsString, OsString)>>) -> Daemon {
        let starter = Starter { home: home.clone(), yori, env, one: tokio::sync::Mutex::new(()) };
        Daemon { home, starter: Arc::new(starter), starts: std::sync::Mutex::new(Vec::new()) }
    }

    /// The `yori` it would be started with, where it is found.
    pub(crate) async fn find_yori(&self) -> Option<PathBuf> {
        self.starter.find_yori().await
    }

    pub fn socket(&self) -> PathBuf {
        self.home.join("daemon.sock")
    }

    /// Tries to reach it, with `patience`.
    #[cfg(unix)]
    pub fn reach(&self, patience: Patience) -> Reach<'_> {
        Reach { daemon: self, patience, next_at: None, wait: FIRST_WAIT, free_since: None, held_since: None }
    }

    /// Start it if nobody else has meanwhile; returns once it listens.
    /// The start runs in a task of its own: dropping this future leaves it
    /// to finish, so `yori ls` is never left half done with the lock let go.
    #[cfg(unix)]
    async fn start(&self) -> Result<(), Error> {
        let starter = self.starter.clone();
        let task = tokio::spawn(async move { starter.start().await });
        {
            let mut starts = self.starts.lock().unwrap();
            starts.retain(|t| !t.is_finished());
            starts.push(task.abort_handle());
        }
        task.await.unwrap_or(Err(Error::Closed))
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        for start in self.starts.lock().unwrap().drain(..) {
            start.abort();
        }
    }
}

impl Starter {
    #[cfg(unix)]
    async fn start(&self) -> Result<(), Error> {
        let _one = self.one.lock().await;
        if UnixStream::connect(self.home.join("daemon.sock")).await.is_ok() {
            return Ok(());
        }
        let yori = self.find_yori().await.ok_or(Error::NotInstalled)?;
        let mut cmd = tokio::process::Command::new(&yori);
        cmd.arg("ls");
        if let Some(env) = &self.env {
            cmd.env_clear().envs(env.iter().map(|(k, v)| (k, v)));
        }
        // A test's client asks for the same timers for the daemon it
        // starts, whatever environment it was given; the daemon takes them
        // only if that environment marks it as a test's
        // (`YORI_TEST_STARTED`, testing.md "Settings for tests").
        if let Some((k, v)) = yori_proto::timers::pass_on() {
            cmd.env(k, v);
        }
        cmd.env("YORI_HOME", &self.home).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
        let ran = tokio::time::timeout(START_WAIT, cmd.output()).await;
        let out = match ran {
            Err(_) => {
                return Err(Error::NoDaemon(format!("`yori ls` didn't finish within {} s", START_WAIT.as_secs())));
            }
            Ok(Err(e)) => return Err(Error::NoDaemon(format!("couldn't run {}: {e}", yori.display()))),
            Ok(Ok(out)) => out,
        };
        if out.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&out.stderr);
        let said = said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
        let said = said.trim().trim_start_matches("yori: ");
        Err(Error::NoDaemon(if said.is_empty() { format!("`yori ls` {}", out.status) } else { said.to_string() }))
    }

    /// `yori`: the one the app was given, then `YORI_BIN`,
    /// `~/.local/bin/yori` (where `just install` puts it), then the login
    /// shell's `PATH`.
    pub(crate) async fn find_yori(&self) -> Option<PathBuf> {
        #[cfg(unix)]
        {
            if let Some(yori) = &self.yori {
                return Some(yori.clone());
            }
            if let Some(found) = look_for_yori(std::env::var_os("YORI_BIN"), std::env::var_os("HOME")) {
                return Some(found);
            }
            in_login_shell(self.env.as_deref()).await
        }
        #[cfg(not(unix))]
        {
            self.yori.clone()
        }
    }
}

/// `YORI_BIN` if it names a file, else `$HOME/.local/bin/yori` if it is one.
#[cfg(unix)]
fn look_for_yori(yori_bin: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let named = yori_bin.map(PathBuf::from).filter(|p| p.is_file());
    named.or_else(|| home.map(|h| Path::new(&h).join(".local/bin/yori")).filter(|p| p.is_file()))
}

/// `yori` on the login shell's `PATH` (the app may have been started with a
/// bare one, as a macOS app is): the last resort, after the `yori` the app
/// names, `YORI_BIN` and `~/.local/bin`. The shell gets the environment
/// `yori` would be started with (`env`, when the app gave one: without the
/// variables it keeps to itself), else this process's.
#[cfg(unix)]
async fn in_login_shell(env: Option<&[(OsString, OsString)]>) -> Option<PathBuf> {
    let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into());
    // How long looking for `yori` in the login shell's `PATH` may take:
    // `login_shell_wait` in the timer table (5 s).
    ask_login_shell(Path::new(&shell), yori_proto::timers::get().login_shell_wait, env).await
}

/// `yori` on `shell`'s login `PATH`, if it says within `wait`, run with
/// `env` (or this process's environment). The shell runs in a process
/// group of its own, and the whole group is killed if it takes longer, so
/// nothing a slow profile started is left behind.
#[cfg(unix)]
async fn ask_login_shell(shell: &Path, wait: Duration, env: Option<&[(OsString, OsString)]>) -> Option<PathBuf> {
    let mut cmd = tokio::process::Command::new(shell);
    if let Some(env) = env {
        cmd.env_clear().envs(env.iter().map(|(k, v)| (k, v)));
    }
    cmd.args(["-l", "-c", "command -v yori"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true);
    let child = cmd.spawn().ok()?;
    let group = child.id().and_then(|pid| i32::try_from(pid).ok());
    let Ok(out) = tokio::time::timeout(wait, child.wait_with_output()).await else {
        if let Some(group) = group {
            // SAFETY: kill(2) of the process group this function just made
            // for the shell (its id is the shell's own pid).
            unsafe { libc::kill(-group, libc::SIGKILL) };
        }
        return None;
    };
    let out = out.ok()?;
    let said = String::from_utf8_lossy(&out.stdout);
    let path = PathBuf::from(said.lines().rev().find(|l| !l.trim().is_empty())?.trim());
    (path.is_absolute() && path.is_file()).then_some(path)
}

/// Is `home`'s daemon lock held: is a daemon running, starting or handing
/// over there? Asked without taking it: a shared lock is refused while a
/// daemon holds it exclusively, and closing the file lets go at once.
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn lock_is_held(home: &Path) -> bool {
    let Ok(file) = std::fs::File::open(home.join("daemon.lock")) else { return false };
    loop {
        match file.try_lock_shared() {
            Ok(()) => return false,
            Err(std::fs::TryLockError::Error(e)) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            // Anything but "it is free" counts as held: never start a
            // second daemon on a guess.
            Err(_) => return true,
        }
    }
}

/// Tries to reach a daemon: each [`Reach::next`] returns a connected
/// socket, waiting (and starting a daemon) as its [`Patience`] says.
#[cfg(unix)]
pub(crate) struct Reach<'a> {
    daemon: &'a Daemon,
    patience: Patience,
    /// When the next try may be made (`None`: now).
    next_at: Option<Instant>,
    wait: Duration,
    /// Since when the lock has been seen free, and held, without an answer.
    free_since: Option<Instant>,
    held_since: Option<Instant>,
}

#[cfg(unix)]
impl Reach<'_> {
    /// The next connection to the daemon. Cancel-safe: dropped while it
    /// waits, the next call carries on with the same waits. An error says
    /// why it couldn't (`yori` isn't installed, it didn't start, or a
    /// daemon held the lock for too long); calling again keeps trying.
    pub async fn next(&mut self) -> Result<UnixStream, Error> {
        loop {
            if let Some(at) = self.next_at {
                tokio::time::sleep_until(at).await;
            }
            self.next_at = Some(Instant::now() + self.wait);
            self.wait = next_wait(self.wait);
            if let Ok(stream) = UnixStream::connect(self.daemon.socket()).await {
                (self.free_since, self.held_since) = (None, None);
                return Ok(stream);
            }
            let now = Instant::now();
            if lock_is_held(&self.daemon.home) {
                self.free_since = None;
                let since = *self.held_since.get_or_insert(now);
                if let Some(most) = self.patience.held_for
                    && now - since >= most
                {
                    self.held_since = None;
                    return Err(Error::NoDaemon(format!(
                        "a daemon holds {} but hasn't answered for {} s",
                        self.daemon.home.join("daemon.lock").display(),
                        most.as_secs()
                    )));
                }
                continue;
            }
            self.held_since = None;
            let since = *self.free_since.get_or_insert(now);
            if now - since < self.patience.free_for {
                continue;
            }
            self.free_since = None;
            self.daemon.start().await?;
            self.next_at = None;
        }
    }
}

#[cfg(test)]
mod tests;
